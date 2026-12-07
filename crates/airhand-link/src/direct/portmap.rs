use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;
use tracing::debug;

use crate::tasks::OwnedTask;

const GATEWAY_PORT: u16 = 5351;
const SSDP_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);
const MAP_LIFETIME_SECS: u32 = 600;
const RENEW_INTERVAL: Duration = Duration::from_secs(300);
const PROTOCOL_TIMEOUT: Duration = Duration::from_millis(750);
const SSDP_TIMEOUT: Duration = Duration::from_millis(800);
const HTTP_TIMEOUT: Duration = Duration::from_millis(1500);
const MAX_XML_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortMapping {
    pub external: SocketAddr,
    pub protocol: &'static str,
    pub is_global: bool,
}

pub struct PortMapper {
    current: Arc<Mutex<Option<PortMapping>>>,
    _task: Option<OwnedTask<()>>,
}

impl PortMapper {
    pub fn disabled() -> Arc<Self> {
        Arc::new(Self {
            current: Arc::new(Mutex::new(None)),
            _task: None,
        })
    }

    #[allow(dead_code)]
    pub fn start(local_port: u16) -> Arc<Self> {
        Self::start_with_uplink(local_port, None)
    }

    pub fn start_with_uplink(
        local_port: u16,
        uplink: Option<crate::bypass::PhysicalUplink>,
    ) -> Arc<Self> {
        if local_port == 0 || env_disabled() {
            return Self::disabled();
        }
        let current = Arc::new(Mutex::new(None));
        let slot = Arc::downgrade(&current);
        let task = OwnedTask(tokio::spawn(async move {
            let mut prev_port = None;
            loop {
                let mapped = discover_and_map(local_port, prev_port, uplink.as_ref()).await;
                let Some(strong) = slot.upgrade() else {
                    return;
                };
                if let Some(ref m) = mapped {
                    prev_port = Some(m.external.port());
                    debug!(external = %m.external, protocol = m.protocol, global = m.is_global, "port mapping active");
                }
                *strong.lock().unwrap() = mapped;
                drop(strong);
                tokio::time::sleep(RENEW_INTERVAL).await;
            }
        }));
        Arc::new(Self {
            current,
            _task: Some(task),
        })
    }

    pub fn mapping(&self) -> Option<PortMapping> {
        self.current.lock().unwrap().clone()
    }

    #[allow(dead_code)]
    pub fn external_global(&self) -> Option<SocketAddr> {
        self.mapping().filter(|m| m.is_global).map(|m| m.external)
    }
}

fn env_disabled() -> bool {
    std::env::var("AIRHAND_DISABLE_PORTMAP")
        .ok()
        .is_some_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true")
        })
}

pub(crate) fn is_global_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0xc0) == 64;
    let is_benchmark = o[0] == 198 && (o[1] & 0xfe) == 18;
    let is_ietf_protocol = o[0] == 192 && o[1] == 0 && o[2] == 0;
    let is_reserved = o[0] >= 240;
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || is_cgnat
        || is_benchmark
        || is_ietf_protocol
        || is_reserved)
}

fn is_global_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => is_global_ipv4(v4),
        IpAddr::V6(v6) => super::is_global_unicast_ipv6(IpAddr::V6(v6)),
    }
}

fn default_gateway_v4(local_ip: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    #[cfg(target_os = "linux")]
    if let Ok(text) = std::fs::read_to_string("/proc/net/route") {
        for line in text.lines().skip(1) {
            let mut cols = line.split_whitespace();
            let (Some(_iface), Some(dest), Some(gw), Some(flags_str)) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            let Ok(flags) = u32::from_str_radix(flags_str, 16) else {
                continue;
            };
            if dest == "00000000"
                && (flags & 0x2) != 0
                && let Ok(raw) = u32::from_str_radix(gw, 16)
            {
                let ip = Ipv4Addr::from(raw.to_ne_bytes());
                if !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() {
                    return Some(ip);
                }
            }
        }
    }
    if let Some(ip) = local_ip
        && ip.is_private()
    {
        let o = ip.octets();
        return Some(Ipv4Addr::new(o[0], o[1], o[2], 1));
    }
    None
}

pub(crate) fn pick_local_v4(uplink: Option<&crate::bypass::PhysicalUplink>) -> Option<Ipv4Addr> {
    if let Some(v4) = uplink.and_then(|u| u.v4_ip) {
        return Some(v4);
    }
    match super::route_ip(super::PUBLIC_V4) {
        Some(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    }
}

async fn bind_udp_v4(
    target: SocketAddr,
    uplink: Option<&crate::bypass::PhysicalUplink>,
    multicast: bool,
) -> Option<UdpSocket> {
    let sock = if let Some(up) = uplink
        && let Ok(std_sock) = crate::udp::bind_on_uplink_single(target, up)
        && std_sock.set_nonblocking(true).is_ok()
        && let Ok(s) = UdpSocket::from_std(std_sock)
    {
        s
    } else {
        UdpSocket::bind("0.0.0.0:0").await.ok()?
    };
    if multicast
        && let Some(v4_ip) = uplink.and_then(|u| u.v4_ip)
    {
        let _ = socket2::SockRef::from(&sock).set_multicast_if_v4(&v4_ip);
    }
    Some(sock)
}

async fn discover_and_map(
    local_port: u16,
    suggested_ext: Option<u16>,
    uplink: Option<&crate::bypass::PhysicalUplink>,
) -> Option<PortMapping> {
    let local_v4 = pick_local_v4(uplink);
    if let (Some(gw), Some(local_ip)) = (default_gateway_v4(local_v4), local_v4) {
        let gw_addr = SocketAddr::new(IpAddr::V4(gw), GATEWAY_PORT);
        if let Some(m) = pcp_map(
            gw_addr,
            local_ip,
            local_port,
            suggested_ext.unwrap_or(local_port),
            MAP_LIFETIME_SECS,
            uplink,
        )
        .await
        {
            return Some(m);
        }
        if let Some(m) = nat_pmp_map(
            gw_addr,
            local_port,
            suggested_ext.unwrap_or(local_port),
            MAP_LIFETIME_SECS,
            uplink,
        )
        .await
        {
            return Some(m);
        }
    }
    upnp_map_with_ssdp(
        SSDP_ADDR,
        local_port,
        suggested_ext,
        MAP_LIFETIME_SECS,
        false,
        uplink,
    )
    .await
}

async fn pcp_map(
    gateway: SocketAddr,
    local_ip: Ipv4Addr,
    local_port: u16,
    suggested_ext_port: u16,
    lifetime_secs: u32,
    uplink: Option<&crate::bypass::PhysicalUplink>,
) -> Option<PortMapping> {
    let sock = bind_udp_v4(gateway, uplink, false).await?;
    sock.connect(gateway).await.ok()?;

    let mut nonce = [0u8; 12];
    for b in &mut nonce {
        *b = rand::random();
    }

    let mut req = [0u8; 60];
    req[0] = 2; // PCP version 2
    req[1] = 1; // MAP opcode
    req[4..8].copy_from_slice(&lifetime_secs.to_be_bytes());
    req[8..24].copy_from_slice(&local_ip.to_ipv6_mapped().octets());
    req[24..36].copy_from_slice(&nonce);
    req[36] = 17; // UDP
    req[40..42].copy_from_slice(&local_port.to_be_bytes());
    req[42..44].copy_from_slice(&suggested_ext_port.to_be_bytes());
    req[44..60].copy_from_slice(&Ipv4Addr::UNSPECIFIED.to_ipv6_mapped().octets());

    let mut buf = [0u8; 128];
    for _ in 0..2 {
        if sock.send(&req).await.is_err() {
            return None;
        }
        let until = tokio::time::Instant::now() + PROTOCOL_TIMEOUT / 2;
        while let Some(rem) = until
            .checked_duration_since(tokio::time::Instant::now())
            .filter(|d| !d.is_zero())
        {
            let Ok(Ok(n)) = timeout(rem, sock.recv(&mut buf)).await else {
                break;
            };
            if n < 60 || buf[0] != 2 || buf[1] != 0x81 || buf[24..36] != nonce {
                continue;
            }
            if buf[3] != 0 || buf[36] != 17 || u16::from_be_bytes([buf[40], buf[41]]) != local_port
            {
                return None;
            }
            let ext_port = u16::from_be_bytes([buf[42], buf[43]]);
            if ext_port == 0 {
                return None;
            }
            let ext_ip = IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&buf[44..60]).ok()?))
                .to_canonical();
            return Some(PortMapping {
                external: SocketAddr::new(ext_ip, ext_port),
                protocol: "PCP",
                is_global: is_global_ip(ext_ip),
            });
        }
    }
    None
}

async fn nat_pmp_map(
    gateway: SocketAddr,
    local_port: u16,
    suggested_ext_port: u16,
    lifetime_secs: u32,
    uplink: Option<&crate::bypass::PhysicalUplink>,
) -> Option<PortMapping> {
    let sock = bind_udp_v4(gateway, uplink, false).await?;
    sock.connect(gateway).await.ok()?;

    let mut ext_ip = None;
    let mut buf = [0u8; 64];
    for _ in 0..2 {
        if sock.send(&[0u8, 0u8]).await.is_err() {
            return None;
        }
        let until = tokio::time::Instant::now() + PROTOCOL_TIMEOUT / 2;
        while let Some(rem) = until
            .checked_duration_since(tokio::time::Instant::now())
            .filter(|d| !d.is_zero())
        {
            let Ok(Ok(n)) = timeout(rem, sock.recv(&mut buf)).await else {
                break;
            };
            if n < 12 || buf[0] != 0 || buf[1] != 128 {
                continue;
            }
            if buf[2] != 0 || buf[3] != 0 {
                return None;
            }
            ext_ip = Some(Ipv4Addr::from(<[u8; 4]>::try_from(&buf[8..12]).ok()?));
            break;
        }
        if ext_ip.is_some() {
            break;
        }
    }
    let ext_ip = ext_ip?;

    let mut req = [0u8; 12];
    req[0] = 0; // version 0
    req[1] = 1; // opcode UDP map
    req[4..6].copy_from_slice(&local_port.to_be_bytes());
    req[6..8].copy_from_slice(&suggested_ext_port.to_be_bytes());
    req[8..12].copy_from_slice(&lifetime_secs.to_be_bytes());

    for _ in 0..2 {
        if sock.send(&req).await.is_err() {
            return None;
        }
        let until = tokio::time::Instant::now() + PROTOCOL_TIMEOUT / 2;
        while let Some(rem) = until
            .checked_duration_since(tokio::time::Instant::now())
            .filter(|d| !d.is_zero())
        {
            let Ok(Ok(n)) = timeout(rem, sock.recv(&mut buf)).await else {
                break;
            };
            if n < 16 || buf[0] != 0 || buf[1] != 129 {
                continue;
            }
            if buf[2] != 0 || buf[3] != 0 || u16::from_be_bytes([buf[8], buf[9]]) != local_port {
                return None;
            }
            let ext_port = u16::from_be_bytes([buf[10], buf[11]]);
            if ext_port == 0 {
                return None;
            }
            return Some(PortMapping {
                external: SocketAddr::new(IpAddr::V4(ext_ip), ext_port),
                protocol: "NAT-PMP",
                is_global: is_global_ipv4(ext_ip),
            });
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedUrl {
    host: Ipv4Addr,
    port: u16,
    path: String,
}

impl ParsedUrl {
    fn host_header(&self) -> String {
        if self.port == 80 {
            self.host.to_string()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(self.host), self.port)
    }
}

fn is_safe_http_token(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c.is_ascii_control() || c.is_whitespace())
}

fn parse_location_url(raw: &str, allow_loopback: bool) -> Option<ParsedUrl> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_ascii_control() || c.is_whitespace()) {
        return None;
    }
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| {
            trimmed
                .get(..7)
                .filter(|p| p.eq_ignore_ascii_case("http://"))
                .map(|_| &trimmed[7..])
        })?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.contains('@')
        || authority.contains('?')
        || authority.contains('#')
        || !path.starts_with('/')
        || path.contains(['?', '#'])
    {
        return None;
    }
    let (host_str, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (authority, 80),
    };
    let ip: Ipv4Addr = host_str.parse().ok()?;
    let safe = ip.is_private() || (allow_loopback && ip.is_loopback());
    if !safe || port == 0 {
        return None;
    }
    Some(ParsedUrl {
        host: ip,
        port,
        path: path.to_string(),
    })
}

async fn upnp_map_with_ssdp(
    ssdp_target: SocketAddr,
    local_port: u16,
    suggested_ext_port: Option<u16>,
    lease_secs: u32,
    allow_loopback: bool,
    uplink: Option<&crate::bypass::PhysicalUplink>,
) -> Option<PortMapping> {
    let sock = bind_udp_v4(
        ssdp_target,
        (!allow_loopback).then_some(uplink).flatten(),
        true,
    )
    .await?;
    let _ = sock.set_broadcast(true);

    for st in [
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
        "urn:schemas-upnp-org:service:WANIPConnection:1",
    ] {
        let query = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: {ssdp_target}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {st}\r\n\r\n"
        );
        let _ = sock.send_to(query.as_bytes(), ssdp_target).await;
    }

    let mut locations = Vec::new();
    let mut seen: HashSet<(Ipv4Addr, u16)> = HashSet::new();
    let deadline = tokio::time::Instant::now() + SSDP_TIMEOUT;
    let mut buf = [0u8; 2048];
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            break;
        }
        match timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, from))) => {
                if let Ok(text) = std::str::from_utf8(&buf[..n])
                    && let Some(loc) = extract_header(text, "location")
                    && let Some(parsed) = parse_location_url(&loc, allow_loopback)
                    && from.ip().to_canonical() == IpAddr::V4(parsed.host)
                    && seen.insert((parsed.host, parsed.port))
                {
                    locations.push(parsed);
                    if locations.len() >= 4 {
                        break;
                    }
                }
            }
            _ => break,
        }
    }

    for loc in locations {
        if let Some(m) = upnp_try_device(&loc, local_port, suggested_ext_port, lease_secs).await {
            return Some(m);
        }
    }
    None
}

async fn upnp_try_device(
    loc: &ParsedUrl,
    local_port: u16,
    suggested_ext_port: Option<u16>,
    lease_secs: u32,
) -> Option<PortMapping> {
    let (xml, detected_local) =
        http_request(loc.socket_addr(), "GET", &loc.path, &loc.host_header(), None, None)
            .await?;
    let (service_type, control_url) = find_igd_control(&xml)?;
    let control = resolve_control_target(loc, &control_url)?;

    let local_ip = match detected_local?.to_canonical() {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(_) => return None,
    };

    let mut ext_port = suggested_ext_port.unwrap_or(local_port);
    if !upnp_add_mapping(
        control.socket_addr(),
        &control.host_header(),
        &control.path,
        &service_type,
        local_ip,
        local_port,
        ext_port,
        lease_secs,
    )
    .await
    {
        ext_port = rand::random_range(40000..=60000);
        if !upnp_add_mapping(
            control.socket_addr(),
            &control.host_header(),
            &control.path,
            &service_type,
            local_ip,
            local_port,
            ext_port,
            lease_secs,
        )
        .await
        {
            return None;
        }
    }

    let ext_ip = upnp_external_ip(
        control.socket_addr(),
        &control.host_header(),
        &control.path,
        &service_type,
    )
    .await?;

    Some(PortMapping {
        external: SocketAddr::new(IpAddr::V4(ext_ip), ext_port),
        protocol: "UPnP",
        is_global: is_global_ipv4(ext_ip),
    })
}

#[allow(clippy::too_many_arguments)]
async fn upnp_add_mapping(
    addr: SocketAddr,
    host_header: &str,
    control_path: &str,
    service_type: &str,
    local_ip: Ipv4Addr,
    internal_port: u16,
    external_port: u16,
    lease_secs: u32,
) -> bool {
    if !is_safe_http_token(service_type) || !is_safe_http_token(control_path) {
        return false;
    }
    let body = format!(
        "<?xml version=\"1.0\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body><u:AddPortMapping xmlns:u=\"{service_type}\">\
<NewRemoteHost></NewRemoteHost>\
<NewExternalPort>{external_port}</NewExternalPort>\
<NewProtocol>UDP</NewProtocol>\
<NewInternalPort>{internal_port}</NewInternalPort>\
<NewInternalClient>{local_ip}</NewInternalClient>\
<NewEnabled>1</NewEnabled>\
<NewPortMappingDescription>Airhand</NewPortMappingDescription>\
<NewLeaseDuration>{lease_secs}</NewLeaseDuration>\
</u:AddPortMapping></s:Body></s:Envelope>"
    );
    let action = format!("\"{service_type}#AddPortMapping\"");
    let Some((resp, _)) = http_request(
        addr,
        "POST",
        control_path,
        host_header,
        Some(&action),
        Some(body.as_bytes()),
    )
    .await
    else {
        return false;
    };
    !resp.contains("<errorCode>") && resp.contains("AddPortMappingResponse")
}

async fn upnp_external_ip(
    addr: SocketAddr,
    host_header: &str,
    control_path: &str,
    service_type: &str,
) -> Option<Ipv4Addr> {
    if !is_safe_http_token(service_type) || !is_safe_http_token(control_path) {
        return None;
    }
    let body = format!(
        "<?xml version=\"1.0\"?>\
<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
<s:Body><u:GetExternalIPAddress xmlns:u=\"{service_type}\"></u:GetExternalIPAddress></s:Body></s:Envelope>"
    );
    let action = format!("\"{service_type}#GetExternalIPAddress\"");
    let (resp, _) = http_request(
        addr,
        "POST",
        control_path,
        host_header,
        Some(&action),
        Some(body.as_bytes()),
    )
    .await?;
    extract_xml_tag(&resp, "NewExternalIPAddress")?.trim().parse().ok()
}

async fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    host_header: &str,
    soap_action: Option<&str>,
    body: Option<&[u8]>,
) -> Option<(String, Option<IpAddr>)> {
    if !is_safe_http_token(method)
        || !is_safe_http_token(path)
        || !is_safe_http_token(host_header)
        || soap_action.is_some_and(|a| !is_safe_http_token(a))
    {
        return None;
    }
    let mut stream = timeout(HTTP_TIMEOUT, TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;
    let local_ip = stream.local_addr().ok().map(|a| a.ip());
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n"
    );
    if let Some(action) = soap_action {
        req.push_str("Content-Type: text/xml; charset=\"utf-8\"\r\n");
        req.push_str(&format!("SOAPAction: {action}\r\n"));
    }
    let mut payload = Vec::new();
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n\r\n", b.len()));
        payload.extend_from_slice(req.as_bytes());
        payload.extend_from_slice(b);
    } else {
        req.push_str("\r\n");
        payload.extend_from_slice(req.as_bytes());
    }
    timeout(HTTP_TIMEOUT, stream.write_all(&payload))
        .await
        .ok()?
        .ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + HTTP_TIMEOUT;
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() || buf.len() >= MAX_XML_BYTES {
            break;
        }
        match timeout(rem, stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => break,
            Ok(Ok(n)) => {
                let take = n.min(MAX_XML_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let (head, body_text) = text.split_once("\r\n\r\n")?;
    let status_line = head.lines().next()?;
    let code: u16 = status_line.split_whitespace().nth(1)?.parse().ok()?;
    if !(200..300).contains(&code) && code != 500 {
        return None;
    }
    Some((body_text.to_string(), local_ip))
}

fn extract_header(http: &str, name: &str) -> Option<String> {
    for line in http.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case(name)
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn find_igd_control(xml: &str) -> Option<(String, String)> {
    let lower = xml.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<service>") {
        let start = pos + rel;
        let end_rel = lower[start..].find("</service>")?;
        let block = &xml[start..start + end_rel + "</service>".len()];
        if let (Some(stype), Some(curl)) = (
            extract_xml_tag(block, "serviceType"),
            extract_xml_tag(block, "controlURL"),
        ) && (stype.contains("WANIPConnection:") || stype.contains("WANPPPConnection:"))
        {
            let stype = stype.trim();
            let curl = curl.trim();
            if is_safe_http_token(stype) && is_safe_http_token(curl) {
                return Some((stype.to_string(), curl.to_string()));
            }
        }
        pos = start + end_rel + "</service>".len();
    }
    None
}

fn extract_xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let lower = xml.to_ascii_lowercase();
    let open = format!("<{}", tag.to_ascii_lowercase());
    let close = format!("</{}>", tag.to_ascii_lowercase());
    let start = lower.find(&open)?;
    let after_open = xml[start..].find('>')? + start + 1;
    let end = lower[after_open..].find(&close)? + after_open;
    Some(&xml[after_open..end])
}

fn resolve_control_target(loc: &ParsedUrl, control_url: &str) -> Option<ParsedUrl> {
    let control_url = control_url.trim();
    if !is_safe_http_token(control_url) {
        return None;
    }
    let has_scheme = control_url
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || control_url
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    if has_scheme {
        let parsed = parse_location_url(control_url, loc.host.is_loopback())?;
        if parsed.host != loc.host {
            return None;
        }
        return Some(parsed);
    }
    let path = if control_url.starts_with('/') {
        control_url.to_string()
    } else {
        let dir = match loc.path.rfind('/') {
            Some(idx) => &loc.path[..=idx],
            None => "/",
        };
        format!("{dir}{control_url}")
    };
    if !path.starts_with('/') || path.contains(['?', '#']) || !is_safe_http_token(&path) {
        return None;
    }
    Some(ParsedUrl {
        host: loc.host,
        port: loc.port,
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn global_ipv4_filter_and_ssrf_guard() {
        assert!(!is_global_ipv4("203.0.113.10".parse().unwrap())); // TEST-NET-3 documentation
        assert!(is_global_ipv4("1.1.1.1".parse().unwrap()));
        assert!(is_global_ipv4("8.8.8.8".parse().unwrap()));
        assert!(!is_global_ipv4("10.0.0.1".parse().unwrap()));
        assert!(!is_global_ipv4("172.16.0.1".parse().unwrap()));
        assert!(!is_global_ipv4("192.168.1.1".parse().unwrap()));
        assert!(!is_global_ipv4("100.64.0.1".parse().unwrap()));
        assert!(!is_global_ipv4("198.18.0.1".parse().unwrap()));
        assert!(!is_global_ipv4("127.0.0.1".parse().unwrap()));

        // SSRF guard: reject public IPs, hostnames, link-local, and loopback when allow_loopback = false
        assert!(parse_location_url("http://8.8.8.8:1900/rootDesc.xml", false).is_none());
        assert!(parse_location_url("http://evil.example/rootDesc.xml", false).is_none());
        assert!(parse_location_url("http://127.0.0.1:1900/rootDesc.xml", false).is_none());
        assert!(parse_location_url("http://169.254.169.254:80/latest/meta-data", false).is_none());
        assert!(parse_location_url("https://192.168.1.1:1900/rootDesc.xml", false).is_none());
        assert_eq!(
            parse_location_url("http://192.168.1.1:49152/rootDesc.xml", false),
            Some(ParsedUrl {
                host: Ipv4Addr::new(192, 168, 1, 1),
                port: 49152,
                path: "/rootDesc.xml".into(),
            })
        );
        let loc = parse_location_url("http://192.168.1.1:49152/rootDesc.xml", false).unwrap();
        assert_eq!(
            resolve_control_target(&loc, "http://192.168.1.1:54321/ctl/IPConn"),
            Some(ParsedUrl {
                host: Ipv4Addr::new(192, 168, 1, 1),
                port: 54321,
                path: "/ctl/IPConn".into(),
            })
        );
        assert!(resolve_control_target(&loc, "http://192.168.1.2:54321/ctl").is_none());
        assert!(resolve_control_target(&loc, "/ctl\r\nX-Inject: 1").is_none());
    }

    #[tokio::test]
    async fn nat_pmp_maps_port_against_mock_gateway() {
        let gw = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut buf = [0u8; 64];
            for _ in 0..2 {
                let (n, from) = gw.recv_from(&mut buf).await.unwrap();
                if n == 2 && buf[0] == 0 && buf[1] == 0 {
                    gw.send_to(b"stray", from).await.unwrap();
                    let mut resp = [0u8; 12];
                    resp[1] = 128;
                    resp[8..12].copy_from_slice(&[198, 51, 100, 77]); // not global TEST-NET or wait: let's use 1.2.3.4
                    resp[8..12].copy_from_slice(&[1, 2, 3, 4]);
                    gw.send_to(&resp, from).await.unwrap();
                } else if n == 12 && buf[0] == 0 && buf[1] == 1 {
                    let mut resp = [0u8; 16];
                    resp[1] = 129;
                    resp[8..10].copy_from_slice(&buf[4..6]);
                    resp[10..12].copy_from_slice(&45678u16.to_be_bytes());
                    resp[12..16].copy_from_slice(&buf[8..12]);
                    gw.send_to(&resp, from).await.unwrap();
                }
            }
        });

        let mapped = nat_pmp_map(gw_addr, 50000, 50000, 600, None).await.unwrap();
        task.await.unwrap();
        assert_eq!(mapped.protocol, "NAT-PMP");
        assert_eq!(mapped.external, "1.2.3.4:45678".parse().unwrap());
        assert!(mapped.is_global);
    }

    #[tokio::test]
    async fn pcp_maps_port_against_mock_gateway() {
        let gw = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let (n, from) = gw.recv_from(&mut buf).await.unwrap();
            assert_eq!(n, 60);
            assert_eq!(buf[0], 2);
            assert_eq!(buf[1], 1);
            gw.send_to(b"junk", from).await.unwrap();
            let mut resp = [0u8; 60];
            resp.copy_from_slice(&buf[..60]);
            resp[1] = 0x81;
            resp[3] = 0;
            resp[42..44].copy_from_slice(&51234u16.to_be_bytes());
            let ext: IpAddr = "8.8.4.4".parse().unwrap();
            if let IpAddr::V4(v4) = ext {
                resp[44..60].copy_from_slice(&v4.to_ipv6_mapped().octets());
            }
            gw.send_to(&resp, from).await.unwrap();
        });

        let mapped = pcp_map(gw_addr, Ipv4Addr::new(192, 168, 1, 50), 50000, 50000, 600, None)
            .await
            .unwrap();
        task.await.unwrap();
        assert_eq!(mapped.protocol, "PCP");
        assert_eq!(mapped.external, "8.8.4.4:51234".parse().unwrap());
        assert!(mapped.is_global);
    }

    #[tokio::test]
    async fn upnp_igd_maps_port_via_ssdp_and_soap() {
        let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_addr = http.local_addr().unwrap();
        let ssdp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ssdp_addr = ssdp.local_addr().unwrap();

        let ssdp_task = tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            let (_, from) = ssdp.recv_from(&mut buf).await.unwrap();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nLOCATION: http://{http_addr}/igd/desc.xml\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n"
            );
            ssdp.send_to(reply.as_bytes(), from).await.unwrap();
        });

        let http_task = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut stream, _) = http.accept().await.unwrap();
                let mut req_buf = vec![0u8; 4096];
                let n = stream.read(&mut req_buf).await.unwrap();
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let resp = if req.starts_with("GET /igd/desc.xml") {
                    let body = "<root><device><serviceList><service>\
<serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>\
<controlURL>/ctl/IPConn</controlURL>\
</service></serviceList></device></root>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                } else if req.contains("AddPortMapping") {
                    let body = "<s:Envelope><s:Body><u:AddPortMappingResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"/></s:Body></s:Envelope>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    let body = "<s:Envelope><s:Body><u:GetExternalIPAddressResponse xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:1\"><NewExternalIPAddress>9.9.9.9</NewExternalIPAddress></u:GetExternalIPAddressResponse></s:Body></s:Envelope>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                };
                stream.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let mapped = upnp_map_with_ssdp(ssdp_addr, 54321, None, 600, true, None)
            .await
            .unwrap();
        ssdp_task.await.unwrap();
        http_task.await.unwrap();
        assert_eq!(mapped.protocol, "UPnP");
        assert_eq!(mapped.external, "9.9.9.9:54321".parse().unwrap());
        assert!(mapped.is_global);
    }

    #[test]
    fn pick_local_v4_prefers_uplink_ip() {
        let uplink = crate::bypass::PhysicalUplink {
            iface_name: "en0".into(),
            v4_if_index: Some(11),
            v4_ip: Some(Ipv4Addr::new(192, 168, 68, 28)),
            v6_if_index: Some(11),
            v6_ip: None,
            dns_servers: vec![],
        };
        assert_eq!(
            pick_local_v4(Some(&uplink)),
            Some(Ipv4Addr::new(192, 168, 68, 28))
        );
    }
}
