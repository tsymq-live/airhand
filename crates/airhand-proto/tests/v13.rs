use airhand_proto::handshake::{
    ControllerIntro, DeviceAction, HandshakeInit, HandshakeReply, HostVerdict, Pattern, Refusal,
    SessionMode,
};
use airhand_proto::media::{VIDEO_HEADER_LEN, VideoHeader};
use airhand_proto::minicbor::{Decode, Encode};
use airhand_proto::probe::{FLAG_RESP, PROBE_LEN, ProbePacket};
use airhand_proto::relay::{
    RelayAuth, RelayReady, RelayTicket, RelayTicketPayload, TICKET_SIGN_DOMAIN,
};
use airhand_proto::session::*;
use airhand_proto::signal::{
    AccountInfo, ClientHello, ClientMsg, ConnectError, NodeLatency, Peer, RelayAssignment,
    RelayNodeSummary, ServerHello, ServerMsg, SessionGrant,
};
use airhand_proto::terminal::{TermEvent, TermRequest};
use airhand_proto::{
    ALPN, CENTER_NODE_ID, DIRECT_ALPN, RELAY_ALPN, Role, SESSION_VERSION, SIGNAL_VERSION,
    SessionHeader, SessionLane, framing,
};

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn golden<T: Encode<()> + for<'b> Decode<'b, ()>>(value: T, expected: &str) {
    let wire = framing::to_vec(&value);
    assert_eq!(hex(&wire), expected);
    let decoded: T = framing::decode_known(&wire).unwrap();
    assert_eq!(framing::to_vec(&decoded), wire);
}

#[test]
fn protocol_versions_and_alpns() {
    assert_eq!(SIGNAL_VERSION, 13);
    assert_eq!(SESSION_VERSION, 3);
    assert_eq!(ALPN, b"airhand/2");
    assert_eq!(DIRECT_ALPN, b"airhand-direct/2");
    assert_eq!(RELAY_ALPN, b"airhand-relay/2");
    assert_eq!(TICKET_SIGN_DOMAIN, b"airhand-relay-ticket-v2\0");
}

#[test]
fn signal_and_handshake_layout() {
    golden(
        ClientHello::new(Role::Host, "PC".into(), "W".into()),
        "840d006250436157",
    );
    golden(
        ClientHello::new(Role::Controller, "PC".into(), "W".into())
            .with_auth_token(Some("tok".into())),
        "850d01625043615763746f6b",
    );
    golden(ServerHello::new(None), "850df6f6f680");
    golden(ServerHello::new(Some(0)), "850d00f6f680");
    golden(
        ServerHello::new(None)
            .with_api_url(Some("https://a".into()))
            .with_account(Some(AccountInfo {
                user_id: "u".into(),
                username: "a".into(),
            })),
        "850df66968747470733a2f2f61826175616180",
    );
    golden(
        ClientMsg::Register {
            reclaim: None,
            keep: true,
            rekey: false,
            host_key: None,
        },
        "820083f6f5f4",
    );
    golden(
        ClientMsg::Register {
            reclaim: None,
            keep: true,
            rekey: false,
            host_key: Some([1; 32]),
        },
        &format!("820084f6f5f45820{}", "01".repeat(32)),
    );
    golden(
        ClientMsg::Connect {
            req_id: 7,
            code: 123456,
            resume: None,
            init: vec![1, 2],
            preferred_node: None,
        },
        "820184071a0001e240f6420102",
    );
    golden(
        ClientMsg::Rekey { secret: [7; 16] },
        "8203815007070707070707070707070707070707",
    );
    golden(
        ClientMsg::Authenticate {
            token: Some("tok".into()),
        },
        "82048163746f6b",
    );
    golden(
        ServerMsg::connect_result(1, Err(ConnectError::GuestRelayDisabled)),
        "8201820182018105",
    );
    golden(
        ServerMsg::connect_result(3, Err(ConnectError::NoRelayAvailable)),
        "8201820382018106",
    );
    golden(
        ServerMsg::Incoming {
            session_id: 1,
            peer: Peer {
                name: "PC".into(),
                ip: "127.0.0.1".parse().unwrap(),
            },
            observed: "127.0.0.1:4433".parse().unwrap(),
            init: vec![1, 2],
            file_limit: Some(1024),
            same_account: true,
            relays: Vec::new(),
        },
        "82028701826250438200447f000001820082447f000001191151420102190400f580",
    );
    golden(
        ServerMsg::connect_result(
            2,
            Ok(SessionGrant {
                session_id: 1,
                host_name: "PC".into(),
                host_os: "W".into(),
                resume: [7; 16],
                observed: "127.0.0.1:4433".parse().unwrap(),
                file_limit: Some(1024),
                guest_throttled: true,
                relays: Vec::new(),
            }),
        ),
        "82018202820081880162504361575007070707070707070707070707070707820082447f000001191151190400f580",
    );
    golden(
        ServerMsg::AuthResult {
            account: Some(AccountInfo {
                user_id: "u".into(),
                username: "a".into(),
            }),
        },
        "8205818261756161",
    );
    golden(
        ServerMsg::DeviceStatus {
            device_id: "d".into(),
            code: 123456,
            online: true,
            name: "PC".into(),
            os: "W".into(),
        },
        "82068561641a0001e240f56250436157",
    );
    golden(
        ServerMsg::DeviceUnbound {
            device_id: "d".into(),
        },
        "8207816164",
    );
    let node = RelayNodeSummary {
        id: "edge-hk-1".into(),
        name: "Hong Kong 1".into(),
        region: "ap-east".into(),
        addr: "hk1.example.com:4433".into(),
        cert_fp: "ab".repeat(32),
    };
    let hello_with_nodes = ServerHello::new(Some(1024)).with_relay_nodes(vec![node.clone()]);
    let hello_wire = framing::to_vec(&hello_with_nodes);
    let hello_dec: ServerHello = framing::decode_known(&hello_wire).unwrap();
    assert_eq!(framing::to_vec(&hello_dec), hello_wire);
    assert_eq!(hello_dec.relay_nodes.len(), 1);
    assert_eq!(hello_dec.relay_nodes[0].id, "edge-hk-1");

    let report_lat = ClientMsg::ReportLatency {
        latencies: vec![NodeLatency {
            node_id: "edge-hk-1".into(),
            rtt_ms: 28,
            loss_pct: None,
        }],
    };
    let lat_wire = framing::to_vec(&report_lat);
    let lat_dec: ClientMsg = framing::decode_known(&lat_wire).unwrap();
    assert_eq!(framing::to_vec(&lat_dec), lat_wire);

    let relay_push = ServerMsg::RelayNodes {
        nodes: vec![node.clone()],
    };
    let push_wire = framing::to_vec(&relay_push);
    let push_dec: ServerMsg = framing::decode_known(&push_wire).unwrap();
    assert_eq!(framing::to_vec(&push_dec), push_wire);

    let assignment = RelayAssignment {
        node_id: "edge-hk-1".into(),
        addr: "hk1.example.com:4433".into(),
        cert_fp: "ab".repeat(32),
        ticket: vec![1, 2, 3, 4],
    };
    let connect_pref = ClientMsg::Connect {
        req_id: 9,
        code: 654321,
        resume: None,
        init: vec![9],
        preferred_node: Some("edge-hk-1".into()),
    };
    let pref_wire = framing::to_vec(&connect_pref);
    let pref_dec: ClientMsg = framing::decode_known(&pref_wire).unwrap();
    assert_eq!(framing::to_vec(&pref_dec), pref_wire);

    let grant_with_relay = ServerMsg::connect_result(
        9,
        Ok(SessionGrant {
            session_id: 42,
            host_name: "PC".into(),
            host_os: "W".into(),
            resume: [8; 16],
            observed: "127.0.0.1:4433".parse().unwrap(),
            file_limit: None,
            guest_throttled: false,
            relays: vec![
                assignment.clone(),
                RelayAssignment {
                    node_id: CENTER_NODE_ID.into(),
                    addr: String::new(),
                    cert_fp: String::new(),
                    ticket: Vec::new(),
                },
            ],
        }),
    );
    let grant_wire = framing::to_vec(&grant_with_relay);
    let grant_dec: ServerMsg = framing::decode_known(&grant_wire).unwrap();
    assert_eq!(framing::to_vec(&grant_dec), grant_wire);

    let ticket_payload = RelayTicketPayload {
        session_id: 42,
        node_id: "edge-hk-1".into(),
        role: Role::Controller,
        exp_unix: 1_900_000_000,
        max_relay_kbps: Some(4096),
        file_limit: Some(10_485_760),
        guest_throttled: false,
    };
    let payload_bytes = framing::to_vec(&ticket_payload);
    let ticket = RelayTicket {
        payload: payload_bytes.clone(),
        signature: [0x5a; 64],
    };
    let ticket_wire = framing::to_vec(&ticket);
    let auth = RelayAuth {
        ticket: ticket_wire.clone(),
    };
    assert_eq!(
        framing::decode_known::<RelayAuth>(&framing::to_vec(&auth)).unwrap(),
        auth
    );
    let ready = RelayReady {
        ok: false,
        reason: Some("expired".into()),
    };
    assert_eq!(
        framing::decode_known::<RelayReady>(&framing::to_vec(&ready)).unwrap(),
        ready
    );

    let req = ProbePacket::request(77, 12345).encode();
    assert_eq!(req.len(), PROBE_LEN);
    let resp = ProbePacket::make_response(&req).unwrap();
    assert_eq!(ProbePacket::decode(&resp).unwrap().flags, FLAG_RESP);
    golden(
        HandshakeInit {
            pattern: Pattern::Known,
            pake: None,
            noise: vec![1, 2, 3],
        },
        "8300f643010203",
    );
    golden(
        HandshakeReply {
            error: None,
            pake: None,
            noise: Some(vec![4, 5]),
            verdict: None,
        },
        "83f6f6420405",
    );
    golden(
        ControllerIntro {
            version: SESSION_VERSION,
            name: "PC".into(),
            os: "W".into(),
            settings: QualitySettings::default(),
            audio: true,
            view: vec![],
            privacy: false,
            mode: SessionMode::Desktop,
            virtual_display: None,
        },
        "8803625043615786181e190fa0190438f500f4f580f4f4",
    );
    golden(
        ControllerIntro {
            version: SESSION_VERSION,
            name: "PC".into(),
            os: "W".into(),
            settings: QualitySettings::default(),
            audio: false,
            view: vec![],
            privacy: false,
            mode: SessionMode::Terminal,
            virtual_display: None,
        },
        "8803625043615786181e190fa0190438f500f4f480f4f5",
    );
    golden(
        ControllerIntro {
            version: SESSION_VERSION,
            name: "PC".into(),
            os: "W".into(),
            settings: QualitySettings::default(),
            audio: false,
            view: vec![],
            privacy: false,
            mode: SessionMode::Application,
            virtual_display: None,
        },
        "8803625043615786181e190fa0190438f500f4f480f402",
    );
    golden(
        ControllerIntro {
            version: SESSION_VERSION,
            name: "PC".into(),
            os: "W".into(),
            settings: QualitySettings::default(),
            audio: true,
            view: vec![],
            privacy: false,
            mode: SessionMode::ViewOnly,
            virtual_display: None,
        },
        "8803625043615786181e190fa0190438f500f4f580f403",
    );
    golden(
        SessionMode::DeviceAction(DeviceAction::LockScreen),
        "820500",
    );
    golden(SessionMode::DeviceAction(DeviceAction::Restart), "820501");
    golden(SessionMode::DeviceAction(DeviceAction::Shutdown), "820502");
    golden(SessionMode::DeviceAction(DeviceAction::PowerMenu), "820503");
    assert!(framing::decode_known::<SessionMode>(&[0x82, 5, 4]).is_err());
    assert!(framing::decode_known::<SessionMode>(&[0x83, 5, 0, 1]).is_err());
    let unknown_mode = [
        0x88, 0x03, 0x62, 0x50, 0x43, 0x61, 0x57, 0x86, 0x18, 0x1e, 0x19, 0x0f, 0xa0, 0x19, 0x04,
        0x38, 0xf5, 0x00, 0xf4, 0xf5, 0x80, 0xf4, 0x18, 0x63,
    ];
    assert!(framing::decode_known::<ControllerIntro>(&unknown_mode).is_err());
    golden(
        ControllerIntro {
            version: SESSION_VERSION,
            name: "PC".into(),
            os: "W".into(),
            settings: QualitySettings::default(),
            audio: true,
            view: vec![],
            privacy: true,
            mode: SessionMode::Desktop,
            virtual_display: None,
        },
        "8803625043615786181e190fa0190438f500f4f580f5f4",
    );
    golden(
        HostVerdict {
            version: SESSION_VERSION,
            refused: None,
        },
        "8103",
    );
    golden(
        HostVerdict {
            version: SESSION_VERSION,
            refused: Some(Refusal::PairingRequired),
        },
        "820301",
    );
    golden(
        HostVerdict {
            version: SESSION_VERSION,
            refused: Some(Refusal::TerminalUnavailable),
        },
        "820302",
    );
    golden(
        HostVerdict {
            version: SESSION_VERSION,
            refused: Some(Refusal::ApplicationUnavailable),
        },
        "820305",
    );
}

#[test]
fn session_messages_layout() {
    golden(HostDatagram::Pong { t: 99 }, "8200811863");
    golden(HostDatagram::Probe { t: 7 }, "82018107");
    golden(ControllerDatagram::Ping { t: 5 }, "82008105");
    golden(ControllerDatagram::Echo { t: 7 }, "82028107");
    golden(
        ControllerDatagram::Ack {
            seq: 99,
            arrived: 1000,
            stream: 0,
        },
        "82018318631903e800",
    );
    golden(HostMsg::Bye(ByeReason::Kicked), "82068100");
    golden(
        HostMsg::DeviceAction(DeviceActionStatus::Accepted),
        "82158100",
    );
    golden(
        HostMsg::Terminal(Some(TermEvent::Output {
            id: 1,
            data: b"ok".to_vec(),
        })),
        "820e8182018201426f6b",
    );
    golden(
        ControllerMsg::Terminal(Some(TermRequest::Ack { id: 1, offset: 2 })),
        "820a818203820102",
    );
    golden(HostMsg::Clipboard { text: "hi".into() }, "820581626869");
    golden(
        HostMsg::Cursor {
            visibility: CursorVisibility::Hidden,
            shape: None,
        },
        "82048100",
    );
    let reference = CursorRef {
        slot: 2,
        generation: 7,
    };
    golden(
        HostMsg::Cursor {
            visibility: CursorVisibility::Shown,
            shape: Some(reference),
        },
        "82048201820207",
    );
    golden(
        HostMsg::Cursor {
            visibility: CursorVisibility::InFrame,
            shape: None,
        },
        "82048102",
    );
    golden(
        HostMsg::CursorImage {
            reference,
            image: CursorShape {
                width: 1,
                height: 1,
                hot_x: 0,
                hot_y: 0,
                rgba: vec![1, 2, 3, 4],
            },
        },
        "82078282020785010100004401020304",
    );
    golden(
        ControllerMsg::Input {
            t: 5,
            events: vec![InputEvent::ReleaseAll],
        },
        "8200820581820680",
    );
    golden(
        ControllerMsg::RequestKeyframe {
            after: 5,
            stream: 0,
        },
        "8202820500",
    );
    for (state, bytes) in [
        (MicState::Unsupported, "82098100"),
        (MicState::Ready, "82098101"),
        (MicState::Busy, "82098102"),
        (MicState::Failed, "82098103"),
        (MicState::Preparing, "82098104"),
        (MicState::NoDriver, "82098105"),
    ] {
        golden(
            HostMsg::Mic {
                state,
                detail: None,
            },
            bytes,
        );
    }
    golden(
        HostMsg::Mic {
            state: MicState::Failed,
            detail: Some("x".into()),
        },
        "820982036178",
    );
    golden(ControllerMsg::Mic { enabled: true }, "820681f5");
    golden(
        HostMsg::Privacy {
            state: PrivacyState::On,
            detail: None,
        },
        "820b8104",
    );
    golden(
        HostMsg::Privacy {
            state: PrivacyState::ScreenOnly,
            detail: None,
        },
        "820b8106",
    );
    golden(
        HostMsg::Privacy {
            state: PrivacyState::Failed,
            detail: Some("x".into()),
        },
        "820b82056178",
    );
    golden(ControllerMsg::Privacy { on: true }, "820981f5");
    golden(
        HostMsg::Gamepad {
            state: GamepadSupport::Ready,
            detail: None,
        },
        "820c8103",
    );
    golden(
        HostMsg::Gamepad {
            state: GamepadSupport::Failed,
            detail: Some("x".into()),
        },
        "820c82046178",
    );
    golden(
        HostMsg::Rumble {
            pad: 1,
            large: 200,
            small: 0,
        },
        "820d830118c800",
    );
    golden(
        ControllerMsg::Input {
            t: 5,
            events: vec![
                InputEvent::Gamepad {
                    pad: 0,
                    buttons: gamepad_buttons::A,
                    left_trigger: 255,
                    right_trigger: 0,
                    left_x: -1,
                    left_y: 1,
                    right_x: 0,
                    right_y: 0,
                },
                InputEvent::GamepadRemoved { pad: 2 },
            ],
        },
        "82008205828209880019100018ff0020010000820a8102",
    );
}

#[test]
fn lane_headers_keep_their_wire_encoding() {
    let id = 0x0102_0304_0506_0708;
    assert_eq!(
        hex(&SessionHeader::new(id, SessionLane::Control).encode()),
        "080706050403020100"
    );
    assert_eq!(
        hex(&SessionHeader::new(id, SessionLane::Bulk).encode()),
        "080706050403020101"
    );
    assert_eq!(
        hex(&SessionHeader::new(id, SessionLane::Video(0)).encode()),
        "080706050403020102"
    );
}

#[test]
fn fixed_video_header_and_reference_wire_encoding() {
    let h = VideoHeader {
        seq: 0x10,
        stream: 0,
        key: false,
        codec: Codec::H264,
        width: 8,
        height: 4,
        capture_us: 1,
        reference: Some(0x0f),
    };
    let enc = h.encode();
    assert_eq!(enc.len(), VIDEO_HEADER_LEN);
    assert_eq!(
        hex(&enc),
        "0102001c10000000080004000000000001000000000000000f000000"
    );

    let key = VideoHeader {
        seq: 1,
        stream: 2,
        key: true,
        codec: Codec::H264,
        width: 8,
        height: 4,
        capture_us: 1,
        reference: None,
    };
    assert_eq!(
        hex(&key.encode()),
        "0101001c010000000800040002000000010000000000000000000000"
    );
}

#[test]
fn frames_messages_keep_their_wire_encoding() {
    assert_eq!(
        hex(&framing::to_vec(&ControllerDatagram::Lost {
            decoded: 99,
            stream: 0
        })),
        "820382186300"
    );
}

#[test]
fn multi_display_formats_keep_their_wire_encoding() {
    assert_eq!(airhand_proto::MAX_STREAMS, 4);
    let h = SessionHeader::new(0x0102_0304_0506_0708, SessionLane::Video(1));
    assert_eq!(hex(&h.encode()), "080706050403020103");
    let ack = ControllerDatagram::Ack {
        seq: 5,
        arrived: 6,
        stream: 1,
    };
    assert_eq!(hex(&framing::to_vec(&ack)), "820183050601");
    let lost = ControllerDatagram::Lost {
        decoded: 7,
        stream: 3,
    };
    assert_eq!(hex(&framing::to_vec(&lost)), "8203820703");
    let keyframe = ControllerMsg::RequestKeyframe {
        after: 5,
        stream: 2,
    };
    assert_eq!(hex(&framing::to_vec(&keyframe)), "8202820502");
    let view = ControllerMsg::View {
        streams: vec![
            StreamView::display(1),
            StreamView {
                display: 0,
                max_short: 720,
            },
        ],
    };
    assert_eq!(hex(&framing::to_vec(&view)), "8207818282010082001902d0");
    let mv = ControllerMsg::Input {
        t: 0,
        events: vec![InputEvent::MouseMove {
            x: 0.5,
            y: 0.25,
            stream: 1,
        }],
    };
    assert_eq!(
        hex(&framing::to_vec(&mv)),
        "8200820081820083fa3f000000fa3e80000001"
    );
}

#[test]
fn application_session_messages() {
    golden(
        ControllerMsg::Application {
            id: None,
            size: None,
        },
        "821080",
    );
    golden(
        ControllerMsg::Application {
            id: Some(7),
            size: None,
        },
        "82108107",
    );
    golden(
        ControllerMsg::Application {
            id: Some(7),
            size: Some([800, 600]),
        },
        "8210820782190320190258",
    );
    golden(
        HostMsg::Applications {
            state: ApplicationState::Active,
            windows: vec![AppWindow {
                id: 7,
                title: "Test".into(),
                width: 800,
                height: 600,
                frame: None,
            }],
            first_seq: 12,
        },
        "8213830381840764546573741903201902580c",
    );
    golden(
        AppWindow {
            id: 7,
            title: "Test".into(),
            width: 800,
            height: 600,
            frame: Some(airhand_proto::session::AppFrame {
                resizable: true,
                maximized: false,
                caption_height: 30,
                drag: vec![[100, 600]],
            }),
        },
        "8507645465737419032019025884f5f4181e81821864190258",
    );
}

#[test]
fn file_formats_keep_their_wire_encoding() {
    use airhand_proto::files::{FileEntry, FileError, FileKind, FileMsg, reset};
    let h = SessionHeader::new(0x0102_0304_0506_0708, SessionLane::File);
    assert_eq!(hex(&h.encode()), "080706050403020106");
    assert_eq!((reset::CANCELLED, reset::RELAY_LIMIT), (0x10, 0x20));
    let offer = HostMsg::Files(Some(FileMsg::Offer {
        clip: 1,
        items: vec![FileEntry {
            path: vec!["a".into()],
            kind: FileKind::File,
            size: 3,
            mtime: None,
            target: None,
        }],
    }));
    assert_eq!(
        hex(&framing::to_vec(&offer)),
        "820a818200820181838161610003"
    );
    let image_offer = HostMsg::Files(Some(FileMsg::ImageOffer {
        clip: 5,
        size: 1234,
    }));
    assert_eq!(hex(&framing::to_vec(&image_offer)), "820a81820882051904d2");
    let fetch = ControllerMsg::Files(Some(FileMsg::Fetch {
        fetch: 2,
        clip: 1,
        path: vec!["a".into()],
        offset: 0,
        size: 3,
        mtime: Some(4),
        until: 5,
    }));
    assert_eq!(
        hex(&framing::to_vec(&fetch)),
        "820881820487020181616100030405"
    );
    let failed = HostMsg::Files(Some(FileMsg::Failed {
        fetch: 2,
        error: FileError::TooLarge,
    }));
    assert_eq!(hex(&framing::to_vec(&failed)), "820a818207820204");
}

#[test]
fn stream_reports_and_quality_keep_their_wire_encoding() {
    let report = VideoReport {
        frames: 60,
        stalled: 2,
    };
    let first = ControllerDatagram::Report { report, stream: 0 };
    assert_eq!(hex(&framing::to_vec(&first)), "82048282183c0200");
    let second = ControllerDatagram::Report { report, stream: 2 };
    assert_eq!(hex(&framing::to_vec(&second)), "82048282183c0202");
    let quality = QualitySettings::default();
    assert_eq!(
        hex(&framing::to_vec(&ControllerMsg::Settings(quality))),
        "82018186181e190fa0190438f500f4"
    );
    let cursor = QualitySettings {
        draw_cursor: true,
        ..quality
    };
    assert_eq!(
        hex(&framing::to_vec(&ControllerMsg::Settings(cursor))),
        "82018186181e190fa0190438f500f5"
    );
}

#[test]
fn virtual_display_layout() {
    golden(
        VirtualDisplayConfig { on: true, position: Some(3), ..Default::default() },
        "85f50000f603",
    );
    golden(
        VirtualDisplayConfig {
            on: true,
            width: 0,
            height: 0,
            scale: Some(150),
            position: None,
        },
        "84f500001896",
    );
    golden(
        ControllerMsg::VirtualDisplay {
            on: true,
            width: 1920,
            height: 1080,
            scale: Some(125),
            position: None,
        },
        "820b84f5190780190438187d",
    );
    golden(
        VirtualDisplayConfig {
            on: false,
            width: 0,
            height: 0,
            scale: None,
            position: None,
        },
        "83f40000",
    );
    golden(
        VirtualDisplayConfig {
            on: true,
            width: 0,
            height: 0,
            scale: None,
            position: None,
        },
        "83f50000",
    );
    golden(
        VirtualDisplayConfig {
            on: true,
            width: 2560,
            height: 1440,
            scale: None,
            position: None,
        },
        "83f5190a001905a0",
    );
    golden(
        HostMsg::VirtualDisplay {
            state: VirtualDisplayState::On,
            display: Some(2),
            width: 1920,
            height: 1080,
            detail: None,
        },
        "820f840302190780190438",
    );
    golden(
        HostMsg::VirtualDisplay {
            state: VirtualDisplayState::Unavailable,
            display: None,
            width: 0,
            height: 0,
            detail: None,
        },
        "820f8400f60000",
    );
    golden(
        ControllerMsg::VirtualDisplay {
            on: true,
            width: 1920,
            height: 1080,
            scale: None,
            position: None,
        },
        "820b83f5190780190438",
    );
    golden(
        ControllerMsg::VirtualDisplay {
            on: false,
            width: 0,
            height: 0,
            scale: None,
            position: None,
        },
        "820b83f40000",
    );
    let intro_none = ControllerIntro {
        version: SESSION_VERSION,
        name: "c".into(),
        os: "L".into(),
        settings: QualitySettings::default(),
        audio: false,
        view: vec![],
        privacy: false,
        mode: SessionMode::Desktop,
        virtual_display: None,
    };
    let wire_none = framing::to_vec(&intro_none);
    let intro_some = ControllerIntro {
        virtual_display: Some(VirtualDisplayConfig {
            on: true,
            width: 1920,
            height: 1080,
            scale: None,
            position: None,
        }),
        ..intro_none.clone()
    };
    let wire_some = framing::to_vec(&intro_some);
    assert!(wire_some.len() > wire_none.len());
    let decoded: ControllerIntro = framing::decode_known(&wire_some).unwrap();
    assert_eq!(decoded, intro_some);
}

#[test]
fn unlock_layout() {
    golden(
        HostMsg::Unlock {
            state: UnlockState::Unlocked,
            detail: None,
        },
        "82108100",
    );
    golden(
        HostMsg::Unlock {
            state: UnlockState::Blocked,
            detail: Some("x".into()),
        },
        "821082036178",
    );
    golden(
        ControllerMsg::UnlockPin {
            pin: "1234".into(),
        },
        "820c816431323334",
    );
}

#[test]
fn media_path_layout() {
    golden(HostMsg::MediaPath { direct: true }, "821481f5");
    let wire = framing::to_vec(&HostMsg::MediaPath { direct: false });
    let decoded: HostMsg = framing::decode_known(&wire).unwrap();
    assert!(matches!(decoded, HostMsg::MediaPath { direct: false }));
}

#[test]
fn host_mute_layout() {
    golden(ControllerMsg::HostMute { on: true }, "821181f5");
    golden(
        HostMsg::HostMute {
            on: true,
            failed: false,
        },
        "821682f5f4",
    );
}

#[test]
fn session_debug_signal_layout() {
    let req = ServerMsg::SessionDebugRequest {
        req_id: 42,
        session_id: 0x0123_4567_89ab_cdef,
    };
    let req_wire = framing::to_vec(&req);
    let req_dec: ServerMsg = framing::decode_known(&req_wire).unwrap();
    assert_eq!(framing::to_vec(&req_dec), req_wire);
    assert!(matches!(
        req_dec,
        ServerMsg::SessionDebugRequest {
            req_id: 42,
            session_id: 0x0123_4567_89ab_cdef
        }
    ));

    let env = airhand_proto::debug::PeerDebugEnvelope {
        found: true,
        host: Some(airhand_proto::debug::HostSessionDebug {
            hostname: "win-box".into(),
            os: "Windows".into(),
            version: "0.5.0".into(),
            platform: "windows".into(),
            session_kind: "desktop".into(),
            ..Default::default()
        }),
        controller: None,
        error: None,
    };
    let json = serde_json::to_string(&env).unwrap();
    let rep = ClientMsg::SessionDebugReport {
        req_id: 42,
        session_id: 0x0123_4567_89ab_cdef,
        payload_json: json.clone(),
    };
    let rep_wire = framing::to_vec(&rep);
    let rep_dec: ClientMsg = framing::decode_known(&rep_wire).unwrap();
    assert_eq!(framing::to_vec(&rep_dec), rep_wire);
    match rep_dec {
        ClientMsg::SessionDebugReport {
            req_id,
            session_id,
            payload_json,
        } => {
            assert_eq!(req_id, 42);
            assert_eq!(session_id, 0x0123_4567_89ab_cdef);
            let parsed: airhand_proto::debug::PeerDebugEnvelope =
                serde_json::from_str(&payload_json).unwrap();
            assert_eq!(parsed, env);
        }
        other => panic!("unexpected msg: {other:?}"),
    }
}

#[test]
fn direct_offer_nat_info_and_reflex_layout() {
    use airhand_proto::probe::{REFLEX_LEN, ReflexPacket};
    use std::net::SocketAddr;

    let addr: SocketAddr = "203.0.113.10:41234".parse().unwrap();
    let offer = DirectOffer {
        round: 2,
        addrs: vec![addr],
        cert: [0xaa; 32],
        nat: DirectNatInfo {
            kind: NAT_SYMMETRIC_SEQ,
            port_delta: 4,
        },
    };
    let wire = framing::to_vec(&offer);
    assert_eq!(wire[0], 0x84);
    let roundtrip: DirectOffer = framing::decode_known(&wire).unwrap();
    assert_eq!(roundtrip, offer);

    let req = ReflexPacket::encode_request(987654321);
    assert_eq!(req.len(), REFLEX_LEN);
    let nonce = ReflexPacket::decode_request(&req).unwrap();
    assert_eq!(nonce, 987654321);
    let resp = ReflexPacket::encode_response(nonce, addr);
    assert_eq!(resp.len(), REFLEX_LEN);
    assert_eq!(ReflexPacket::decode_response(&resp), Some((nonce, addr)));
}

#[test]
fn riv_video_capabilities_are_opaque_and_local_to_riv() {
    let mut q = QualitySettings {
        codec: Codec::Riv,
        ..Default::default()
    };
    assert_eq!(q.riv_video_mask, 0);
    for bits in 0..=u8::MAX {
        q.riv_video_mask = bits;
        let wire = framing::to_vec(&(q, true));
        let (new, audio): (QualitySettings, bool) = framing::decode_known(&wire).unwrap();
        assert_eq!((new.sanitized(), audio), (q, true));
    }
    q.codec = Codec::AV1;
    assert_eq!(q.sanitized().riv_video_mask, 0);
}

#[test]
fn paused_video_is_a_trailing_extension_of_the_old_quality_settings() {
    // 与旧被控端一样只解前六项，不能把暂停误读成画光标，也不能影响握手里的下一项。
    #[derive(Decode)]
    struct Legacy {
        #[n(0)]
        fps: u8,
        #[n(1)]
        bitrate: u32,
        #[n(5)]
        draw_cursor: bool,
    }
    for draw_cursor in [false, true] {
        let paused = QualitySettings {
            fps: 5,
            bitrate_kbps: 417,
            draw_cursor,
            video_paused: true,
            ..Default::default()
        };
        let wire = framing::to_vec(&(paused, true));
        let (old, audio): (Legacy, bool) = framing::decode_known(&wire).unwrap();
        assert_eq!(
            (old.fps, old.bitrate, old.draw_cursor, audio),
            (5, 417, draw_cursor, true)
        );
        let (new, _): (QualitySettings, bool) = framing::decode_known(&wire).unwrap();
        assert_eq!(new.sanitized(), paused);
    }
}

#[test]
fn node_probe_loss_is_optional_and_preserves_measured_rtt() {
    #[derive(Encode, Decode)]
    struct OldLatency {
        #[n(0)]
        id: String,
        #[n(1)]
        rtt: u32,
    }
    let old = OldLatency { id: "edge".into(), rtt: 18 };
    let mut lat: NodeLatency = framing::decode_known(&framing::to_vec(&old)).unwrap();
    assert_eq!(lat.loss_pct, None);
    assert_eq!(lat.route_cost_ms(), 18);
    lat.loss_pct = Some(33);
    assert!(lat.route_cost_ms() > 60);
    let legacy: OldLatency = framing::decode_known(&framing::to_vec(&lat)).unwrap();
    assert_eq!(legacy.rtt, 18);
    assert_eq!(legacy.id, "edge");
}
