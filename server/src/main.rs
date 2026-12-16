mod auth;
mod broker;
mod codes;
mod db;
mod http;
mod mailer;
#[cfg(test)]
mod multinode_tests;
mod nodes;
mod oauth;
mod probe_mux;
mod relay_node;
mod settings;
mod store;
mod subscriptions;
mod ticket;
mod tickets;
mod tls;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use airhand_proto::ALPN;
use anyhow::{Context, Result};
use quinn::crypto::rustls::QuicServerConfig;
use quinn::{ServerConfig, TransportConfig, VarInt};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tracing::{error, info, warn};

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn default_data_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("data")))
        .unwrap_or_else(|| PathBuf::from("data"))
}

fn env_path(key: &str, default: PathBuf) -> PathBuf {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or(default)
}

fn resolve_db_path() -> PathBuf {
    let data_dir = default_data_dir();
    let cert_path = env_path("AIRHAND_CERT", data_dir.join("cert.pem"));
    match std::env::var("AIRHAND_DB") {
        Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
        _ => cert_path
            .parent()
            .map(|d| d.join("airhand.db"))
            .unwrap_or_else(|| PathBuf::from("airhand.db")),
    }
}

fn resolve_http_root() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("AIRHAND_HTTP_ROOT") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            if matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "off" | "disabled" | "none"
            ) {
                return None;
            }
            let p = PathBuf::from(trimmed);
            if p.join("index.html").is_file() {
                return Some(p);
            }
            warn!(
                "AIRHAND_HTTP_ROOT={} does not contain index.html; falling back to placeholder page",
                p.display()
            );
            return None;
        }
    }

    let candidates = [
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("admin"))),
        Some(PathBuf::from("/usr/share/airhand/admin")),
        Some(PathBuf::from("admin/dist")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|dir| dir.join("index.html").is_file())
}

fn parse_user_pass_args(cmd: &str, args: &[String]) -> Result<(String, String)> {
    let mut username: Option<String> = None;
    let mut password: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--username" | "-u" => {
                i += 1;
                let v = args
                    .get(i)
                    .with_context(|| format!("{cmd}: missing value after --username"))?;
                username = Some(v.clone());
            }
            "--password" | "-p" => {
                i += 1;
                let v = args
                    .get(i)
                    .with_context(|| format!("{cmd}: missing value after --password"))?;
                password = Some(v.clone());
            }
            "--help" | "-h" => {
                anyhow::bail!(
                    "usage: airhand-server {cmd} [--username <USER>] [--password <PASS>] | <USER> <PASS>"
                );
            }
            other if other.starts_with('-') => {
                anyhow::bail!("{cmd}: unknown option {other}");
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }
    let u = username
        .or_else(|| (!positional.is_empty()).then(|| positional.remove(0)))
        .with_context(|| format!("usage: airhand-server {cmd} <username> <password>"))?;
    let p = password
        .or_else(|| (!positional.is_empty()).then(|| positional.remove(0)))
        .with_context(|| format!("usage: airhand-server {cmd} <username> <password>"))?;
    anyhow::ensure!(
        positional.is_empty(),
        "usage: airhand-server {cmd} <username> <password>"
    );
    Ok((u, p))
}

fn print_cli_help() {
    println!(
        "airhand-server {}\n\n\
         USAGE:\n  \
           airhand-server [--mode full|control|relay]\n  \
           airhand-server create-admin <USER> <PASS> Create a new administrator user in DB\n  \
           airhand-server reset-password <USER> <PASS> Reset password and revoke sessions for USER",
        env!("CARGO_PKG_VERSION")
    );
}

pub fn transport_config() -> TransportConfig {
    let mut t = TransportConfig::default();
    t.max_concurrent_bidi_streams(VarInt::from_u32(1));
    t.max_concurrent_uni_streams(VarInt::from_u32(1024));
    t.max_idle_timeout(Some(Duration::from_secs(20).try_into().unwrap()));
    t.keep_alive_interval(Some(Duration::from_secs(4)));
    t.stream_receive_window(VarInt::from_u32(4 * 1024 * 1024));
    t.receive_window(VarInt::from_u32(16 * 1024 * 1024));
    t.send_window(16 * 1024 * 1024);
    t.datagram_receive_buffer_size(Some(256 * 1024));
    t.datagram_send_buffer_size(256 * 1024);
    t.congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()));
    t
}

pub fn server_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<ServerConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .context("the certificate and private key don't match")?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.max_early_data_size = 0;

    let mut cfg = ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    cfg.transport_config(Arc::new(transport_config()));
    Ok(cfg)
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut cli_mode: Option<nodes::ServerMode> = None;
    let mut positional_args: Vec<String> = Vec::with_capacity(raw_args.len());
    let mut i = 0;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        if arg == "--mode" {
            i += 1;
            let val = raw_args
                .get(i)
                .context("--mode requires a value (full, control, or relay)")?;
            cli_mode = Some(nodes::ServerMode::parse(val)?);
        } else if let Some(val) = arg.strip_prefix("--mode=") {
            cli_mode = Some(nodes::ServerMode::parse(val)?);
        } else {
            positional_args.push(arg.clone());
        }
        i += 1;
    }

    if let Some(cmd) = positional_args.first().map(String::as_str) {
        match cmd {
            "--help" | "-h" | "help" => {
                print_cli_help();
                return Ok(());
            }
            "create-admin" => {
                let (username, password) =
                    parse_user_pass_args("create-admin", &positional_args[1..])?;
                let db_path = resolve_db_path();
                let store =
                    store::Store::open(Some(&db_path), settings::SettingsDefaults::default())?;
                store.cli_create_admin(&username, &password)?;
                println!(
                    "created administrator '{username}' in {}",
                    db_path.display()
                );
                return Ok(());
            }
            "reset-password" => {
                let (username, password) =
                    parse_user_pass_args("reset-password", &positional_args[1..])?;
                let db_path = resolve_db_path();
                let store =
                    store::Store::open(Some(&db_path), settings::SettingsDefaults::default())?;
                store.cli_reset_password(&username, &password)?;
                println!(
                    "reset password and revoked active sessions for '{username}' in {}",
                    db_path.display()
                );
                return Ok(());
            }
            other => {
                anyhow::bail!("unknown command or argument: {other} (try --help)");
            }
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let mode = match cli_mode {
        Some(m) => m,
        None => match std::env::var("AIRHAND_MODE") {
            Ok(v) if !v.trim().is_empty() => nodes::ServerMode::parse(&v)?,
            _ => nodes::ServerMode::Full,
        },
    };

    if mode == nodes::ServerMode::Relay {
        let listen: SocketAddr = env_or("AIRHAND_LISTEN", "0.0.0.0:4433")
            .parse()
            .context("invalid AIRHAND_LISTEN")?;
        let control_url = std::env::var("AIRHAND_CONTROL_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .context("AIRHAND_CONTROL_URL is required in relay mode")?;
        let node_token = std::env::var("AIRHAND_RELAY_TOKEN")
            .or_else(|_| std::env::var("AIRHAND_NODE_TOKEN"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .context("AIRHAND_RELAY_TOKEN is required in relay mode")?;
        let control_fp = match std::env::var("AIRHAND_CONTROL_FP") {
            Ok(v) if !v.trim().is_empty() => {
                relay_node::parse_cert_fp_hex(&v).context("invalid AIRHAND_CONTROL_FP")?
            }
            _ => None,
        };
        let public_addr = std::env::var("AIRHAND_RELAY_PUBLIC_ADDR")
            .or_else(|_| std::env::var("AIRHAND_PUBLIC_ADDR"))
            .ok()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let region_hint = env_or("AIRHAND_RELAY_REGION", "");
        let data_dir = default_data_dir();
        let cert_path = match std::env::var("AIRHAND_RELAY_CERT") {
            Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
            _ => env_path("AIRHAND_CERT", data_dir.join("relay-cert.pem")),
        };
        let key_path = match std::env::var("AIRHAND_RELAY_KEY") {
            Ok(v) if !v.trim().is_empty() => PathBuf::from(v),
            _ => env_path("AIRHAND_KEY", data_dir.join("relay-key.pem")),
        };
        let names: Vec<String> = env_or("AIRHAND_CERT_NAMES", "airhand-relay,airhand,localhost")
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let cert = tls::load_or_generate(&cert_path, &key_path, &names)?;
        info!(
            "Airhand Plus relay node certificate SHA-256 fingerprint: {}",
            cert.fingerprint
        );
        return relay_node::run_relay_node(relay_node::RelayNodeConfig {
            listen,
            public_addr,
            control_url,
            control_fp,
            node_token,
            region_hint,
            cert_chain: cert.chain,
            cert_key: cert.key,
            cert_fp: cert.fingerprint,
        })
        .await;
    }

    let listen: SocketAddr = env_or("AIRHAND_LISTEN", "0.0.0.0:4433")
        .parse()
        .context("invalid AIRHAND_LISTEN")?;
    let http_listen_raw = env_or("AIRHAND_HTTP_LISTEN", "0.0.0.0:8091");
    let http_listen: Option<SocketAddr> = match http_listen_raw.trim().to_ascii_lowercase().as_str()
    {
        "off" | "disabled" | "none" => None,
        _ => Some(
            http_listen_raw
                .parse()
                .context("invalid AIRHAND_HTTP_LISTEN")?,
        ),
    };

    let data_dir = default_data_dir();
    let cert_path = env_path("AIRHAND_CERT", data_dir.join("cert.pem"));
    let key_path = env_path("AIRHAND_KEY", data_dir.join("key.pem"));
    let db_path = resolve_db_path();
    let names: Vec<String> = env_or("AIRHAND_CERT_NAMES", "airhand,localhost")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let max_sessions: usize = env_or("AIRHAND_MAX_SESSIONS", "4")
        .parse()
        .unwrap_or(4)
        .max(1);
    let number = |key: &str, default: usize| -> usize {
        env_or(key, &default.to_string())
            .parse()
            .unwrap_or(default)
            .max(1)
    };
    let max_conns_per_ip = number(
        "AIRHAND_MAX_CONNS_PER_IP",
        broker::Config::DEFAULT_MAX_CONNS_PER_IP,
    );
    let new_codes_per_ip = number(
        "AIRHAND_NEW_CODES_PER_IP",
        broker::Config::DEFAULT_NEW_CODES_PER_IP,
    );
    let connects_per_minute = number(
        "AIRHAND_CONNECTS_PER_MINUTE",
        broker::Config::DEFAULT_CONNECTS_PER_MINUTE,
    )
    .max(max_sessions);

    let file_limit = match std::env::var("AIRHAND_MAX_FILE_SIZE") {
        Ok(v) if !v.trim().is_empty() => {
            parse_size(&v).with_context(|| format!("invalid AIRHAND_MAX_FILE_SIZE: {v:?}"))?
        }
        _ => Some(settings::DEFAULT_FILE_LIMIT),
    };
    let guest_file_limit = match std::env::var("AIRHAND_GUEST_MAX_FILE_SIZE") {
        Ok(v) if !v.trim().is_empty() => {
            parse_size(&v).with_context(|| format!("invalid AIRHAND_GUEST_MAX_FILE_SIZE: {v:?}"))?
        }
        _ => match file_limit {
            None => Some(settings::DEFAULT_GUEST_FILE_LIMIT),
            Some(n) => Some(n.min(settings::DEFAULT_GUEST_FILE_LIMIT)),
        },
    };
    let registration_mode = match std::env::var("AIRHAND_REGISTRATION_MODE") {
        Ok(v) if !v.trim().is_empty() => settings::RegistrationMode::parse(&v)
            .with_context(|| format!("invalid AIRHAND_REGISTRATION_MODE: {v:?}"))?,
        _ => settings::RegistrationMode::AdminOnly,
    };
    let guest_relay_kbps: u64 = match std::env::var("AIRHAND_GUEST_RELAY_KBPS") {
        Ok(v) if !v.trim().is_empty() => v
            .trim()
            .parse()
            .with_context(|| format!("invalid AIRHAND_GUEST_RELAY_KBPS: {v:?}"))?,
        _ => settings::DEFAULT_GUEST_RELAY_KBPS,
    };
    let public_api_url = std::env::var("AIRHAND_API_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty());

    let cert = tls::load_or_generate(&cert_path, &key_path, &names)?;
    info!("Certificate SHA-256 fingerprint: {}", cert.fingerprint);
    info!(
        "(to enable certificate pinning, set AIRHAND_SERVER_FP to this fingerprint when building the clients and when starting the web console; installed desktop clients can also set it in the console's server panel or as server_fp in config.toml, and Android in Settings)"
    );

    let settings_defaults = settings::SettingsDefaults {
        registration_mode,
        guest_relay_kbps,
        file_limit_bytes: file_limit,
        guest_file_limit_bytes: guest_file_limit,
        public_api_url,
        ..Default::default()
    };
    let store = store::Store::open(Some(&db_path), settings_defaults)?;

    if let (Ok(admin_user), Ok(admin_pass)) = (
        std::env::var("AIRHAND_ADMIN_USER"),
        std::env::var("AIRHAND_ADMIN_PASSWORD"),
    ) && !admin_user.trim().is_empty()
        && !admin_pass.is_empty()
    {
        match store.bootstrap_env_admin(&admin_user, &admin_pass).await {
            Ok(true) => info!("bootstrapped initial administrator from AIRHAND_ADMIN_USER"),
            Ok(false) => {}
            Err(e) => return Err(e.context("failed to bootstrap AIRHAND_ADMIN_USER")),
        }
    }

    let broker = broker::Broker::with_store_and_mode(
        broker::Config {
            max_sessions_per_host: max_sessions,
            db: Some(db_path),
            max_conns_per_ip,
            new_codes_per_ip,
            connects_per_minute,
            file_limit,
        },
        store.clone(),
        cert.fingerprint.clone(),
        mode,
    )?;

    let endpoint = probe_mux::bind_endpoint(
        listen,
        server_config(cert.chain.clone(), cert.key.clone_key())?,
    )
    .with_context(|| format!("can't listen on {listen}"))?;
    info!(
        mode = %mode.as_str(),
        "Airhand Plus server started on udp://{listen}, up to {max_sessions} sessions per host"
    );

    let live_settings = broker.settings().snapshot();
    match live_settings.file_limit_bytes {
        None => info!("clipboard files (authenticated): no limit on what the relay carries"),
        Some(0) => info!("clipboard files (authenticated): not relayed (direct connections only)"),
        Some(n) => info!(
            "clipboard files (authenticated): up to {} per paste through the relay",
            format_size(n)
        ),
    }
    if live_settings.guest_relay_kbps == 0 {
        info!("pure-guest relay: disabled (guest <-> guest rejected)");
    } else {
        info!(
            "pure-guest relay: throttled to {} kbps (guest file limit: {})",
            live_settings.guest_relay_kbps,
            live_settings
                .guest_file_limit_bytes
                .map_or_else(|| "unlimited".to_string(), format_size)
        );
    }
    if store.needs_setup().await.unwrap_or(false) {
        info!(
            "initial setup pending: configure first admin via HTTP POST /api/setup or create-admin"
        );
    }

    let janitor_task = tokio::spawn(broker.clone().janitor());
    let stats_task = {
        let broker = broker.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(300));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            tick.tick().await;
            loop {
                tick.tick().await;
                let st = broker.stats();
                info!(
                    "status: {} host(s) online, {} session(s) ({} still starting), {} fixed control code(s), \
                     {} retired control code(s), {} of clipboard files relayed since startup",
                    st.hosts,
                    st.sessions,
                    st.starting,
                    st.fixed,
                    st.retired,
                    format_size(broker.relayed_file_bytes())
                );
            }
        })
    };

    let (http_shutdown_tx, mut http_shutdown_rx) = tokio::sync::watch::channel(false);
    let mut http_task: Option<tokio::task::JoinHandle<()>> = None;
    let mut http_cleanup_task: Option<tokio::task::JoinHandle<()>> = None;

    if let Some(http_addr) = http_listen {
        let http_cert_env = std::env::var("AIRHAND_HTTP_CERT")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let http_key_env = std::env::var("AIRHAND_HTTP_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let (http_tls, http_cert_fp) = match (http_cert_env, http_key_env) {
            (Some(c), Some(k)) => http::tls_dual::load_tls_acceptor_with_fp(
                PathBuf::from(c).as_path(),
                PathBuf::from(k).as_path(),
                &names,
            )?,
            (None, None) => (
                http::tls_dual::tls_acceptor_from_cert(&cert)?,
                cert.fingerprint.clone(),
            ),
            _ => anyhow::bail!(
                "AIRHAND_HTTP_CERT and AIRHAND_HTTP_KEY must both be set when overriding the HTTP TLS certificate"
            ),
        };
        let tcp_listener = tokio::net::TcpListener::bind(http_addr)
            .await
            .with_context(|| format!("can't listen on HTTP control plane {http_addr}"))?;
        let http_state = http::HttpState::new(broker.clone())?.with_http_cert_fp(http_cert_fp);
        let cleanup_state = http_state.clone();
        http_cleanup_task = Some(tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            tick.tick().await;
            loop {
                tick.tick().await;
                cleanup_state.cleanup_transient();
            }
        }));
        let http_root = resolve_http_root();
        let router = http::router_with_static(http_state, http_root.clone());
        http_task = Some(tokio::spawn(async move {
            http::tls_dual::serve(tcp_listener, router, http_tls, async move {
                let _ = http_shutdown_rx.changed().await;
            })
            .await;
        }));
        info!(
            "HTTP/HTTPS control plane started on tcp://{http_addr} (publicApiUrl: {}, ui: {})",
            live_settings
                .public_api_url
                .as_deref()
                .unwrap_or("<inferred from Host header>"),
            http_root
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<built-in placeholder>".into())
        );
    } else {
        info!("HTTP/HTTPS control plane disabled (AIRHAND_HTTP_LISTEN=off)");
    }

    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break };
                tokio::spawn(broker.clone().handle_incoming(incoming));
            }
            _ = &mut shutdown => {
                info!("shutting down…");
                break;
            }
        }
    }

    let _ = http_shutdown_tx.send(true);
    endpoint.close(VarInt::from_u32(0), b"server shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(3), endpoint.wait_idle()).await;
    if let Some(task) = http_task
        && let Err(e) = tokio::time::timeout(Duration::from_secs(3), task).await
    {
        warn!("HTTP/HTTPS server task did not exit within timeout: {e}");
    }
    if let Some(t) = http_cleanup_task {
        t.abort();
    }
    stats_task.abort();
    janitor_task.abort();
    if let Err(e) = tokio::time::timeout(Duration::from_secs(6), broker.flush_bindings()).await {
        error!("timed out flushing bindings: {e}");
    }
    Ok(())
}

fn parse_size(s: &str) -> Result<Option<u64>> {
    let s = s.trim().to_ascii_lowercase();
    if s == "unlimited" || s == "none" {
        return Ok(None);
    }
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (digits, unit) = s.split_at(split);
    let n: u64 = digits.parse().context("not a number")?;
    let shift = match unit.trim() {
        "" | "b" => 0,
        "k" | "kb" | "kib" => 10,
        "m" | "mb" | "mib" => 20,
        "g" | "gb" | "gib" => 30,
        "t" | "tb" | "tib" => 40,
        other => anyhow::bail!("unknown unit {other:?}"),
    };
    let n = n.checked_mul(1 << shift).context("too large")?;
    Ok(Some(n))
}

fn format_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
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

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("50MiB").unwrap(), Some(50 << 20));
        assert_eq!(parse_size(" 512 kb ").unwrap(), Some(512 << 10));
        assert_eq!(parse_size("2G").unwrap(), Some(2 << 30));
        assert_eq!(parse_size("1048576").unwrap(), Some(1 << 20));
        assert_eq!(parse_size("0").unwrap(), Some(0));
        assert_eq!(parse_size("Unlimited").unwrap(), None);
        assert!(parse_size("lots").is_err());
        assert!(parse_size("5 parsecs").is_err());
        assert!(parse_size("99999999999999999999").is_err());
        assert_eq!(format_size(50 << 20), "50.0 MiB");
        assert_eq!(format_size(12), "12 B");
    }
}
