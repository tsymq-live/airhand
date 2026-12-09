mod account;
mod auth;
mod console;
mod fs_util;
mod http;
mod identity;
mod tls;
mod trust;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use airhand_link::LinkConfig;
use anyhow::{Context, Result, bail, ensure};
use tracing::{info, warn};

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn env_or(key: &str, default: &str) -> String {
    env(key).unwrap_or_else(|| default.to_string())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,quinn=warn,quinn_proto=warn".into()),
        )
        .init();

    let server = env_or("AIRHAND_SERVER", "127.0.0.1:4433");
    let fingerprint = env("AIRHAND_SERVER_FP").unwrap_or_default();
    let name = env_or("AIRHAND_NAME", "Airhand Plus Web");
    let os = format!("{} (web console)", std::env::consts::OS);
    let mut link = LinkConfig::new(server.trim(), &fingerprint, name, os)
        .context("invalid AIRHAND_SERVER_FP")?
        .with_app_version(env!("CARGO_PKG_VERSION"));
    if !link.pinned() {
        let trust_file = env("AIRHAND_SERVER_TRUST").map(PathBuf::from).or_else(|| {
            env("AIRHAND_WEB_CERT")
                .and_then(|c| Some(Path::new(&c).parent()?.join("server-trust.txt")))
        });
        match trust_file {
            Some(path) => {
                info!(
                    "AIRHAND_SERVER_FP is not set: the relay server's certificate is remembered on the first connection ({}) and a different one is refused later",
                    path.display()
                );
                link = link.with_store(Arc::new(trust::FileTrust::new(path)));
            }
            None => warn!(
                "AIRHAND_SERVER_FP is not set: the relay server's certificate is remembered on the first connection, but only until restart (set AIRHAND_SERVER_TRUST to keep it, or AIRHAND_SERVER_FP to pin it)"
            ),
        }
    }

    let listen: SocketAddr = env_or("AIRHAND_WEB_LISTEN", "0.0.0.0:8090")
        .parse()
        .context("invalid AIRHAND_WEB_LISTEN")?;
    let root = PathBuf::from(env_or("AIRHAND_WEB_ROOT", "../client/dist"));
    ensure!(
        root.join("index.html").is_file(),
        "the console isn't built: {} has no index.html (run `npm run build` in client/, or set AIRHAND_WEB_ROOT)",
        root.display()
    );

    let names: Vec<String> = env_or("AIRHAND_WEB_CERT_NAMES", "localhost")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let tls = match (env("AIRHAND_WEB_CERT"), env("AIRHAND_WEB_KEY")) {
        (Some(cert), Some(key)) => {
            tls::load_or_generate(Path::new(&cert), Path::new(&key), &names)?
        }
        (None, None) => tls::generate(&names)?,
        _ => bail!("set both AIRHAND_WEB_CERT and AIRHAND_WEB_KEY, or neither"),
    };
    info!("HTTPS certificate SHA-256 fingerprint: {}", tls.fingerprint);

    let password = env("AIRHAND_WEB_PASSWORD");
    if password.is_none() {
        info!(
            "AIRHAND_WEB_PASSWORD is not set: anyone who can reach this port can use the console (a control code is still needed for each computer)"
        );
    }
    let identity_file = env("AIRHAND_WEB_IDENTITY").map(PathBuf::from).or_else(|| {
        env("AIRHAND_WEB_CERT")
            .and_then(|c| Some(Path::new(&c).parent()?.join("controller-key.txt")))
    });
    let trust_proxy = env("AIRHAND_WEB_TRUST_PROXY")
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        || std::env::args().any(|a| a == "--trust-proxy");
    if trust_proxy {
        info!("AIRHAND_WEB_TRUST_PROXY enabled: trusting Forwarded/X-Forwarded-* headers from proxy peers");
    }
    let link = Arc::new(link);
    let api_url = env("AIRHAND_API_URL");
    let app = Arc::new(http::App {
        link: link.clone(),
        auth: password.map(auth::Auth::new),
        identity: identity::load(identity_file.as_deref()),
        account: Arc::new(account::AccountHub::new(link, api_url)),
        trust_proxy,
    });
    let router = http::router(app.clone(), &root);
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("can't listen on {listen}"))?;
    info!(
        relay = %app.link.server,
        pinned = app.link.pinned(),
        "Airhand Plus web console listening on {listen} (HTTP and HTTPS on the same port). Open http://localhost:{port} on this computer, or https://<this computer's address>:{port} from other computers",
        port = listen.port(),
    );

    http::serve(listener, router, tls.acceptor, shutdown_signal()).await;
    info!("shutting down…");
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("signal");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
