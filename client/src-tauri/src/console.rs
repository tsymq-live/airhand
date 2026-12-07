use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use airhand_link::console::{self, MAX_MESSAGE, Setup, WsMessage};
use futures_util::{SinkExt, StreamExt, future};
use tauri::{AppHandle, Manager};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::http::header::ORIGIN;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};
use tracing::{info, warn};

use crate::{AppState, clipboard, config};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const CONSOLE_ORIGINS: [&str; 3] = [
    "http://tauri.localhost",
    "https://tauri.localhost",
    "tauri://localhost",
];

struct Gate {
    token: String,
    dev_origin: Option<String>,
}

impl Gate {
    fn allows(&self, req: &Request) -> bool {
        let token_ok = req
            .uri()
            .path()
            .strip_prefix('/')
            .is_some_and(|t| same(t.as_bytes(), self.token.as_bytes()));
        let origin = req.headers().get(ORIGIN).and_then(|o| o.to_str().ok());
        token_ok
            && origin.is_some_and(|o| {
                CONSOLE_ORIGINS.contains(&o) || self.dev_origin.as_deref() == Some(o)
            })
    }
}

pub async fn listen(app: AppHandle) -> std::io::Result<String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let gate = Arc::new(Gate {
        token: rand::random::<[u8; 16]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        dev_origin: cfg!(debug_assertions)
            .then(|| app.config().build.dev_url.as_ref())
            .flatten()
            .map(|u| u.origin().ascii_serialization()),
    });
    let url = format!("ws://{}/{}", listener.local_addr()?, gate.token);
    tauri::async_runtime::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((tcp, _)) => {
                    tauri::async_runtime::spawn(connection(tcp, gate.clone(), app.clone()));
                }
                Err(e) => {
                    warn!("accepting a console connection failed: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    });
    Ok(url)
}

async fn connection(tcp: TcpStream, gate: Arc<Gate>, app: AppHandle) {
    let _ = tcp.set_nodelay(true);
    #[allow(clippy::result_large_err)]
    let check = |req: &Request, res: Response| {
        if gate.allows(req) {
            return Ok(res);
        }
        warn!(origin = ?req.headers().get(ORIGIN), "rejected a console connection");
        let mut forbidden = ErrorResponse::new(None);
        *forbidden.status_mut() = StatusCode::FORBIDDEN;
        Err(forbidden)
    };
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE));
    let accepted = tokio_tungstenite::accept_hdr_async_with_config(tcp, check, Some(config));
    let Ok(Ok(ws)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, accepted).await else {
        return;
    };

    let state = app.state::<AppState>();
    if state.is_app_locked() {
        return;
    }
    let Some(identity) = state.services.lock().unwrap().controller.clone() else {
        return;
    };
    let mut status = state.hub.subscribe();
    let mut links = config::watch_link();
    let setup = Setup {
        link: links.borrow_and_update().clone(),
        identity,
        info: serde_json::to_value(crate::app_info()).unwrap_or_default(),
        report: None,
        clipboard: Some(|| Box::new(clipboard::ClipSync::new())),
        session: session_guard(),
        video_decoder: Some(crate::decoder::create_decoder),
        auth: Some(state.account.subscribe_token()),
        meta: Some({
            let account = std::sync::Arc::clone(&state.account);
            std::sync::Arc::new(move |api_url, _acct| {
                account.set_advertised_api_url(api_url);
            })
        }),
    };
    let socket = ws
        .with(|m| future::ready(Ok::<_, tungstenite::Error>(to_tungstenite(m))))
        .map(|m| m.map(from_tungstenite));
    info!("console connected");
    tokio::select! {
        r = console::serve(socket, setup) => match r {
            Ok(()) => info!("console disconnected"),
            Err(e) => info!("console disconnected: {e:#}"),
        },
        _ = status.wait_for(|s| !s.console) => {}
        Ok(()) = links.changed() => info!("the relay server settings changed, reconnecting the console"),
    }
}

fn session_guard() -> Option<fn() -> console::SessionGuard> {
    #[cfg(target_os = "macos")]
    return Some(|| Box::new(crate::awdl::session()));
    #[cfg(not(target_os = "macos"))]
    None
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn from_tungstenite(m: Message) -> WsMessage {
    match m {
        Message::Text(t) => WsMessage::Text(t.as_str().to_owned()),
        Message::Binary(b) => WsMessage::Binary(b),
        Message::Close(_) => WsMessage::Close,
        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => WsMessage::Ping,
    }
}

fn to_tungstenite(m: WsMessage) -> Message {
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

    #[test]
    fn token_comparison() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"abcd"));
        assert!(!same(b"", b"a"));
    }

    #[test]
    fn only_the_console_page_gets_in() {
        let gate = Gate {
            token: "0123abcd".into(),
            dev_origin: Some("http://localhost:1420".into()),
        };
        let req = |path: &str, origin: Option<&str>| {
            let mut b = Request::builder().uri(path);
            if let Some(o) = origin {
                b = b.header(ORIGIN, o);
            }
            b.body(()).unwrap()
        };
        for origin in CONSOLE_ORIGINS.into_iter().chain(["http://localhost:1420"]) {
            assert!(gate.allows(&req("/0123abcd", Some(origin))), "{origin}");
        }
        assert!(!gate.allows(&req("/0123abce", Some("tauri://localhost"))));
        assert!(!gate.allows(&req("/", Some("tauri://localhost"))));
        assert!(!gate.allows(&req("/0123abcd/x", Some("tauri://localhost"))));
        assert!(!gate.allows(&req("/0123abcd", Some("https://evil.example"))));
        assert!(!gate.allows(&req("/0123abcd", Some("null"))));
        assert!(!gate.allows(&req("/0123abcd", None)));
        let release = Gate {
            dev_origin: None,
            ..gate
        };
        assert!(!release.allows(&req("/0123abcd", Some("http://localhost:1420"))));
    }

    #[test]
    fn message_conversion() {
        for m in [
            WsMessage::Text("{}".into()),
            WsMessage::Binary(vec![1, 2].into()),
            WsMessage::Ping,
            WsMessage::Close,
        ] {
            assert_eq!(from_tungstenite(to_tungstenite(m.clone())), m);
        }
    }
}
