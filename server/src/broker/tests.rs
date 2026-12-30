use airhand_link::Problem;
use airhand_link::controller::{
    ConnectOptions, ControllerService, Frontend, SessionEvent, SessionInfo, SessionUi, UiClosed,
    establish,
};
use airhand_link::host::{Gate, HostStreams, Incoming, Request, Router};
use airhand_link::lanes::open_lane;
use airhand_link::net::{LinkConfig, Signal, connect_signal};
use airhand_link::secure::{self, Identity, Initiator, InitiatorParams};
use airhand_link::wire::{read_msg, write_msg};
use airhand_proto::handshake::PublicKey;
use airhand_proto::session::{ByeReason, QualitySettings};
use airhand_proto::signal::{ClientMsg, ConnectError, Reclaim, ResumeToken, SessionGrant};
use airhand_proto::{CODE_MAX, CODE_MIN, SessionLane, datagram};
use quinn::VarInt;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::time::Instant;
use tokio::sync::watch;

use super::limits::{FAIL_LIMIT, limiter_key, registration_key};
use super::registry::MAX_WAITING;
use super::tokens::{ct_eq, hmac_sha256};
use super::*;

mod relay_bench;

struct KnownGate(Identity);

impl Gate for KnownGate {
    fn identity(&self) -> Identity {
        self.0.clone()
    }
    fn is_known(&self, _: &PublicKey) -> bool {
        true
    }
}

fn incoming(
    host: &Signal,
    router: &Arc<Router>,
    code: u32,
    msg: ServerMsg,
) -> (Incoming, watch::Sender<ByeReason>) {
    let ServerMsg::Incoming {
        session_id,
        peer,
        init,
        file_limit,
        same_account,
        ..
    } = msg
    else {
        panic!("expected Incoming, got {msg:?}");
    };
    let (kick_tx, kick) = watch::channel(ByeReason::Kicked);
    let inc = Incoming {
        conn: host.conn.clone(),
        router: router.clone(),
        session_id,
        init,
        code,
        peer,
        kick,
        direct: None,
        file_limit,
        same_account,
        endpoint: host.endpoint.clone(),
        relays: Vec::new(),
        debug: Default::default(),
    };
    (inc, kick_tx)
}

fn initiate(code: u32) -> (Initiator, Vec<u8>) {
    let me = Identity::generate();
    let intro = secure::controller_intro(
        "ctl",
        "test",
        QualitySettings::default(),
        false,
        Vec::new(),
        false,
    );
    secure::initiate(InitiatorParams {
        code,
        me: &me,
        host_key: None,
        pairing: None,
        intro: &intro,
    })
    .unwrap()
}

fn answer(sig: Signal, code: u32) -> tokio::task::JoinHandle<()> {
    let gate = KnownGate(Identity::generate());
    tokio::spawn(async move {
        let mut sessions = Vec::new();
        let mut buf = Vec::new();
        let mut sig = sig;
        let (router, _router) = Router::start(&sig.conn);
        while let Ok(Some(m)) =
            read_msg::<_, ServerMsg>(&mut sig.recv, MAX_SIGNAL_MSG, &mut buf).await
        {
            if let ServerMsg::Incoming { .. } = m {
                let (inc, kick) = incoming(&sig, &router, code, m);
                if let Ok(s) = HostStreams::open(&inc, 2, 16, &gate).await {
                    sessions.push((s, kick));
                }
            }
        }
    })
}

#[test]
fn limiter_key_groups_addresses() {
    let key = |s: &str| limiter_key(s.parse().unwrap()).to_string();
    assert_eq!(key("203.0.113.9"), "203.0.113.9");
    assert_eq!(key("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::");
    assert_eq!(key("2001:db8:1:2:bbbb::9"), "2001:db8:1:2::");
    assert_eq!(key("::ffff:203.0.113.9"), "203.0.113.9");
    let reg = |s: &str| registration_key(s.parse().unwrap()).to_string();
    assert_eq!(reg("2001:db8:1:2:aaaa::1"), "2001:db8:1::");
    assert_eq!(reg("2001:db8:1:ff00::1"), "2001:db8:1::");
    assert_eq!(reg("::ffff:203.0.113.9"), "203.0.113.9");
}

#[test]
fn resume_token_binds_code_and_secret() {
    let broker = Broker::new(test_config(None)).unwrap();
    let t = broker.resume_token(123_456, &[1; 16]);
    assert!(ct_eq(&t, &broker.resume_token(123_456, &[1; 16])));
    assert!(!ct_eq(&t, &broker.resume_token(123_457, &[1; 16])));
    assert!(!ct_eq(&t, &broker.resume_token(123_456, &[2; 16])));
    assert!(broker.vouches(123_456, &broker.resume_token(123_456, &[2; 16])));
    assert!(!broker.vouches(123_457, &t));
    assert!(!Broker::new(test_config(None)).unwrap().vouches(123_456, &t));
    assert!(!broker.vouches(123_456, &[0; 16]));
    assert!(!ct_eq(&t, &t[..15]));
}

#[test]
fn hmac_matches_rfc4231() {
    let mut key = [0u8; 32];
    key[..4].copy_from_slice(b"Jefe");
    let mac = hmac_sha256(&key, &[b"what do ya ", b"want for nothing?"]);
    let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        hex,
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

#[test]
fn secrets_are_signed_for_one_code() {
    let broker = Broker::new(test_config(None)).unwrap();
    let s = broker.issue_secret(123_456);
    assert!(broker.issued_here(123_456, &s));
    assert!(!broker.issued_here(123_457, &s));
    let mut forged = s;
    forged[15] ^= 1;
    assert!(!broker.issued_here(123_456, &forged));
    assert!(
        !Broker::new(test_config(None))
            .unwrap()
            .issued_here(123_456, &s)
    );
}

fn test_config(db: Option<std::path::PathBuf>) -> Config {
    Config {
        max_sessions_per_host: 8,
        db,
        max_conns_per_ip: Config::DEFAULT_MAX_CONNS_PER_IP,
        new_codes_per_ip: 1000,
        connects_per_minute: 1000,
        file_limit: Some(Config::DEFAULT_FILE_LIMIT),
    }
}

async fn start() -> (Arc<Broker>, LinkConfig) {
    start_with(None).await
}

async fn start_with(db: Option<std::path::PathBuf>) -> (Arc<Broker>, LinkConfig) {
    start_cfg(test_config(db)).await
}

fn test_endpoint() -> (quinn::Endpoint, CertificateDer<'static>) {
    let ck = rcgen::generate_simple_self_signed(vec!["airhand".into()]).unwrap();
    let cert = ck.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
    let endpoint = quinn::Endpoint::server(
        crate::server_config(vec![cert.clone()], key).unwrap(),
        "127.0.0.1:0".parse().unwrap(),
    )
    .unwrap();
    (endpoint, cert)
}

async fn start_cfg(cfg: Config) -> (Arc<Broker>, LinkConfig) {
    let (endpoint, _) = test_endpoint();
    let server = endpoint.local_addr().unwrap().to_string();
    let broker = Broker::new(cfg).unwrap();
    let b = broker.clone();
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            tokio::spawn(b.clone().handle_incoming(incoming));
        }
    });
    let cfg = LinkConfig::new(server, "", "test", "test").unwrap();
    (broker, cfg)
}

#[tokio::test]
async fn a_signal_version_mismatch_cannot_register() {
    let (server, cert) = test_endpoint();
    let addr = server.local_addr().unwrap();
    let broker = Broker::new(test_config(None)).unwrap();
    let b = broker.clone();
    let task = tokio::spawn(async move {
        while let Some(c) = server.accept().await {
            tokio::spawn(b.clone().handle_incoming(c));
        }
    });

    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    tls.alpn_protocols = vec![airhand_proto::ALPN.to_vec()];
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut client = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    client.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));

    for version in [SIGNAL_VERSION - 1, SIGNAL_VERSION + 1] {
        let conn = client.connect(addr, "airhand").unwrap().await.unwrap();
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        let hello = ClientHello {
            version,
            ..ClientHello::new(Role::Host, "test".into(), "test".into())
        };
        let mut out = framing::encode(&hello);
        framing::append_msg(
            &mut out,
            &ClientMsg::Register {
                reclaim: None,
                keep: false,
                rekey: false,
                host_key: None,
            },
        );
        send.write_all(&out).await.unwrap();
        let mut buf = Vec::new();
        let reply: ServerHello = timeout(
            Duration::from_secs(2),
            read_msg(&mut recv, MAX_SIGNAL_MSG, &mut buf),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(reply.version, SIGNAL_VERSION);
        assert!(matches!(
            timeout(
                Duration::from_secs(2),
                read_msg::<_, ServerMsg>(&mut recv, MAX_SIGNAL_MSG, &mut buf)
            )
            .await
            .unwrap(),
            Ok(None) | Err(_)
        ));
        assert_eq!(broker.stats(), Stats::default());
    }
    task.abort();
}

#[tokio::test]
async fn the_client_reports_the_servers_signal_version() {
    let (endpoint, _) = test_endpoint();
    let cfg = LinkConfig::new(
        endpoint.local_addr().unwrap().to_string(),
        "",
        "test",
        "test",
    )
    .unwrap();
    let version = SIGNAL_VERSION + 1;
    let server = async {
        let conn = endpoint.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = conn.accept_bi().await.unwrap();
        let mut buf = Vec::new();
        let request: ClientHello = read_msg(&mut recv, MAX_SIGNAL_MSG, &mut buf)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(request.version, SIGNAL_VERSION);
        write_msg(
            &mut send,
            &ServerHello {
                version,
                ..ServerHello::new(None)
            },
        )
        .await
        .unwrap();
        send.finish().unwrap();
        let _ = send.stopped().await;
    };
    let (client, ()) = timeout(Duration::from_secs(2), async {
        tokio::join!(connect_signal(&cfg, Role::Controller, None), server)
    })
    .await
    .unwrap();
    assert!(
        matches!(client, Err(Problem::Incompatible { server, client: SIGNAL_VERSION }) if server == version)
    );
}

async fn next(sig: &mut Signal) -> ServerMsg {
    let mut buf = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        read_msg(&mut sig.recv, MAX_SIGNAL_MSG, &mut buf),
    )
    .await
    .expect("timed out waiting for a server message")
    .unwrap()
    .expect("the server closed the control stream")
}

async fn register(cfg: &LinkConfig, reclaim: Option<Reclaim>) -> (Signal, Reclaim) {
    register_with(cfg, reclaim, false).await
}

async fn register_with(
    cfg: &LinkConfig,
    reclaim: Option<Reclaim>,
    keep: bool,
) -> (Signal, Reclaim) {
    register_full(cfg, reclaim, keep, false).await
}

async fn register_full(
    cfg: &LinkConfig,
    reclaim: Option<Reclaim>,
    keep: bool,
    rekey: bool,
) -> (Signal, Reclaim) {
    let register = ClientMsg::Register {
        reclaim,
        keep,
        rekey,
        host_key: None,
    };
    let mut sig = connect_signal(cfg, Role::Host, Some(&register))
        .await
        .unwrap();
    match next(&mut sig).await {
        ServerMsg::Registered { code, secret } => (sig, Reclaim { code, secret }),
        other => panic!("{other:?}"),
    }
}

async fn ask(
    ctrl: &mut Signal,
    req_id: u32,
    code: u32,
    resume: Option<ResumeToken>,
) -> Result<SessionGrant, ConnectError> {
    ask_with(ctrl, req_id, code, resume, Vec::new()).await
}

async fn ask_with(
    ctrl: &mut Signal,
    req_id: u32,
    code: u32,
    resume: Option<ResumeToken>,
    init: Vec<u8>,
) -> Result<SessionGrant, ConnectError> {
    write_msg(
        &mut ctrl.send,
        &ClientMsg::Connect {
            req_id,
            code,
            resume,
            init,
            preferred_node: None,
        },
    )
    .await
    .unwrap();
    match next(ctrl).await {
        ServerMsg::ConnectResult { req_id: r, outcome } if r == req_id => outcome.into_result(),
        other => panic!("{other:?}"),
    }
}

async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn waiter_count(broker: &Broker) -> usize {
    broker.waiters.lock().values().map(Vec::len).sum()
}

struct NoopUi;
impl SessionUi for NoopUi {
    fn packet(&self, _: Vec<u8>) -> Result<(), UiClosed> {
        Ok(())
    }
    fn event(&self, _: SessionEvent) -> Result<(), UiClosed> {
        Ok(())
    }
}

fn with_token(cfg: &LinkConfig, tok: impl Into<String>) -> LinkConfig {
    let mut cfg = cfg.clone();
    cfg.auth_token = Some(tok.into());
    cfg
}

fn start_controller(cfg: LinkConfig) -> ControllerService {
    ControllerService::start(
        Arc::new(cfg),
        tokio::runtime::Handle::current(),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Identity::generate(),
    )
}

async fn connect_retry(
    svc: &ControllerService,
    code: &str,
    opts: ConnectOptions,
    ui: Arc<dyn SessionUi>,
) -> Result<SessionInfo, Problem> {
    loop {
        match svc
            .connect(code, opts.clone(), ui.clone(), Frontend::Browser)
            .await
        {
            Err(Problem::NotConnected) => tokio::time::sleep(Duration::from_millis(10)).await,
            r => return r,
        }
    }
}

async fn connect_when_ready(
    svc: &ControllerService,
    code: u32,
    ui: Arc<dyn SessionUi>,
) -> Result<SessionInfo, Problem> {
    timeout(
        Duration::from_secs(5),
        connect_retry(svc, &code.to_string(), ConnectOptions::default(), ui),
    )
    .await
    .unwrap()
}

async fn mk_user(broker: &Broker, name: &str) -> (String, String) {
    let user = broker
        .store()
        .admin_create_user(name.into(), "password123".into(), None, None, None)
        .await
        .unwrap();
    let (tok, _) = broker
        .store()
        .create_session(&user.id, "desktop", "Desktop", "127.0.0.1")
        .await
        .unwrap();
    (user.id, tok)
}

async fn bind_dev(
    broker: &Broker,
    user_id: &str,
    hostname: &str,
    os: &str,
    host_key: Option<String>,
) -> (String, crate::store::OwnedDeviceRecord) {
    broker
        .store()
        .bind_device(crate::store::BindDeviceParams {
            user_id: user_id.into(),
            hostname: hostname.into(),
            os: os.into(),
            alias: None,
            host_key,
            machine_id: None,
            prefs: None,
            group_id: None,
            preferred_node_id: None,
            online_device_ids: Default::default(),
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn blocked_video_lane_does_not_block_control_or_audio() {
    use airhand_link::controller::FromHost;
    use airhand_link::lanes::first_stream;
    use airhand_proto::session::{HostMsg, Notice};
    let (_broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let (ctrl_router, _ctrl_router) = Router::start(&ctrl.conn);
    let sid = ask(&mut ctrl, 1, id.code, None).await.unwrap().session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let (mut inbox, _reg) = ctrl_router.register(sid);
    let mut host_control = open_lane(&host.conn, sid, SessionLane::Control)
        .await
        .unwrap();
    let mut video_tx = open_lane(&host.conn, sid, SessionLane::Video(0))
        .await
        .unwrap();
    let stalled = tokio::spawn(async move {
        let chunk = vec![0u8; 1024 * 1024];
        for _ in 0..128 {
            video_tx.write_all(&chunk).await.unwrap();
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !stalled.is_finished(),
        "video must be blocked by the unread lane"
    );
    write_msg(
        &mut host_control,
        &HostMsg::Notice(Some(Notice::NoDisplays)),
    )
    .await
    .unwrap();
    let mut ctrl_control = first_stream(&mut inbox.control, Duration::from_secs(2))
        .await
        .unwrap();
    let mut buf = Vec::new();
    let msg: HostMsg = timeout(
        Duration::from_secs(2),
        read_msg(&mut ctrl_control, airhand_proto::MAX_CONTROL_MSG, &mut buf),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert!(matches!(msg, HostMsg::Notice(Some(Notice::NoDisplays))));
    let d = [&sid.to_le_bytes()[..], &[datagram::AUDIO], b"opus"].concat();
    host.conn.send_datagram(d.into()).unwrap();
    let got = timeout(Duration::from_secs(2), inbox.audio.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&got[datagram::HEADER..], b"opus");
    stalled.abort();
    let _ = stalled.await;

    let (host_router, _host_router) = Router::start(&host.conn);
    let (initiator, init) = initiate(id.code);
    let grant = ask_with(&mut ctrl, 2, id.code, None, init).await.unwrap();
    let msg = next(&mut host).await;
    let (inc, _kick) = incoming(&host, &host_router, id.code, msg);
    let gate = KnownGate(Identity::generate());
    let (io, link) = tokio::join!(
        HostStreams::open(&inc, 2, 16, &gate),
        establish(&ctrl_router, &ctrl.conn, grant.session_id, initiator)
    );
    let ((io, _), mut link) = (io.unwrap(), link.unwrap());
    assert!(
        timeout(Duration::from_millis(10), link.receiver.recv())
            .await
            .is_err()
    );
    io.out.send(&HostMsg::Bye(ByeReason::Kicked)).unwrap();
    io.close(inc.session_id, Ok(())).await.unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(2), link.receiver.recv())
            .await
            .unwrap()
            .unwrap(),
        FromHost::Control(HostMsg::Bye(ByeReason::Kicked))
    ));
}

#[tokio::test]
async fn resume_and_wait_for_the_host() {
    let (broker, cfg) = start().await;
    let ip = limiter_key("127.0.0.1".parse().unwrap());
    let (host, id) = register(&cfg, None).await;
    let code = id.code;
    let other = if code == CODE_MAX { CODE_MIN } else { code + 1 };
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let token = ask(&mut ctrl, 1, code, None).await.unwrap().resume;

    let mut stranger = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    for (req, c, t) in [(1, code, [0; 16]), (2, other, [0; 16]), (3, other, token)] {
        assert_eq!(
            ask(&mut stranger, req, c, Some(t)).await.unwrap_err(),
            ConnectError::Revoked
        );
    }
    assert_eq!(broker.failure_count(ip), 0);
    assert_eq!(waiter_count(&broker), 0);

    host.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 0).await;
    drop(host);

    for _ in 0..FAIL_LIMIT {
        broker.record_failure(ip);
    }
    assert_eq!(
        ask(&mut ctrl, 10, other, None).await.unwrap_err(),
        ConnectError::RateLimited
    );
    for i in 0..5 {
        assert_eq!(
            ask(&mut ctrl, 11 + i, code, Some(token)).await.unwrap_err(),
            ConnectError::Offline
        );
    }
    assert_eq!(broker.failure_count(ip), FAIL_LIMIT);

    let (_host, again) = register(&cfg, Some(id)).await;
    assert_eq!(again.code, code);
    assert!(matches!(next(&mut ctrl).await, ServerMsg::HostOnline { code: c } if c == code));
    assert!(ask(&mut ctrl, 20, code, Some(token)).await.is_ok());
    assert_eq!(
        ask(&mut stranger, 4, other, Some(token)).await.unwrap_err(),
        ConnectError::Revoked
    );

    for i in 0..MAX_WAITING as u32 + 8 {
        let c = CODE_MIN + i;
        if c != code {
            let t = broker.resume_token(c, &[0; 16]);
            assert_eq!(
                ask(&mut stranger, 100 + i, c, Some(t)).await.unwrap_err(),
                ConnectError::Offline
            );
        }
    }
    assert_eq!(waiter_count(&broker), MAX_WAITING);
    stranger.conn.close(VarInt::from_u32(0), b"");
    wait_until("the waiters are forgotten", || waiter_count(&broker) == 0).await;
}

#[tokio::test]
async fn controller_service_waits_for_the_host() {
    let (broker, cfg) = start().await;
    let ip = limiter_key("127.0.0.1".parse().unwrap());
    let (host, id) = register(&cfg, None).await;
    let host_conn = host.conn.clone();
    let host = answer(host, id.code);
    let (online_tx, mut online_rx) = mpsc::unbounded_channel();
    let svc = ControllerService::start(
        Arc::new(cfg.clone()),
        tokio::runtime::Handle::current(),
        Arc::new(|_| {}),
        Arc::new(move |code| {
            let _ = online_tx.send(code);
        }),
        Identity::generate(),
    );
    let code = id.code.to_string();
    let connect = |resume| {
        svc.connect(
            &code,
            ConnectOptions {
                resume,
                ..Default::default()
            },
            Arc::new(NoopUi),
            Frontend::Browser,
        )
    };
    let first = loop {
        match connect(None).await {
            Err(Problem::NotConnected) => tokio::time::sleep(Duration::from_millis(20)).await,
            r => break r,
        }
    };
    let token = Some(first.unwrap().resume);

    host_conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 0).await;
    host.abort();
    for _ in 0..FAIL_LIMIT {
        broker.record_failure(ip);
    }
    assert_eq!(connect(token).await.unwrap_err(), Problem::HostOffline);
    assert_eq!(connect(None).await.unwrap_err(), Problem::RateLimited);

    let (host, _) = register(&cfg, Some(id)).await;
    let _host = answer(host, id.code);
    let code = tokio::time::timeout(Duration::from_secs(5), online_rx.recv())
        .await
        .expect("host_online wasn't called")
        .unwrap();
    assert_eq!(code, id.code);
    assert!(connect(token).await.is_ok());
}

/// 设备操作走正常的加密中转，控制端等待明确的回执而不是把握手成功当作操作成功。
#[tokio::test]
async fn device_action_waits_for_the_host_result() {
    use airhand_proto::handshake::{DeviceAction, SessionMode};
    use airhand_proto::session::{DeviceActionStatus, HostMsg};

    let (broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let (router, _router) = Router::start(&host.conn);
    let gate = KnownGate(Identity::generate());
    let key = secure::hex(gate.0.public());
    let ready = Arc::new(tokio::sync::Notify::new());
    let connected = ready.clone();
    let svc = ControllerService::start(
        Arc::new(cfg),
        tokio::runtime::Handle::current(),
        Arc::new(move |s| {
            if matches!(s, airhand_link::ServerState::Connected) {
                connected.notify_one();
            }
        }),
        Arc::new(|_| {}),
        Identity::generate(),
    );
    timeout(Duration::from_secs(5), ready.notified())
        .await
        .unwrap();
    let code = id.code.to_string();
    let request = svc.device_action(&code, &key, None, DeviceAction::LockScreen);
    let reply = async {
        let msg = next(&mut host).await;
        let (inc, _kick) = incoming(&host, &router, id.code, msg);
        let (mut io, admitted) = HostStreams::open(&inc, 1, 1, &gate).await.unwrap();
        assert_eq!(
            admitted.mode,
            SessionMode::DeviceAction(DeviceAction::LockScreen)
        );
        assert!(io.files.is_none());
        io.incoming.confirmation().await.unwrap();
        io.out
            .send(&HostMsg::DeviceAction(DeviceActionStatus::Unavailable))
            .unwrap();
        io.close(inc.session_id, Ok(())).await.unwrap();
    };
    let (result, ()) = tokio::join!(request, reply);
    assert_eq!(result, Ok(DeviceActionStatus::Unavailable));
    wait_until("one-shot session closed", || broker.stats().sessions == 0).await;
}

#[tokio::test]
async fn unknown_video_codec_does_not_end_the_controller_session() {
    use airhand_link::host::Acks;
    use airhand_proto::media::{self, VideoHeader};
    use airhand_proto::session::Codec;
    struct Ui(mpsc::UnboundedSender<Vec<u8>>);
    struct AckTx(mpsc::UnboundedSender<(u32, u64)>);
    impl Acks for AckTx {
        fn ack(&self, _stream: u8, seq: u32, arrived: u64) {
            let _ = self.0.send((seq, arrived));
        }
    }
    impl SessionUi for Ui {
        fn packet(&self, p: Vec<u8>) -> Result<(), UiClosed> {
            self.0.send(p).map_err(|_| UiClosed)
        }
        fn event(&self, _: SessionEvent) -> Result<(), UiClosed> {
            Ok(())
        }
    }
    let (_broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let host_task = tokio::spawn(async move {
        let (router, _router) = Router::start(&host.conn);
        let msg = next(&mut host).await;
        let (inc, _kick) = incoming(&host, &router, id.code, msg);
        let session_id = inc.session_id;
        let gate = KnownGate(Identity::generate());
        let (io, _) = HostStreams::open(&inc, 2, 16, &gate).await.unwrap();
        let (ack_tx, mut acks) = mpsc::unbounded_channel();
        io.incoming.set_acks(Arc::new(AckTx(ack_tx)));
        for seq in [1, 2] {
            let mut header = VideoHeader {
                seq,
                stream: 0,
                key: true,
                codec: Codec::H264,
                width: 8,
                height: 8,
                capture_us: 0,
                reference: None,
            }
            .encode();
            if seq == 1 {
                header[2] = 99;
            }
            io.video[0]
                .send(media::frame(&header, &[&[1]]).into())
                .await
                .unwrap();
        }
        loop {
            let (seq, arrived) = timeout(Duration::from_secs(5), acks.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(arrived > 0);
            if seq == 2 {
                break;
            }
        }
        io.close(session_id, Ok(())).await.unwrap();
    });
    let (packets, mut received) = mpsc::unbounded_channel();
    let svc = start_controller(cfg);
    let session = connect_when_ready(&svc, id.code, Arc::new(Ui(packets)))
        .await
        .unwrap();
    for seq in [1, 2] {
        let packet = timeout(Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
        let h = VideoHeader::decode_any(&packet).unwrap();
        assert_eq!(h.seq, seq);
        assert_eq!(
            h.codec,
            if seq == 1 {
                Codec::Unknown(99)
            } else {
                Codec::H264
            }
        );
        svc.ack(session.sid, 0, seq).unwrap();
    }
    host_task.await.unwrap();
}

#[tokio::test]
async fn two_video_streams_travel_through_the_relay() {
    use airhand_link::host::Acks;
    use airhand_proto::media::{self, VideoHeader};
    use airhand_proto::session::Codec;
    struct Ui(mpsc::UnboundedSender<Vec<u8>>);
    struct AckTx(mpsc::UnboundedSender<(u8, u32)>);
    impl Acks for AckTx {
        fn ack(&self, stream: u8, seq: u32, _arrived: u64) {
            let _ = self.0.send((stream, seq));
        }
    }
    impl SessionUi for Ui {
        fn packet(&self, p: Vec<u8>) -> Result<(), UiClosed> {
            self.0.send(p).map_err(|_| UiClosed)
        }
        fn event(&self, _: SessionEvent) -> Result<(), UiClosed> {
            Ok(())
        }
    }
    let (_broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let host_task = tokio::spawn(async move {
        let (router, _router) = Router::start(&host.conn);
        let msg = next(&mut host).await;
        let (inc, _kick) = incoming(&host, &router, id.code, msg);
        let session_id = inc.session_id;
        let gate = KnownGate(Identity::generate());
        let (io, _) = HostStreams::open(&inc, 2, 16, &gate).await.unwrap();
        let (ack_tx, mut acks) = mpsc::unbounded_channel();
        io.incoming.set_acks(Arc::new(AckTx(ack_tx)));
        for seq in 1..=3u32 {
            for stream in [1u8, 0] {
                let header = VideoHeader {
                    seq,
                    stream,
                    key: seq == 1,
                    codec: Codec::H264,
                    width: 8 << stream,
                    height: 8,
                    capture_us: 0,
                    reference: (seq > 1).then(|| seq - 1),
                }
                .encode();
                io.video[stream as usize]
                    .send(media::frame(&header, &[&[stream; 100]]).into())
                    .await
                    .unwrap();
            }
        }
        let mut last = [0u32; 2];
        while last != [3, 3] {
            let (stream, seq) = timeout(Duration::from_secs(5), acks.recv())
                .await
                .unwrap()
                .unwrap();
            last[stream as usize] = last[stream as usize].max(seq);
        }
        io.close(session_id, Ok(())).await.unwrap();
    });
    let (packets, mut received) = mpsc::unbounded_channel();
    let svc = start_controller(cfg);
    let session = connect_when_ready(&svc, id.code, Arc::new(Ui(packets)))
        .await
        .unwrap();
    let mut got: [Vec<u32>; 2] = Default::default();
    while got[0].len() + got[1].len() < 6 {
        let packet = timeout(Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
        let h = VideoHeader::decode(&packet).unwrap();
        assert_eq!(h.width, 8 << h.stream);
        assert_eq!(media::payload(&packet).unwrap()[0], h.stream);
        got[h.stream as usize].push(h.seq);
        svc.ack(session.sid, h.stream, h.seq).unwrap();
    }
    assert_eq!(got, [vec![1, 2, 3], vec![1, 2, 3]]);
    host_task.await.unwrap();
}

fn temp_db() -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/test-tmp")
        .join(format!("broker-{:016x}", rand::random::<u64>()));
    let file = dir.join("airhand.db");
    (dir, file)
}

#[tokio::test]
async fn resume_survives_a_server_restart() {
    let (dir, file) = temp_db();
    let (old, cfg) = start_with(Some(file.clone())).await;
    let (host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let token = ask(&mut ctrl, 1, id.code, None).await.unwrap().resume;
    old.flush_bindings().await;
    drop((host, ctrl, old));

    let (_new, cfg) = start_with(Some(file)).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    assert_eq!(
        ask(&mut ctrl, 1, id.code, Some(token)).await.unwrap_err(),
        ConnectError::Offline
    );
    let (_host, again) = register(&cfg, Some(id)).await;
    assert_eq!(again, id);
    assert!(matches!(next(&mut ctrl).await, ServerMsg::HostOnline { code } if code == id.code));
    assert!(ask(&mut ctrl, 2, id.code, Some(token)).await.is_ok());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn registration_does_not_reveal_whether_a_code_is_taken() {
    let (broker, cfg) = start().await;
    let (_victim, v) = register(&cfg, None).await;
    let free = if v.code == CODE_MAX {
        CODE_MIN
    } else {
        v.code + 1
    };
    assert!(!broker.hosts.lock().contains_key(&free));
    for code in [v.code, free] {
        let (_s, got) = register(
            &cfg,
            Some(Reclaim {
                code,
                secret: [0xAB; 16],
            }),
        )
        .await;
        assert_ne!(got.code, code);
    }
    let (host, own) = register(&cfg, None).await;
    host.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || {
        !broker.hosts.lock().contains_key(&own.code)
    })
    .await;
    broker.reserved.lock().clear();
    let (_host, again) = register(&cfg, Some(own)).await;
    assert_eq!(again, own);
}

#[tokio::test]
async fn session_lane_limits_reject_oversized_control_and_wrong_lanes() {
    use airhand_proto::framing;
    use airhand_proto::session::{ControllerMsg, InputEvent};
    for wrong_lane in [false, true] {
        let (_broker, cfg) = start().await;
        let (mut host, id) = register(&cfg, None).await;
        let (host_router, _host_router) = Router::start(&host.conn);
        let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
        let (ctrl_router, _ctrl_router) = Router::start(&ctrl.conn);
        let (initiator, init) = initiate(id.code);
        let grant = ask_with(&mut ctrl, 1, id.code, None, init).await.unwrap();
        let msg = next(&mut host).await;
        let (inc, _kick) = incoming(&host, &host_router, id.code, msg);
        let gate = KnownGate(Identity::generate());
        let (host_io, link) = tokio::join!(
            HostStreams::open(&inc, 2, 16, &gate),
            establish(&ctrl_router, &ctrl.conn, grant.session_id, initiator)
        );
        let ((mut host_io, _), mut link) = (host_io.unwrap(), link.unwrap());
        let text = "x".repeat(100_000);
        let mut frame = framing::encode(&ControllerMsg::Clipboard { text: text.clone() });
        link.bulk.1.seal_frame(&mut frame).unwrap();
        link.bulk.0.write_all(&frame).await.unwrap();
        let req = timeout(Duration::from_secs(5), host_io.incoming.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(req, Request::Clipboard(ref t) if *t == text));
        if wrong_lane {
            let keyframe = ControllerMsg::RequestKeyframe {
                after: 1,
                stream: 0,
            };
            assert_eq!(keyframe.lane(), SessionLane::Control);
            let mut frame = framing::encode(&keyframe);
            link.bulk.1.seal_frame(&mut frame).unwrap();
            link.bulk.0.write_all(&frame).await.unwrap();
        } else {
            let mut frame = framing::encode(&ControllerMsg::Input {
                t: 0,
                events: vec![InputEvent::Text { text }],
            });
            link.control.1.seal_frame(&mut frame).unwrap();
            link.control.0.write_all(&frame).await.unwrap();
        }
        assert!(
            timeout(Duration::from_secs(5), host_io.incoming.recv())
                .await
                .unwrap()
                .is_none()
        );
        assert!(host_io.close(inc.session_id, Ok(())).await.is_err());
    }
}

#[tokio::test]
async fn rekey_voids_tokens_and_keeps_the_code() {
    let (dir, file) = temp_db();
    let (broker, cfg) = start_with(Some(file.clone())).await;
    let (mut host, id) = register_with(&cfg, None, true).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let old_token = ask(&mut ctrl, 1, id.code, None).await.unwrap().resume;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));

    write_msg(&mut host.send, &ClientMsg::Rekey { secret: id.secret })
        .await
        .unwrap();
    let ServerMsg::Rekeyed { secret } = next(&mut host).await else {
        panic!("expected Rekeyed");
    };
    assert_ne!(secret, id.secret);
    assert_eq!(
        ask(&mut ctrl, 2, id.code, Some(old_token))
            .await
            .unwrap_err(),
        ConnectError::Revoked
    );
    let fresh = ask(&mut ctrl, 3, id.code, None).await.unwrap().resume;
    assert_ne!(fresh, old_token);
    assert!(ask(&mut ctrl, 4, id.code, Some(fresh)).await.is_ok());

    host.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 0).await;
    broker.flush_bindings().await;
    drop((host, ctrl, broker));
    let (broker, cfg) = start_with(Some(file)).await;
    let (h1, again) = register_with(&cfg, Some(id), true).await;
    assert_eq!(again.code, id.code);
    assert!(again.secret != id.secret && again.secret != secret);
    h1.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 0).await;
    let (h2, back) = register_with(&cfg, Some(again), true).await;
    assert_eq!(back, again);
    h2.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 0).await;
    broker.reserved.lock().clear();
    let (_h3, stolen) = register_with(&cfg, Some(id), true).await;
    assert_ne!(stolen.code, id.code);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn repeated_rekey_preserves_the_last_confirmed_secret() {
    let (dir, file) = temp_db();
    let (broker, cfg) = start_with(Some(file.clone())).await;
    let (mut host, saved) = register_with(&cfg, None, true).await;
    let request = ClientMsg::Rekey {
        secret: saved.secret,
    };
    write_msg(&mut host.send, &request).await.unwrap();
    write_msg(&mut host.send, &request).await.unwrap();
    let ServerMsg::Rekeyed { secret: first } = next(&mut host).await else {
        panic!()
    };
    let ServerMsg::Rekeyed { secret: duplicate } = next(&mut host).await else {
        panic!()
    };
    assert_eq!(first, duplicate);
    assert_eq!(
        broker.bindings.lock().check(saved.code, &saved.secret),
        crate::codes::Owner::Previous
    );
    host.conn.close(VarInt::from_u32(0), b"replies not saved");
    wait_until("the host disconnected", || broker.stats().hosts == 0).await;
    broker.flush_bindings().await;
    let (restarted, cfg) = start_with(Some(file)).await;
    let (mut host, recovered) = register_full(&cfg, Some(saved), true, true).await;
    assert_eq!(recovered.code, saved.code);
    assert_ne!(recovered.secret, saved.secret);
    write_msg(
        &mut host.send,
        &ClientMsg::Rekey {
            secret: recovered.secret,
        },
    )
    .await
    .unwrap();
    let ServerMsg::Rekeyed { secret: next } = next(&mut host).await else {
        panic!()
    };
    assert_ne!(next, recovered.secret);
    assert_eq!(
        restarted
            .bindings
            .lock()
            .check(saved.code, &recovered.secret),
        crate::codes::Owner::Previous
    );
    assert_eq!(
        restarted.bindings.lock().check(saved.code, &saved.secret),
        crate::codes::Owner::Other
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn host_service_rekeys_on_kick_all() {
    use airhand_link::host::{HostCmd, HostEvents};
    struct Events(mpsc::UnboundedSender<(Reclaim, bool)>);
    impl HostEvents for Events {
        fn server(&self, _: airhand_link::ServerState) {}
        async fn registered(&self, code: Reclaim, changed: bool) {
            let _ = self.0.send((code, changed));
        }
        async fn released(&self) {}
        fn ended(&self, _: u64) {}
        fn offline(&self) {}
    }
    let (_broker, cfg) = start().await;
    let (tx, mut saved) = mpsc::unbounded_channel();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(airhand_link::host::run(
        Arc::new(cfg.clone()),
        true,
        None,
        Arc::new(Events(tx)),
        |_inc| async {},
        cmd_rx,
    ));
    let next_saved = async |saved: &mut mpsc::UnboundedReceiver<(Reclaim, bool)>| {
        timeout(Duration::from_secs(5), saved.recv())
            .await
            .expect("the host didn't save its code")
            .unwrap()
    };
    let (first, changed) = next_saved(&mut saved).await;
    assert!(changed);
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let token = ask(&mut ctrl, 1, first.code, None).await.unwrap().resume;

    cmd_tx.send(HostCmd::KickAll).unwrap();
    let (second, changed) = next_saved(&mut saved).await;
    assert!(changed);
    assert_eq!(second.code, first.code);
    assert_ne!(second.secret, first.secret);
    assert_eq!(
        ask(&mut ctrl, 2, first.code, Some(token))
            .await
            .unwrap_err(),
        ConnectError::Revoked
    );
    task.abort();
}

#[tokio::test]
async fn host_service_retries_an_unanswered_rekey() {
    use airhand_link::host::{HostCmd, HostEvents};
    struct Events;
    impl HostEvents for Events {
        fn server(&self, _: airhand_link::ServerState) {}
        async fn registered(&self, _: Reclaim, _: bool) {}
        async fn released(&self) {}
        fn ended(&self, _: u64) {}
        fn offline(&self) {}
    }
    let (endpoint, _) = test_endpoint();
    let cfg = LinkConfig::new(endpoint.local_addr().unwrap().to_string(), "", "t", "t").unwrap();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(airhand_link::host::run(
        Arc::new(cfg),
        false,
        None,
        Arc::new(Events),
        |_inc| async {},
        cmd_rx,
    ));
    let mut buf = Vec::new();
    let mut accept = async || {
        let incoming = timeout(Duration::from_secs(10), endpoint.accept())
            .await
            .expect("the host didn't (re)connect")
            .unwrap();
        let conn = incoming.await.unwrap();
        let (mut send, mut recv) = conn.accept_bi().await.unwrap();
        assert!(
            read_frame(&mut recv, MAX_SIGNAL_MSG, &mut buf)
                .await
                .unwrap()
        );
        let hello: ClientHello = airhand_proto::framing::decode_known(&buf).unwrap();
        assert_eq!(hello.role, Role::Host);
        assert_eq!(hello.version, SIGNAL_VERSION);
        write_msg(&mut send, &ServerHello::new(None)).await.unwrap();
        let reg: ClientMsg = read_msg(&mut recv, MAX_SIGNAL_MSG, &mut buf)
            .await
            .unwrap()
            .unwrap();
        (conn, send, recv, reg)
    };
    let (conn, mut send, mut recv, reg) = accept().await;
    assert!(
        matches!(
            reg,
            ClientMsg::Register {
                reclaim: None,
                rekey: false,
                ..
            }
        ),
        "{reg:?}"
    );
    let id = Reclaim {
        code: 123_456,
        secret: [7; 16],
    };
    write_msg(
        &mut send,
        &ServerMsg::Registered {
            code: id.code,
            secret: id.secret,
        },
    )
    .await
    .unwrap();
    cmd_tx.send(HostCmd::KickAll).unwrap();
    cmd_tx.send(HostCmd::KickAll).unwrap();
    let (requests, mut received) = mpsc::channel(4);
    let reader = tokio::spawn(async move {
        let mut b = Vec::new();
        while let Ok(Some(m)) = read_msg::<_, ClientMsg>(&mut recv, MAX_SIGNAL_MSG, &mut b).await {
            if requests.send(m).await.is_err() {
                break;
            }
        }
    });
    let rekey = received.recv().await.unwrap();
    assert!(matches!(rekey, ClientMsg::Rekey { secret: s } if s == id.secret));
    assert!(
        timeout(Duration::from_millis(100), received.recv())
            .await
            .is_err(),
        "only one rekey may be outstanding"
    );
    write_msg(&mut send, &ServerMsg::Rekeyed { secret: [8; 16] })
        .await
        .unwrap();
    let rekey = timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(rekey, ClientMsg::Rekey { secret: s } if s == [8; 16]));
    conn.close(VarInt::from_u32(0), b"gone");
    let (_conn, _send, _recv, reg) = accept().await;
    assert!(
        matches!(reg, ClientMsg::Register { reclaim: Some(r), keep: false, rekey: true, .. } if r == (Reclaim { code: id.code, secret: [8; 16] })),
        "{reg:?}"
    );
    reader.abort();
    task.abort();
}

#[tokio::test]
async fn rekey_on_register_survives_a_lost_answer_and_a_restart() {
    let (dir, file) = temp_db();
    let (old, cfg) = start_with(Some(file.clone())).await;
    let (host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let token = ask(&mut ctrl, 1, id.code, None).await.unwrap().resume;
    old.flush_bindings().await;
    drop((host, ctrl, old));

    let (broker, cfg) = start_with(Some(file)).await;
    let (h1, again) = register_full(&cfg, Some(id), false, true).await;
    assert_eq!(again.code, id.code);
    assert_ne!(again.secret, id.secret);
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    assert_eq!(
        ask(&mut ctrl, 1, id.code, Some(token)).await.unwrap_err(),
        ConnectError::Revoked
    );
    h1.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 0).await;
    let (_h2, third) = register(&cfg, Some(id)).await;
    assert_eq!(third.code, id.code);
    assert!(third.secret != id.secret && third.secret != again.secret);
    assert_eq!(
        ask(&mut ctrl, 2, id.code, Some(token)).await.unwrap_err(),
        ConnectError::Revoked
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn stale_tokens_are_revoked_and_never_count_as_guesses() {
    let (broker, cfg) = start().await;
    let ip = limiter_key("127.0.0.1".parse().unwrap());
    let (mut host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let stale = ask(&mut ctrl, 1, id.code, None).await.unwrap().resume;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    write_msg(&mut host.send, &ClientMsg::Rekey { secret: id.secret })
        .await
        .unwrap();
    let ServerMsg::Rekeyed { secret } = next(&mut host).await else {
        panic!("expected Rekeyed");
    };
    assert_eq!(
        ask(&mut ctrl, 2, id.code, Some(stale)).await.unwrap_err(),
        ConnectError::Revoked
    );
    host.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 0).await;
    drop(host);
    assert_eq!(
        ask(&mut ctrl, 3, id.code, Some(stale)).await.unwrap_err(),
        ConnectError::Offline
    );
    assert_eq!(broker.failure_count(ip), 0);
    let (_host, _) = register(
        &cfg,
        Some(Reclaim {
            code: id.code,
            secret,
        }),
    )
    .await;
    assert!(matches!(next(&mut ctrl).await, ServerMsg::HostOnline { code } if code == id.code));
    assert_eq!(
        ask(&mut ctrl, 4, id.code, Some(stale)).await.unwrap_err(),
        ConnectError::Revoked
    );
    assert!(ask(&mut ctrl, 5, id.code, None).await.is_ok());
    assert_eq!(broker.failure_count(ip), 0);
}

#[tokio::test]
async fn a_host_that_isnt_ready_is_answered_like_an_unknown_code() {
    let (broker, cfg) = start().await;
    let ip = limiter_key("127.0.0.1".parse().unwrap());
    let (_host, id) = register(&cfg, None).await;
    broker.hosts.lock().get_mut(&id.code).unwrap().ready = false;
    let unknown = (CODE_MIN..=CODE_MAX)
        .find(|c| !broker.hosts.lock().contains_key(c))
        .unwrap();
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    for (req, code) in [(1, id.code), (2, unknown)] {
        let t = Instant::now();
        assert_eq!(
            ask(&mut ctrl, req, code, None).await.unwrap_err(),
            ConnectError::NotFound
        );
        assert!(t.elapsed() >= Duration::from_millis(400), "{code}");
    }
    assert_eq!(broker.failure_count(ip), 2);
}

#[tokio::test]
async fn unknown_lanes_and_duplicate_persistent_streams_are_rejected() {
    use airhand_proto::SessionHeader;
    let (broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let sid = ask(&mut ctrl, 1, id.code, None).await.unwrap().session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let lane = async |conn: &quinn::Connection, lane: SessionLane| {
        let mut send = conn.open_uni().await.unwrap();
        send.write_all(&SessionHeader::new(sid, lane).encode())
            .await
            .unwrap();
        send
    };
    let accept = async |conn: &quinn::Connection| {
        let mut recv = timeout(Duration::from_secs(2), conn.accept_uni())
            .await
            .unwrap()
            .unwrap();
        let mut hdr = [0u8; SessionHeader::LEN];
        recv.read_exact(&mut hdr).await.unwrap();
        (SessionHeader::decode(&hdr).unwrap(), recv)
    };
    let mut unknown = host.conn.open_uni().await.unwrap();
    let mut header = SessionHeader::new(sid, SessionLane::Bulk).encode();
    header[SessionHeader::LEN - 1] = u8::MAX;
    unknown.write_all(&header).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), unknown.stopped())
            .await
            .unwrap()
            .unwrap(),
        Some(VarInt::from_u32(1))
    );
    let mut bulk = lane(&host.conn, SessionLane::Bulk).await;
    bulk.write_all(b"bulk message").await.unwrap();
    let (h, mut bulk_recv) = accept(&ctrl.conn).await;
    assert_eq!(h, SessionHeader::new(sid, SessionLane::Bulk));
    let mut buf = [0u8; 12];
    timeout(Duration::from_secs(2), bulk_recv.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"bulk message");
    let hc = lane(&host.conn, SessionLane::Control).await;
    let mut cc = lane(&ctrl.conn, SessionLane::Control).await;
    cc.write_all(b"ping").await.unwrap();
    let (h, mut hcr) = accept(&host.conn).await;
    assert_eq!(h.lane, SessionLane::Control);
    let mut b4 = [0u8; 4];
    timeout(Duration::from_secs(2), hcr.read_exact(&mut b4))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&b4, b"ping");
    let (_, _ccr) = accept(&ctrl.conn).await;
    let dup = lane(&host.conn, SessionLane::Bulk).await;
    assert_eq!(
        timeout(Duration::from_secs(2), dup.stopped())
            .await
            .unwrap()
            .unwrap(),
        Some(VarInt::from_u32(1))
    );
    assert!(broker.sessions.lock().contains_key(&sid));
    drop(hc);
    wait_until("the session is gone", || {
        !broker.sessions.lock().contains_key(&sid)
    })
    .await;
    assert!(
        timeout(Duration::from_secs(2), bulk_recv.read(&mut buf))
            .await
            .unwrap()
            .is_err()
    );
    drop(cc);
}

#[tokio::test]
async fn frame_streams_are_relayed_one_frame_each() {
    use airhand_proto::{MAX_FRAME_STREAMS, SessionHeader};
    let (broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let sid = ask(&mut ctrl, 1, id.code, None).await.unwrap().session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let frame = async |lane: SessionLane, body: &[u8]| {
        let mut send = open_lane(&host.conn, sid, lane).await.unwrap();
        send.write_all(body).await.unwrap();
        send
    };
    let accept = async || {
        let mut recv = timeout(Duration::from_secs(2), ctrl.conn.accept_uni())
            .await
            .unwrap()
            .unwrap();
        let mut hdr = [0u8; SessionHeader::LEN];
        recv.read_exact(&mut hdr).await.unwrap();
        (SessionHeader::decode(&hdr).unwrap(), recv)
    };
    for body in [&b"first"[..], b"second"] {
        let mut s = frame(SessionLane::Video(0), body).await;
        s.finish().unwrap();
        let (h, mut r) = accept().await;
        assert_eq!(h, SessionHeader::new(sid, SessionLane::Video(0)));
        let got = timeout(Duration::from_secs(2), r.read_to_end(64))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got, body);
    }
    let mut abandoned = frame(SessionLane::Video(0), b"stale").await;
    let (_, mut r) = accept().await;
    let mut b = [0u8; 5];
    timeout(Duration::from_secs(2), r.read_exact(&mut b))
        .await
        .unwrap()
        .unwrap();
    abandoned.reset(VarInt::from_u32(0)).unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(2), r.read_to_end(64))
            .await
            .unwrap(),
        Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(_)))
    ));
    wait_until("the finished frame streams are gone", || {
        broker.host_frame_streams(sid) == 0
    })
    .await;
    let mut open = Vec::new();
    for _ in 0..MAX_FRAME_STREAMS {
        open.push(frame(SessionLane::Video(0), b"x").await);
    }
    wait_until("all frame streams are relayed", || {
        broker.host_frame_streams(sid) == MAX_FRAME_STREAMS
    })
    .await;
    let over = frame(SessionLane::Video(0), b"x").await;
    assert!(
        timeout(Duration::from_secs(2), over.stopped())
            .await
            .unwrap()
            .is_ok()
    );
    let mut done = open.pop().unwrap();
    done.finish().unwrap();
    wait_until("a frame stream finished", || {
        broker.host_frame_streams(sid) < MAX_FRAME_STREAMS
    })
    .await;
    assert!(broker.sessions.lock().contains_key(&sid));
    drop(open);
}

#[tokio::test]
async fn file_streams_are_limited_by_the_relay() {
    use airhand_proto::SessionHeader;
    use airhand_proto::files::{reset, wire_size};
    const LIMIT: u64 = 1000;
    let (broker, cfg) = start_cfg(Config {
        file_limit: Some(LIMIT),
        ..test_config(None)
    })
    .await;
    let (mut host, id) = register(&cfg, None).await;
    assert_eq!(host.file_limit, Some(LIMIT));
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    assert_eq!(ctrl.file_limit, Some(LIMIT));
    let sid = ask(&mut ctrl, 1, id.code, None).await.unwrap().session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let open = async |header: SessionHeader| {
        let mut send = host.conn.open_uni().await.unwrap();
        send.write_all(&header.encode()).await.unwrap();
        send
    };
    let accept = async || {
        let mut recv = timeout(Duration::from_secs(2), ctrl.conn.accept_uni())
            .await
            .unwrap()
            .unwrap();
        let mut hdr = [0u8; SessionHeader::LEN];
        recv.read_exact(&mut hdr).await.unwrap();
        (SessionHeader::decode(&hdr).unwrap(), recv)
    };
    let file = SessionHeader::new(sid, SessionLane::File);
    let body = vec![7u8; wire_size(LIMIT) as usize];
    let mut s = open(file).await;
    s.write_all(&body).await.unwrap();
    s.finish().unwrap();
    let (h, mut r) = accept().await;
    assert_eq!(h, file);
    let got = timeout(Duration::from_secs(2), r.read_to_end(1 << 20))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got, body);
    wait_until("the relayed bytes are counted", || {
        broker.session_file_bytes(sid) == body.len() as u64
    })
    .await;
    let mut s = open(file).await;
    let (_, mut r) = accept_after(&mut s, &body, &accept).await;
    let _ = s.write_all(&[1]).await;
    let read = timeout(Duration::from_secs(2), r.read_to_end(1 << 20))
        .await
        .unwrap();
    assert!(
        matches!(read, Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(c))) if c == VarInt::from_u32(reset::RELAY_LIMIT)),
        "{read:?}"
    );
    let stopped = timeout(Duration::from_secs(2), s.stopped()).await.unwrap();
    assert_eq!(stopped.unwrap(), Some(VarInt::from_u32(reset::RELAY_LIMIT)));
    let mut s = open(file).await;
    let (_, mut r) = accept_after(&mut s, b"part", &accept).await;
    r.stop(VarInt::from_u32(reset::CANCELLED)).unwrap();
    let stopped = timeout(Duration::from_secs(2), s.stopped()).await.unwrap();
    assert_eq!(stopped.unwrap(), Some(VarInt::from_u32(reset::CANCELLED)));
    assert!(broker.sessions.lock().contains_key(&sid));

    let (_broker, cfg) = start_cfg(Config {
        file_limit: Some(0),
        ..test_config(None)
    })
    .await;
    let (mut host, id) = register(&cfg, None).await;
    assert_eq!(host.file_limit, Some(0));
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let sid = ask(&mut ctrl, 1, id.code, None).await.unwrap().session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let mut s = host.conn.open_uni().await.unwrap();
    s.write_all(&SessionHeader::new(sid, SessionLane::File).encode())
        .await
        .unwrap();
    let stopped = timeout(Duration::from_secs(2), s.stopped()).await.unwrap();
    assert_eq!(stopped.unwrap(), Some(VarInt::from_u32(reset::RELAY_LIMIT)));
}

async fn accept_after<F, Fut>(
    s: &mut quinn::SendStream,
    body: &[u8],
    accept: &F,
) -> (airhand_proto::SessionHeader, quinn::RecvStream)
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = (airhand_proto::SessionHeader, quinn::RecvStream)>,
{
    s.write_all(body).await.unwrap();
    let (h, mut r) = accept().await;
    let mut got = vec![0u8; body.len()];
    timeout(Duration::from_secs(2), r.read_exact(&mut got))
        .await
        .unwrap()
        .unwrap();
    (h, r)
}

#[tokio::test]
async fn datagrams_are_relayed_between_the_two_ends_of_a_session() {
    let (broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let sid = ask(&mut ctrl, 1, id.code, None).await.unwrap().session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let dgram = |sid: u64, body: &[u8]| {
        [&sid.to_le_bytes()[..], &[datagram::AUDIO], body]
            .concat()
            .into()
    };
    let recv = async |conn: &quinn::Connection| {
        let d = timeout(Duration::from_secs(2), conn.read_datagram())
            .await
            .expect("no datagram")
            .unwrap();
        assert_eq!(datagram::session(&d), Some(sid));
        d[datagram::HEADER..].to_vec()
    };
    host.conn.send_datagram(dgram(sid, b"hello")).unwrap();
    assert_eq!(recv(&ctrl.conn).await, b"hello");
    ctrl.conn.send_datagram(dgram(sid, b"back")).unwrap();
    assert_eq!(recv(&host.conn).await, b"back");
    let other = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    other.conn.send_datagram(dgram(sid, b"intruder")).unwrap();
    host.conn.send_datagram(dgram(sid ^ 1, b"lost")).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    ctrl.conn.send_datagram(dgram(sid, b"back again")).unwrap();
    host.conn.send_datagram(dgram(sid, b"again")).unwrap();
    assert_eq!(recv(&host.conn).await, b"back again");
    assert_eq!(recv(&ctrl.conn).await, b"again");
    let control = open_lane(&host.conn, sid, SessionLane::Control)
        .await
        .unwrap();
    drop(control);
    wait_until("the session is gone", || {
        !broker.sessions.lock().contains_key(&sid)
    })
    .await;
    host.conn.send_datagram(dgram(sid, b"late")).unwrap();
    ctrl.conn.send_datagram(dgram(sid, b"late")).unwrap();
    for conn in [&host.conn, &ctrl.conn] {
        let late = timeout(Duration::from_millis(300), conn.read_datagram()).await;
        assert!(late.is_err(), "relayed a datagram after the session ended");
    }
}

#[tokio::test]
async fn controller_service_gets_audio_over_datagrams() {
    use airhand_proto::media::{self, AudioHeader, Kind};
    struct Ui(mpsc::UnboundedSender<Vec<u8>>);
    impl SessionUi for Ui {
        fn packet(&self, p: Vec<u8>) -> Result<(), UiClosed> {
            if Kind::of(&p) == Some(Kind::Audio) {
                let _ = self.0.send(p);
            }
            Ok(())
        }
        fn event(&self, _: SessionEvent) -> Result<(), UiClosed> {
            Ok(())
        }
    }
    let (broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let svc = start_controller(cfg.clone());
    let (tx, mut audio) = mpsc::unbounded_channel();
    let ui = Arc::new(Ui(tx));
    let code = id.code.to_string();
    let connecting = connect_retry(
        &svc,
        &code,
        ConnectOptions {
            settings: QualitySettings {
                fps: 50,
                ..QualitySettings::default()
            },
            audio: true,
            ..ConnectOptions::default()
        },
        ui.clone(),
    );
    let gate = KnownGate(Identity::generate());
    let (router, _router) = Router::start(&host.conn);
    let accepting = async {
        let msg = next(&mut host).await;
        let (inc, kick) = incoming(&host, &router, id.code, msg);
        let (s, admitted) = HostStreams::open(&inc, 2, 16, &gate).await.unwrap();
        (inc.session_id, s, admitted, kick)
    };
    let (info, (sid, session, admitted, _kick)) = tokio::join!(connecting, accepting);
    let info = info.unwrap();
    assert_eq!(info.safety, admitted.safety);
    assert_eq!((admitted.settings.fps, admitted.audio), (50, true));
    assert_eq!(info.host_key, airhand_link::secure::hex(gate.0.public()));
    assert!(broker.sessions.lock().contains_key(&sid));
    for seq in 1..=5u32 {
        let h = AudioHeader {
            seq,
            start: seq == 1,
            capture_us: seq as u64,
        };
        let packet = media::frame(&h.encode(), &[&[seq as u8; 200]]);
        session.audio.send(packet.into()).await.unwrap();
    }
    let mut got = Vec::new();
    while got.len() < 5 {
        let p = timeout(Duration::from_secs(5), audio.recv())
            .await
            .expect("no audio")
            .unwrap();
        assert_eq!(p.len(), media::HEADER_LEN + 200);
        got.push(AudioHeader::decode(&p).unwrap().seq);
    }
    assert_eq!(got, [1, 2, 3, 4, 5]);
    assert!(host.conn.stats().frame_tx.datagram >= 5);
    drop(session);
}

#[tokio::test]
async fn clipboard_files_cross_the_relay_both_ways() {
    use airhand_link::controller::Command;
    use airhand_link::files::{LocalFs, RemoteFile};
    use airhand_proto::files::{FileError, FileKind};
    use airhand_proto::session::InputEvent;
    struct Ui(mpsc::UnboundedSender<SessionEvent>);
    impl SessionUi for Ui {
        fn packet(&self, _: Vec<u8>) -> Result<(), UiClosed> {
            Ok(())
        }
        fn event(&self, e: SessionEvent) -> Result<(), UiClosed> {
            let _ = self.0.send(e);
            Ok(())
        }
    }
    async fn read_all(f: &mut RemoteFile) -> Result<Vec<u8>, FileError> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 65536];
        loop {
            let n = timeout(Duration::from_secs(10), f.read(&mut buf))
                .await
                .expect("reading timed out")?;
            if n == 0 {
                return Ok(out);
            }
            out.extend_from_slice(&buf[..n]);
        }
    }
    let dir = std::env::temp_dir().join(format!(
        "airhand-relay-files-{}-{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    std::fs::create_dir_all(dir.join("folder").join("sub")).unwrap();
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("folder").join("sub").join("big.bin"), &big).unwrap();
    std::fs::write(dir.join("folder").join("a.txt"), b"from the host").unwrap();
    std::fs::write(dir.join("note.txt"), b"from the controller").unwrap();

    let (_broker, cfg) = start_cfg(Config {
        file_limit: Some(400_000),
        ..test_config(None)
    })
    .await;
    let (mut host, id) = register(&cfg, None).await;
    let svc = start_controller(cfg.clone());
    let (tx, mut events) = mpsc::unbounded_channel();
    let ui = Arc::new(Ui(tx));
    let code = id.code.to_string();
    let connecting = connect_retry(&svc, &code, ConnectOptions::default(), ui.clone());
    let gate = KnownGate(Identity::generate());
    let (router, _router) = Router::start(&host.conn);
    let accepting = async {
        let msg = next(&mut host).await;
        let (inc, kick) = incoming(&host, &router, id.code, msg);
        let (s, _) = HostStreams::open(&inc, 2, 16, &gate).await.unwrap();
        (s, kick)
    };
    let (info, (mut session, _kick)) = tokio::join!(connecting, accepting);
    let sid = info.unwrap().sid;
    let host_files = session
        .files
        .clone()
        .expect("both ends support clipboard files");
    let next_event = async |events: &mut mpsc::UnboundedReceiver<SessionEvent>,
                            f: &dyn Fn(&SessionEvent) -> bool| {
        loop {
            let e = timeout(Duration::from_secs(5), events.recv())
                .await
                .expect("no event")
                .unwrap();
            if f(&e) {
                return e;
            }
        }
    };

    host_files.offer(Arc::new(LocalFs::new(&[dir.join("folder")])));
    let SessionEvent::ClipboardFiles { clip, items } = next_event(&mut events, &|e| {
        matches!(e, SessionEvent::ClipboardFiles { .. })
    })
    .await
    else {
        unreachable!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].name(), items[0].kind), ("folder", FileKind::Dir));
    let offer = svc.remote_files(sid, clip).unwrap();
    let tree = offer.list(&["folder".to_string()], true).await.unwrap();
    let files: Vec<_> = tree.iter().filter(|e| e.kind == FileKind::File).collect();
    assert_eq!(files.len(), 2);
    for e in files {
        let mut path = vec!["folder".to_string()];
        path.extend(e.path.iter().cloned());
        let mut f = offer.open(path, e.size, e.mtime);
        let got = read_all(&mut f).await.unwrap();
        let want = std::fs::read(dir.join("folder").join(e.path.join("/"))).unwrap();
        assert!(got == want, "{:?}", e.path);
    }

    svc.offer_files(sid, Arc::new(LocalFs::new(&[dir.join("note.txt")])))
        .unwrap();
    svc.command(Command::Input {
        sid,
        events: vec![InputEvent::Text { text: "v".into() }],
    })
    .unwrap();
    let offer = match timeout(Duration::from_secs(5), session.incoming.recv())
        .await
        .unwrap()
        .unwrap()
    {
        Request::ClipboardFiles(offer) => offer,
        other => panic!("the input overtook the offer: {other:?}"),
    };
    assert!(
        timeout(Duration::from_millis(300), session.incoming.recv())
            .await
            .is_err(),
        "the input wasn't held back"
    );
    offer.ready();
    assert!(matches!(
        timeout(Duration::from_secs(5), session.incoming.recv()).await,
        Ok(Some(Request::Input(_)))
    ));
    let item = offer.items()[0].clone();
    let mut f = offer.open(item.path.clone(), item.size, item.mtime);
    assert_eq!(read_all(&mut f).await.unwrap(), b"from the controller");

    std::fs::write(dir.join("huge.bin"), vec![1u8; 500_000]).unwrap();
    host_files.offer(Arc::new(LocalFs::new(&[dir.join("huge.bin")])));
    let SessionEvent::ClipboardFiles { clip, items } = next_event(&mut events, &|e| {
        matches!(e, SessionEvent::ClipboardFiles { .. })
    })
    .await
    else {
        unreachable!()
    };
    let offer = svc.remote_files(sid, clip).unwrap();
    let mut f = offer.open(items[0].path.clone(), items[0].size, items[0].mtime);
    assert_eq!(read_all(&mut f).await, Err(FileError::TooLarge));
    let e = next_event(&mut events, &|e| {
        matches!(e, SessionEvent::FileError { .. })
    })
    .await;
    assert!(
        matches!(&e, SessionEvent::FileError { name, error: FileError::TooLarge } if name == "huge.bin"),
        "{e:?}"
    );
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn new_codes_are_limited_per_network() {
    let (_broker, cfg) = start_cfg(Config {
        new_codes_per_ip: 2,
        ..test_config(None)
    })
    .await;
    let (_a, a) = register(&cfg, None).await;
    let (_b, _) = register(&cfg, None).await;
    let mut sig = connect_signal(&cfg, Role::Host, None).await.unwrap();
    write_msg(
        &mut sig.send,
        &ClientMsg::Register {
            reclaim: None,
            keep: false,
            rekey: false,
            host_key: None,
        },
    )
    .await
    .unwrap();
    let reason = timeout(Duration::from_secs(5), sig.conn.closed())
        .await
        .unwrap();
    assert!(
        matches!(&reason, quinn::ConnectionError::ApplicationClosed(c)
            if c.error_code == VarInt::from_u32(close::REGISTER_REFUSED)),
        "{reason:?}"
    );
    let (_again, back) = register(&cfg, Some(a)).await;
    assert_eq!(back, a);
}

#[tokio::test]
async fn sessions_are_limited_per_source_and_code() {
    let (broker, cfg) = start_cfg(Config {
        connects_per_minute: 3,
        ..test_config(None)
    })
    .await;
    let ip = limiter_key("127.0.0.1".parse().unwrap());
    let (mut host, id) = register(&cfg, None).await;
    let (mut other_host, other) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let mut token = None;
    for req in 0..3 {
        let grant = ask(&mut ctrl, req, id.code, token).await.unwrap();
        token = Some(grant.resume);
        assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    }
    assert_eq!(broker.stats().sessions, 3);
    assert_eq!(broker.stats().starting, 3);

    for (req, resume) in [(10, None), (11, token)] {
        assert_eq!(
            ask(&mut ctrl, req, id.code, resume).await.unwrap_err(),
            ConnectError::RateLimited
        );
    }
    let mut second = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    assert_eq!(
        ask(&mut second, 1, id.code, None).await.unwrap_err(),
        ConnectError::RateLimited
    );
    assert_eq!(broker.stats().sessions, 3);
    assert_eq!(broker.failure_count(ip), 0);
    write_msg(&mut host.send, &ClientMsg::Rekey { secret: id.secret })
        .await
        .unwrap();
    assert!(matches!(next(&mut host).await, ServerMsg::Rekeyed { .. }));

    assert!(ask(&mut second, 2, other.code, None).await.is_ok());
    assert!(matches!(
        next(&mut other_host).await,
        ServerMsg::Incoming { .. }
    ));
}

#[test]
fn limiter_counts_per_key_within_its_window() {
    let limiter = Limiter::new(Rank::Connects, Duration::from_millis(100));
    let ip: std::net::IpAddr = "203.0.113.9".parse().unwrap();
    limiter.hit((ip, 123_456));
    limiter.hit((ip, 123_456));
    assert_eq!(limiter.count((ip, 123_456)), 2);
    assert_eq!(limiter.count((ip, 123_457)), 0);
    assert_eq!(limiter.count(("203.0.113.10".parse().unwrap(), 123_456)), 0);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(limiter.count((ip, 123_456)), 0);
}

#[tokio::test]
async fn connections_are_limited_per_network() {
    let (broker, cfg) = start_cfg(Config {
        max_conns_per_ip: 2,
        ..test_config(None)
    })
    .await;
    let a = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let _b = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    assert!(connect_signal(&cfg, Role::Controller, None).await.is_err());
    a.conn.close(VarInt::from_u32(0), b"");
    drop(a);
    wait_until("a connection slot is free", || {
        broker.conns.lock().values().sum::<usize>() < 2
    })
    .await;
    assert!(connect_signal(&cfg, Role::Controller, None).await.is_ok());
}

#[tokio::test]
async fn fixed_codes_are_never_handed_out() {
    let (dir, file) = temp_db();
    let (old, cfg) = start_with(Some(file.clone())).await;
    let (host, id) = register_with(&cfg, None, true).await;
    host.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || old.stats().hosts == 0).await;
    old.flush_bindings().await;
    drop((host, old));

    let (broker, cfg) = start_with(Some(file.clone())).await;
    assert_eq!(broker.stats().fixed, 1);
    let thief = Reclaim {
        code: id.code,
        secret: [0xEE; 16],
    };
    let (_thief, got) = register(&cfg, Some(thief)).await;
    assert_ne!(got.code, id.code);
    let (mut host, again) = register_with(&cfg, Some(id), true).await;
    assert_eq!(again, id);

    write_msg(&mut host.send, &ClientMsg::Release)
        .await
        .unwrap();
    wait_until("the code is retired", || {
        broker.bindings.lock().is_retired(id.code)
    })
    .await;
    let st = broker.stats();
    assert_eq!((st.fixed, st.retired), (0, 1));
    host.conn.close(VarInt::from_u32(0), b"");
    wait_until("the host is gone", || broker.stats().hosts == 1).await;
    assert!(!broker.reserved.lock().contains_key(&id.code));
    broker.flush_bindings().await;
    let saved = Bindings::open(Some(&file)).unwrap();
    assert!(saved.is_retired(id.code) && !saved.contains(id.code));
    assert_eq!(saved.check(id.code, &id.secret), crate::codes::Owner::Other);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn released_codes_cannot_be_reclaimed() {
    let (dir, file) = temp_db();
    let (broker, cfg) = start_with(Some(file.clone())).await;
    let mut released = Vec::new();
    for keep in [true, false] {
        let (mut host, id) = register_with(&cfg, None, keep).await;
        write_msg(&mut host.send, &ClientMsg::Release)
            .await
            .unwrap();
        wait_until("the server handled the release", || {
            broker
                .hosts
                .lock()
                .get(&id.code)
                .is_some_and(|h| h.released)
        })
        .await;
        let (_other, got) = register_with(&cfg, Some(id), keep).await;
        assert_ne!(
            got.code, id.code,
            "taken over while disconnecting (keep: {keep})"
        );
        host.conn.close(VarInt::from_u32(0), b"");
        wait_until("the host is gone", || {
            !broker.hosts.lock().contains_key(&id.code)
        })
        .await;
        let (_again, got) = register_with(&cfg, Some(id), keep).await;
        assert_ne!(
            got.code, id.code,
            "reclaimed after disconnecting (keep: {keep})"
        );
        released.push(id);
    }
    broker.flush_bindings().await;
    drop(broker);

    let (_broker, cfg) = start_with(Some(file)).await;
    for id in released {
        let (_host, got) = register_with(&cfg, Some(id), true).await;
        assert_ne!(got.code, id.code, "reclaimed after a server restart");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn video_takes_the_direct_path_and_falls_back_to_the_relay() {
    use airhand_link::host::{Acks, DirectHub, HostLink};
    use airhand_proto::media::{self, VideoHeader};
    use airhand_proto::session::{Codec, HostMsg, Notice};
    use std::sync::atomic::{AtomicBool, AtomicU32};

    struct Ui {
        packets: mpsc::UnboundedSender<Vec<u8>>,
        direct: watch::Sender<Option<bool>>,
        notices: mpsc::UnboundedSender<String>,
    }
    impl SessionUi for Ui {
        fn packet(&self, p: Vec<u8>) -> Result<(), UiClosed> {
            self.packets.send(p).map_err(|_| UiClosed)
        }
        fn event(&self, e: SessionEvent) -> Result<(), UiClosed> {
            match e {
                SessionEvent::Stats { direct, frames, .. } if frames > 0 => {
                    self.direct.send_replace(Some(direct));
                }
                SessionEvent::Notice { notice } => {
                    let _ = self.notices.send(format!("{notice:?}"));
                }
                _ => {}
            }
            Ok(())
        }
    }
    #[derive(Default)]
    struct Paths {
        lost: AtomicU32,
        changed: AtomicU32,
    }
    impl Acks for Paths {
        fn ack(&self, _: u8, _: u32, _: u64) {}
        fn path_changed(&self, lost: bool) {
            self.changed.fetch_add(1, Ordering::Relaxed);
            if lost {
                self.lost.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    let (broker, cfg) = start().await;
    let relay: SocketAddr = cfg.server.parse().unwrap();
    let (mut host, id) = register(&cfg, None).await;
    let (hub, _hub_task) = DirectHub::start(&host.endpoint, &host.punch, &host.conn).unwrap();
    let (router, _router) = Router::start(&host.conn);
    let svc = start_controller(cfg.clone());
    let (packets, mut received) = mpsc::unbounded_channel();
    let (direct_tx, mut direct) = watch::channel(None);
    let (notices, mut notice_rx) = mpsc::unbounded_channel();
    let ui = Arc::new(Ui {
        packets,
        direct: direct_tx,
        notices,
    });
    let code = id.code.to_string();
    let connecting = async {
        connect_retry(&svc, &code, ConnectOptions::default(), ui.clone())
            .await
            .unwrap()
    };
    let gate = KnownGate(Identity::generate());
    let host_endpoint = host.endpoint.local_addr().unwrap();
    let accepting = async {
        let msg = next(&mut host).await;
        let ServerMsg::Incoming { observed, .. } = msg else {
            panic!("expected Incoming");
        };
        assert_eq!(observed.port(), host_endpoint.port());
        let (mut inc, kick) = incoming(&host, &router, id.code, msg);
        inc.direct = Some(HostLink {
            hub: hub.clone(),
            observed,
        });
        let (io, _) = HostStreams::open(&inc, 4, 16, &gate).await.unwrap();
        (inc.session_id, io, kick)
    };
    let (info, (session_id, mut io, _kick)) = tokio::join!(connecting, accepting);
    let st = broker.stats();
    assert_eq!((st.sessions, st.starting), (1, 0));
    let paths = Arc::new(Paths::default());
    io.incoming.set_acks(paths.clone());
    io.started().notify_one();

    let keyframes = Arc::new(AtomicU32::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let pump = {
        let (keyframes, stop) = (keyframes.clone(), stop.clone());
        tokio::spawn(async move {
            let mut seq = 0u32;
            let mut key = true;
            let mut tick = tokio::time::interval(Duration::from_millis(20));
            while !stop.load(Ordering::Relaxed) {
                tokio::select! {
                    m = io.incoming.recv() => match m {
                        Some(Request::Keyframe(_)) => {
                            keyframes.fetch_add(1, Ordering::Relaxed);
                            key = true;
                        }
                        Some(_) => {}
                        None => break,
                    },
                    _ = tick.tick() => {
                        seq += 1;
                        let header = VideoHeader {
                            seq,
                            stream: 0,
                            key: std::mem::take(&mut key),
                            codec: Codec::H264,
                            width: 8,
                            height: 8,
                            capture_us: 0,
                            reference: None,
                        }
                        .encode();
                        io.video[0]
                            .send(media::frame(&header, &[&[0; 600]]).into())
                            .await
                            .unwrap();
                        if seq.is_multiple_of(10) {
                            io.out
                                .send(&HostMsg::Notice(Some(Notice::CaptureFailed {
                                    detail: seq.to_string(),
                                })))
                                .unwrap();
                        }
                    }
                }
            }
            io.close(session_id, Ok(())).await
        })
    };
    let svc = Arc::new(svc);
    let frames = Arc::new(AtomicU32::new(0));
    let checker = {
        let (svc, frames, sid) = (svc.clone(), frames.clone(), info.sid);
        tokio::spawn(async move {
            let mut last = 0u32;
            while let Some(p) = received.recv().await {
                let Some(h) = VideoHeader::decode(&p) else {
                    continue;
                };
                assert!(h.seq > last, "video went backwards: {} after {last}", h.seq);
                assert!(
                    h.seq == last + 1 || h.key,
                    "frame {} after {last} isn't a keyframe",
                    h.seq
                );
                last = h.seq;
                frames.fetch_add(1, Ordering::Relaxed);
                let _ = svc.ack(sid, 0, h.seq);
            }
        })
    };
    let wait_for = async |direct: &mut watch::Receiver<Option<bool>>, want: bool, secs: u64| {
        timeout(
            Duration::from_secs(secs),
            direct.wait_for(|d| *d == Some(want)),
        )
        .await
        .unwrap_or_else(|_| panic!("video didn't switch to direct={want} in {secs} s"))
        .unwrap();
    };

    wait_for(&mut direct, true, 10).await;
    assert_eq!(paths.lost.load(Ordering::Relaxed), 0);
    assert!(paths.changed.load(Ordering::Relaxed) >= 1);
    let before = notice_rx.len();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(notice_rx.len() > before);

    host.punch.only_to(Some(relay));
    wait_for(&mut direct, false, 6).await;
    assert_eq!(paths.lost.load(Ordering::Relaxed), 1);
    assert!(
        keyframes.load(Ordering::Relaxed) >= 1,
        "no keyframe after losing the direct path"
    );
    let at = keyframes.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(500)).await;
    while notice_rx.try_recv().is_ok() {}
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(notice_rx.try_recv().is_ok(), "control messages stopped");
    assert_eq!(*direct.borrow(), Some(false));

    host.punch.only_to(None);
    wait_for(&mut direct, true, 15).await;
    assert!(keyframes.load(Ordering::Relaxed) >= at);

    stop.store(true, Ordering::Relaxed);
    pump.await.unwrap().unwrap();
    if checker.is_finished() {
        checker.await.unwrap();
    } else {
        checker.abort();
    }
    let frames = frames.load(Ordering::Relaxed);
    assert!(frames > 100, "{frames}");
    drop(svc);
}

async fn start_with_defaults(
    cfg: Config,
    defaults: crate::settings::SettingsDefaults,
) -> (Arc<Broker>, LinkConfig) {
    let (endpoint, _) = test_endpoint();
    let server = endpoint.local_addr().unwrap().to_string();
    let store = crate::store::Store::open(cfg.db.as_deref(), defaults).unwrap();
    let broker = Broker::with_store(cfg, store, "deadbeef".into()).unwrap();
    let b = broker.clone();
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            tokio::spawn(b.clone().handle_incoming(incoming));
        }
    });
    let cfg = LinkConfig::new(server, "", "test", "test").unwrap();
    (broker, cfg)
}

async fn register_host_with_key(
    cfg: &LinkConfig,
    reclaim: Option<Reclaim>,
    keep: bool,
    host_key: Option<[u8; 32]>,
) -> (Signal, Reclaim) {
    let register = ClientMsg::Register {
        reclaim,
        keep,
        rekey: false,
        host_key,
    };
    let mut sig = connect_signal(cfg, Role::Host, Some(&register))
        .await
        .unwrap();
    match next(&mut sig).await {
        ServerMsg::Registered { code, secret } => (sig, Reclaim { code, secret }),
        other => panic!("{other:?}"),
    }
}

struct AccountGate {
    id: Identity,
    allow_same_account: bool,
}

impl Gate for AccountGate {
    fn identity(&self) -> Identity {
        self.id.clone()
    }
    fn is_known(&self, _key: &airhand_proto::handshake::PublicKey) -> bool {
        false
    }
    fn allows_same_account(&self) -> bool {
        self.allow_same_account
    }
}

#[tokio::test]
async fn server_hello_reports_api_url_and_account() {
    use crate::settings::SettingsDefaults;
    use airhand_proto::signal::AccountInfo;

    let defaults = SettingsDefaults {
        public_api_url: Some("https://panel.example.com:8443".into()),
        ..Default::default()
    };
    let (broker, cfg) = start_with_defaults(test_config(None), defaults).await;
    let (user_id, user_tok) = mk_user(&broker, "alice").await;
    let (dev_tok, _) = bind_dev(&broker, &user_id, "host-a", "linux", None).await;

    let expected_acct = Some(AccountInfo {
        user_id,
        username: "alice".into(),
    });

    let ctrl_auth_cfg = with_token(&cfg, user_tok);
    let ctrl_auth = connect_signal(&ctrl_auth_cfg, Role::Controller, None)
        .await
        .unwrap();
    assert_eq!(
        ctrl_auth.api_url.as_deref(),
        Some("https://panel.example.com:8443")
    );
    assert_eq!(ctrl_auth.account, expected_acct);

    let host_auth_cfg = with_token(&cfg, dev_tok);
    let (host_auth, _) = register_host_with_key(&host_auth_cfg, None, false, None).await;
    assert_eq!(
        host_auth.api_url.as_deref(),
        Some("https://panel.example.com:8443")
    );
    assert_eq!(host_auth.account, expected_acct);

    let bad_cfg = with_token(&cfg, "ahs_invalid_token");
    let guest = connect_signal(&bad_cfg, Role::Controller, None)
        .await
        .unwrap();
    assert_eq!(
        guest.api_url.as_deref(),
        Some("https://panel.example.com:8443")
    );
    assert_eq!(guest.account, None);
}

#[tokio::test]
async fn same_account_admits_without_pairing_and_respects_gate() {
    use crate::settings::SettingsDefaults;
    use airhand_link::secure::Admission;

    let (broker, cfg) = start_with_defaults(test_config(None), SettingsDefaults::default()).await;
    let (alice_id, user_tok) = mk_user(&broker, "alice").await;
    let host_id = Identity::generate();
    let host_pub = host_id.public();
    let host_key_hex = hex::encode(host_pub);
    let (dev_tok, _) = bind_dev(
        &broker,
        &alice_id,
        "workstation",
        "linux",
        Some(host_key_hex),
    )
    .await;

    let host_cfg = with_token(&cfg, dev_tok);
    let (mut host, host_reg) =
        register_host_with_key(&host_cfg, None, false, Some(*host_pub)).await;

    let svc = start_controller(with_token(&cfg, user_tok));

    let (router, _router) = Router::start(&host.conn);
    let router_a = router.clone();
    let host_task = tokio::spawn(async move {
        let msg = next(&mut host).await;
        let ServerMsg::Incoming { same_account, .. } = msg else {
            panic!("expected Incoming, got {msg:?}");
        };
        assert!(same_account);
        let (inc, _kick) = incoming(&host, &router_a, host_reg.code, msg);
        let gate = AccountGate {
            id: host_id.clone(),
            allow_same_account: true,
        };
        let (io, admitted) = HostStreams::open(&inc, 1, 16, &gate).await.unwrap();
        assert_eq!(admitted.admission, Admission::SameAccount);
        (host, host_id, io, inc.session_id)
    });

    let info = connect_when_ready(&svc, host_reg.code, Arc::new(NoopUi))
        .await
        .unwrap();
    assert!(!info.guest_throttled);

    let (mut host, host_id, io, sid_a) = host_task.await.unwrap();
    let _ = io.close(sid_a, Ok(())).await;

    let router_b = router.clone();
    let reject_task = tokio::spawn(async move {
        let msg = next(&mut host).await;
        let (inc, _kick) = incoming(&host, &router_b, host_reg.code, msg);
        let gate = AccountGate {
            id: host_id,
            allow_same_account: false,
        };
        assert!(HostStreams::open(&inc, 1, 16, &gate).await.is_err());
    });
    let err = timeout(
        Duration::from_secs(5),
        svc.connect(
            &host_reg.code.to_string(),
            ConnectOptions::default(),
            Arc::new(NoopUi),
            Frontend::Browser,
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(err, Problem::PairingRequired);
    reject_task.await.unwrap();
    drop(svc);
}

#[tokio::test]
async fn cross_account_requires_pairing_and_is_not_guest_throttled() {
    use crate::settings::SettingsDefaults;

    let (broker, cfg) = start_with_defaults(test_config(None), SettingsDefaults::default()).await;
    let (alice_id, _) = mk_user(&broker, "alice").await;
    let (_, bob_tok) = mk_user(&broker, "bob").await;
    let host_id = Identity::generate();
    let (alice_dev_tok, _) = bind_dev(&broker, &alice_id, "alice-pc", "linux", None).await;

    let host_cfg = with_token(&cfg, alice_dev_tok);
    let (mut host, host_reg) = register_host_with_key(&host_cfg, None, false, None).await;

    let ctrl_cfg = with_token(&cfg, bob_tok);
    let mut ctrl_sig = connect_signal(&ctrl_cfg, Role::Controller, None)
        .await
        .unwrap();
    let grant = ask(&mut ctrl_sig, 1, host_reg.code, None).await.unwrap();
    assert!(!grant.guest_throttled);
    let ServerMsg::Incoming { same_account, .. } = next(&mut host).await else {
        panic!("expected Incoming");
    };
    assert!(!same_account);
    drop(ctrl_sig);

    let svc = start_controller(ctrl_cfg);
    let (router, _r) = Router::start(&host.conn);
    let host_task = tokio::spawn(async move {
        let msg = next(&mut host).await;
        let ServerMsg::Incoming { same_account, .. } = msg else {
            panic!("expected Incoming");
        };
        assert!(!same_account);
        let (inc, _kick) = incoming(&host, &router, host_reg.code, msg);
        let gate = AccountGate {
            id: host_id,
            allow_same_account: true,
        };
        assert!(HostStreams::open(&inc, 1, 16, &gate).await.is_err());
    });
    let err = connect_when_ready(&svc, host_reg.code, Arc::new(NoopUi))
        .await
        .unwrap_err();
    assert_eq!(err, Problem::PairingRequired);
    host_task.await.unwrap();
    drop(svc);
}

#[tokio::test]
async fn pure_guest_disabled_rejects_guest_only_and_preserves_anti_enumeration() {
    use crate::settings::SettingsDefaults;

    let defaults = SettingsDefaults {
        guest_relay_kbps: 0,
        ..Default::default()
    };
    let (broker, cfg) = start_with_defaults(test_config(None), defaults).await;
    let (alice_id, alice_tok) = mk_user(&broker, "alice").await;
    let (dev_tok, _) = bind_dev(&broker, &alice_id, "alice-pc", "linux", None).await;

    let (mut guest_host, guest_id) = register(&cfg, None).await;
    let bound_cfg = with_token(&cfg, dev_tok);
    let (mut bound_host, bound_id) = register(&bound_cfg, None).await;

    let mut guest_ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let auth_cfg = with_token(&cfg, alice_tok);
    let mut auth_ctrl = connect_signal(&auth_cfg, Role::Controller, None)
        .await
        .unwrap();

    let mut unused = 999_999;
    if unused == guest_id.code || unused == bound_id.code {
        unused = 888_888;
    }
    assert_eq!(
        ask(&mut guest_ctrl, 1, unused, None).await.unwrap_err(),
        ConnectError::NotFound
    );

    assert_eq!(
        ask(&mut guest_ctrl, 2, guest_id.code, None)
            .await
            .unwrap_err(),
        ConnectError::GuestRelayDisabled
    );

    let grant = ask(&mut auth_ctrl, 3, guest_id.code, None).await.unwrap();
    assert!(!grant.guest_throttled);
    assert!(matches!(
        next(&mut guest_host).await,
        ServerMsg::Incoming { .. }
    ));

    let grant = ask(&mut guest_ctrl, 4, bound_id.code, None).await.unwrap();
    assert!(!grant.guest_throttled);
    assert!(matches!(
        next(&mut bound_host).await,
        ServerMsg::Incoming { .. }
    ));
}

#[tokio::test]
async fn pure_guest_relay_throttles_media_but_not_control_or_authenticated() {
    use crate::settings::SettingsDefaults;
    use airhand_proto::{SessionHeader, datagram};

    let defaults = SettingsDefaults {
        guest_relay_kbps: 160,
        ..Default::default()
    };
    let (broker, cfg) = start_with_defaults(test_config(None), defaults).await;
    let (_, alice_tok) = mk_user(&broker, "alice").await;

    let (mut host, host_id) = register(&cfg, None).await;
    let mut guest_ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let grant = ask(&mut guest_ctrl, 1, host_id.code, None).await.unwrap();
    assert!(grant.guest_throttled);
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let sid = grant.session_id;

    let video_tx = open_lane(&host.conn, sid, SessionLane::Video(0))
        .await
        .unwrap();
    let video_rx = timeout(Duration::from_secs(2), guest_ctrl.conn.accept_uni())
        .await
        .unwrap()
        .unwrap();

    let started = Instant::now();
    let payload = vec![0x5au8; 80 * 1024];
    let send_task = tokio::spawn(async move {
        let mut s = video_tx;
        s.write_all(&payload).await.unwrap();
        s.finish().unwrap();
    });
    let mut rx = video_rx;
    let mut hdr = [0u8; SessionHeader::LEN];
    rx.read_exact(&mut hdr).await.unwrap();
    let got = timeout(Duration::from_secs(10), rx.read_to_end(256 * 1024))
        .await
        .unwrap()
        .unwrap();
    send_task.await.unwrap();
    assert_eq!(got.len(), 80 * 1024);
    let guest_video_elapsed = started.elapsed();
    assert!(
        guest_video_elapsed >= Duration::from_millis(800),
        "expected pure-guest video stream to be throttled, took {guest_video_elapsed:?}"
    );

    let mut ctrl_tx = open_lane(&host.conn, sid, SessionLane::Control)
        .await
        .unwrap();
    let ctrl_start = Instant::now();
    let ctrl_payload = vec![0xa5u8; 40 * 1024];
    ctrl_tx.write_all(&ctrl_payload).await.unwrap();
    let mut ctrl_rx = timeout(Duration::from_secs(2), guest_ctrl.conn.accept_uni())
        .await
        .unwrap()
        .unwrap();
    ctrl_rx.read_exact(&mut hdr).await.unwrap();
    let mut ctrl_got = vec![0u8; ctrl_payload.len()];
    timeout(Duration::from_secs(2), ctrl_rx.read_exact(&mut ctrl_got))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ctrl_got, ctrl_payload);
    assert!(
        ctrl_start.elapsed() < Duration::from_millis(500),
        "control lane should not be throttled (took {:?})",
        ctrl_start.elapsed()
    );

    let mut dgram = Vec::with_capacity(datagram::HEADER + 8);
    dgram.extend_from_slice(&datagram::header(sid, datagram::CONTROL));
    dgram.extend_from_slice(b"pingctrl");
    host.conn.send_datagram(dgram.into()).unwrap();
    let got_dg = timeout(Duration::from_secs(2), guest_ctrl.conn.read_datagram())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&got_dg[datagram::HEADER..], b"pingctrl");
    drop((ctrl_tx, ctrl_rx));

    let mut auth_cfg = cfg;
    auth_cfg.auth_token = Some(alice_tok);
    let mut auth_ctrl = connect_signal(&auth_cfg, Role::Controller, None)
        .await
        .unwrap();
    let auth_grant = ask(&mut auth_ctrl, 2, host_id.code, None).await.unwrap();
    assert!(!auth_grant.guest_throttled);
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let auth_sid = auth_grant.session_id;

    let auth_start = Instant::now();
    let mut auth_tx = open_lane(&host.conn, auth_sid, SessionLane::Video(0))
        .await
        .unwrap();
    let auth_send = tokio::spawn(async move {
        auth_tx.write_all(&vec![0x33u8; 80 * 1024]).await.unwrap();
        auth_tx.finish().unwrap();
    });
    let mut auth_rx = timeout(Duration::from_secs(2), auth_ctrl.conn.accept_uni())
        .await
        .unwrap()
        .unwrap();
    auth_rx.read_exact(&mut hdr).await.unwrap();
    let auth_got = timeout(Duration::from_secs(2), auth_rx.read_to_end(256 * 1024))
        .await
        .unwrap()
        .unwrap();
    auth_send.await.unwrap();
    assert_eq!(auth_got.len(), 80 * 1024);
    assert!(
        auth_start.elapsed() < Duration::from_millis(600),
        "authenticated video stream should not be throttled (took {:?})",
        auth_start.elapsed()
    );
    let _ = broker;
}

#[tokio::test]
async fn guest_file_limit_differs_from_authenticated_and_hot_reloads() {
    use crate::settings::SettingsDefaults;

    let defaults = SettingsDefaults {
        file_limit_bytes: Some(100_000),
        guest_file_limit_bytes: Some(1_000),
        ..Default::default()
    };
    let (broker, cfg) = start_with_defaults(test_config(None), defaults).await;
    let (_, alice_tok) = mk_user(&broker, "alice").await;

    let (mut host, host_id) = register(&cfg, None).await;
    let mut guest_ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let auth_cfg = with_token(&cfg, alice_tok);
    let mut auth_ctrl = connect_signal(&auth_cfg, Role::Controller, None)
        .await
        .unwrap();

    let guest_grant = ask(&mut guest_ctrl, 1, host_id.code, None).await.unwrap();
    assert_eq!(guest_grant.file_limit, Some(1_000));
    assert!(guest_grant.guest_throttled);
    match next(&mut host).await {
        ServerMsg::Incoming { file_limit, .. } => assert_eq!(file_limit, Some(1_000)),
        other => panic!("{other:?}"),
    }

    let auth_grant = ask(&mut auth_ctrl, 2, host_id.code, None).await.unwrap();
    assert_eq!(auth_grant.file_limit, Some(100_000));
    assert!(!auth_grant.guest_throttled);
    match next(&mut host).await {
        ServerMsg::Incoming { file_limit, .. } => assert_eq!(file_limit, Some(100_000)),
        other => panic!("{other:?}"),
    }

    broker.settings().set_guest_file_limit_for_test(Some(2_000));
    let guest_grant_2 = ask(&mut guest_ctrl, 3, host_id.code, None).await.unwrap();
    assert_eq!(guest_grant_2.file_limit, Some(2_000));
    match next(&mut host).await {
        ServerMsg::Incoming { file_limit, .. } => assert_eq!(file_limit, Some(2_000)),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn authenticate_device_status_unbind_and_force_kick() {
    use crate::settings::SettingsDefaults;
    use airhand_proto::signal::AccountInfo;

    let (broker, cfg) = start_with_defaults(test_config(None), SettingsDefaults::default()).await;
    let (alice_id, user_tok) = mk_user(&broker, "alice").await;
    let (dev_tok, dev_rec) = bind_dev(&broker, &alice_id, "studio-pc", "windows", None).await;

    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    assert_eq!(ctrl.account, None);
    write_msg(
        &mut ctrl.send,
        &ClientMsg::Authenticate {
            token: Some(user_tok),
        },
    )
    .await
    .unwrap();
    match next(&mut ctrl).await {
        ServerMsg::AuthResult { account } => {
            assert_eq!(
                account,
                Some(AccountInfo {
                    user_id: alice_id,
                    username: "alice".into(),
                })
            );
        }
        other => panic!("expected AuthResult, got {other:?}"),
    }

    let host_cfg = with_token(&cfg, dev_tok);
    let (mut host, host_id) = register(&host_cfg, None).await;
    assert_eq!(dev_rec.code, 0);
    assert!(host_id.code >= CODE_MIN);
    match next(&mut ctrl).await {
        ServerMsg::DeviceStatus {
            device_id,
            code,
            online,
            ..
        } => {
            assert_eq!(device_id, dev_rec.id);
            assert_eq!(code, host_id.code);
            assert!(online);
        }
        other => panic!("expected DeviceStatus(online=true), got {other:?}"),
    }

    let grant = ask(&mut ctrl, 1, host_id.code, None).await.unwrap();
    let sid = grant.session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let mut _h_ctrl = open_lane(&host.conn, sid, SessionLane::Control)
        .await
        .unwrap();
    let mut _c_ctrl = open_lane(&ctrl.conn, sid, SessionLane::Control)
        .await
        .unwrap();
    wait_until("active session enters relay", || {
        broker.stats().starting == 0
    })
    .await;
    assert_eq!(broker.active_sessions_snapshot().len(), 1);
    assert!(broker.force_kick_session(sid));
    wait_until("kicked session is removed", || broker.stats().sessions == 0).await;

    broker.unbind_device(&dev_rec.id);
    match next(&mut host).await {
        ServerMsg::DeviceUnbound { device_id } => assert_eq!(device_id, dev_rec.id),
        other => panic!("expected DeviceUnbound, got {other:?}"),
    }
    match next(&mut ctrl).await {
        ServerMsg::DeviceStatus {
            device_id,
            code,
            online,
            ..
        } => {
            assert_eq!(device_id, dev_rec.id);
            assert_eq!(code, host_id.code);
            assert!(!online);
        }
        other => panic!("expected DeviceStatus(online=false), got {other:?}"),
    }
}

#[tokio::test]
async fn session_debug_collects_host_controller_and_center_stats() {
    use airhand_proto::debug::{
        ControllerFrontendDebug, ControllerSessionDebug, HostDirectDebug, HostSessionDebug,
        PeerDebugEnvelope,
    };

    let (broker, cfg) = start().await;
    assert!(broker.collect_session_debug(0xdeadbeef).await.is_none());

    let (mut host, host_id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let grant = ask(&mut ctrl, 1, host_id.code, None).await.unwrap();
    let sid = grant.session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));

    let mut _h_ctrl = open_lane(&host.conn, sid, SessionLane::Control)
        .await
        .unwrap();
    let mut _c_ctrl = open_lane(&ctrl.conn, sid, SessionLane::Control)
        .await
        .unwrap();
    wait_until("session active", || broker.stats().starting == 0).await;

    let snap = broker.active_sessions_snapshot();
    assert_eq!(snap.len(), 1);
    assert!(!snap[0].host_ip.is_empty());

    let b = broker.clone();
    let probe = tokio::spawn(async move { b.collect_session_debug(sid).await });

    let (h_msg, c_msg) = tokio::join!(next(&mut host), next(&mut ctrl));
    let ServerMsg::SessionDebugRequest {
        req_id: h_req,
        session_id: h_sid,
    } = h_msg
    else {
        panic!("expected host SessionDebugRequest, got {h_msg:?}");
    };
    assert_eq!(h_sid, sid);
    let h_env = PeerDebugEnvelope {
        found: true,
        host: Some(HostSessionDebug {
            hostname: "host-debug-test".into(),
            os: "linux".into(),
            version: "0.4.2".into(),
            platform: "linux".into(),
            session_kind: "desktop".into(),
            direct: HostDirectDebug {
                enabled: true,
                state: "retrying".into(),
                media_path: "relay".into(),
                observed_addr: Some("203.0.113.5:41000".into()),
                ..Default::default()
            },
            ..Default::default()
        }),
        controller: None,
        error: None,
    };
    write_msg(
        &mut host.send,
        &ClientMsg::SessionDebugReport {
            req_id: h_req,
            session_id: sid,
            payload_json: serde_json::to_string(&h_env).unwrap(),
        },
    )
    .await
    .unwrap();

    let ServerMsg::SessionDebugRequest {
        req_id: c_req,
        session_id: c_sid,
    } = c_msg
    else {
        panic!("expected ctrl SessionDebugRequest, got {c_msg:?}");
    };
    assert_eq!(c_sid, sid);
    let c_env = PeerDebugEnvelope {
        found: true,
        host: None,
        controller: Some(ControllerSessionDebug {
            name: "ctrl-debug-test".into(),
            os: "macos".into(),
            version: "0.4.2".into(),
            media_path: "relay".into(),
            app_rtt_ms: Some(36.0),
            app_min_rtt_ms: Some(24.0),
            frontend: Some(ControllerFrontendDebug {
                frontend_kind: Some("web".into()),
                decode_ms: Some(3.2),
                render_ms: Some(0.9),
                ..Default::default()
            }),
            ..Default::default()
        }),
        error: None,
    };
    write_msg(
        &mut ctrl.send,
        &ClientMsg::SessionDebugReport {
            req_id: c_req,
            session_id: sid,
            payload_json: serde_json::to_string(&c_env).unwrap(),
        },
    )
    .await
    .unwrap();

    let report = probe
        .await
        .unwrap()
        .expect("debug report should be present");
    assert_eq!(report.host.as_ref().unwrap().hostname, "host-debug-test");
    assert_eq!(
        report.controller.as_ref().unwrap().name,
        "ctrl-debug-test"
    );
    assert_eq!(
        report.endpoints.host_observed_addr.as_deref(),
        Some("203.0.113.5:41000")
    );
    assert!(!report.endpoints.host_public_ip.is_empty());
    assert!(report.ai_report.contains("203.0.113.5:41000"));
    assert!(report.ai_report.contains("host-debug-test"));
    assert!(report.ai_report.contains("ctrl-debug-test"));
}

#[tokio::test]
async fn unknown_datagram_kinds_are_dropped_and_guest_control_burst_is_bounded_and_killable() {
    use crate::settings::SettingsDefaults;
    use airhand_proto::{SessionHeader, datagram};

    let defaults = SettingsDefaults {
        guest_relay_kbps: 160,
        ..Default::default()
    };
    let (broker, cfg) = start_with_defaults(test_config(None), defaults).await;
    let (_, alice_tok) = mk_user(&broker, "alice").await;

    let (mut host, host_id) = register(&cfg, None).await;
    let mut guest_ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let guest_grant = ask(&mut guest_ctrl, 1, host_id.code, None).await.unwrap();
    assert!(guest_grant.guest_throttled);
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let guest_sid = guest_grant.session_id;

    let mut auth_host_cfg = cfg.clone();
    auth_host_cfg.auth_token = Some(alice_tok.clone());
    let (mut auth_host, auth_id) = register(&auth_host_cfg, None).await;
    let mut auth_ctrl = connect_signal(&auth_host_cfg, Role::Controller, None)
        .await
        .unwrap();
    let auth_grant = ask(&mut auth_ctrl, 1, auth_id.code, None).await.unwrap();
    assert!(!auth_grant.guest_throttled);
    assert!(matches!(
        next(&mut auth_host).await,
        ServerMsg::Incoming { .. }
    ));
    let auth_sid = auth_grant.session_id;

    // Unknown datagram kind (2) must be dropped before valid AUDIO datagram.
    let mut bad_dg = Vec::with_capacity(datagram::HEADER + 3);
    bad_dg.extend_from_slice(&datagram::header(guest_sid, 2));
    bad_dg.extend_from_slice(b"bad");
    host.conn.send_datagram(bad_dg.into()).unwrap();

    let mut ok_dg = Vec::with_capacity(datagram::HEADER + 4);
    ok_dg.extend_from_slice(&datagram::header(guest_sid, datagram::AUDIO));
    ok_dg.extend_from_slice(b"good");
    host.conn.send_datagram(ok_dg.into()).unwrap();

    let got_dg = timeout(Duration::from_secs(2), guest_ctrl.conn.read_datagram())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(datagram::kind(&got_dg), Some(datagram::AUDIO));
    assert_eq!(&got_dg[datagram::HEADER..], b"good");

    // Sustained guest Control stream (> 64 KiB min_burst at 160 kbps) must be throttled.
    let ctrl_tx = open_lane(&host.conn, guest_sid, SessionLane::Control)
        .await
        .unwrap();
    let mut ctrl_rx = timeout(Duration::from_secs(2), guest_ctrl.conn.accept_uni())
        .await
        .unwrap()
        .unwrap();
    let mut hdr = [0u8; SessionHeader::LEN];
    ctrl_rx.read_exact(&mut hdr).await.unwrap();

    let started = Instant::now();
    let payload = vec![0xabu8; 90 * 1024];
    let send_task = tokio::spawn(async move {
        let mut s = ctrl_tx;
        s.write_all(&payload).await.unwrap();
        s.finish().unwrap();
    });
    let got = timeout(Duration::from_secs(10), ctrl_rx.read_to_end(256 * 1024))
        .await
        .unwrap()
        .unwrap();
    send_task.await.unwrap();
    assert_eq!(got.len(), 90 * 1024);
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(400),
        "sustained guest control transfer past burst should be throttled, took {elapsed:?}"
    );

    wait_until("guest session cleared after control FIN", || {
        !broker.sessions.lock().contains_key(&guest_sid)
    })
    .await;

    // Spin a live pure-guest session and verify kick_guest_sessions() kills it while sparing auth_sid.
    let mut guest_ctrl2 = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let guest_grant2 = ask(&mut guest_ctrl2, 1, host_id.code, None).await.unwrap();
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));
    let guest_sid2 = guest_grant2.session_id;
    assert_eq!(broker.kick_guest_sessions(), 1);
    assert!(!broker.sessions.lock().contains_key(&guest_sid2));
    assert!(broker.sessions.lock().contains_key(&auth_sid));
}

#[tokio::test]
async fn debug_report_requires_matching_conn_and_session_and_cleans_waiter_on_cancel() {
    let (broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let sid = ask(&mut ctrl, 1, id.code, None).await.unwrap().session_id;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));

    {
        let probe = broker.collect_session_debug(sid);
        tokio::pin!(probe);
        let h_req = tokio::select! {
            _ = &mut probe => panic!("collect_session_debug resolved unexpectedly"),
            msg = next(&mut host) => match msg {
                ServerMsg::SessionDebugRequest { req_id, session_id } => {
                    assert_eq!(session_id, sid);
                    req_id
                }
                other => panic!("expected host SessionDebugRequest, got {other:?}"),
            }
        };
        let _c_req = tokio::select! {
            _ = &mut probe => panic!("collect_session_debug resolved unexpectedly"),
            msg = next(&mut ctrl) => match msg {
                ServerMsg::SessionDebugRequest { req_id, session_id } => {
                    assert_eq!(session_id, sid);
                    req_id
                }
                other => panic!("expected ctrl SessionDebugRequest, got {other:?}"),
            }
        };

        assert_eq!(broker.debug_waiters.lock().unwrap().len(), 2);

        // Wrong session_id from host connection and right req_id from wrong connection (ctrl)
        // must both be ignored.
        write_msg(
            &mut host.send,
            &ClientMsg::SessionDebugReport {
                req_id: h_req,
                session_id: sid ^ 1,
                payload_json: "{}".into(),
            },
        )
        .await
        .unwrap();
        write_msg(
            &mut ctrl.send,
            &ClientMsg::SessionDebugReport {
                req_id: h_req,
                session_id: sid,
                payload_json: "{}".into(),
            },
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(broker.debug_waiters.lock().unwrap().len(), 2);
    }

    // Dropping the canceled probe future must immediately remove both waiters via Drop guard.
    assert!(broker.debug_waiters.lock().unwrap().is_empty());
}

#[tokio::test]
async fn released_host_rejects_connect_and_resume_immediately() {
    let (broker, cfg) = start().await;
    let (mut host, id) = register(&cfg, None).await;
    let mut ctrl = connect_signal(&cfg, Role::Controller, None).await.unwrap();
    let resume = ask(&mut ctrl, 1, id.code, None).await.unwrap().resume;
    assert!(matches!(next(&mut host).await, ServerMsg::Incoming { .. }));

    write_msg(&mut host.send, &ClientMsg::Release)
        .await
        .unwrap();
    wait_until("server marked host released", || {
        broker
            .hosts
            .lock()
            .get(&id.code)
            .is_some_and(|h| h.released)
    })
    .await;

    assert_eq!(
        ask(&mut ctrl, 2, id.code, None).await.unwrap_err(),
        ConnectError::NotFound
    );
    assert_eq!(
        ask(&mut ctrl, 3, id.code, Some(resume)).await.unwrap_err(),
        ConnectError::Revoked
    );
    assert_eq!(waiter_count(&broker), 0);

    host.conn.close(VarInt::from_u32(0), b"");
    wait_until("host gone", || broker.stats().hosts == 0).await;

    assert_eq!(
        ask(&mut ctrl, 4, id.code, Some(resume)).await.unwrap_err(),
        ConnectError::Revoked
    );
    assert_eq!(waiter_count(&broker), 0);
}

#[tokio::test]
async fn subscription_concurrent_session_limit_and_same_account_counts_once() {
    use crate::subscriptions::{
        AssignMode, AssignSubscriptionParams, CreatePlanParams, FileLimitMode,
    };

    let (broker, cfg) = start().await;
    let (alice_id, alice_tok) = mk_user(&broker, "alice").await;
    let (_, bob_tok) = mk_user(&broker, "bob").await;

    let admin_user = broker
        .store()
        .admin_create_user("boss".into(), "password123".into(), None, None, Some("admin".into()))
        .await
        .unwrap();
    let (admin_tok, _) = broker
        .store()
        .create_session(&admin_user.id, "desktop", "AdminBox", "127.0.0.1")
        .await
        .unwrap();

    let single_plan = broker
        .store()
        .create_plan(CreatePlanParams {
            slug: Some("single-session".into()),
            name: "SingleSession".into(),
            description: String::new(),
            badge: "1S".into(),
            price_cents: 0,
            currency: "CNY".into(),
            billing_period: Default::default(),
            duration_days: None,
            max_owned_devices: None,
            max_relay_kbps: None,
            file_limit_mode: FileLimitMode::Inherit,
            file_limit_bytes: None,
            max_concurrent_sessions: Some(1),
            features: Vec::new(),
            sort_order: 10,
            enabled: true,
            is_default: false,
        })
        .await
        .unwrap();

    broker
        .store()
        .assign_user_subscription(
            &alice_id,
            &admin_user.id,
            "boss",
            AssignSubscriptionParams {
                plan_id: single_plan.id.clone(),
                mode: AssignMode::Assign,
                duration_days: None,
                expires_at: None,
                permanent: true,
                note: String::new(),
            },
            0,
        )
        .await
        .unwrap();

    // Bind 2 hosts for alice and register both
    let (h1_tok, _) = bind_dev(&broker, &alice_id, "h1", "linux", None).await;
    let (h2_tok, _) = bind_dev(&broker, &alice_id, "h2", "linux", None).await;
    let (mut host1, id1) = register(&with_token(&cfg, h1_tok), None).await;
    let (mut host2, id2) = register(&with_token(&cfg, h2_tok), None).await;

    // Same-account controller (alice) connecting to host1 (alice) counts as 1 active session
    let mut alice_ctrl1 = connect_signal(&with_token(&cfg, alice_tok.clone()), Role::Controller, None)
        .await
        .unwrap();
    let grant1 = ask(&mut alice_ctrl1, 1, id1.code, None).await.unwrap();
    assert!(matches!(next(&mut host1).await, ServerMsg::Incoming { .. }));
    assert_eq!(broker.active_session_count_for_user(&alice_id), 1);

    // Second concurrent session for alice is rejected with SessionLimitReached (both same-account & cross-account bob->alice)
    let mut alice_ctrl2 = connect_signal(&with_token(&cfg, alice_tok), Role::Controller, None)
        .await
        .unwrap();
    assert_eq!(
        ask(&mut alice_ctrl2, 2, id2.code, None).await.unwrap_err(),
        ConnectError::SessionLimitReached
    );

    let mut bob_ctrl = connect_signal(&with_token(&cfg, bob_tok), Role::Controller, None)
        .await
        .unwrap();
    assert_eq!(
        ask(&mut bob_ctrl, 3, id2.code, None).await.unwrap_err(),
        ConnectError::SessionLimitReached
    );

    // Admin user is exempt from even a 1-session default plan
    broker
        .store()
        .set_default_plan(&single_plan.id)
        .await
        .unwrap();
    let (ah1_tok, _) = bind_dev(&broker, &admin_user.id, "ah1", "linux", None).await;
    let (ah2_tok, _) = bind_dev(&broker, &admin_user.id, "ah2", "linux", None).await;
    let (mut ahost1, aid1) = register(&with_token(&cfg, ah1_tok), None).await;
    let (mut ahost2, aid2) = register(&with_token(&cfg, ah2_tok), None).await;
    let mut actrl1 = connect_signal(&with_token(&cfg, admin_tok.clone()), Role::Controller, None)
        .await
        .unwrap();
    let mut actrl2 = connect_signal(&with_token(&cfg, admin_tok), Role::Controller, None)
        .await
        .unwrap();
    assert!(ask(&mut actrl1, 10, aid1.code, None).await.is_ok());
    assert!(matches!(next(&mut ahost1).await, ServerMsg::Incoming { .. }));
    assert!(ask(&mut actrl2, 11, aid2.code, None).await.is_ok());
    assert!(matches!(next(&mut ahost2).await, ServerMsg::Incoming { .. }));
    let _ = (grant1, &mut host2);
}

#[tokio::test]
async fn subscription_bandwidth_throttle_and_cross_account_file_limit_overrides() {
    use crate::settings::SettingsDefaults;
    use crate::subscriptions::{
        AssignMode, AssignSubscriptionParams, CreatePlanParams, FileLimitMode,
    };
    use airhand_proto::SessionHeader;

    let defaults = SettingsDefaults {
        file_limit_bytes: Some(100_000),
        guest_relay_kbps: 160,
        ..Default::default()
    };
    let (broker, cfg) = start_with_defaults(test_config(None), defaults).await;
    let (alice_id, alice_tok) = mk_user(&broker, "alice").await;
    let (bob_id, bob_tok) = mk_user(&broker, "bob").await;
    let (carol_id, carol_tok) = mk_user(&broker, "carol").await;
    let admin_user = broker
        .store()
        .admin_create_user("boss".into(), "password123".into(), None, None, Some("admin".into()))
        .await
        .unwrap();

    let capped = broker
        .store()
        .create_plan(CreatePlanParams {
            slug: Some("capped".into()),
            name: "Capped".into(),
            description: String::new(),
            badge: "CAP".into(),
            price_cents: 0,
            currency: "CNY".into(),
            billing_period: Default::default(),
            duration_days: None,
            max_owned_devices: None,
            max_relay_kbps: Some(160),
            file_limit_mode: FileLimitMode::Custom,
            file_limit_bytes: Some(42_000),
            max_concurrent_sessions: None,
            features: Vec::new(),
            sort_order: 1,
            enabled: true,
            is_default: false,
        })
        .await
        .unwrap();

    let generous = broker
        .store()
        .create_plan(CreatePlanParams {
            slug: Some("generous".into()),
            name: "Generous".into(),
            description: String::new(),
            badge: "GEN".into(),
            price_cents: 0,
            currency: "CNY".into(),
            billing_period: Default::default(),
            duration_days: None,
            max_owned_devices: None,
            max_relay_kbps: Some(1024),
            file_limit_mode: FileLimitMode::Unlimited,
            file_limit_bytes: None,
            max_concurrent_sessions: None,
            features: Vec::new(),
            sort_order: 2,
            enabled: true,
            is_default: false,
        })
        .await
        .unwrap();

    let no_file = broker
        .store()
        .create_plan(CreatePlanParams {
            slug: Some("nofile".into()),
            name: "NoFile".into(),
            description: String::new(),
            badge: String::new(),
            price_cents: 0,
            currency: "CNY".into(),
            billing_period: Default::default(),
            duration_days: None,
            max_owned_devices: None,
            max_relay_kbps: None,
            file_limit_mode: FileLimitMode::Disabled,
            file_limit_bytes: None,
            max_concurrent_sessions: None,
            features: Vec::new(),
            sort_order: 3,
            enabled: true,
            is_default: false,
        })
        .await
        .unwrap();

    for (uid, pid) in [
        (&alice_id, &capped.id),
        (&bob_id, &generous.id),
        (&carol_id, &no_file.id),
    ] {
        broker
            .store()
            .assign_user_subscription(
                uid,
                &admin_user.id,
                "boss",
                AssignSubscriptionParams {
                    plan_id: pid.clone(),
                    mode: AssignMode::Assign,
                    duration_days: None,
                    expires_at: None,
                    permanent: true,
                    note: String::new(),
                },
                0,
            )
            .await
            .unwrap();
    }

    // 1. Alice (capped 160 kbps, 42_000 file limit) connecting to guest host:
    // throttled cleanly WITHOUT setting guest_throttled=true and NOT kicked by kick_guest_sessions
    let (mut guest_host, guest_id) = register(&cfg, None).await;
    let mut alice_ctrl = connect_signal(&with_token(&cfg, alice_tok), Role::Controller, None)
        .await
        .unwrap();
    let alice_grant = ask(&mut alice_ctrl, 1, guest_id.code, None).await.unwrap();
    assert!(!alice_grant.guest_throttled);
    assert_eq!(alice_grant.file_limit, Some(42_000));
    assert!(matches!(next(&mut guest_host).await, ServerMsg::Incoming { file_limit: Some(42_000), .. }));

    let snap = broker.active_sessions_snapshot();
    assert_eq!(snap.len(), 1);
    assert!(!snap[0].guest_throttled);
    assert_eq!(snap[0].throttle_kbps, Some(160));
    assert_eq!(broker.kick_guest_sessions(), 0);
    assert_eq!(broker.active_sessions_snapshot().len(), 1);

    let video_tx = open_lane(&guest_host.conn, alice_grant.session_id, SessionLane::Video(0))
        .await
        .unwrap();
    let video_rx = timeout(Duration::from_secs(2), alice_ctrl.conn.accept_uni())
        .await
        .unwrap()
        .unwrap();
    let started = Instant::now();
    let payload = vec![0x77u8; 64 * 1024];
    let send_task = tokio::spawn(async move {
        let mut s = video_tx;
        s.write_all(&payload).await.unwrap();
        s.finish().unwrap();
    });
    let mut rx = video_rx;
    let mut hdr = [0u8; SessionHeader::LEN];
    rx.read_exact(&mut hdr).await.unwrap();
    let got = timeout(Duration::from_secs(10), rx.read_to_end(128 * 1024))
        .await
        .unwrap()
        .unwrap();
    send_task.await.unwrap();
    assert_eq!(got.len(), 64 * 1024);
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "plan-throttled authenticated video should be throttled (took {:?})",
        started.elapsed()
    );

    // 2. Cross-account: host owned by alice (capped 160 kbps / 42_000 B), ctrl is bob (generous 1024 kbps / Unlimited)
    // Should resolve to more generous (1024 kbps / Unlimited file limit)
    let (ah_tok, _) = bind_dev(&broker, &alice_id, "a-box", "linux", None).await;
    let (mut alice_host, alice_host_id) = register(&with_token(&cfg, ah_tok), None).await;
    let mut bob_ctrl = connect_signal(&with_token(&cfg, bob_tok), Role::Controller, None)
        .await
        .unwrap();
    let cross_grant = ask(&mut bob_ctrl, 2, alice_host_id.code, None).await.unwrap();
    assert_eq!(cross_grant.file_limit, None);
    assert!(matches!(next(&mut alice_host).await, ServerMsg::Incoming { file_limit: None, .. }));
    let cross_snap = broker
        .active_sessions_snapshot()
        .into_iter()
        .find(|s| s.host_code == alice_host_id.code)
        .unwrap();
    assert_eq!(cross_snap.throttle_kbps, Some(1024));

    // 3. Carol (FileLimitMode::Disabled) overrides global 100_000 B with Some(0)
    let mut carol_ctrl = connect_signal(&with_token(&cfg, carol_tok), Role::Controller, None)
        .await
        .unwrap();
    let carol_grant = ask(&mut carol_ctrl, 3, guest_id.code, None).await.unwrap();
    assert_eq!(carol_grant.file_limit, Some(0));
    assert!(matches!(next(&mut guest_host).await, ServerMsg::Incoming { file_limit: Some(0), .. }));
}

#[tokio::test]
async fn wake_only_via_authenticated_same_lan_peer_with_receipt() {
    use airhand_proto::signal::WakeNetwork;
    let (broker, cfg) = start().await;
    let (user, _) = mk_user(&broker, "wake-owner").await;
    let (token, relay) = bind_dev(&broker, &user, "helper", "linux", Some("ab".repeat(32))).await;
    let (_, target) = bind_dev(&broker, &user, "sleeping", "Windows", Some("cd".repeat(32))).await;
    let network = WakeNetwork {
        lan: [7; 32],
        mac: Some([2, 1, 2, 3, 4, 5]),
    };
    broker
        .store()
        .save_wake_networks(user.clone(), target.id.clone(), vec![network.clone()])
        .await
        .unwrap();
    assert!(
        broker
            .store()
            .wake_networks("other".to_string())
            .await
            .unwrap()
            .is_empty()
    );
    let devices = broker.store().wake_networks(user.clone()).await.unwrap();
    let targets = &devices[&target.id];
    assert_eq!(
        broker
            .wake_relay(&user, &target.id, targets, true)
            .unwrap_err(),
        "noRelay"
    );
    let (mut host, _) = register(&with_token(&cfg, token), None).await;
    assert!(host.wake_lan);
    write_msg(
        &mut host.send,
        &ClientMsg::WakeReport {
            networks: vec![WakeNetwork {
                lan: network.lan,
                mac: None,
            }],
        },
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while broker
            .wake_relay(&user, &target.id, targets, false)
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        broker
            .wake_relay("other", &target.id, targets, true)
            .unwrap_err(),
        "noRelay"
    );
    assert_eq!(
        broker
            .wake_relay(&user, &relay.id, targets, true)
            .unwrap_err(),
        "online"
    );
    let other = WakeNetwork {
        lan: [8; 32],
        mac: network.mac,
    };
    assert_eq!(
        broker
            .wake_relay(&user, &target.id, &[other], true)
            .unwrap_err(),
        "noRelay"
    );
    let receipt = broker
        .wake_relay(&user, &target.id, targets, true)
        .unwrap()
        .unwrap();
    let ServerMsg::WakeLan {
        request,
        target: got,
    } = next(&mut host).await
    else {
        panic!("expected wake command")
    };
    assert!(got == network);
    write_msg(
        &mut host.send,
        &ClientMsg::WakeResult {
            request,
            sent: true,
        },
    )
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), receipt)
            .await
            .unwrap()
            .unwrap()
    );
    assert_eq!(
        broker
            .wake_relay(&user, &target.id, targets, true)
            .unwrap_err(),
        "busy"
    );
}
