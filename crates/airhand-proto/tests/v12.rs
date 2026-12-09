use airhand_proto::handshake::{
    Confirm, ControllerIntro, HandshakeInit, HostVerdict, Pattern, Refusal,
};
use airhand_proto::media::VideoHeader;
use airhand_proto::minicbor::{Decode, Encode};
use airhand_proto::probe::{FLAG_RESP, PROBE_LEN, ProbePacket};
use airhand_proto::relay::{RelayAuth, RelayReady, RelayTicket, RelayTicketPayload};
use airhand_proto::session::*;
use airhand_proto::signal::{
    AccountInfo, ClientHello, ClientMsg, ConnectError, NodeLatency, Peer, RelayAssignment,
    RelayNodeSummary, ServerHello, ServerMsg, SessionGrant,
};
use airhand_proto::terminal::{TermEvent, TermRequest};
use airhand_proto::{
    CENTER_NODE_ID, RELAY_ALPN, Role, SESSION_VERSION, SessionHeader, SessionLane, framing,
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
fn signal_and_handshake_layout() {
    golden(
        ClientHello::new(Role::Host, "PC".into(), "W".into()),
        "840c006250436157",
    );
    golden(
        ClientHello::new(Role::Controller, "PC".into(), "W".into())
            .with_auth_token(Some("tok".into())),
        "850c01625043615763746f6b",
    );
    golden(ServerHello::new(None), "810c");
    golden(ServerHello::new(Some(0)), "820c00");
    golden(
        ServerHello::new(None)
            .with_api_url(Some("https://a".into()))
            .with_account(Some(AccountInfo {
                user_id: "u".into(),
                username: "a".into(),
            })),
        "840cf66968747470733a2f2f618261756161",
    );
    golden(
        ClientMsg::Register {
            reclaim: None,
            keep: true,
            rekey: false,
            host_key: None,
        },
        "820183f6f5f4",
    );
    golden(
        ClientMsg::Register {
            reclaim: None,
            keep: true,
            rekey: false,
            host_key: Some([1; 32]),
        },
        &format!("820184f6f5f45820{}", "01".repeat(32)),
    );
    golden(
        ClientMsg::Connect {
            req_id: 7,
            code: 123456,
            resume: None,
            init: vec![1, 2],
            preferred_node: None,
        },
        "820284071a0001e240f6420102",
    );
    golden(
        ClientMsg::Rekey { secret: [7; 16] },
        "8204815007070707070707070707070707070707",
    );
    golden(
        ClientMsg::Authenticate {
            token: Some("tok".into()),
        },
        "82058163746f6b",
    );
    golden(
        ServerMsg::connect_result(1, Err(ConnectError::GuestRelayDisabled)),
        "82028301f605",
    );
    golden(
        ServerMsg::connect_result(3, Err(ConnectError::NoRelayAvailable)),
        "82028303f606",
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
        "82038601826250438200447f000001820082447f000001191151420102190400f5",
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
        "82028202870162504361575007070707070707070707070707070707820082447f000001191151190400f5",
    );
    golden(
        ServerMsg::AuthResult {
            account: Some(AccountInfo {
                user_id: "u".into(),
                username: "a".into(),
            }),
        },
        "8206818261756161",
    );
    golden(
        ServerMsg::DeviceStatus {
            device_id: "d".into(),
            code: 123456,
            online: true,
            name: "PC".into(),
            os: "W".into(),
        },
        "82078561641a0001e240f56250436157",
    );
    golden(
        ServerMsg::DeviceUnbound {
            device_id: "d".into(),
        },
        "8208816164",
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

    assert_eq!(RELAY_ALPN, b"airhand-relay/1");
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
        "a200000243010203",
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
            terminal: false,
            virtual_display: None,
        },
        "8602625043615785181e190fa0190438f500f580",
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
            terminal: true,
            virtual_display: None,
        },
        "8802625043615785181e190fa0190438f500f480f4f5",
    );
    golden(
        ControllerIntro {
            version: SESSION_VERSION,
            name: "PC".into(),
            os: "W".into(),
            settings: QualitySettings::default(),
            audio: true,
            view: vec![],
            privacy: true,
            terminal: false,
            virtual_display: None,
        },
        "8702625043615785181e190fa0190438f500f580f5",
    );
    golden(
        HostVerdict {
            version: SESSION_VERSION,
            refused: None,
        },
        "8102",
    );
    golden(
        HostVerdict {
            version: SESSION_VERSION,
            refused: Some(Refusal::PairingRequired),
        },
        "820201",
    );
    golden(
        HostVerdict {
            version: SESSION_VERSION,
            refused: Some(Refusal::TerminalUnavailable),
        },
        "820202",
    );
    golden(Confirm::default(), "a0");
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
        "82018218631903e8",
    );
    golden(HostMsg::Bye(ByeReason::Kicked), "82098100");
    golden(
        HostMsg::Terminal(Some(TermEvent::Output {
            id: 1,
            data: b"ok".to_vec(),
        })),
        "82118182018201426f6b",
    );
    golden(
        ControllerMsg::Terminal(Some(TermRequest::Ack { id: 1, offset: 2 })),
        "820e818203820102",
    );
    golden(HostMsg::Clipboard { text: "hi".into() }, "820881626869");
    golden(
        HostMsg::Cursor {
            visibility: CursorVisibility::Hidden,
            shape: None,
        },
        "82078100",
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
        "82078201820207",
    );
    golden(
        HostMsg::Cursor {
            visibility: CursorVisibility::InFrame,
            shape: None,
        },
        "82078102",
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
        "820a8282020785010100004401020304",
    );
    golden(
        ControllerMsg::Input {
            t: 5,
            events: vec![InputEvent::ReleaseAll],
        },
        "8201820581820680",
    );
    golden(
        ControllerMsg::RequestKeyframe {
            after: 5,
            stream: 0,
        },
        "82048105",
    );
    golden(
        HostMsg::Mic {
            state: MicState::Ready,
            detail: None,
        },
        "820c8102",
    );
    golden(
        HostMsg::Mic {
            state: MicState::Failed,
            detail: Some("x".into()),
        },
        "820c82046178",
    );
    for (state, bytes) in [
        (MicState::SteamMissing, "820c8105"),
        (MicState::Preparing, "820c8106"),
        (MicState::SetupFailed, "820c8107"),
        (MicState::NoDriver, "820c8108"),
    ] {
        golden(
            HostMsg::Mic {
                state,
                detail: None,
            },
            bytes,
        );
    }
    golden(ControllerMsg::Mic { enabled: true }, "820a81f5");
    golden(
        HostMsg::Privacy {
            state: PrivacyState::On,
            detail: None,
        },
        "820e8104",
    );
    golden(
        HostMsg::Privacy {
            state: PrivacyState::Failed,
            detail: Some("x".into()),
        },
        "820e82056178",
    );
    golden(ControllerMsg::Privacy { on: true }, "820d81f5");
    golden(
        HostMsg::Gamepad {
            state: GamepadSupport::Ready,
            detail: None,
        },
        "820f8103",
    );
    golden(
        HostMsg::Gamepad {
            state: GamepadSupport::Failed,
            detail: Some("x".into()),
        },
        "820f82046178",
    );
    golden(
        HostMsg::Rumble {
            pad: 1,
            large: 200,
            small: 0,
        },
        "8210830118c800",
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
        "82018205828209880019100018ff0020010000820a8102",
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
fn the_reference_extension_keeps_its_wire_encoding() {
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
    assert_eq!(
        hex(&h.encode()),
        "0100001e100000000800040000000000010000000000000001040f000000"
    );
}

#[test]
fn frames_messages_keep_their_wire_encoding() {
    assert_eq!(
        hex(&framing::to_vec(&ControllerDatagram::Lost {
            decoded: 99,
            stream: 0
        })),
        "8203811863"
    );
}

#[test]
fn multi_display_formats_keep_their_wire_encoding() {
    assert_eq!(airhand_proto::MAX_STREAMS, 4);
    let h = SessionHeader::new(0x0102_0304_0506_0708, SessionLane::Video(1));
    assert_eq!(hex(&h.encode()), "080706050403020103");
    let v = VideoHeader {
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
        hex(&v.encode()),
        "010100180100000008000400020000000100000000000000"
    );
    let ack = ControllerDatagram::Ack {
        seq: 5,
        arrived: 6,
        stream: 1,
    };
    assert_eq!(
        hex(&framing::to_vec(&ack)),
        "8201830506 01".replace(' ', "")
    );
    let lost = ControllerDatagram::Lost {
        decoded: 7,
        stream: 3,
    };
    assert_eq!(hex(&framing::to_vec(&lost)), "8203820703");
    let keyframe = ControllerMsg::RequestKeyframe {
        after: 5,
        stream: 2,
    };
    assert_eq!(hex(&framing::to_vec(&keyframe)), "8204820502");
    let view = ControllerMsg::View {
        streams: vec![
            StreamView::display(1),
            StreamView {
                display: 0,
                max_short: 720,
            },
        ],
    };
    assert_eq!(
        hex(&framing::to_vec(&view)),
        "820b81828201008200 1902d0".replace(' ', "")
    );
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
        "8201820081820083fa3f000000fa3e80000001"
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
        png: false,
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
        "820d818200820181838161610003"
    );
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
        "820c818204870201816161000304 05".replace(' ', "")
    );
    let failed = HostMsg::Files(Some(FileMsg::Failed {
        fetch: 2,
        error: FileError::TooLarge,
    }));
    assert_eq!(hex(&framing::to_vec(&failed)), "820d818207820204");
}

#[test]
fn stream_reports_and_quality_keep_their_wire_encoding() {
    let report = VideoReport {
        frames: 60,
        stalled: 2,
    };
    let first = ControllerDatagram::Report { report, stream: 0 };
    assert_eq!(hex(&framing::to_vec(&first)), "82048182183c02");
    let second = ControllerDatagram::Report { report, stream: 2 };
    assert_eq!(hex(&framing::to_vec(&second)), "82048282183c0202");
    let quality = QualitySettings::default();
    assert_eq!(
        hex(&framing::to_vec(&ControllerMsg::Settings(quality))),
        "82038185181e190fa0190438f500"
    );
    let cursor = QualitySettings {
        draw_cursor: true,
        ..quality
    };
    assert_eq!(
        hex(&framing::to_vec(&ControllerMsg::Settings(cursor))),
        "82038186181e190fa0190438f500f5"
    );
}

#[test]
fn virtual_display_layout() {
    golden(
        VirtualDisplayConfig {
            on: false,
            width: 0,
            height: 0,
        },
        "80",
    );
    golden(
        VirtualDisplayConfig {
            on: true,
            width: 0,
            height: 0,
        },
        "81f5",
    );
    golden(
        VirtualDisplayConfig {
            on: true,
            width: 2560,
            height: 1440,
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
        "8212840302190780190438",
    );
    golden(
        HostMsg::VirtualDisplay {
            state: VirtualDisplayState::Unavailable,
            display: None,
            width: 0,
            height: 0,
            detail: None,
        },
        "82128100",
    );
    golden(
        ControllerMsg::VirtualDisplay {
            on: true,
            width: 1920,
            height: 1080,
        },
        "820f83f5190780190438",
    );
    golden(
        ControllerMsg::VirtualDisplay {
            on: false,
            width: 0,
            height: 0,
        },
        "820f81f4",
    );
    let intro_none = ControllerIntro {
        version: SESSION_VERSION,
        name: "c".into(),
        os: "L".into(),
        settings: QualitySettings::default(),
        audio: false,
        view: vec![],
        privacy: false,
        terminal: false,
        virtual_display: None,
    };
    let wire_none = framing::to_vec(&intro_none);
    let intro_some = ControllerIntro {
        virtual_display: Some(VirtualDisplayConfig {
            on: true,
            width: 1920,
            height: 1080,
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
        "82138100",
    );
    golden(
        HostMsg::Unlock {
            state: UnlockState::Blocked,
            detail: Some("x".into()),
        },
        "821382036178",
    );
    golden(
        ControllerMsg::UnlockPin {
            pin: "1234".into(),
        },
        "8210816431323334",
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
            version: "0.4.2".into(),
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
fn direct_offer_nat_info_cbor_compat_and_reflex_layout() {
    use airhand_proto::probe::{REFLEX_LEN, ReflexPacket};
    use std::net::SocketAddr;

    #[derive(Encode, Decode, Debug, PartialEq, Eq)]
    struct LegacyDirectOffer {
        #[n(0)]
        round: u32,
        #[n(1)]
        addrs: Vec<SocketAddr>,
        #[cbor(n(2), with = "minicbor::bytes")]
        cert: [u8; 32],
    }

    let addr: SocketAddr = "203.0.113.10:41234".parse().unwrap();
    let legacy = LegacyDirectOffer {
        round: 2,
        addrs: vec![addr],
        cert: [0xaa; 32],
    };
    let legacy_wire = framing::to_vec(&legacy);
    assert_eq!(legacy_wire[0], 0x83);

    let decoded_new: DirectOffer = framing::decode_known(&legacy_wire).unwrap();
    assert_eq!(decoded_new.round, 2);
    assert_eq!(decoded_new.addrs, vec![addr]);
    assert_eq!(decoded_new.cert, [0xaa; 32]);
    assert_eq!(decoded_new.nat, None);
    assert_eq!(framing::to_vec(&decoded_new), legacy_wire);

    let modern = DirectOffer {
        round: 2,
        addrs: vec![addr],
        cert: [0xaa; 32],
        nat: Some(DirectNatInfo {
            kind: NAT_SYMMETRIC_SEQ,
            port_delta: 4,
            caps: DIRECT_CAP_DISCO | DIRECT_CAP_BIRTHDAY,
        }),
    };
    let modern_wire = framing::to_vec(&modern);
    assert_eq!(modern_wire[0], 0x84);

    let decoded_legacy: LegacyDirectOffer = framing::decode_known(&modern_wire).unwrap();
    assert_eq!(decoded_legacy, legacy);
    let roundtrip_modern: DirectOffer = framing::decode_known(&modern_wire).unwrap();
    assert_eq!(roundtrip_modern, modern);

    let bidir = DirectOffer {
        round: 2,
        addrs: vec![addr],
        cert: [0xaa; 32],
        nat: Some(DirectNatInfo {
            kind: NAT_CONE,
            port_delta: 0,
            caps: DIRECT_CAP_DISCO | DIRECT_CAP_BIRTHDAY | DIRECT_CAP_BIDIR,
        }),
    };
    let bidir_wire = framing::to_vec(&bidir);
    assert_eq!(bidir_wire[0], 0x84);
    let bidir_dec: DirectOffer = framing::decode_known(&bidir_wire).unwrap();
    assert_eq!(bidir_dec, bidir);
    assert_eq!(
        framing::decode_known::<LegacyDirectOffer>(&bidir_wire).unwrap(),
        legacy
    );

    let req = ReflexPacket::encode_request(987654321);
    assert_eq!(req.len(), REFLEX_LEN);
    let nonce = ReflexPacket::decode_request(&req).unwrap();
    assert_eq!(nonce, 987654321);
    let resp = ReflexPacket::encode_response(nonce, addr);
    assert_eq!(resp.len(), REFLEX_LEN);
    assert_eq!(ReflexPacket::decode_response(&resp), Some((nonce, addr)));
}

