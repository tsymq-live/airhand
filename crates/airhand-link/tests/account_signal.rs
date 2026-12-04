//! `airhand-link` 账号认证、元信息下发、`HostCmd::RefreshAuth`、被控端解绑通知、
//! 以及控制端实时 `DeviceStatus` / `ServerMeta` 回调的进程内 QUIC 集成测试。

use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::controller::{ControllerService, DeviceStatusUpdate};
use airhand_link::host::{self, HostCmd, HostEvents};
use airhand_link::secure::Identity;
use airhand_link::wire::{read_frame, read_msg, write_msg};
use airhand_link::{LinkConfig, ServerState};
use airhand_proto::framing;
use airhand_proto::signal::{AccountInfo, ClientHello, ClientMsg, Reclaim, ServerHello, ServerMsg};
use airhand_proto::{ALPN, MAX_SIGNAL_MSG, Role, SIGNAL_VERSION};
use quinn::crypto::rustls::QuicServerConfig;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::time::timeout;

fn start_mock_signal_server() -> (quinn::Endpoint, String, String) {
    let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let der = CertificateDer::from(ck.cert.der().to_vec());
    let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
    let fp_hex: String = fp.iter().map(|b| format!("{b:02x}")).collect();
    let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der], key.into())
        .unwrap();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.max_early_data_size = 0;
    let quic_cfg =
        quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap()));
    let ep = quinn::Endpoint::server(quic_cfg, SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
    let addr = ep.local_addr().unwrap().to_string();
    (ep, addr, fp_hex)
}

struct MockHostEvents {
    token: Mutex<Option<String>>,
    hello_tx: mpsc::UnboundedSender<(Option<String>, Option<AccountInfo>)>,
    auth_tx: mpsc::UnboundedSender<Option<AccountInfo>>,
    unbound_tx: mpsc::UnboundedSender<String>,
    reg_tx: mpsc::UnboundedSender<u32>,
    kicked: AtomicBool,
}

impl HostEvents for MockHostEvents {
    fn server(&self, _state: ServerState) {}

    fn auth_token(&self) -> Option<String> {
        self.token.lock().unwrap().clone()
    }

    fn hello(&self, api_url: Option<&str>, account: Option<&AccountInfo>) {
        let _ = self
            .hello_tx
            .send((api_url.map(str::to_owned), account.cloned()));
    }

    fn auth_changed(&self, account: Option<&AccountInfo>) {
        let _ = self.auth_tx.send(account.cloned());
    }

    fn unbound(&self, device_id: &str) {
        let _ = self.unbound_tx.send(device_id.to_string());
    }

    fn registered(&self, code: Reclaim, _changed: bool) -> impl Future<Output = ()> + Send {
        let _ = self.reg_tx.send(code.code);
        async {}
    }

    fn released(&self) -> impl Future<Output = ()> + Send {
        async {}
    }

    fn ended(&self, _session_id: u64) {}

    fn offline(&self) {}

    fn kicked(&self, _cmd: HostCmd) {
        self.kicked.store(true, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn host_auth_hello_refresh_and_unbound() {
    let (ep, addr, fp_hex) = start_mock_signal_server();
    let server_task = tokio::spawn(async move {
        let incoming = ep.accept().await.expect("host connection");
        let conn = incoming.await.expect("quic handshake");
        let (mut send, mut recv) = conn.accept_bi().await.expect("bi stream");

        let mut buf = Vec::new();
        assert!(
            read_frame(&mut recv, MAX_SIGNAL_MSG, &mut buf)
                .await
                .unwrap()
        );
        let client_hello: ClientHello = framing::decode_known(&buf).unwrap();
        assert_eq!(client_hello.role, Role::Host);
        assert_eq!(client_hello.auth_token.as_deref(), Some("ahd_tok_1"));

        let server_hello = ServerHello {
            version: SIGNAL_VERSION,
            file_limit: None,
            api_url: Some("https://relay.test:8443".into()),
            account: Some(AccountInfo {
                user_id: "u1".into(),
                username: "alice".into(),
            }),
            relay_nodes: Vec::new(),
        };
        write_msg(&mut send, &server_hello).await.unwrap();

        let reg = read_msg::<_, ClientMsg>(&mut recv, MAX_SIGNAL_MSG, &mut buf)
            .await
            .unwrap()
            .expect("register msg");
        assert!(matches!(reg, ClientMsg::Register { .. }));
        write_msg(
            &mut send,
            &ServerMsg::Registered {
                code: 654321,
                secret: [7u8; 16],
            },
        )
        .await
        .unwrap();

        let auth = read_msg::<_, ClientMsg>(&mut recv, MAX_SIGNAL_MSG, &mut buf)
            .await
            .unwrap()
            .expect("authenticate refresh msg");
        assert!(matches!(auth, ClientMsg::Authenticate { token: None }));
        write_msg(&mut send, &ServerMsg::AuthResult { account: None })
            .await
            .unwrap();

        write_msg(
            &mut send,
            &ServerMsg::DeviceUnbound {
                device_id: "dev-1".into(),
            },
        )
        .await
        .unwrap();

        (ep, conn, send, recv)
    });

    let (hello_tx, mut hello_rx) = mpsc::unbounded_channel();
    let (auth_tx, mut auth_rx) = mpsc::unbounded_channel();
    let (unbound_tx, mut unbound_rx) = mpsc::unbounded_channel();
    let (reg_tx, mut reg_rx) = mpsc::unbounded_channel();
    let events = Arc::new(MockHostEvents {
        token: Mutex::new(Some("ahd_tok_1".into())),
        hello_tx,
        auth_tx,
        unbound_tx,
        reg_tx,
        kicked: AtomicBool::new(false),
    });

    let link = Arc::new(LinkConfig::new(&addr, &fp_hex, "TestHost", "Linux").unwrap());
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let host_task = tokio::spawn(host::run(
        link,
        true,
        None,
        Arc::clone(&events),
        |_inc| async {},
        cmd_rx,
    ));

    let (api_url, acct) = timeout(Duration::from_secs(5), hello_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(api_url.as_deref(), Some("https://relay.test:8443"));
    assert_eq!(
        acct,
        Some(AccountInfo {
            user_id: "u1".into(),
            username: "alice".into(),
        })
    );
    let reg_code = timeout(Duration::from_secs(5), reg_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reg_code, 654321);

    *events.token.lock().unwrap() = None;
    cmd_tx.send(HostCmd::RefreshAuth).unwrap();

    let next_auth = timeout(Duration::from_secs(5), auth_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next_auth, None);
    assert!(!events.kicked.load(Ordering::SeqCst));

    let unbound_id = timeout(Duration::from_secs(5), unbound_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unbound_id, "dev-1");

    host_task.abort();
    let _ = host_task.await;
    let _ = timeout(Duration::from_secs(5), server_task).await;
}

#[tokio::test]
async fn controller_meta_and_device_status_handlers() {
    let (ep, addr, fp_hex) = start_mock_signal_server();
    let server_task = tokio::spawn(async move {
        let incoming = ep.accept().await.expect("controller connection");
        let conn = incoming.await.expect("quic handshake");
        let (mut send, mut recv) = conn.accept_bi().await.expect("bi stream");

        let mut buf = Vec::new();
        assert!(
            read_frame(&mut recv, MAX_SIGNAL_MSG, &mut buf)
                .await
                .unwrap()
        );
        let client_hello: ClientHello = framing::decode_known(&buf).unwrap();
        assert_eq!(client_hello.role, Role::Controller);
        assert_eq!(client_hello.auth_token.as_deref(), Some("ahs_tok_1"));

        let server_hello = ServerHello {
            version: SIGNAL_VERSION,
            file_limit: None,
            api_url: Some("https://relay.test:8443".into()),
            account: Some(AccountInfo {
                user_id: "u1".into(),
                username: "alice".into(),
            }),
            relay_nodes: Vec::new(),
        };
        write_msg(&mut send, &server_hello).await.unwrap();

        write_msg(
            &mut send,
            &ServerMsg::DeviceStatus {
                device_id: "dev-1".into(),
                code: 654321,
                online: true,
                name: "Lab".into(),
                os: "Linux".into(),
            },
        )
        .await
        .unwrap();

        let auth = read_msg::<_, ClientMsg>(&mut recv, MAX_SIGNAL_MSG, &mut buf)
            .await
            .unwrap()
            .expect("controller refresh auth");
        assert!(matches!(auth, ClientMsg::Authenticate { token: None }));
        write_msg(&mut send, &ServerMsg::AuthResult { account: None })
            .await
            .unwrap();

        (ep, conn, send, recv)
    });

    let mut cfg = LinkConfig::new(&addr, &fp_hex, "TestCtl", "Linux").unwrap();
    cfg.auth_token = Some("ahs_tok_1".into());
    let svc = ControllerService::start(
        Arc::new(cfg),
        Handle::current(),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Identity::generate(),
    );

    let (meta_tx, mut meta_rx) = mpsc::unbounded_channel();
    let (status_tx, mut status_rx) = mpsc::unbounded_channel();
    svc.set_meta_handler(Arc::new(move |api_url, account| {
        let _ = meta_tx.send((api_url, account));
    }));
    svc.set_device_status_handler(Arc::new(move |status| {
        let _ = status_tx.send(status);
    }));

    let (api_url, account) = timeout(Duration::from_secs(5), meta_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(api_url.as_deref(), Some("https://relay.test:8443"));
    assert_eq!(
        account,
        Some(AccountInfo {
            user_id: "u1".into(),
            username: "alice".into(),
        })
    );

    let dev_status = timeout(Duration::from_secs(5), status_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        dev_status,
        DeviceStatusUpdate {
            device_id: "dev-1".into(),
            code: 654321,
            online: true,
            name: "Lab".into(),
            os: "Linux".into(),
        }
    );

    svc.set_auth_token(None);
    let (api_url2, account2) = timeout(Duration::from_secs(5), meta_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(api_url2.as_deref(), Some("https://relay.test:8443"));
    assert_eq!(account2, None);

    drop(svc);
    let _ = timeout(Duration::from_secs(5), server_task).await;
}
