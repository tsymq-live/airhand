//! 端到端测试：真实服务器 + 真实被控端（屏幕采集 + 编码）+ 协议级控制端。
//!
//! 先在另一个终端启动服务器（不固定证书）：
//! ```text
//! AIRHAND_CERT=target/e2e/cert.pem AIRHAND_KEY=target/e2e/key.pem cargo run -p airhand-server
//! ```
//! 然后运行：`cargo test --lib e2e -- --ignored --nocapture`

use std::sync::Arc;
use std::time::{Duration, Instant};

use airhand_link::controller::{Established, FromHost, establish};
use airhand_link::host::Router;
use airhand_link::merge::Video;
use airhand_link::net::Signal;
use airhand_link::secure::{self, Identity, InitiatorParams, Sealer};
use airhand_link::wire::{read_msg, write_msg};
use airhand_proto::handshake::SEAL_OVERHEAD;
use airhand_proto::media::{self, AudioHeader, VideoHeader};
use airhand_proto::session::{
    ByeReason, Codec, ControllerDatagram, ControllerMsg, GamepadSupport, HostMsg, InputEvent,
    MicState, Notice, QualitySettings,
};
use airhand_proto::signal::{ClientMsg, ConnectError, ConnectOutcome, ServerMsg};
use airhand_proto::{MAX_SIGNAL_MSG, Role};

use airhand_link::ServerState;

use crate::host::{HostCode, HostService};
use crate::status;

struct Ctl {
    send: quinn::SendStream,
    sealer: Sealer,
}

impl Ctl {
    async fn send(&mut self, msg: &ControllerMsg) {
        let mut f = airhand_proto::framing::encode_with_spare(msg, SEAL_OVERHEAD);
        self.sealer.seal_frame(&mut f).unwrap();
        self.send.write_all(&f).await.unwrap();
    }
}

async fn wait_code(hub: &status::StatusHub) -> u32 {
    wait_host(hub).await.0
}

async fn wait_host(hub: &status::StatusHub) -> (u32, Option<String>) {
    let mut rx = hub.subscribe();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        {
            let st = rx.borrow_and_update();
            if let (ServerState::Connected, Some(code)) = (&st.host.server, st.host.code) {
                return (code, st.host.pairing.clone());
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "被控端未能注册");
        let _ = tokio::time::timeout(left, rx.changed()).await;
    }
}

struct Report {
    hello: bool,
    encoders: Vec<(Codec, String, bool)>,
    frames: u32,
    keyframes: u32,
    bytes: usize,
    pongs: u32,
    cursor: u32,
    decoded: u32,
    audio: u32,
    audio_starts: u32,
    audio_rms: f64,
    audio_late: u32,
    video_age_ms: f64,
    audio_age_ms: f64,
    no_screen_permission: bool,
    capture_failed: u32,
    audio_failed: u32,
    mic: Option<MicState>,
    gamepad: Option<GamepadSupport>,
}

async fn open_session(
    sig: &mut Signal,
    router: &Arc<Router>,
    code: u32,
    pairing: Option<&str>,
    settings: QualitySettings,
    audio: bool,
    req_id: u32,
) -> Established {
    let me = Identity::generate();
    let intro = secure::controller_intro("e2e", "test", settings, audio, Vec::new(), false);
    let (initiator, init) = secure::initiate(InitiatorParams {
        code,
        me: &me,
        host_key: None,
        pairing,
        intro: &intro,
    })
    .unwrap();
    write_msg(
        &mut sig.send,
        &ClientMsg::Connect {
            req_id,
            code,
            resume: None,
            init,
            preferred_node: None,
        },
    )
    .await
    .unwrap();
    let mut buf = Vec::new();
    let r: ServerMsg = read_msg(&mut sig.recv, MAX_SIGNAL_MSG, &mut buf)
        .await
        .unwrap()
        .unwrap();
    let ServerMsg::ConnectResult {
        req_id: got,
        outcome,
    } = r
    else {
        panic!("{r:?}")
    };
    assert_eq!(got, req_id);
    let grant = outcome.into_result().expect("服务器批准了连接");
    println!("会话已授权: {} ({})", grant.host_name, grant.host_os);
    let link = establish(router, &sig.conn, grant.session_id, initiator)
        .await
        .expect("端到端握手");
    println!("端到端握手完成，安全码 {}", link.safety);
    link
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn e2e_roundtrip() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,quinn=warn")
        .try_init();
    let hub = status::new_hub();
    let _host = HostService::start(hub.clone(), HostCode::default());
    let (code, pairing) = wait_host(&hub).await;
    println!("被控端控制码: {code}，配对码: {pairing:?}");

    let mut sig = airhand_link::net::connect_signal(&crate::config::link(), Role::Controller, None)
        .await
        .expect("控制端连接服务器");
    let (router, _router) = Router::start(&sig.conn);
    let mut buf = Vec::new();

    let wrong = if code == 999_999 { 100_000 } else { code + 1 };
    write_msg(
        &mut sig.send,
        &ClientMsg::Connect {
            req_id: 1,
            code: wrong,
            resume: None,
            init: Vec::new(),
            preferred_node: None,
        },
    )
    .await
    .unwrap();
    let r: ServerMsg = read_msg(&mut sig.recv, MAX_SIGNAL_MSG, &mut buf)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            r,
            ServerMsg::ConnectResult {
                req_id: 1,
                outcome: ConnectOutcome::Denied(ConnectError::NotFound),
            }
        ),
        "{r:?}"
    );

    let settings = QualitySettings {
        codec: Codec::H264,
        fps: 30,
        ..Default::default()
    };
    let link = open_session(
        &mut sig,
        &router,
        code,
        pairing.as_deref(),
        settings,
        true,
        2,
    )
    .await;
    let mut ctl = Ctl {
        send: link.control.0,
        sealer: link.control.1,
    };
    let mut bulk = Ctl {
        send: link.bulk.0,
        sealer: link.bulk.1,
    };
    let datagrams = link.datagrams;
    let mut recv = link.receiver;
    let _registration = link.registration;
    ctl.send(&ControllerMsg::Input {
        t: 1,
        events: vec![InputEvent::ReleaseAll],
    })
    .await;
    let tone = match crate::host::audio::TonePlayer::start(440.0, 0.001) {
        Ok(t) => Some(t),
        Err(e) => {
            println!("无法播放测试音（没有声音输出设备？），跳过声音检查: {e:#}");
            None
        }
    };
    let mut audio_dec = opus::Decoder::new(48_000, opus::Channels::Stereo).unwrap();
    let mut pcm = vec![0f32; 5760 * 2];
    let (mut audio_energy, mut audio_samples) = (0f64, 0usize);
    let mut audio_off: Option<Instant> = None;

    let mut rep = Report {
        hello: false,
        encoders: vec![],
        frames: 0,
        keyframes: 0,
        bytes: 0,
        pongs: 0,
        cursor: 0,
        decoded: 0,
        audio: 0,
        audio_starts: 0,
        audio_rms: 0.0,
        audio_late: 0,
        video_age_ms: 0.0,
        audio_age_ms: 0.0,
        no_screen_permission: false,
        capture_failed: 0,
        audio_failed: 0,
        mic: None,
        gamepad: None,
    };
    let age_ms = |capture_us: u64| {
        (crate::host::clock::us(Instant::now()) as f64 - capture_us as f64) / 1000.0
    };
    let mut decoder = openh264::decoder::Decoder::new().unwrap();
    let mut switched = false;
    // Wayland 要先等本机授权；可能没有 XWayland 或只有 ScreenCast，不能假定剪贴板可用。
    #[cfg(target_os = "linux")]
    let wayland = crate::host::wayland::active();
    #[cfg(not(target_os = "linux"))]
    let wayland = false;
    let mut sharing = !wayland;
    let original_clip = (!wayland)
        .then(crate::clipboard::get_text)
        .and_then(Result::ok);
    let to_host = format!("airhand-e2e-to-host-{}", rand::random::<u32>());
    let from_host = format!("airhand-e2e-from-host-{}", rand::random::<u32>());
    if !wayland {
        bulk.send(&ControllerMsg::Clipboard {
            text: to_host.clone(),
        })
        .await;
    }
    let mut clip_written = false;
    let mut clip_echo = 0;
    let mut clip_back = false;
    let mut started = Instant::now();
    let mut last_ping = Instant::now() - Duration::from_secs(1);

    while started.elapsed() < Duration::from_secs(if sharing { 8 } else { 190 }) {
        if last_ping.elapsed() > Duration::from_millis(500) {
            last_ping = Instant::now();
            datagrams.send(&ControllerDatagram::Ping { t: 1 });
        }
        if !wayland && !clip_written && started.elapsed() > Duration::from_secs(1) {
            let now = crate::clipboard::get_text().unwrap_or_default();
            assert_eq!(now, to_host, "被控端没有写入剪贴板");
            clip_written = true;
            crate::clipboard::set_text(&from_host).unwrap();
        }
        if sharing && !switched && started.elapsed() > Duration::from_secs(3) {
            switched = true;
            let s = QualitySettings {
                codec: Codec::AV1,
                fps: 60,
                bitrate_kbps: 8000,
                max_short: 720,
                ..settings
            };
            ctl.send(&ControllerMsg::Settings(s)).await;
        }
        if sharing && audio_off.is_none() && started.elapsed() > Duration::from_secs(6) {
            audio_off = Some(Instant::now());
            ctl.send(&ControllerMsg::Audio { enabled: false }).await;
        }
        let msg = match tokio::time::timeout(Duration::from_secs(1), recv.recv()).await {
            Ok(m) => m.expect("读取会话消息"),
            Err(_) => continue,
        };
        let msg = match msg {
            FromHost::Video {
                packet: p, arrived, ..
            } => {
                let v = VideoHeader::decode(&p).expect("画面包的头");
                let data = media::payload(&p).expect("画面包的负载");
                let age = age_ms(v.capture_us);
                assert!(age >= 0.0, "画面时间戳在未来: {age} ms");
                rep.video_age_ms = rep.video_age_ms.max(age);
                rep.frames += 1;
                rep.keyframes += v.key as u32;
                rep.bytes += data.len();
                if rep.frames == 1 {
                    assert!(v.key, "第一帧必须是关键帧");
                }
                if v.codec == Codec::H264 && matches!(decoder.decode(data), Ok(Some(_))) {
                    rep.decoded += 1;
                }
                datagrams.send(&ControllerDatagram::Ack {
                    seq: v.seq,
                    arrived,
                    stream: v.stream,
                });
                continue;
            }
            FromHost::VideoEvent(stream, ev) => {
                match ev {
                    Video::Skipped { seq, arrived } => datagrams.send(&ControllerDatagram::Ack {
                        seq,
                        arrived,
                        stream,
                    }),
                    Video::Lost { decoded } => {
                        datagrams.send(&ControllerDatagram::Lost { decoded, stream })
                    }
                    Video::Keyframe { after } => {
                        ctl.send(&ControllerMsg::RequestKeyframe { after, stream })
                            .await
                    }
                    Video::Frame(_) => {}
                }
                continue;
            }
            FromHost::Audio(p) => {
                let a = AudioHeader::decode(&p).expect("声音包的头");
                let age = age_ms(a.capture_us);
                assert!(age >= 0.0, "声音时间戳在未来: {age} ms");
                rep.audio_age_ms = rep.audio_age_ms.max(age);
                if audio_off.is_some_and(|t| t.elapsed() > Duration::from_millis(300)) {
                    rep.audio_late += 1;
                }
                rep.audio += 1;
                rep.audio_starts += a.start as u32;
                let n = audio_dec
                    .decode_float(media::payload(&p).unwrap(), &mut pcm, false)
                    .expect("Opus 解码");
                if rep.audio > 10 {
                    audio_energy += pcm[..n * 2]
                        .iter()
                        .map(|s| (*s as f64).powi(2))
                        .sum::<f64>();
                    audio_samples += n * 2;
                }
                continue;
            }
            FromHost::Pong(_) => {
                rep.pongs += 1;
                continue;
            }
            FromHost::Control(m) => m,
        };
        match msg {
            HostMsg::Hello(h) => {
                rep.hello = true;
                if wayland {
                    assert!(h.displays.is_empty(), "授权之前不应列出屏幕");
                }
                assert!(!h.touch && h.actions.is_empty(), "{h:?}");
                assert_ne!(h.platform, airhand_proto::session::Platform::Android);
                println!(
                    "Hello: {} / {} / 显示器 {} / 编码 {:?}",
                    h.hostname,
                    h.os,
                    h.displays.len(),
                    h.codecs
                );
            }
            HostMsg::Encoder(e) => {
                println!(
                    "编码器: {} {:?} {}x{} hw={}",
                    e.name, e.codec, e.width, e.height, e.hardware
                );
                rep.encoders.push((e.codec, e.name, e.hardware));
            }
            HostMsg::Cursor { .. } => rep.cursor += 1,
            HostMsg::CursorImage { .. } => {}
            HostMsg::Clipboard { text } => {
                if text == to_host {
                    clip_echo += 1;
                } else if text == from_host {
                    clip_back = true;
                }
            }
            HostMsg::Bye(reason) => panic!("意外的 Bye: {reason:?}"),
            HostMsg::Direct(_) | HostMsg::MediaPath { .. } => {}
            HostMsg::Files(_) => {}
            HostMsg::Displays { displays, .. } => {
                if !sharing && !displays.is_empty() {
                    sharing = true;
                    started = Instant::now();
                }
            }
            HostMsg::Camera { .. } => {}
            HostMsg::Mic { state, detail } => {
                println!("麦克风: {state:?} {detail:?}");
                rep.mic = Some(state);
            }
            HostMsg::Privacy { state, detail } => println!("防窥模式: {state:?} {detail:?}"),
            HostMsg::Annotation { .. } => {}
            HostMsg::HostMute { on, failed } => println!("被控端静音: {on}, 失败: {failed}"),
            HostMsg::VirtualDisplay {
                state,
                display,
                width,
                height,
                detail,
            } => println!("虚拟屏幕: {state:?} {display:?} {width}x{height} {detail:?}"),
            HostMsg::Unlock { state, detail } => println!("自动解锁: {state:?} {detail:?}"),
            HostMsg::Gamepad { state, detail } => {
                println!("手柄: {state:?} {detail:?}");
                rep.gamepad = Some(state);
            }
            HostMsg::Rumble { .. } => panic!("rumble without a gamepad"),
            HostMsg::Terminal(_) => panic!("a terminal message in a desktop session"),
            HostMsg::Applications { .. } => panic!("an app list in a desktop session"),
            HostMsg::DeviceAction(_) => panic!("a device action reply in a desktop session"),
            HostMsg::Notice(notice) => {
                println!("提示: {notice:?}");
                match notice.expect("同一个版本的提示都认识") {
                    Notice::MissingPermissions { screen, .. } => rep.no_screen_permission = screen,
                    Notice::Wayland => panic!("无法通过桌面门户共享屏幕"),
                    Notice::CaptureFailed { .. } => rep.capture_failed += 1,
                    Notice::AudioFailed { .. } => rep.audio_failed += 1,
                    _ => {}
                }
            }
        }
    }
    let tone_ok = tone.is_some();
    drop(tone);
    rep.audio_rms = (audio_energy / audio_samples.max(1) as f64).sqrt();
    if let Some(t) = original_clip {
        let _ = crate::clipboard::set_text(&t);
    }
    if wayland {
        assert!(sharing && !rep.no_screen_permission, "没有收到共享的屏幕");
    } else {
        assert!(clip_back, "本机剪贴板变化没有同步给控制端");
        assert_eq!(clip_echo, 0, "剪贴板出现回声");
    }

    _host.send(crate::host::HostCmd::KickAll);
    let bye = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match recv.recv().await {
                Ok(FromHost::Control(HostMsg::Bye(reason))) => break Some(reason),
                Ok(_) => continue,
                _ => break None,
            }
        }
    })
    .await
    .ok()
    .flatten();
    assert_eq!(
        bye,
        Some(ByeReason::Kicked),
        "没有收到\"断开所有控制端\"的 Bye"
    );
    let _ = ctl.send.finish();
    println!(
        "帧 {} (关键帧 {}) · {:.1} KB · H.264 解码成功 {} · pong {} · 光标 {} · 声音包 {} (start {}, RMS {:.6}, 关闭后 {})",
        rep.frames,
        rep.keyframes,
        rep.bytes as f64 / 1024.0,
        rep.decoded,
        rep.pongs,
        rep.cursor,
        rep.audio,
        rep.audio_starts,
        rep.audio_rms,
        rep.audio_late,
    );
    let capture = !rep.no_screen_permission;
    if !capture {
        println!("被控端没有屏幕录制权限，跳过画面和声音的检查");
        assert_eq!(rep.capture_failed, 0, "缺少权限不应报告为采集失败");
        assert_eq!(rep.audio_failed, 0, "缺少权限不应报告为无法采集声音");
        assert_eq!(rep.frames, 0);
    }
    if tone_ok && capture {
        assert_eq!(rep.audio_failed, 0, "能采集到声音时不应报告失败");
        assert!(rep.audio >= 150, "声音包太少: {}", rep.audio);
        assert!(
            rep.audio_rms > 1e-5,
            "声音能量异常（系统音量是否为 0？）: {}",
            rep.audio_rms
        );
        assert_eq!(rep.audio_late, 0, "关闭声音后仍在发送");
        println!(
            "采集到收到：画面最多 {:.1} ms，声音最多 {:.1} ms",
            rep.video_age_ms, rep.audio_age_ms
        );
        assert!(
            rep.audio_age_ms < 500.0,
            "声音时间戳与画面不在同一个时钟上？{:.1} ms",
            rep.audio_age_ms
        );
    }
    assert!(rep.hello, "没有收到 Hello");
    assert!(rep.pongs >= 3, "Ping/Pong 不工作");
    if !wayland {
        let mic = rep.mic.expect("被控端没有说麦克风的状态");
        assert_eq!(mic, crate::host::mic::probe(0).await.0);
        let gamepad = rep.gamepad.expect("被控端没有说手柄的状态");
        assert_eq!(gamepad, crate::host::gamepad::probe().0);
    }
    if capture {
        assert!(rep.frames >= 2, "收到的视频帧太少");
        assert!(rep.keyframes >= 1);
        assert!(!rep.encoders.is_empty());
        assert!(rep.encoders.len() >= 2, "切换编码格式后应重建编码器");
        assert!(rep.decoded >= 1, "H.264 的关键帧无法解码");
        assert!(
            rep.video_age_ms < 10_000.0,
            "画面时间戳异常: {:.1} ms",
            rep.video_age_ms
        );
    }

    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        hub.borrow().host.controllers.is_empty(),
        "会话没有被清理: {:?}",
        hub.borrow().host.controllers
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn e2e_multi_display() {
    use airhand_proto::session::StreamView;
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,quinn=warn")
        .try_init();
    let hub = status::new_hub();
    let _host = HostService::start(hub.clone(), HostCode::default());
    let (code, pairing) = wait_host(&hub).await;
    let mut sig = airhand_link::net::connect_signal(&crate::config::link(), Role::Controller, None)
        .await
        .expect("控制端连接服务器");
    let (router, _router) = Router::start(&sig.conn);
    let settings = QualitySettings {
        codec: Codec::H264,
        fps: 30,
        ..Default::default()
    };
    let link = open_session(
        &mut sig,
        &router,
        code,
        pairing.as_deref(),
        settings,
        false,
        1,
    )
    .await;
    let mut ctl = Ctl {
        send: link.control.0,
        sealer: link.control.1,
    };
    let datagrams = link.datagrams;
    let mut recv = link.receiver;
    let _registration = link.registration;

    #[derive(Default, Debug, Clone, Copy)]
    struct Got {
        first_key: Option<bool>,
        frames: u32,
        size: (u16, u16),
    }
    let mut got = [Got::default(); airhand_proto::MAX_STREAMS as usize];
    let mut multi: Option<([Got; airhand_proto::MAX_STREAMS as usize], Vec<u8>)> = None;
    let mut displays = Vec::new();
    let mut shown = Vec::new();
    let mut asked = 0u8;
    let started = Instant::now();
    let mut last_ping = Instant::now() - Duration::from_secs(1);
    let mut step_at = Instant::now();
    while started.elapsed() < Duration::from_secs(12) {
        if last_ping.elapsed() > Duration::from_millis(500) {
            last_ping = Instant::now();
            datagrams.send(&ControllerDatagram::Ping { t: 1 });
        }
        if asked == 1 && displays.len() >= 2 && step_at.elapsed() > Duration::from_secs(4) {
            asked = 2;
            step_at = Instant::now();
            multi = Some((got, shown.clone()));
            got = Default::default();
            ctl.send(&ControllerMsg::View {
                streams: vec![StreamView::display(1)],
            })
            .await;
        }
        let msg = match tokio::time::timeout(Duration::from_millis(500), recv.recv()).await {
            Ok(m) => m.expect("读取会话消息"),
            Err(_) => continue,
        };
        match msg {
            FromHost::Video {
                stream,
                packet,
                arrived,
                ..
            } => {
                let v = VideoHeader::decode(&packet).expect("画面包的头");
                assert_eq!(v.stream, stream);
                let g = &mut got[stream as usize];
                g.first_key.get_or_insert(v.key);
                g.frames += 1;
                g.size = (v.width, v.height);
                datagrams.send(&ControllerDatagram::Ack {
                    seq: v.seq,
                    arrived,
                    stream,
                });
            }
            FromHost::VideoEvent(stream, Video::Skipped { seq, arrived }) => {
                datagrams.send(&ControllerDatagram::Ack {
                    seq,
                    arrived,
                    stream,
                });
            }
            FromHost::VideoEvent(stream, Video::Lost { decoded }) => {
                datagrams.send(&ControllerDatagram::Lost { decoded, stream });
            }
            FromHost::VideoEvent(stream, Video::Keyframe { after }) => {
                ctl.send(&ControllerMsg::RequestKeyframe { after, stream })
                    .await;
            }
            FromHost::Control(HostMsg::Hello(h)) => {
                println!(
                    "显示器 {:?}，最多同时 {} 路",
                    h.displays
                        .iter()
                        .map(|d| (d.width, d.height))
                        .collect::<Vec<_>>(),
                    h.max_streams()
                );
                assert_eq!(h.max_streams(), airhand_proto::MAX_STREAMS);
                assert_eq!(h.shown.len(), 1);
                displays = h.displays;
                if displays.len() < 2 {
                    ctl.send(&ControllerMsg::View {
                        streams: vec![StreamView::display(0), StreamView::display(1)],
                    })
                    .await;
                    asked = 9;
                    continue;
                }
                asked = 1;
                step_at = Instant::now();
                ctl.send(&ControllerMsg::View {
                    streams: vec![
                        StreamView::display(0),
                        StreamView {
                            display: 1,
                            max_short: 720,
                        },
                    ],
                })
                .await;
            }
            FromHost::Control(HostMsg::Displays { shown: s, .. }) => {
                println!("每一路画面的显示器: {s:?}");
                shown = s;
            }
            FromHost::Control(HostMsg::Bye(reason)) => panic!("意外的 Bye: {reason:?}"),
            _ => {}
        }
        if (asked == 2 || asked == 9) && step_at.elapsed() > Duration::from_secs(3) {
            break;
        }
    }
    println!("{got:?}");
    if displays.len() < 2 {
        println!("这台电脑只有一个显示器，跳过多屏的检查");
        assert!(shown.is_empty() || shown == [0], "{shown:?}");
        assert!(got[1].frames == 0, "只有一个显示器却收到了第二路画面");
        return;
    }
    let (both, both_shown) = multi.expect("没有改回只看一个");
    assert_eq!(both_shown, [0, 1]);
    for (stream, g) in both.iter().take(2).enumerate() {
        assert_eq!(g.first_key, Some(true), "第 {stream} 路");
        assert!(g.frames >= 1, "第 {stream} 路没有画面");
    }
    assert!(both[1].size.0.min(both[1].size.1) <= 720, "{:?}", both[1]);
    assert_eq!(shown, [1]);
    assert_eq!(got[0].first_key, Some(true));
    assert!(got[0].frames >= 1);
    let _ = ctl.send.finish();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a relay and the system audio server; on Windows plugs a USB microphone through usbip-win2"]
async fn e2e_mic() {
    use crate::host::mic::tests::goertzel;
    #[cfg(not(windows))]
    use crate::host::mic::unix_recorder::Recorder;
    #[cfg(windows)]
    use crate::host::mic::wasapi::tests::Recorder;
    use airhand_proto::datagram;

    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,quinn=warn,airhand_lib::host::mic=debug")
        .try_init();
    let hub = status::new_hub();
    let _host = HostService::start(hub.clone(), HostCode::default());
    let (code, pairing) = wait_host(&hub).await;
    let mut sig = airhand_link::net::connect_signal(&crate::config::link(), Role::Controller, None)
        .await
        .expect("控制端连接服务器");
    let (router, _router) = Router::start(&sig.conn);
    let link = open_session(
        &mut sig,
        &router,
        code,
        pairing.as_deref(),
        QualitySettings::default(),
        false,
        1,
    )
    .await;
    let mut ctl = Ctl {
        send: link.control.0,
        sealer: link.control.1,
    };
    let (session_id, mut mic_sealer, datagrams) = (link.session_id, link.mic, link.datagrams);
    let mut recv = link.receiver;
    let _registration = link.registration;

    let mut enabled = false;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < deadline, "等待虚拟麦克风就绪超时");
        datagrams.send(&ControllerDatagram::Ping { t: 1 });
        let Ok(Ok(FromHost::Control(HostMsg::Mic { state, detail }))) =
            tokio::time::timeout(Duration::from_millis(500), recv.recv()).await
        else {
            continue;
        };
        println!("麦克风: {state:?} {detail:?}");
        if state == MicState::NoDriver && !enabled {
            println!("这台电脑上没有 usbip-win2，跳过声音的检查");
            return;
        }
        assert!(
            matches!(state, MicState::Ready | MicState::Preparing),
            "{state:?}: {detail:?}"
        );
        if !enabled {
            ctl.send(&ControllerMsg::Mic { enabled: true }).await;
            enabled = true;
            continue;
        }
        if state == MicState::Ready {
            break;
        }
    }
    let mut rec = Recorder::open().expect("从远端系统的虚拟麦克风录音");
    let conn = sig.conn.clone();
    let sender = std::thread::spawn(move || {
        let mut enc =
            opus::Encoder::new(48_000, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let (mut phase, mut opus_buf) = (0f64, vec![0u8; 1000]);
        let mut previous: Option<Vec<u8>> = None;
        let start = Instant::now();
        for seq in 1..=150u32 {
            let at = start + Duration::from_millis(20 * (seq as u64 - 1));
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            let pcm: Vec<f32> = (0..960)
                .map(|_| {
                    let v = phase.sin() as f32 * 0.5;
                    phase += 2.0 * std::f64::consts::PI * 1000.0 / 48_000.0;
                    v
                })
                .collect();
            let len = enc.encode_float(&pcm, &mut opus_buf).unwrap();
            let h = AudioHeader {
                seq,
                start: seq == 1,
                capture_us: seq as u64 * 20_000,
            };
            let packet = media::frame(&h.encode(), &[&opus_buf[..len]])[4..].to_vec();
            let plain = media::audio_datagram(&packet, previous.as_deref()).unwrap();
            previous = Some(packet);
            let d = mic_sealer
                .seal_datagram(session_id, datagram::AUDIO, &plain)
                .unwrap();
            if seq % 7 != 0 {
                conn.send_datagram(d.into()).unwrap();
            }
        }
    });
    let (mut states, mut recorded) = (Vec::new(), Vec::new());
    let end = Instant::now() + Duration::from_millis(3_300);
    while Instant::now() < end {
        datagrams.send(&ControllerDatagram::Ping { t: 1 });
        rec.read(&mut recorded).unwrap();
        let slice = Instant::now() + Duration::from_millis(20);
        while let Ok(Ok(m)) =
            tokio::time::timeout(slice.saturating_duration_since(Instant::now()), recv.recv()).await
        {
            if let FromHost::Control(HostMsg::Mic { state, detail }) = m {
                println!("麦克风: {state:?} {detail:?}");
                states.push(state);
            }
        }
    }
    sender.join().unwrap();
    rec.read(&mut recorded).unwrap();
    drop(rec);
    assert!(
        !states.contains(&MicState::Failed),
        "被控端打不开虚拟麦克风: {states:?}"
    );
    let voice: Vec<f32> = recorded
        .iter()
        .copied()
        .skip_while(|v| v.abs() < 0.05)
        .collect();
    let secs = voice.len() as f64 / 48_000.0;
    let windows: Vec<f32> = voice
        .chunks(480)
        .take(250)
        .map(|w| (w.iter().map(|v| v * v).sum::<f32>() / w.len() as f32).sqrt())
        .collect();
    let quiet = windows.iter().filter(|r| **r < 0.1).count();
    println!("前 {} 段 10 ms 里没声音的 {quiet} 段", windows.len());
    assert!(quiet <= 5, "声音断断续续：{quiet} 段没声音");
    let at = |f| goertzel(&voice, 48_000.0, f);
    let (tone, others) = (at(1000.0), [at(459.0), at(500.0), at(918.0), at(1088.0)]);
    println!("录到 {secs:.2} 秒声音：1 kHz {tone:.3}，459/500/918/1088 Hz {others:.4?}");
    assert!(secs > 2.0, "从虚拟麦克风录到的声音太少");
    assert!(tone > 0.1, "声音太小：{tone}");
    assert!(
        others.iter().all(|o| tone > o * 20.0),
        "声音变调了（虚拟麦克风两边的格式没对上？）"
    );

    ctl.send(&ControllerMsg::Mic { enabled: false }).await;
    let off = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(FromHost::Control(HostMsg::Mic { state, .. })) = recv.recv().await {
                break state;
            }
        }
    })
    .await;
    assert!(matches!(off, Err(_) | Ok(MicState::Ready)), "{off:?}");
    let _ = ctl.send.finish();
}

async fn restart_host(host: HostService, code: &HostCode) -> (HostService, status::StatusHub, u32) {
    drop(host);
    let hub = status::new_hub();
    let host = HostService::start(hub.clone(), code.clone());
    let got = wait_code(&hub).await;
    (host, hub, got)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn e2e_reconnect_keeps_code() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,quinn=warn")
        .try_init();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let exe = root.join(format!(
        "target/debug/airhand-server{}",
        std::env::consts::EXE_SUFFIX
    ));
    let spawn = || {
        std::process::Command::new(&exe)
            .env("AIRHAND_LISTEN", "127.0.0.1:4433")
            .env("AIRHAND_CERT", root.join("target/e2e/cert.pem"))
            .env("AIRHAND_KEY", root.join("target/e2e/key.pem"))
            .env("RUST_LOG", "warn")
            .spawn()
            .expect("启动服务器（先 cargo build -p airhand-server）")
    };
    let mut server = spawn();
    let host_code = HostCode::default();
    let hub = status::new_hub();
    let host = HostService::start(hub.clone(), host_code.clone());
    let code = wait_code(&hub).await;
    println!("初始控制码 {code}");

    let (host, hub, again) = restart_host(host, &host_code).await;
    println!("被控端停下再启动，控制码 {again}");
    assert_eq!(code, again, "被控端停下再启动后控制码应保持不变");

    server.kill().unwrap();
    let _ = server.wait();
    let t = Instant::now();
    let mut rx = hub.subscribe();
    while matches!(rx.borrow_and_update().host.server, ServerState::Connected) {
        let _ = tokio::time::timeout(Duration::from_secs(20), rx.changed()).await;
        assert!(t.elapsed() < Duration::from_secs(25), "没有检测到掉线");
    }
    println!(
        "检测到掉线，用时 {:.1}s: {:?}",
        t.elapsed().as_secs_f32(),
        hub.borrow().host.server
    );

    let mut server = spawn();
    let t = Instant::now();
    let code2 = wait_code(&hub).await;
    println!(
        "重连成功，用时 {:.1}s，控制码 {code2}",
        t.elapsed().as_secs_f32()
    );
    assert_eq!(code, code2, "重连后控制码应保持不变");

    host.send(crate::host::HostCmd::NewCode);
    let t = Instant::now();
    let code3 = loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let st = hub.borrow().clone();
        if let (ServerState::Connected, Some(c)) = (&st.host.server, st.host.code)
            && c != code2
        {
            break c;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "更换控制码超时");
    };
    println!(
        "已更换控制码 {code2} -> {code3}，用时 {:.1}s",
        t.elapsed().as_secs_f32()
    );

    let (_host, _hub, code4) = restart_host(host, &host_code).await;
    println!("更换控制码之后被控端停下再启动，控制码 {code4}");
    assert_eq!(code3, code4, "更换控制码之后停下再启动，应保持新的控制码");
    server.kill().unwrap();
    let _ = server.wait();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn e2e_terminal() {
    use airhand_link::Problem;
    use airhand_link::controller::{
        Command, ConnectOptions, ControllerService, Frontend, SessionEvent, SessionUi, UiClosed,
    };
    use airhand_proto::terminal::TermSize;

    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,quinn=warn")
        .try_init();
    let hub = status::new_hub();
    let _host = HostService::start(hub.clone(), HostCode::default());
    let (code, pairing) = wait_host(&hub).await;

    struct Ui(tokio::sync::mpsc::UnboundedSender<SessionEvent>);
    impl SessionUi for Ui {
        fn packet(&self, _: Vec<u8>) -> Result<(), UiClosed> {
            panic!("a media packet in a terminal session")
        }
        fn event(&self, e: SessionEvent) -> Result<(), UiClosed> {
            let _ = self.0.send(e);
            Ok(())
        }
    }
    let svc = ControllerService::start(
        crate::config::link(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Identity::generate(),
    );
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let code = code.to_string();
    let connect = |pairing: Option<String>| {
        svc.connect(
            &code,
            ConnectOptions {
                pairing,
                terminal: true,
                ..Default::default()
            },
            Arc::new(Ui(tx.clone())),
            Frontend::Browser,
        )
    };
    crate::host::terminal::set_allowed(false);
    let refused = loop {
        match connect(pairing.clone()).await {
            Err(Problem::NotConnected) => tokio::time::sleep(Duration::from_millis(50)).await,
            r => break r,
        }
    };
    assert_eq!(refused.err(), Some(Problem::TerminalUnavailable));
    crate::host::terminal::set_allowed(true);
    let info = connect(None).await.expect("终端会话");
    println!("终端会话已连上：{} {}", info.host_name, info.host_os);
    let sid = info.sid;
    svc.command(Command::TerminalOpen {
        sid,
        term: 1,
        size: TermSize {
            cols: 100,
            rows: 30,
        },
        resume: None,
    })
    .unwrap();
    let mut text = String::new();
    let mut offset = 0u64;
    let mut sent = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    let code = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let ev = tokio::time::timeout(left, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("没等到终端结束：{text}"))
            .unwrap();
        match ev {
            SessionEvent::TerminalOpened {
                term: 1,
                offset: o,
                resumed: false,
                ..
            } => {
                offset = o;
                let line = if cfg!(windows) {
                    "echo airhand-e2e-42\r"
                } else {
                    "echo airhand-e2e-$((6*7))\r"
                };
                svc.command(Command::TerminalInput {
                    sid,
                    term: 1,
                    data: line.into(),
                })
                .unwrap();
            }
            SessionEvent::TerminalOutput {
                term: 1,
                data,
                bytes,
            } => {
                text.push_str(&data);
                offset += bytes as u64;
                svc.command(Command::TerminalAck {
                    sid,
                    term: 1,
                    offset,
                })
                .unwrap();
                if !sent
                    && text.contains("airhand-e2e-42")
                    && text.matches("airhand-e2e").count() >= 2
                {
                    sent = true;
                    svc.command(Command::TerminalInput {
                        sid,
                        term: 1,
                        data: "exit\r".into(),
                    })
                    .unwrap();
                }
            }
            SessionEvent::TerminalExited { term: 1, code } => break code,
            SessionEvent::TerminalFailed { error, detail, .. } => {
                panic!("开不了终端：{error:?} {detail:?}")
            }
            SessionEvent::Closed { reason, .. } => panic!("会话断了：{reason:?}"),
            _ => {}
        }
    };
    println!("终端退出了（{code:?}），输出 {offset} 字节");
    assert!(sent, "{text}");
    crate::host::terminal::set_allowed(false);
    let closed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(SessionEvent::Closed { reason, .. }) = rx.recv().await {
                break reason;
            }
        }
    })
    .await
    .expect("关掉之后终端会话应该结束");
    println!("关掉远程终端之后会话结束：{closed:?}");
    crate::host::terminal::set_allowed(true);
    svc.disconnect(sid);
}
