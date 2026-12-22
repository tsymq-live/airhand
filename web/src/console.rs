use std::net::SocketAddr;
use std::sync::Arc;

use airhand_link::console::{self, MAX_MESSAGE, Setup, WsMessage};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::header::{HOST, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt, future};
use serde_json::json;
use tracing::{info, warn};

use crate::account::{WebSid, WsSessionGuard};
use crate::http::{App, Conn};

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(app): State<Arc<App>>,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    headers: HeaderMap,
) -> Response {
    let peer_opt = req_peer.map(|e| e.0.0);
    let peer = peer_opt.unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)));
    let conn = req_conn.map(|e| e.0);
    if !same_origin(&headers, conn.as_ref(), peer_opt, app.trust_proxy) {
        warn!(%peer, origin = ?headers.get(ORIGIN), "rejected a WebSocket opened by another website");
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(session) = req_sid.and_then(|e| app.account.get_session(&e.0.0)) else {
        warn!(%peer, "rejected WebSocket without a valid server-issued session");
        return StatusCode::FORBIDDEN.into_response();
    };
    let ws_guard = session.enter_ws();
    let auth = Some(session.subscribe_token());
    ws.max_message_size(MAX_MESSAGE)
        .on_upgrade(move |socket| run(socket, app, peer, auth, ws_guard))
}

fn default_port(scheme: &str) -> u16 {
    if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    }
}

fn parse_authority(raw: &str) -> Option<(String, Option<u16>)> {
    let s = raw.trim();
    if s.is_empty()
        || !s.is_ascii()
        || s.contains('@')
        || s.contains('/')
        || s.contains('?')
        || s.contains('#')
        || s.bytes().any(|b| b.is_ascii_whitespace())
    {
        return None;
    }
    if let Some(after_open) = s.strip_prefix('[') {
        let end = after_open.find(']')?;
        if end == 0 {
            return None;
        }
        let host = &s[..=end + 1];
        let rest = &after_open[end + 1..];
        if rest.is_empty() {
            return Some((host.to_ascii_lowercase(), None));
        }
        let port_str = rest.strip_prefix(':')?;
        let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
        return Some((host.to_ascii_lowercase(), Some(port)));
    }
    if s.contains('[') || s.contains(']') {
        return None;
    }
    if let Some((host, port_str)) = s.split_once(':') {
        if host.is_empty() || port_str.contains(':') {
            return None;
        }
        let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
        Some((host.to_ascii_lowercase(), Some(port)))
    } else {
        Some((s.to_ascii_lowercase(), None))
    }
}

fn parse_origin(raw: &str) -> Option<(&'static str, String, u16)> {
    let (scheme, rest) = raw.trim().split_once("://")?;
    let canonical_scheme = if scheme.eq_ignore_ascii_case("https") {
        "https"
    } else if scheme.eq_ignore_ascii_case("http") {
        "http"
    } else {
        return None;
    };
    let (host, opt_port) = parse_authority(rest)?;
    Some((
        canonical_scheme,
        host,
        opt_port.unwrap_or_else(|| default_port(canonical_scheme)),
    ))
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ()> {
    let mut iter = headers.get_all(name).iter();
    let Some(first) = iter.next() else {
        return Ok(None);
    };
    if iter.next().is_some() {
        return Err(());
    }
    let s = first.to_str().map_err(|_| ())?;
    Ok(Some(s))
}

pub(crate) fn same_origin(
    headers: &HeaderMap,
    conn: Option<&Conn>,
    peer: Option<SocketAddr>,
    trust_proxy: bool,
) -> bool {
    let mut origins = headers.get_all(ORIGIN).iter();
    let Some(origin_hdr) = origins.next() else {
        return true;
    };
    if origins.next().is_some() {
        return false;
    }
    let Some(origin_str) = origin_hdr.to_str().ok() else {
        return false;
    };
    let Some((origin_scheme, origin_host, origin_port)) = parse_origin(origin_str) else {
        return false;
    };

    let expected_https = crate::http::is_https_request(headers, conn, peer, trust_proxy);
    let expected_scheme = if expected_https { "https" } else { "http" };
    if origin_scheme != expected_scheme {
        return false;
    }

    let trusted_proxy = trust_proxy && peer.is_some_and(crate::http::is_trusted_proxy_peer);
    let forwarded_host = if trusted_proxy {
        match single_header(headers, "x-forwarded-host") {
            Ok(Some(v)) => Some(v.split(',').next().unwrap_or("")),
            Ok(None) => None,
            Err(()) => return false,
        }
    } else {
        None
    };

    let (expected_host, expected_opt_port) = if let Some(xfh) = forwarded_host {
        let Some((h, mut p)) = parse_authority(xfh) else {
            return false;
        };
        if p.is_none()
            && let Ok(Some(xfp)) = single_header(headers, "x-forwarded-port")
            && let Some(first) = xfp.split(',').next()
        {
            let Ok(parsed_port) = first.trim().parse::<u16>() else {
                return false;
            };
            if parsed_port == 0 {
                return false;
            }
            p = Some(parsed_port);
        }
        (h, p)
    } else {
        let Ok(Some(host_hdr)) = single_header(headers, HOST.as_str()) else {
            return false;
        };
        let Some((h, p)) = parse_authority(host_hdr) else {
            return false;
        };
        (h, p)
    };

    let expected_port = expected_opt_port.unwrap_or_else(|| default_port(expected_scheme));
    origin_host == expected_host && origin_port == expected_port
}

async fn run(
    socket: WebSocket,
    app: Arc<App>,
    peer: SocketAddr,
    auth: Option<tokio::sync::watch::Receiver<Option<String>>>,
    _ws_guard: WsSessionGuard,
) {
    info!(%peer, "console opened");
    let socket = socket
        .with(|m| future::ready(Ok::<_, axum::Error>(to_axum(m))))
        .map(|m| m.map(from_axum));
    let hub = app.account.clone();
    let meta: airhand_link::controller::ServerMetaHandler =
        Arc::new(move |api_url, _account| hub.set_advertised_api_url(api_url));
    let setup = Setup {
        link: app.link.clone(),
        identity: app.identity.clone(),
        info: json!({
            "version": env!("CARGO_PKG_VERSION"),
            "server": app.link.server,
            "pinned": app.link.pinned(),
            "hostname": app.link.name,
        }),
        report: None,
        clipboard: None,
        session: None,
        video: None,
        riv_decoder: None,
        video_decoder: None,
        auth,
        meta: Some(meta),
    };
    match console::serve(socket, setup).await {
        Ok(()) => info!(%peer, "console closed"),
        Err(e) => info!(%peer, "console closed: {e:#}"),
    }
}

fn from_axum(m: Message) -> WsMessage {
    match m {
        Message::Text(t) => WsMessage::Text(t.as_str().to_owned()),
        Message::Binary(b) => WsMessage::Binary(b),
        Message::Ping(_) | Message::Pong(_) => WsMessage::Ping,
        Message::Close(_) => WsMessage::Close,
    }
}

fn to_axum(m: WsMessage) -> Message {
    match m {
        WsMessage::Text(t) => Message::Text(t.into()),
        WsMessage::Binary(b) => Message::Binary(b),
        WsMessage::Ping => Message::Ping(Default::default()),
        WsMessage::Close => Message::Close(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn origin_check() {
        let h = |pairs: &[(&str, &str)]| {
            let mut m = HeaderMap::new();
            for (k, v) in pairs {
                m.insert(
                    axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    HeaderValue::from_str(v).unwrap(),
                );
            }
            m
        };
        let tls = Some(Conn { tls: true });
        let plain = Some(Conn { tls: false });
        let loopback = Some(SocketAddr::from(([127, 0, 0, 1], 1234)));
        let public_peer = Some(SocketAddr::from(([203, 0, 113, 5], 1234)));

        assert!(same_origin(&h(&[("host", "nas:8080")]), plain.as_ref(), loopback, false));
        assert!(same_origin(
            &h(&[("host", "nas:8080"), ("origin", "https://nas:8080")]),
            tls.as_ref(),
            loopback,
            false
        ));
        assert!(same_origin(
            &h(&[("host", "NAS:8080"), ("origin", "http://nas:8080")]),
            plain.as_ref(),
            loopback,
            false
        ));
        // Scheme mismatch rejected both ways
        assert!(!same_origin(
            &h(&[("host", "nas:8080"), ("origin", "http://nas:8080")]),
            tls.as_ref(),
            loopback,
            false
        ));
        assert!(!same_origin(
            &h(&[("host", "nas:8080"), ("origin", "https://nas:8080")]),
            plain.as_ref(),
            loopback,
            false
        ));
        // Default ports match explicitly supplied ports
        assert!(same_origin(
            &h(&[("host", "nas:443"), ("origin", "https://nas")]),
            tls.as_ref(),
            loopback,
            false
        ));
        assert!(same_origin(
            &h(&[("host", "[::1]:8443"), ("origin", "https://[::1]:8443")]),
            tls.as_ref(),
            loopback,
            false
        ));
        // Host/port/syntax/userinfo rejections
        assert!(!same_origin(
            &h(&[("host", "localhost:8080"), ("origin", "https://evil.example")]),
            tls.as_ref(),
            loopback,
            false
        ));
        assert!(!same_origin(
            &h(&[("host", "localhost:8080"), ("origin", "http://localhost:8081")]),
            plain.as_ref(),
            loopback,
            false
        ));
        assert!(!same_origin(
            &h(&[("host", "nas:8080"), ("origin", "null")]),
            plain.as_ref(),
            loopback,
            false
        ));
        assert!(!same_origin(
            &h(&[("host", "nas:8080"), ("origin", "https://nas:8080@evil.com")]),
            tls.as_ref(),
            loopback,
            false
        ));
        // X-Forwarded-* ignored unless trust_proxy=true AND trusted proxy peer
        assert!(!same_origin(
            &h(&[
                ("host", "127.0.0.1:8080"),
                ("x-forwarded-host", "airhand.example.com"),
                ("x-forwarded-proto", "https"),
                ("origin", "https://airhand.example.com")
            ]),
            plain.as_ref(),
            loopback,
            false
        ));
        assert!(!same_origin(
            &h(&[
                ("host", "127.0.0.1:8080"),
                ("x-forwarded-host", "airhand.example.com"),
                ("x-forwarded-proto", "https"),
                ("origin", "https://airhand.example.com")
            ]),
            plain.as_ref(),
            public_peer,
            true
        ));
        assert!(same_origin(
            &h(&[
                ("host", "127.0.0.1:8080"),
                ("x-forwarded-host", "airhand.example.com"),
                ("x-forwarded-proto", "https"),
                ("origin", "https://airhand.example.com")
            ]),
            plain.as_ref(),
            loopback,
            true
        ));
    }

    #[test]
    fn message_conversion() {
        for m in [
            WsMessage::Text("{}".into()),
            WsMessage::Binary(vec![1, 2].into()),
            WsMessage::Ping,
            WsMessage::Close,
        ] {
            assert_eq!(from_axum(to_axum(m.clone())), m);
        }
        assert_eq!(
            from_axum(Message::Pong(Default::default())),
            WsMessage::Ping
        );
    }
}
