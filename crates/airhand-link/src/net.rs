use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::wire::read_frame;
use airhand_proto::framing;
use airhand_proto::signal::{AccountInfo, ClientHello, ClientMsg, RelayNodeSummary, ServerHello};
use airhand_proto::{ALPN, MAX_SIGNAL_MSG, RELAY_ALPN, Role, SIGNAL_VERSION};
use anyhow::{Context, Result, anyhow, bail};
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{
    ClientConfig, Connection, Endpoint, EndpointConfig, RecvStream, SendStream, TransportConfig,
    VarInt,
};
use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::direct::Punch;
use crate::problem::Problem;
use crate::proxy::Socks5Proxy;

#[derive(Clone)]
pub struct LinkConfig {
    pub server: String,
    pub trust: Trust,
    pub name: String,
    pub os: String,
    pub auth_token: Option<String>,
    pub socks5_proxy: Option<Socks5Proxy>,
}

impl std::fmt::Debug for LinkConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkConfig")
            .field("server", &self.server)
            .field("pinned", &self.pinned())
            .field("name", &self.name)
            .field("os", &self.os)
            .field("authenticated", &self.auth_token.is_some())
            .field("socks5_proxy", &self.socks5_proxy.is_some())
            .finish()
    }
}

#[derive(Clone)]
pub enum Trust {
    Pinned([u8; 32]),
    FirstUse(Arc<dyn TrustStore>),
}

pub trait TrustStore: Send + Sync + 'static {
    fn load(&self, server: &str) -> Option<[u8; 32]>;
    fn save(&self, server: &str, fp: [u8; 32]);
}

#[derive(Default)]
pub struct MemoryTrust(Mutex<Option<(String, [u8; 32])>>);

impl MemoryTrust {
    pub fn with(server: &str, fp: Option<[u8; 32]>) -> Self {
        Self(Mutex::new(fp.map(|fp| (server.to_string(), fp))))
    }
}

impl TrustStore for MemoryTrust {
    fn load(&self, server: &str) -> Option<[u8; 32]> {
        match &*self.0.lock().unwrap() {
            Some((s, fp)) if s == server => Some(*fp),
            _ => None,
        }
    }

    fn save(&self, server: &str, fp: [u8; 32]) {
        *self.0.lock().unwrap() = Some((server.to_string(), fp));
    }
}

impl LinkConfig {
    pub fn new(
        server: impl Into<String>,
        fingerprint: &str,
        name: impl Into<String>,
        os: impl Into<String>,
    ) -> Result<Self> {
        let trust = match parse_fingerprint(fingerprint)? {
            Some(fp) => Trust::Pinned(fp),
            None => Trust::FirstUse(Arc::new(MemoryTrust::default())),
        };
        Ok(Self {
            server: server.into(),
            trust,
            name: name.into(),
            os: os.into(),
            auth_token: None,
            socks5_proxy: None,
        })
    }

    pub fn with_auth_token(mut self, token: Option<String>) -> Self {
        self.auth_token = token;
        self
    }

    pub fn with_socks5_proxy(mut self, proxy: Option<Socks5Proxy>) -> Self {
        self.socks5_proxy = proxy;
        self
    }

    pub fn with_store(mut self, store: Arc<dyn TrustStore>) -> Self {
        if let Trust::FirstUse(_) = self.trust {
            self.trust = Trust::FirstUse(store);
        }
        self
    }

    pub fn pinned(&self) -> bool {
        matches!(self.trust, Trust::Pinned(_))
    }

    fn expected(&self) -> Option<[u8; 32]> {
        match &self.trust {
            Trust::Pinned(fp) => Some(*fp),
            Trust::FirstUse(store) => store.load(&self.server),
        }
    }
}

pub fn format_fingerprint(fp: &[u8; 32]) -> String {
    fp.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn parse_fingerprint(s: &str) -> Result<Option<[u8; 32]>> {
    if let Some(c) = s
        .chars()
        .find(|c| !c.is_ascii_hexdigit() && *c != ':' && !c.is_ascii_whitespace())
    {
        bail!("the server certificate fingerprint contains {c:?}: expected 64 hex digits");
    }
    let hex: Vec<u8> = s.bytes().filter(u8::is_ascii_hexdigit).collect();
    if hex.is_empty() {
        return Ok(None);
    }
    if hex.len() != 64 {
        bail!(
            "the server certificate fingerprint must be 64 hex digits, got {}",
            hex.len()
        );
    }
    let mut out = [0u8; 32];
    for (b, pair) in out.iter_mut().zip(hex.chunks(2)) {
        *b = u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
    }
    Ok(Some(out))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum ServerState {
    Connecting,
    Connected,
    Disconnected {
        reason: Problem,
    },
}

pub type Report = Arc<dyn Fn(ServerState) + Send + Sync>;

pub struct Signal {
    pub conn: Connection,
    pub send: SendStream,
    pub recv: RecvStream,
    pub file_limit: Option<u64>,
    pub api_url: Option<String>,
    pub account: Option<AccountInfo>,
    pub relay_nodes: Vec<RelayNodeSummary>,
    pub endpoint: Endpoint,
    pub punch: Punch,
    pub server_addrs: Vec<SocketAddr>,
}

pub(crate) const DATAGRAM_SEND_BUFFER: usize = 16 * 1024;

pub fn transport_config() -> TransportConfig {
    let mut t = TransportConfig::default();
    t.max_concurrent_bidi_streams(VarInt::from_u32(0));
    t.max_concurrent_uni_streams(VarInt::from_u32(1024));
    t.max_idle_timeout(Some(Duration::from_secs(10).try_into().unwrap()));
    t.keep_alive_interval(Some(Duration::from_secs(2)));
    t.stream_receive_window(VarInt::from_u32(16 * 1024 * 1024));
    t.receive_window(VarInt::from_u32(64 * 1024 * 1024));
    t.send_window(64 * 1024 * 1024);
    t.datagram_send_buffer_size(DATAGRAM_SEND_BUFFER);
    t.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
    t
}

#[derive(Default)]
struct Seen {
    mismatch: AtomicBool,
    fp: Mutex<Option<[u8; 32]>>,
}

fn client_config_with_alpn(
    expected: Option<[u8; 32]>,
    seen: Arc<Seen>,
    alpn: &[u8],
) -> Result<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedVerifier {
            provider,
            pin: expected,
            seen,
        }))
        .with_no_client_auth();
    tls.alpn_protocols = vec![alpn.to_vec()];
    let mut cfg = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    cfg.transport_config(Arc::new(transport_config()));
    Ok(cfg)
}

fn client_config(expected: Option<[u8; 32]>, seen: Arc<Seen>) -> Result<ClientConfig> {
    client_config_with_alpn(expected, seen, ALPN)
}

pub(crate) fn relay_client_config(expected: [u8; 32]) -> Result<ClientConfig> {
    client_config_with_alpn(Some(expected), Arc::new(Seen::default()), RELAY_ALPN)
}

pub(crate) async fn resolve_addr(addr: &str) -> Result<(Vec<SocketAddr>, String)> {
    resolve(addr).await
}

async fn resolve(addr: &str) -> Result<(Vec<SocketAddr>, String)> {
    let host = addr
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(addr)
        .trim_matches(['[', ']']);
    let sni = if host.parse::<std::net::IpAddr>().is_ok() {
        "airhand".to_string()
    } else {
        host.to_string()
    };
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host(addr)
        .await
        .with_context(|| format!("can't resolve {addr}"))?
        .collect();
    if addrs.is_empty() {
        bail!("{addr} has no usable IP address");
    }
    Ok((interleave(addrs), sni))
}

fn interleave(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let mut unique: Vec<SocketAddr> = Vec::with_capacity(addrs.len());
    for a in addrs {
        if !unique.contains(&a) {
            unique.push(a);
        }
    }
    let first_v6 = unique.first().is_some_and(SocketAddr::is_ipv6);
    let (mut a, mut b): (Vec<_>, Vec<_>) =
        unique.into_iter().partition(|x| x.is_ipv6() == first_v6);
    a.reverse();
    b.reverse();
    let mut out = Vec::with_capacity(a.len() + b.len());
    while let Some(x) = a.pop() {
        out.push(x);
        if let Some(y) = b.pop() {
            out.push(y);
        }
    }
    out.extend(b.into_iter().rev());
    out
}

type Attempt = (Endpoint, Punch, Connection, [u8; 32]);

async fn attempt(
    addr: SocketAddr,
    sni: Arc<str>,
    expected: Option<[u8; 32]>,
    mismatch: Arc<AtomicBool>,
    socks5: Option<Socks5Proxy>,
) -> Result<Attempt> {
    let seen = Arc::new(Seen::default());
    let (socket, punch, runtime) = match socks5 {
        Some(ref proxy) => crate::proxy::bind_socks5(proxy, addr)
            .await
            .context("can't create a SOCKS5 UDP socket")?,
        None => crate::direct::bind(addr).context("can't create a UDP socket")?,
    };
    let mut endpoint =
        Endpoint::new_with_abstract_socket(EndpointConfig::default(), None, socket, runtime)
            .context("can't create a QUIC endpoint")?;
    endpoint.set_default_client_config(client_config(expected, seen.clone())?);
    let result = endpoint.connect(addr, &sni)?.await;
    if seen.mismatch.load(Ordering::Relaxed) {
        mismatch.store(true, Ordering::Relaxed);
    }
    let conn = result.with_context(|| format!("can't connect to {addr}"))?;
    let fp = seen
        .fp
        .lock()
        .unwrap()
        .ok_or_else(|| anyhow!("{addr} didn't present a certificate"))?;
    Ok((endpoint, punch, conn, fp))
}

async fn connect_any(
    server: &str,
    addrs: Vec<SocketAddr>,
    sni: String,
    expected: Option<[u8; 32]>,
    mismatch: Arc<AtomicBool>,
    socks5: Option<Socks5Proxy>,
) -> Result<Attempt> {
    const STAGGER: Duration = Duration::from_millis(250);
    type Attempts = JoinSet<Result<Attempt>>;
    let sni: Arc<str> = sni.into();
    let mut next = addrs.into_iter();
    let mut tasks: Attempts = JoinSet::new();
    let mut last_err: Option<anyhow::Error> = None;
    let spawn = |tasks: &mut Attempts, addr: SocketAddr| {
        tasks.spawn(attempt(
            addr,
            sni.clone(),
            expected,
            mismatch.clone(),
            socks5.clone(),
        ));
    };
    if let Some(addr) = next.next() {
        spawn(&mut tasks, addr);
    }
    let deadline = tokio::time::sleep(CONNECT_TIMEOUT);
    tokio::pin!(deadline);
    loop {
        let stagger = tokio::time::sleep(STAGGER);
        tokio::select! {
            _ = &mut deadline => {
                return Err(last_err.unwrap_or_else(|| anyhow!("timed out connecting to {server}")));
            }
            Some(done) = tasks.join_next() => match done {
                Ok(Ok(won)) => return Ok(won),
                Ok(Err(e)) => {
                    last_err = Some(e);
                    match next.next() {
                        Some(addr) => spawn(&mut tasks, addr),
                        None if tasks.is_empty() => return Err(last_err.unwrap()),
                        None => {}
                    }
                }
                Err(e) => return Err(anyhow!("connection attempt failed: {e}")),
            },
            _ = stagger, if next.len() > 0 => {
                if let Some(addr) = next.next() {
                    spawn(&mut tasks, addr);
                }
            }
        }
    }
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

pub async fn connect_signal(
    cfg: &LinkConfig,
    role: Role,
    first: Option<&ClientMsg>,
) -> std::result::Result<Signal, Problem> {
    handshake(cfg, role, first)
        .await
        .map_err(|e| Problem::from_error(e, |detail| Problem::ServerUnreachable { detail }))
}

async fn handshake(cfg: &LinkConfig, role: Role, first: Option<&ClientMsg>) -> Result<Signal> {
    let (addrs, sni) = resolve(&cfg.server).await?;
    let server_addrs = addrs.clone();
    let expected = cfg.expected();
    let mismatch = Arc::new(AtomicBool::new(false));
    let (endpoint, punch, conn, fp) = match connect_any(
        &cfg.server,
        addrs,
        sni,
        expected,
        mismatch.clone(),
        cfg.socks5_proxy.clone(),
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => {
            if mismatch.load(Ordering::Relaxed) {
                return Err(Problem::CertMismatch.into());
            }
            return Err(e);
        }
    };
    let (send, recv, buf) = tokio::time::timeout(Duration::from_secs(8), async {
        let (mut send, mut recv) = conn.open_bi().await?;
        let hello = ClientHello::new(role, cfg.name.clone(), cfg.os.clone())
            .with_auth_token(cfg.auth_token.clone());
        let mut out = framing::encode(&hello);
        if let Some(m) = first {
            framing::append_msg(&mut out, m);
        }
        send.write_all(&out).await?;
        let mut buf = Vec::new();
        let got = read_frame(&mut recv, MAX_SIGNAL_MSG, &mut buf).await?;
        if !got {
            bail!("the server closed the connection during the handshake");
        }
        Ok::<_, anyhow::Error>((send, recv, buf))
    })
    .await
    .map_err(|_| anyhow!("server handshake timed out"))??;
    let resp: ServerHello =
        framing::decode_known(&buf).context("unexpected answer from the server")?;
    if let (Trust::FirstUse(store), None) = (&cfg.trust, expected) {
        info!(server = %cfg.server, fingerprint = %format_fingerprint(&fp), "first connection to this server, remembering its certificate");
        store.save(&cfg.server, fp);
    }
    if resp.version != SIGNAL_VERSION {
        return Err(Problem::Incompatible {
            server: resp.version,
            client: SIGNAL_VERSION,
        }
        .into());
    }
    Ok(Signal {
        conn,
        send,
        recv,
        file_limit: resp.file_limit,
        api_url: resp.api_url,
        account: resp.account,
        relay_nodes: resp.relay_nodes,
        endpoint,
        punch,
        server_addrs,
    })
}

struct PinnedVerifier {
    provider: Arc<CryptoProvider>,
    pin: Option<[u8; 32]>,
    seen: Arc<Seen>,
}

impl std::fmt::Debug for PinnedVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedVerifier")
            .field("pin", &self.pin.map(|p| format_fingerprint(&p)))
            .finish()
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let got: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        *self.seen.fp.lock().unwrap() = Some(got);
        match self.pin {
            None => Ok(ServerCertVerified::assertion()),
            Some(pin) if got == pin => Ok(ServerCertVerified::assertion()),
            Some(_) => {
                self.seen.mismatch.store(true, Ordering::Relaxed);
                Err(rustls::Error::General(
                    "server certificate fingerprint mismatch".into(),
                ))
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// 与服务器的断线重连（被控端、控制端共用）：
///
/// ```ignore
/// let mut reconnect = Reconnect::new(report.clone());
/// loop {
///     reconnect.begin();
///     let result = connect_once(..).await; // 一直运行到断开
///     reconnect.end("host", result).await;
/// }
/// ```
///
/// 带抖动的指数退避（0.5 → 10 秒）；连上后稳定超过 20 秒再断开就从头开始；
/// 版本不一致这类重试也没用的问题每分钟才重试一次。
pub struct Reconnect {
    report: Report,
    delay: Duration,
    started: Instant,
}

impl Reconnect {
    const FIRST: Duration = Duration::from_millis(500);
    const MAX: Duration = Duration::from_secs(10);
    const STABLE: Duration = Duration::from_secs(20);
    const FATAL: Duration = Duration::from_secs(60);

    pub fn new(report: Report) -> Self {
        Self {
            report,
            delay: Self::FIRST,
            started: Instant::now(),
        }
    }

    pub fn begin(&mut self) {
        (self.report)(ServerState::Connecting);
        self.started = Instant::now();
    }

    pub async fn end(&mut self, role: &str, result: Result<()>) {
        let Err(err) = result else {
            self.delay = Self::FIRST;
            return;
        };
        let reason = Problem::from_error(err, |detail| Problem::ServerLost { detail });
        warn!("{role} disconnected from the server: {reason}");
        let wait = if reason.is_fatal() {
            Self::FATAL
        } else {
            if self.started.elapsed() > Self::STABLE {
                self.delay = Self::FIRST;
            }
            let d = self.delay;
            self.delay = (d * 2).min(Self::MAX);
            d + Duration::from_millis(rand::random_range(0..=d.as_millis() as u64 / 4))
        };
        (self.report)(ServerState::Disconnected { reason });
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint() {
        let hex = "3a".repeat(32);
        assert_eq!(parse_fingerprint(&hex).unwrap(), Some([0x3a; 32]));
        let colons = ["3A"; 32].join(":");
        assert_eq!(parse_fingerprint(&colons).unwrap(), Some([0x3a; 32]));
        assert_eq!(
            parse_fingerprint(&format!(" {} \n", ["3a"; 32].join(" "))).unwrap(),
            Some([0x3a; 32])
        );
        assert_eq!(parse_fingerprint("").unwrap(), None);
        assert_eq!(parse_fingerprint("  ").unwrap(), None);
        assert!(parse_fingerprint(&"3a".repeat(31)).is_err());
        assert!(parse_fingerprint(&format!("fingerprint: {hex}")).is_err());
        assert_eq!(format_fingerprint(&[0x3a; 32]), hex);
    }

    #[test]
    fn addresses_alternate_between_families() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        let (v6a, v6b, v4a, v4b, v4c) = (
            a("[2001:db8::1]:4433"),
            a("[2001:db8::2]:4433"),
            a("192.0.2.1:4433"),
            a("192.0.2.2:4433"),
            a("192.0.2.3:4433"),
        );
        assert_eq!(
            interleave(vec![v6a, v6b, v4a, v4b, v4c, v4a]),
            [v6a, v4a, v6b, v4b, v4c]
        );
        assert_eq!(interleave(vec![v4a, v6a, v4b]), [v4a, v6a, v4b]);
        assert_eq!(interleave(vec![v4a]), [v4a]);
    }

    #[test]
    fn trust_follows_the_server_address() {
        let store = MemoryTrust::with("a:1", Some([1; 32]));
        assert_eq!(store.load("a:1"), Some([1; 32]));
        assert_eq!(store.load("b:1"), None);
        store.save("b:1", [2; 32]);
        assert_eq!(store.load("a:1"), None);
        assert_eq!(store.load("b:1"), Some([2; 32]));

        let cfg = LinkConfig::new("a:1", "", "n", "o").unwrap();
        assert!(!cfg.pinned());
        assert_eq!(cfg.expected(), None);
        let cfg = cfg.with_store(Arc::new(MemoryTrust::with("a:1", Some([3; 32]))));
        assert_eq!(cfg.expected(), Some([3; 32]));
        let pinned = LinkConfig::new("a:1", &"ab".repeat(32), "n", "o")
            .unwrap()
            .with_store(Arc::new(MemoryTrust::with("a:1", Some([3; 32]))));
        assert!(pinned.pinned());
        assert_eq!(pinned.expected(), Some([0xab; 32]));
    }
}
