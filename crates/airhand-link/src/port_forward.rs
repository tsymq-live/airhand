use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use quinn::{RecvStream, SendStream};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{oneshot, watch, Semaphore};

use crate::lanes::LaneStreams;
use crate::paths::Paths;
use crate::tasks::OwnedTask;
use crate::secure::{Opener, PortForwardKeys, Sealer};
use airhand_proto::SessionLane;

const MAX_ADDRESS: usize = 255;
const MAX_DATAGRAM: usize = 65_507;
const MAX_FRAME: usize = 128 * 1024;
const COPY_CHUNK: usize = 32 * 1024;
const DATAGRAM_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ACTIVE_FLOWS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortProtocol {
    Tcp,
    Udp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortRule {
    pub id: String,
    pub name: String,
    pub local_port: u16,
    pub target_address: String,
    pub target_port: u16,
    pub protocol: PortProtocol,
}

impl PortRule {
    fn validate(&self) -> Result<()> {
        if self.id.is_empty() || self.id.len() > 64 || self.name.trim().is_empty() || self.name.chars().count() > 80 {
            return Err(anyhow!("invalid port mapping name or id"));
        }
        if self.local_port == 0 || self.target_port == 0 {
            return Err(anyhow!("port must be between 1 and 65535"));
        }
        let address = self.target_address.trim();
        if address.is_empty() || address.len() > MAX_ADDRESS || address.chars().any(|c| matches!(c, '/' | '\\' | '\0' | '\n' | '\r')) {
            return Err(anyhow!("invalid target address"));
        }
        Ok(())
    }

    fn target(&self) -> String {
        let address = self.target_address.trim();
        let address = address.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(address);
        match address.parse::<IpAddr>() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]:{}", self.target_port),
            _ => format!("{address}:{}", self.target_port),
        }
    }
}

struct RuleTask {
    rule: PortRule,
    cancel: watch::Sender<bool>,
}

struct Inner {
    session_id: u64,
    paths: Paths,
    next_id: AtomicU64,
    keys: Arc<PortForwardKeys>,
    active: Arc<Semaphore>,
    tcp_pending: Mutex<HashMap<u64, oneshot::Sender<(bool, RecvStream, Opener)>>>,
    udp_peers: Mutex<HashMap<u64, (Arc<UdpSocket>, SocketAddr)>>,
    rules: Mutex<HashMap<String, RuleTask>>,
}

pub struct PortForwardController {
    inner: Arc<Inner>,
    _task: OwnedTask<()>,
}

impl PortForwardController {
    pub fn start(session_id: u64, paths: Paths, mut incoming: LaneStreams, keys: PortForwardKeys) -> Arc<Self> {
        let keys = Arc::new(keys);
        let inner = Arc::new(Inner {
            session_id,
            paths,
            next_id: AtomicU64::new(0),
            keys,
            active: Arc::new(Semaphore::new(MAX_ACTIVE_FLOWS)),
            tcp_pending: Mutex::new(HashMap::new()),
            udp_peers: Mutex::new(HashMap::new()),
            rules: Mutex::new(HashMap::new()),
        });
        let task_inner = inner.clone();
        let task = OwnedTask(tokio::spawn(async move {
            while let Some(stream) = incoming.recv().await {
                let inner = task_inner.clone();
                let keys = inner.keys.clone();
                tokio::spawn(async move { handle_return_stream(inner, stream.recv, &keys).await });
            }
        }));
        Arc::new(Self { inner, _task: task })
    }

    pub fn add(&self, rule: PortRule) -> Result<()> {
        rule.validate()?;
        let mut rules = self.inner.rules.lock().unwrap();
        if rules.contains_key(&rule.id) {
            return Err(anyhow!("port mapping already exists"));
        }
        if rules.values().any(|entry| entry.rule.local_port == rule.local_port && entry.rule.protocol == rule.protocol) {
            return Err(anyhow!("local port is already mapped"));
        }
        let (cancel, rx) = watch::channel(false);
        let task = match rule.protocol {
            PortProtocol::Tcp => {
                let std_listener = std::net::TcpListener::bind(("127.0.0.1", rule.local_port))
                    .context("could not bind local TCP port")?;
                std_listener.set_nonblocking(true)?;
                let listener = TcpListener::from_std(std_listener)?;
                let inner = self.inner.clone();
                let rule = rule.clone();
                tokio::spawn(async move { tcp_listener(inner, rule, listener, rx).await })
            }
            PortProtocol::Udp => {
                let std_socket = std::net::UdpSocket::bind(("127.0.0.1", rule.local_port))
                    .context("could not bind local UDP port")?;
                std_socket.set_nonblocking(true)?;
                let socket = Arc::new(UdpSocket::from_std(std_socket)?);
                let inner = self.inner.clone();
                let rule = rule.clone();
                tokio::spawn(async move { udp_listener(inner, rule, socket, rx).await })
            }
        };
        drop(task);
        rules.insert(rule.id.clone(), RuleTask { rule, cancel });
        Ok(())
    }

    pub fn remove(&self, id: &str) -> bool {
        let Some(rule) = self.inner.rules.lock().unwrap().remove(id) else { return false };
        let _ = rule.cancel.send(true);
        true
    }

    pub fn close_all(&self) {
        let rules = std::mem::take(&mut *self.inner.rules.lock().unwrap());
        for (_, rule) in rules { let _ = rule.cancel.send(true); }
    }
}

impl Drop for PortForwardController {
    fn drop(&mut self) { self.close_all(); }
}

async fn tcp_listener(inner: Arc<Inner>, rule: PortRule, listener: TcpListener, mut cancel: watch::Receiver<bool>) {
    loop {
        tokio::select! {
            changed = cancel.changed() => if changed.is_err() || *cancel.borrow() { break; },
            accepted = listener.accept() => match accepted {
                Ok((client, _)) => {
                    let inner = inner.clone();
                    let rule = rule.clone();
                    let cancel = cancel.clone();
                    tokio::spawn(async move { forward_tcp(inner, rule, client, cancel).await });
                }
                Err(_) => break,
            }
        }
    }
}

async fn forward_tcp(inner: Arc<Inner>, rule: PortRule, client: TcpStream, mut cancel: watch::Receiver<bool>) {
    let Ok(_permit) = inner.active.clone().try_acquire_owned() else { return };
    let id = inner.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let (tx, rx) = oneshot::channel();
    inner.tcp_pending.lock().unwrap().insert(id, tx);
    let opened = async {
        let mut stream = crate::lanes::open_lane(inner.paths.relay(), inner.session_id, SessionLane::PortForward).await?;
        stream.write_u64_le(id).await?;
        let mut sealer = inner.keys.sealer(id);
        write_tcp_open(&mut stream, &mut sealer, &rule).await?;
        let (ok, mut remote, mut opener) = rx.await.context("remote target connection closed")?;
        if !ok { return Err(anyhow!("remote target refused the connection")); }
        let (mut client_read, mut client_write) = client.into_split();
        let to_remote = copy_to_encrypted(&mut client_read, &mut stream, &mut sealer);
        let to_client = copy_from_encrypted(&mut remote, &mut client_write, &mut opener);
        tokio::try_join!(to_remote, to_client)?;
        Result::<()>::Ok(())
    };
    tokio::select! { _ = cancel.changed() => {}, _ = opened => {} }
    inner.tcp_pending.lock().unwrap().remove(&id);
}

async fn udp_listener(inner: Arc<Inner>, rule: PortRule, socket: Arc<UdpSocket>, mut cancel: watch::Receiver<bool>) {
    let mut buffer = vec![0u8; MAX_DATAGRAM];
    loop {
        tokio::select! {
            changed = cancel.changed() => if changed.is_err() || *cancel.borrow() { break; },
            received = socket.recv_from(&mut buffer) => match received {
                Ok((len, peer)) => {
                    let inner = inner.clone();
                    let rule = rule.clone();
                    let socket = socket.clone();
                    let bytes = buffer[..len].to_vec();
                    tokio::spawn(async move { forward_udp(inner, rule, socket, peer, bytes).await });
                }
                Err(_) => break,
            }
        }
    }
}

async fn forward_udp(inner: Arc<Inner>, rule: PortRule, socket: Arc<UdpSocket>, peer: SocketAddr, bytes: Vec<u8>) {
    let Ok(_permit) = inner.active.clone().try_acquire_owned() else { return };
    let id = inner.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    inner.udp_peers.lock().unwrap().insert(id, (socket, peer));
    let result = async {
        let mut stream = crate::lanes::open_lane(inner.paths.relay(), inner.session_id, SessionLane::PortForward).await?;
        stream.write_u64_le(id).await?;
        let mut sealer = inner.keys.sealer(id);
        write_udp_packet(&mut stream, &mut sealer, &rule, &bytes).await?;
        stream.finish()?;
        Ok::<(), anyhow::Error>(())
    }.await;
    if result.is_err() { inner.udp_peers.lock().unwrap().remove(&id); }
    else {
        let cleanup = inner.clone();
        tokio::spawn(async move {
            tokio::time::sleep(DATAGRAM_TIMEOUT + Duration::from_secs(1)).await;
            cleanup.udp_peers.lock().unwrap().remove(&id);
        });
    }
}

async fn handle_return_stream(inner: Arc<Inner>, mut stream: RecvStream, keys: &PortForwardKeys) -> Result<()> {
    let id = stream.read_u64_le().await?;
    let mut opener = keys.opener(id);
    let frame = read_secure(&mut stream, &mut opener).await?.context("empty port mapping response")?;
    match frame.first().copied() {
        Some(2) => {
            let ok = frame.get(1).copied().unwrap_or(0) != 0;
            if let Some(tx) = inner.tcp_pending.lock().unwrap().remove(&id) { let _ = tx.send((ok, stream, opener)); }
        }
        Some(4) => {
            let data = frame.get(1..).ok_or_else(|| anyhow!("invalid UDP response"))?;
            if data.len() > MAX_DATAGRAM { return Err(anyhow!("invalid forwarded datagram size")); }
            let destination = { inner.udp_peers.lock().unwrap().remove(&id) };
            if let Some((socket, peer)) = destination { let _ = socket.send_to(data, peer).await; }
        }
        _ => return Err(anyhow!("invalid port mapping response")),
    }
    Ok(())
}

pub async fn serve_host(session_id: u64, paths: Paths, mut incoming: LaneStreams, keys: PortForwardKeys) {
    let keys = Arc::new(keys);
    let active = Arc::new(Semaphore::new(MAX_ACTIVE_FLOWS));
    while let Some(stream) = incoming.recv().await {
        let Ok(permit) = active.clone().try_acquire_owned() else { continue };
        let paths = paths.clone();
        let keys = keys.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = handle_host_stream(session_id, paths, stream.recv, &keys).await;
        });
    }
}

async fn handle_host_stream(session_id: u64, paths: Paths, mut stream: RecvStream, keys: &PortForwardKeys) -> Result<()> {
    let id = stream.read_u64_le().await?;
    let mut opener = keys.opener(id);
    let frame = read_secure(&mut stream, &mut opener).await?.context("empty port mapping request")?;
    match frame.first().copied() {
        Some(1) => {
            let (target, _) = decode_target(&frame, 1)?;
            match TcpStream::connect(target.as_str()).await {
                Ok(target_stream) => {
                    let mut response = crate::lanes::open_lane(paths.relay(), session_id, SessionLane::PortForward).await?;
                    response.write_u64_le(id).await?;
                    let mut sealer = keys.sealer(id);
                    write_secure(&mut response, &mut sealer, &[2, 1]).await?;
                    let (mut target_read, mut target_write) = target_stream.into_split();
                    let to_target = copy_from_encrypted(&mut stream, &mut target_write, &mut opener);
                    let to_controller = copy_to_encrypted(&mut target_read, &mut response, &mut sealer);
                    let _ = tokio::try_join!(to_target, to_controller);
                }
                Err(_) => {
                    let mut response = crate::lanes::open_lane(paths.relay(), session_id, SessionLane::PortForward).await?;
                    response.write_u64_le(id).await?;
                    let mut sealer = keys.sealer(id);
                    write_secure(&mut response, &mut sealer, &[2, 0]).await?;
                    response.finish()?;
                }
            }
        }
        Some(3) => {
            let (target, offset) = decode_target(&frame, 1)?;
            let len_end = offset + 2;
            if frame.len() < len_end { return Err(anyhow!("invalid forwarded datagram")); }
            let len = u16::from_le_bytes([frame[offset], frame[offset + 1]]) as usize;
            if len > MAX_DATAGRAM || frame.len() != len_end + len { return Err(anyhow!("invalid forwarded datagram size")); }
            let data = &frame[len_end..];
            let addr = tokio::net::lookup_host(&target).await?.next().context("UDP target did not resolve")?;
            let bind = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
            let udp = UdpSocket::bind(bind).await?;
            udp.send_to(data, addr).await?;
            let mut reply = vec![0; MAX_DATAGRAM];
            if let Ok(Ok((len, _))) = tokio::time::timeout(DATAGRAM_TIMEOUT, udp.recv_from(&mut reply)).await {
                let mut response = crate::lanes::open_lane(paths.relay(), session_id, SessionLane::PortForward).await?;
                response.write_u64_le(id).await?;
                let mut sealer = keys.sealer(id);
                let mut frame = Vec::with_capacity(len + 1);
                frame.push(4);
                frame.extend_from_slice(&reply[..len]);
                write_secure(&mut response, &mut sealer, &frame).await?;
                response.finish()?;
            }
        }
        _ => return Err(anyhow!("invalid port mapping request")),
    }
    Ok(())
}

async fn write_tcp_open(stream: &mut SendStream, sealer: &mut Sealer, rule: &PortRule) -> Result<()> {
    let mut frame = vec![1];
    encode_target(&mut frame, &rule.target())?;
    write_secure(stream, sealer, &frame).await
}

async fn write_udp_packet(stream: &mut SendStream, sealer: &mut Sealer, rule: &PortRule, data: &[u8]) -> Result<()> {
    let mut frame = vec![3];
    encode_target(&mut frame, &rule.target())?;
    frame.extend_from_slice(&(data.len() as u16).to_le_bytes());
    frame.extend_from_slice(data);
    write_secure(stream, sealer, &frame).await
}

fn encode_target(frame: &mut Vec<u8>, target: &str) -> Result<()> {
    let len = u16::try_from(target.len()).context("target address is too long")?;
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(target.as_bytes());
    Ok(())
}

fn decode_target(frame: &[u8], start: usize) -> Result<(String, usize)> {
    if frame.len() < start + 2 { return Err(anyhow!("invalid target address")); }
    let len = u16::from_le_bytes([frame[start], frame[start + 1]]) as usize;
    if len == 0 || len > MAX_ADDRESS + 8 { return Err(anyhow!("invalid target address length")); }
    let end = start + 2 + len;
    let target = String::from_utf8(frame.get(start + 2..end).ok_or_else(|| anyhow!("invalid target address"))?.to_vec())
        .context("invalid target address")?;
    let valid = if target.starts_with('[') {
        target.parse::<SocketAddr>().is_ok()
    } else {
        let Some((host, port)) = target.rsplit_once(':') else { return Err(anyhow!("invalid target")); };
        !host.is_empty() && port.parse::<u16>().is_ok()
    };
    if !valid { return Err(anyhow!("invalid target")); }
    Ok((target, end))
}

async fn write_secure(stream: &mut SendStream, sealer: &mut Sealer, data: &[u8]) -> Result<()> {
    let sealed = sealer.seal(data)?;
    let len = u32::try_from(sealed.len()).context("port mapping frame too large")?;
    stream.write_u32_le(len).await?;
    stream.write_all(&sealed).await?;
    Ok(())
}

async fn read_secure(stream: &mut RecvStream, opener: &mut Opener) -> Result<Option<Vec<u8>>> {
    let mut prefix = [0u8; 4];
    if stream.read(&mut prefix[..1]).await? == Some(0) { return Ok(None); }
    stream.read_exact(&mut prefix[1..]).await?;
    let len = u32::from_le_bytes(prefix) as usize;
    if len < airhand_proto::handshake::SEAL_OVERHEAD || len > MAX_FRAME { return Err(anyhow!("invalid port mapping frame length")); }
    let mut sealed = vec![0; len];
    stream.read_exact(&mut sealed).await?;
    opener.open(&mut sealed)?;
    Ok(Some(sealed))
}

async fn copy_to_encrypted<R: tokio::io::AsyncRead + Unpin>(reader: &mut R, stream: &mut SendStream, sealer: &mut Sealer) -> Result<u64> {
    let mut buf = vec![0; COPY_CHUNK];
    let mut total = 0;
    loop {
        let len = reader.read(&mut buf).await?;
        if len == 0 { stream.finish()?; return Ok(total); }
        write_secure(stream, sealer, &buf[..len]).await?;
        total += len as u64;
    }
}

async fn copy_from_encrypted<W: tokio::io::AsyncWrite + Unpin>(stream: &mut RecvStream, writer: &mut W, opener: &mut Opener) -> Result<u64> {
    let mut total = 0;
    while let Some(data) = read_secure(stream, opener).await? {
        writer.write_all(&data).await?;
        total += data.len() as u64;
    }
    writer.shutdown().await?;
    Ok(total)
}
