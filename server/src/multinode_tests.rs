//! 多节点边缘中继端到端集成测试（进程内 Center `control` + 2 个无状态 `relay_node` + 真实 `airhand-link` QUIC 客户端）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use airhand_link::controller::{FromHost, establish_with_relays};
use airhand_link::host::{Gate, HostStreams, Incoming, Router};
use airhand_link::net::{LinkConfig, Signal, connect_signal};
use airhand_link::probe::probe_nodes;
use airhand_link::secure::{self, Identity, Initiator, InitiatorParams};
use airhand_link::wire::{read_msg, write_msg};
use airhand_proto::handshake::PublicKey;
use airhand_proto::session::{ByeReason, HostMsg, QualitySettings};
use airhand_proto::signal::{
    ClientMsg, ConnectError, NodeLatency, Reclaim, ServerMsg, SessionGrant, connect_outcome,
};
use airhand_proto::{MAX_SIGNAL_MSG, Role};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use crate::broker::{Broker, Config};
use crate::http::{HttpState, router, tls_dual};
use crate::nodes::ServerMode;
use crate::probe_mux;
use crate::relay_node::{self, RelayNodeConfig, RelayNodeHandle, parse_cert_fp_hex};
use crate::settings::SettingsDefaults;
use crate::store::{CreateRelayNodeParams, Store, UpdateRelayNodeParams};
use crate::tls::{self, LoadedCert};

struct KnownGate(Identity);

impl Gate for KnownGate {
    fn identity(&self) -> Identity {
        self.0.clone()
    }
    fn is_known(&self, _: &PublicKey) -> bool {
        true
    }
}

fn gen_cert(names: &[&str]) -> LoadedCert {
    let ck = rcgen::generate_simple_self_signed(
        names.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
    )
    .unwrap();
    let cert_der: CertificateDer<'static> = ck.cert.der().clone();
    let key: PrivateKeyDer<'static> =
        PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
    let fingerprint = tls::fingerprint(&cert_der);
    LoadedCert {
        chain: vec![cert_der],
        key,
        fingerprint,
    }
}

struct TestCluster {
    broker: Arc<Broker>,
    link_cfg: LinkConfig,
    http_port: u16,
    center_fp: String,
    shutdown: watch::Sender<bool>,
    quic_ep: quinn::Endpoint,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    edges: Vec<RelayNodeHandle>,
}

impl TestCluster {
    async fn start(mode: ServerMode) -> Self {
        let cert = gen_cert(&["localhost", "127.0.0.1", "airhand"]);
        let center_fp = cert.fingerprint.clone();

        let cfg = Config {
            max_sessions_per_host: 8,
            db: None,
            max_conns_per_ip: 1000,
            new_codes_per_ip: 1000,
            connects_per_minute: 1000,
            file_limit: Some(Config::DEFAULT_FILE_LIMIT),
        };
        let defaults = SettingsDefaults {
            file_limit_bytes: cfg.file_limit,
            guest_file_limit_bytes: cfg.file_limit,
            ..Default::default()
        };
        let store = Store::open(None, defaults).unwrap();
        let broker = Broker::with_store_and_mode(cfg, store, center_fp.clone(), mode).unwrap();

        let quic_ep = probe_mux::bind_endpoint(
            "127.0.0.1:0".parse().unwrap(),
            crate::server_config(cert.chain.clone(), cert.key.clone_key()).unwrap(),
        )
        .unwrap();
        let quic_addr = quic_ep.local_addr().unwrap();

        let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        let http_state = HttpState::new(broker.clone()).unwrap();
        let app = router(http_state);
        let http_tls = tls_dual::tls_acceptor_from_cert(&cert).unwrap();

        let (shutdown, mut shutdown_rx) = watch::channel(false);

        let http_task = tokio::spawn(async move {
            tls_dual::serve(http_listener, app, http_tls, async move {
                while !*shutdown_rx.borrow_and_update() {
                    if shutdown_rx.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await;
        });

        let accept_ep = quic_ep.clone();
        let accept_broker = broker.clone();
        let quic_task = tokio::spawn(async move {
            while let Some(incoming) = accept_ep.accept().await {
                tokio::spawn(accept_broker.clone().handle_incoming(incoming));
            }
        });

        let janitor_task = tokio::spawn(broker.clone().janitor());
        let link_cfg = LinkConfig::new(quic_addr.to_string(), &center_fp, "test", "test").unwrap();

        Self {
            broker,
            link_cfg,
            http_port,
            center_fp,
            shutdown,
            quic_ep,
            tasks: vec![http_task, quic_task, janitor_task],
            edges: Vec::new(),
        }
    }

    async fn add_and_start_edge(&mut self, name: &str, region: &str) -> (String, RelayNodeHandle) {
        let (token, rec) = self
            .broker
            .store()
            .create_relay_node(CreateRelayNodeParams {
                name: name.into(),
                region: region.into(),
                public_addr: String::new(),
                weight: Some(100),
                max_bandwidth_mbps: Some(0),
                max_sessions: Some(100),
            })
            .await
            .unwrap();
        let node_id = rec.id.clone();

        let edge_cert = gen_cert(&["localhost", "127.0.0.1", "airhand-relay"]);
        let handle = relay_node::start_relay_node(RelayNodeConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            public_addr: "127.0.0.1:0".into(),
            control_url: format!("https://127.0.0.1:{}", self.http_port),
            control_fp: parse_cert_fp_hex(&self.center_fp).unwrap(),
            node_token: token,
            region_hint: region.into(),
            cert_chain: edge_cert.chain,
            cert_key: edge_cert.key,
            cert_fp: edge_cert.fingerprint,
        })
        .await
        .unwrap();

        let broker = self.broker.clone();
        let nid = node_id.clone();
        wait_until(
            "edge node WSS online and registered",
            Duration::from_secs(6),
            || {
                broker.nodes().is_online(&nid)
                    && broker
                        .nodes()
                        .healthy_summaries()
                        .iter()
                        .any(|s| s.id == nid)
            },
        )
        .await;

        (node_id, handle)
    }

    async fn shutdown(mut self) {
        for edge in self.edges.drain(..) {
            let _ = edge.shutdown.send(true);
            let _ = edge.join.await;
        }
        let _ = self.shutdown.send(true);
        self.quic_ep.close(0u32.into(), b"test done");
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }
}

async fn wait_until(what: &str, max_wait: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + max_wait;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        sleep(Duration::from_millis(25)).await;
    }
}

async fn next_msg(sig: &mut Signal) -> ServerMsg {
    let mut buf = Vec::new();
    timeout(
        Duration::from_secs(5),
        read_msg(&mut sig.recv, MAX_SIGNAL_MSG, &mut buf),
    )
    .await
    .expect("timed out reading ServerMsg")
    .unwrap()
    .expect("signal closed unexpectedly")
}

async fn register_host(cfg: &LinkConfig) -> (Signal, Reclaim) {
    let reg = ClientMsg::Register {
        reclaim: None,
        keep: false,
        rekey: false,
        host_key: None,
    };
    let mut sig = connect_signal(cfg, Role::Host, Some(&reg)).await.unwrap();
    match next_msg(&mut sig).await {
        ServerMsg::Registered { code, secret } => (sig, Reclaim { code, secret }),
        other => panic!("expected Registered, got {other:?}"),
    }
}

fn build_incoming(host: &Signal, router: &Arc<Router>, code: u32, msg: ServerMsg) -> Incoming {
    let ServerMsg::Incoming {
        session_id,
        peer,
        init,
        file_limit,
        same_account,
        relays,
        ..
    } = msg
    else {
        panic!("expected Incoming, got {msg:?}");
    };
    let (_kick_tx, kick) = watch::channel(ByeReason::Kicked);
    Incoming {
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
        relays,
    }
}

fn initiate_e2ee(code: u32) -> (Initiator, Vec<u8>) {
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

async fn ask_connect(
    ctrl: &mut Signal,
    req_id: u32,
    code: u32,
    init: Vec<u8>,
    preferred_node: Option<String>,
) -> std::result::Result<SessionGrant, ConnectError> {
    write_msg(
        &mut ctrl.send,
        &ClientMsg::Connect {
            req_id,
            code,
            resume: None,
            init,
            preferred_node,
        },
    )
    .await
    .unwrap();
    loop {
        match next_msg(ctrl).await {
            ServerMsg::ConnectResult {
                req_id: r,
                grant,
                error,
            } if r == req_id => return connect_outcome(grant, error),
            ServerMsg::RelayNodes { .. } => continue,
            other => panic!("unexpected msg while waiting ConnectResult: {other:?}"),
        }
    }
}

async fn next_incoming(host: &mut Signal) -> ServerMsg {
    loop {
        match next_msg(host).await {
            m @ ServerMsg::Incoming { .. } => return m,
            ServerMsg::RelayNodes { .. } => continue,
            other => panic!("unexpected msg while waiting Incoming: {other:?}"),
        }
    }
}

#[tokio::test]
async fn probe_lowest_rtt_schedule_and_e2ee_relay_over_edge() {
    let mut cluster = TestCluster::start(ServerMode::Control).await;
    let (edge_a, h_a) = cluster.add_and_start_edge("edge-hk", "ap-east").await;
    let (edge_b, h_b) = cluster.add_and_start_edge("edge-us", "us-west").await;
    cluster.edges.push(h_a);
    cluster.edges.push(h_b);

    let (mut host, reclaim) = register_host(&cluster.link_cfg).await;
    let (host_router, _host_router) = Router::start(&host.conn);
    assert_eq!(host.relay_nodes.len(), 2);

    // Real 24B UDP AHP1 probes multiplexed on edge UDP 4433 sockets.
    let measured = probe_nodes(&host.relay_nodes).await;
    assert_eq!(measured.len(), 2);

    // Report lower RTT on edge_a so scheduler chooses edge_a first and edge_b second.
    write_msg(
        &mut host.send,
        &ClientMsg::ReportLatency {
            latencies: vec![
                NodeLatency {
                    node_id: edge_a.clone(),
                    rtt_ms: 5,
                },
                NodeLatency {
                    node_id: edge_b.clone(),
                    rtt_ms: 95,
                },
            ],
        },
    )
    .await
    .unwrap();
    sleep(Duration::from_millis(50)).await;

    let mut ctrl = connect_signal(&cluster.link_cfg, Role::Controller, None)
        .await
        .unwrap();
    assert_eq!(ctrl.relay_nodes.len(), 2);
    let (ctrl_router, _ctrl_router) = Router::start(&ctrl.conn);
    write_msg(
        &mut ctrl.send,
        &ClientMsg::ReportLatency {
            latencies: vec![
                NodeLatency {
                    node_id: edge_a.clone(),
                    rtt_ms: 4,
                },
                NodeLatency {
                    node_id: edge_b.clone(),
                    rtt_ms: 90,
                },
            ],
        },
    )
    .await
    .unwrap();

    let (initiator, init) = initiate_e2ee(reclaim.code);
    let grant = ask_connect(&mut ctrl, 1, reclaim.code, init, None)
        .await
        .unwrap();
    assert_eq!(
        grant.relays.len(),
        2,
        "Control mode must emit 2 edge candidates and no center fallback"
    );
    assert_eq!(grant.relays[0].node_id, edge_a);
    assert_eq!(grant.relays[1].node_id, edge_b);

    let inc_msg = next_incoming(&mut host).await;
    let inc = build_incoming(&host, &host_router, reclaim.code, inc_msg);
    let gate = KnownGate(Identity::generate());

    let (io_res, link_res) = tokio::join!(
        HostStreams::open(&inc, 2, 16, &gate),
        establish_with_relays(
            &ctrl.endpoint,
            &ctrl_router,
            &ctrl.conn,
            grant.session_id,
            &grant.relays,
            initiator
        )
    );
    let (io, _) = io_res.unwrap();
    let mut link = link_res.unwrap();

    // Verify E2EE payload passes cleanly across edge_a while center is in Control mode.
    io.out
        .send(&HostMsg::Clipboard {
            text: "e2ee-over-edge-ok".into(),
        })
        .unwrap();
    let got = timeout(Duration::from_secs(3), link.receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        got,
        FromHost::Control(HostMsg::Clipboard { ref text }) if text == "e2ee-over-edge-ok"
    ));

    // Edge heartbeat updates broker active session snapshot with path_mode != starting.
    let sid_hex = format!("{:016x}", grant.session_id);
    let broker = cluster.broker.clone();
    wait_until(
        "edge heartbeat recorded on broker",
        Duration::from_secs(6),
        || {
            broker.active_sessions_snapshot().iter().any(|s| {
                s.session_id == sid_hex
                    && s.relay_node_id.as_deref() == Some(edge_a.as_str())
                    && s.relay_bytes > 0
            })
        },
    )
    .await;

    io.out.send(&HostMsg::Bye(ByeReason::Kicked)).unwrap();
    io.close(grant.session_id, Ok(())).await.unwrap();
    drop(link);

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut written = false;
    while Instant::now() < deadline {
        let logs = cluster
            .broker
            .store()
            .list_connection_logs(20, 0)
            .await
            .unwrap();
        if logs.iter().any(|r| {
            r.session_id == sid_hex
                && r.ended_at.is_some()
                && r.relay_node_id.as_deref() == Some(edge_a.as_str())
                && r.relay_bytes > 0
        }) {
            written = true;
            break;
        }
        sleep(Duration::from_millis(40)).await;
    }
    assert!(
        written,
        "SessionEnded should write connection log for edge session"
    );
    cluster.shutdown().await;
}

#[tokio::test]
async fn primary_edge_failure_deterministic_fallback_to_secondary() {
    let mut cluster = TestCluster::start(ServerMode::Control).await;
    let (edge_a, h_a) = cluster.add_and_start_edge("edge-primary", "ap-east").await;
    let (edge_b, h_b) = cluster.add_and_start_edge("edge-backup", "us-west").await;
    cluster.edges.push(h_b);

    let (mut host, reclaim) = register_host(&cluster.link_cfg).await;
    let (host_router, _host_router) = Router::start(&host.conn);
    write_msg(
        &mut host.send,
        &ClientMsg::ReportLatency {
            latencies: vec![
                NodeLatency {
                    node_id: edge_a.clone(),
                    rtt_ms: 5,
                },
                NodeLatency {
                    node_id: edge_b.clone(),
                    rtt_ms: 70,
                },
            ],
        },
    )
    .await
    .unwrap();
    sleep(Duration::from_millis(50)).await;

    let mut ctrl = connect_signal(&cluster.link_cfg, Role::Controller, None)
        .await
        .unwrap();
    let (ctrl_router, _ctrl_router) = Router::start(&ctrl.conn);
    write_msg(
        &mut ctrl.send,
        &ClientMsg::ReportLatency {
            latencies: vec![
                NodeLatency {
                    node_id: edge_a.clone(),
                    rtt_ms: 5,
                },
                NodeLatency {
                    node_id: edge_b.clone(),
                    rtt_ms: 70,
                },
            ],
        },
    )
    .await
    .unwrap();

    let (initiator, init) = initiate_e2ee(reclaim.code);
    let grant = ask_connect(&mut ctrl, 1, reclaim.code, init, None)
        .await
        .unwrap();
    assert_eq!(grant.relays[0].node_id, edge_a);
    assert_eq!(grant.relays[1].node_id, edge_b);

    let inc_msg = next_incoming(&mut host).await;
    let inc = build_incoming(&host, &host_router, reclaim.code, inc_msg);

    // Kill primary edge immediately before either peer completes QUIC handshake to edge_a.
    let _ = h_a.shutdown.send(true);
    let _ = h_a.join.await;

    let gate = KnownGate(Identity::generate());
    let (io_res, link_res) = timeout(Duration::from_secs(10), async {
        tokio::join!(
            HostStreams::open(&inc, 2, 16, &gate),
            establish_with_relays(
                &ctrl.endpoint,
                &ctrl_router,
                &ctrl.conn,
                grant.session_id,
                &grant.relays,
                initiator
            )
        )
    })
    .await
    .expect("fallback to secondary edge should finish within 10s");

    let (io, _) = io_res.unwrap();
    let mut link = link_res.unwrap();
    io.out
        .send(&HostMsg::Clipboard {
            text: "fallback-edge-b".into(),
        })
        .unwrap();
    let got = timeout(Duration::from_secs(3), link.receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        got,
        FromHost::Control(HostMsg::Clipboard { ref text }) if text == "fallback-edge-b"
    ));

    let sid_hex = format!("{:016x}", grant.session_id);
    let broker = cluster.broker.clone();
    wait_until(
        "fallback heartbeat updates active session to edge_b",
        Duration::from_secs(6),
        || {
            broker.active_sessions_snapshot().iter().any(|s| {
                s.session_id == sid_hex && s.relay_node_id.as_deref() == Some(edge_b.as_str())
            })
        },
    )
    .await;

    io.out.send(&HostMsg::Bye(ByeReason::Kicked)).unwrap();
    io.close(grant.session_id, Ok(())).await.unwrap();
    drop(link);
    cluster.shutdown().await;
}

#[tokio::test]
async fn drain_preserves_existing_blocks_new_and_kick_writes_connection_log() {
    let mut cluster = TestCluster::start(ServerMode::Control).await;
    let (edge_a, h_a) = cluster.add_and_start_edge("edge-drain-a", "ap-east").await;
    let (edge_b, h_b) = cluster.add_and_start_edge("edge-drain-b", "us-west").await;
    cluster.edges.push(h_a);
    cluster.edges.push(h_b);

    let (mut host, reclaim) = register_host(&cluster.link_cfg).await;
    let (host_router, _host_router) = Router::start(&host.conn);
    write_msg(
        &mut host.send,
        &ClientMsg::ReportLatency {
            latencies: vec![
                NodeLatency {
                    node_id: edge_a.clone(),
                    rtt_ms: 4,
                },
                NodeLatency {
                    node_id: edge_b.clone(),
                    rtt_ms: 60,
                },
            ],
        },
    )
    .await
    .unwrap();
    sleep(Duration::from_millis(50)).await;

    let mut ctrl = connect_signal(&cluster.link_cfg, Role::Controller, None)
        .await
        .unwrap();
    let (ctrl_router, _ctrl_router) = Router::start(&ctrl.conn);
    write_msg(
        &mut ctrl.send,
        &ClientMsg::ReportLatency {
            latencies: vec![
                NodeLatency {
                    node_id: edge_a.clone(),
                    rtt_ms: 4,
                },
                NodeLatency {
                    node_id: edge_b.clone(),
                    rtt_ms: 60,
                },
            ],
        },
    )
    .await
    .unwrap();

    // Establish S1 on edge_a.
    let (init1_s, init1) = initiate_e2ee(reclaim.code);
    let grant1 = ask_connect(&mut ctrl, 1, reclaim.code, init1, None)
        .await
        .unwrap();
    assert_eq!(grant1.relays[0].node_id, edge_a);
    let inc1_msg = next_incoming(&mut host).await;
    let inc1 = build_incoming(&host, &host_router, reclaim.code, inc1_msg);
    let gate = KnownGate(Identity::generate());
    let (io1, link1) = tokio::join!(
        HostStreams::open(&inc1, 2, 16, &gate),
        establish_with_relays(
            &ctrl.endpoint,
            &ctrl_router,
            &ctrl.conn,
            grant1.session_id,
            &grant1.relays,
            init1_s
        )
    );
    let (io1, _) = io1.unwrap();
    let mut link1 = link1.unwrap();

    // Put edge_a into Drain mode: S1 must keep working, while new S2 routes to edge_b.
    let updated = cluster
        .broker
        .store()
        .update_relay_node(
            &edge_a,
            UpdateRelayNodeParams {
                draining: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    cluster.broker.nodes().sync_record(updated);
    sleep(Duration::from_millis(80)).await;

    io1.out
        .send(&HostMsg::Clipboard {
            text: "still-alive-under-drain".into(),
        })
        .unwrap();
    let got1 = timeout(Duration::from_secs(3), link1.receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        got1,
        FromHost::Control(HostMsg::Clipboard { ref text }) if text == "still-alive-under-drain"
    ));

    let (init2_s, init2) = initiate_e2ee(reclaim.code);
    let grant2 = ask_connect(&mut ctrl, 2, reclaim.code, init2, None)
        .await
        .unwrap();
    assert_eq!(grant2.relays[0].node_id, edge_b);
    let inc2_msg = next_incoming(&mut host).await;
    let inc2 = build_incoming(&host, &host_router, reclaim.code, inc2_msg);
    let (io2, link2) = tokio::join!(
        HostStreams::open(&inc2, 2, 16, &gate),
        establish_with_relays(
            &ctrl.endpoint,
            &ctrl_router,
            &ctrl.conn,
            grant2.session_id,
            &grant2.relays,
            init2_s
        )
    );
    let (io2, _) = io2.unwrap();
    let mut link2 = link2.unwrap();
    io2.out
        .send(&HostMsg::Clipboard {
            text: "s2-on-edge-b".into(),
        })
        .unwrap();
    let got2 = timeout(Duration::from_secs(3), link2.receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        got2,
        FromHost::Control(HostMsg::Clipboard { ref text }) if text == "s2-on-edge-b"
    ));

    // Admin kick S1 -> edge closes connections immediately and SessionEnded writes logs.
    assert!(cluster.broker.force_kick_session(grant1.session_id));
    let closed = timeout(Duration::from_secs(4), async {
        loop {
            if link1.receiver.recv().await.is_err() {
                break;
            }
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "kicked edge session should close peer receiver"
    );

    let sid1_hex = format!("{:016x}", grant1.session_id);
    let mut ended_row = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let rows = cluster
            .broker
            .store()
            .list_connection_logs(20, 0)
            .await
            .unwrap();
        if let Some(row) = rows
            .into_iter()
            .find(|r| r.session_id == sid1_hex && r.ended_at.is_some() && r.relay_bytes > 0)
        {
            ended_row = Some(row);
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    let row = ended_row.expect("kicked edge session should persist final bytes and end_reason");
    assert_eq!(row.end_reason.as_deref(), Some("admin_kick"));
    assert_eq!(row.relay_node_id.as_deref(), Some(edge_a.as_str()));
    assert!(row.relay_bytes > 0);

    io2.out.send(&HostMsg::Bye(ByeReason::Kicked)).unwrap();
    io2.close(grant2.session_id, Ok(())).await.unwrap();
    drop(io1);
    drop(link2);
    cluster.shutdown().await;
}

#[tokio::test]
async fn control_mode_rejects_connect_when_no_healthy_edges() {
    let cluster = TestCluster::start(ServerMode::Control).await;
    let (_host, reclaim) = register_host(&cluster.link_cfg).await;
    let mut ctrl = connect_signal(&cluster.link_cfg, Role::Controller, None)
        .await
        .unwrap();
    let (_initiator, init) = initiate_e2ee(reclaim.code);
    let err = ask_connect(&mut ctrl, 1, reclaim.code, init, None)
        .await
        .unwrap_err();
    assert_eq!(err, ConnectError::NoRelayAvailable);
    cluster.shutdown().await;
}
