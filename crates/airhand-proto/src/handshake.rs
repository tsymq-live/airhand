//! 端到端握手：控制端的第一条消息随发起会话的请求经服务器交给被控端（[`crate::signal::ClientMsg::Connect`] 的 `init`），
//! 之后几条在控制通道上（明文 CBOR）。握手之后，会话每条通道上的每一帧、每个声音数据报都是密文。
//!
//! # 为什么要有这一层
//!
//! QUIC 的 TLS 在中转服务器终止：没有这一层，服务器（或者拿下了服务器的人）能看到画面、声音、键盘输入、剪贴板，
//! 还能往会话里插入键鼠操作。更要紧的是，控制码是服务器生成、用来路由的，**服务器知道所有控制码**，
//! 它自己就能以控制端的身份连上任何被控端。所以端到端这一层要同时做到：
//!
//! * 加密、防篡改（服务器只能转发或者丢掉）；
//! * 控制端确认对面真的是那台被控端（不是服务器冒充的）；
//! * 被控端确认这个控制端得到了授权，凭的东西服务器不知道（控制码、取回控制码的密钥、重连凭证都是服务器签发的，都不行）。
//!
//! # 身份
//!
//! 每台设备（被控端、控制端）有一对长期的 X25519 密钥，就是 Noise 的静态密钥，保存在本机（和控制码的密钥一样加密保存）。
//!
//! * 控制端记下被控端的公钥（"我的设备"，和 SSH 的 known_hosts 一样：第一次连上时记下），之后只认它。
//!   对不上就是硬错误，不会悄悄改成相信新的（可能是中间人，也可能是对方重装了）。要换成新的身份只能**重新配对**
//!   （[`Pattern::Pairing`]，输入对方现在的配对码），不能退回 [`Pattern::First`]：[`HandshakeError::UnknownKey`]
//!   是明文、服务器伪造得出来，要是"信任新的身份"就是不验证地连，服务器随时能让控制端把它自己当成被控端记下来；
//! * 被控端记下配对过的控制端的公钥。没配对过的控制端都要输入配对码（桌面版和手机一样）。
//!   只凭控制码进不来：服务器知道所有控制码，否则它自己就能连上来。
//!
//! # 流程
//!
//! ```text
//! 控制端                                                  被控端
//! HandshakeInit { pattern, pake?, noise: 第 1 条 }  ──▶  （在 Connect / Incoming 里，经信令流）
//!                                ◀──  HandshakeReply { pake?, noise: 第 2 条, verdict? }（控制通道，下同）
//! （First / Pairing）HandshakeFinish { noise: 第 3 条 } ──▶
//!                                ◀──  HandshakeReply { verdict }
//! 加密的 Confirm（控制通道上控制端 → 被控端的第一帧）  ──▶
//! ═══════════════ 之后：每条通道的每一帧都是密文 ═══════════════
//! ```
//!
//! 三种握手（[`Pattern`]）：
//!
//! * [`Pattern::Known`]：控制端记着被控端的公钥。`Noise_IK`，一个往返，和没加密时一样快（断线重连都走这个）；
//!   被控端的密钥不对，被控端解不开第 1 条，回答 [`HandshakeError::UnknownKey`]；
//! * [`Pattern::First`]：第一次连，还不知道被控端的公钥。`Noise_XX`，多半个往返，控制端记下对方的公钥；
//! * [`Pattern::Pairing`]：带着配对码。`Noise_XXpsk3`，PSK 由 SPAKE2 用配对码算出（见下面的"配对"）。
//!
//! 三种模式都是 v10 的一部分，不认识的模式直接拒绝。
//!
//! Noise 的 prologue 是 [`prologue`]：把握手绑定到这条 [`HandshakeInit`]（模式、SPAKE2 消息），服务器改了其中任何一样，
//! 握手都会失败。会话 ID 不在里面：第一条消息在服务器分配会话 ID 之前就发出了，而会话 ID 本来就是服务器定的，
//! 绑上它也挡不住服务器把一次握手挪到另一个会话里（那样它也只是换了个编号转发同一个控制端）。
//!
//! 控制端的介绍（[`ControllerIntro`]，包含会话版本和初始设置）放在最后一条 Noise 消息的负载里，经过加密和认证。
//! 被控端的决定（[`HostVerdict`]）在最后一条 [`HandshakeReply::verdict`] 里，用控制通道的会话密钥加密（计数 0）。
//! 双方要求会话版本精确匹配；中转看不到也不能修改这两个版本字段。
//!
//! # 确认：挡住重放
//!
//! `Noise_IK` 的第 1 条消息没有新鲜性：恶意的中转可以把录下来的旧 [`HandshakeInit`] 原样再发一次，被控端照样解得开、照样回答。重放的一方解不开回答（没有控制端的私钥），数据泄露不了；
//! 可要是被控端这时就认为配对过的控制端进来了，它会显示"谁在连"、提醒本机用户——"谁在连"就被伪造了。
//!
//! 所以控制端收到决定之后，马上在控制通道上发第一帧空密文确认帧（控制端 → 被控端，计数器 0）。
//! 只有真正做完了这次握手的控制端发得出来（密钥里有被控端这次的临时密钥）。被控端**解开它之后**才显示这个控制端
//! （托盘里的列表、手机的提醒），等不到就结束会话。三种模式都这样做（`Noise_XX` 的第 3 条本来就是新鲜的，统一起来简单）。
//!
//! 会话不等确认就开始：被控端发出决定就开始采集、发画面，省一个往返（编码器的初始化也和它重叠了）。
//! 画面是用会话密钥加密的，重放的一方算不出会话密钥，看不到；它只能让被控端白编码一会儿。控制端的输入、设置
//! 都在控制通道上，排在确认后面，确认之前不会执行任何一条。
//!
//! # 配对
//!
//! 被控端在本机生成 [`crate::PAIRING_DIGITS`] 位数字的配对码，显示给本机用户，**从不发给服务器**
//! （服务器只知道前面的控制码，和 Magic Wormhole 的做法一样）。控制端的用户输入配对码之后：
//!
//! * 双方用 SPAKE2（Ed25519 群）把配对码变成一个 32 字节的强密钥，当作 Noise 的 PSK：
//!   配对码只有几位数字，**不能直接当 PSK**，否则中间人拿到一次握手的记录就能离线把它试出来；
//!   用 SPAKE2 时每次握手只能猜一次；
//! * SPAKE2 的密码是 [`pake_password`]（带上控制码），身份是 [`PAKE_CONTROLLER`] / [`PAKE_HOST`]；
//! * 本机在握手开始时原子地预留一次配对名额，失败次数和在途尝试一起计入预算。配对码不对，
//!   被控端解不开第 3 条，回答 [`HandshakeError::PairingFailed`]；中断或超时也消耗这次尝试。
//!   预算用完之后暂停配对（[`HandshakeError::PairingUnavailable`]），要本机用户换一个配对码才恢复。
//!   解开第 3 条就说明配对码对了、这次握手是新鲜的：这时（发出决定之前）记住对端，换码或清除配对会使旧尝试失效，
//!   所以记住之前要原子地检查代际，失效了回答 [`HandshakeError::PairingUnavailable`]；
//! * 成功之后被控端记下这个控制端的公钥，控制端记下被控端的公钥，以后不用再输配对码。
//!
//! # 安全码
//!
//! 双方都能从握手的哈希算出同一个 6 位数的安全码（[`safety_code`]），显示在界面上。第一次连接（没有配对码）时
//! 两边的人对一下：一样就说明中间没有人。
//!
//! # 之后的每一帧
//!
//! 密钥从 Noise 的结果派生（HKDF-SHA256，salt 是握手的哈希），每条通道、每个方向一把（见 `airhand_link::secure`）。
//! AEAD 是 AES-256-GCM（x86 和 ARMv8 都有硬件 AES，几 MiB 的关键帧也只要零点几毫秒）。加密的单位是**密封单元**：`密文 | 16 字节标签 | u64 LE 计数`（[`SEAL_OVERHEAD`]），
//! nonce 就是后面的计数（这条通道这个方向从 0 开始递增）。计数写在线上，每个单元自己就能解开：
//!
//! * 流上一帧是 `u32 LE 长度 | 密封单元`；数据报是 `会话 ID | 密封单元`（会话 ID 给服务器转发用）；
//! * 控制、大块通道的计数必须一个接一个：丢掉、重排、重放、从别的通道搬过来的消息都解不开（中转删不掉一个"松开按键"）；
//! * 画面、声音只要求没收过（128 个计数的滑动窗口挡掉重放）：声音数据报本来就会丢、会乱序；画面在两条路之间换路时
//!   接收端按计数排好，以后画面也可以分成几条流、丢掉过时的帧，不用再改加密格式。
//!
//! 计数放在最后而不是最前面：收到一帧之后原地解密、截掉尾巴，媒体包照样从缓冲区开头原样交给界面，不用挪动几 MiB 的数据。

use minicbor::{Decode, Encode};

use crate::cbor::open_enum;
use crate::session::QualitySettings;

pub const TAG_LEN: usize = 16;
pub const NONCE_LEN: usize = 8;
pub const SEAL_OVERHEAD: usize = TAG_LEN + NONCE_LEN;
pub type PublicKey = [u8; 32];
pub const MAX_MSG: usize = 16 * 1024;

pub const NOISE_KNOWN: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_FIRST: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_PAIRING: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";

pub const PAKE_CONTROLLER: &[u8] = b"airhand controller";
pub const PAKE_HOST: &[u8] = b"airhand host";

open_enum! {
    pub enum Pattern {
        Known = 0 => "known",
        First = 1 => "first",
        Pairing = 2 => "pairing",
    }
}

impl Pattern {
    pub fn noise(self) -> Option<&'static str> {
        match self {
            Pattern::Known => Some(NOISE_KNOWN),
            Pattern::First => Some(NOISE_FIRST),
            Pattern::Pairing => Some(NOISE_PAIRING),
            Pattern::Unknown(_) => None,
        }
    }
}

#[derive(Encode, Decode, Debug, Clone)]
pub struct HandshakeInit {
    #[n(0)]
    pub pattern: Pattern,
    #[cbor(n(1), with = "minicbor::bytes")]
    pub pake: Option<Vec<u8>>,
    #[cbor(n(2), with = "minicbor::bytes")]
    pub noise: Vec<u8>,
}

#[derive(Encode, Decode, Debug, Clone, Default)]
pub struct HandshakeReply {
    #[n(0)]
    pub error: Option<HandshakeError>,
    #[cbor(n(1), with = "minicbor::bytes")]
    pub pake: Option<Vec<u8>>,
    #[cbor(n(2), with = "minicbor::bytes")]
    pub noise: Option<Vec<u8>>,
    #[cbor(n(3), with = "minicbor::bytes")]
    pub verdict: Option<Vec<u8>>,
}

#[derive(Encode, Decode, Debug, Clone)]
pub struct HandshakeFinish {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub noise: Vec<u8>,
}

open_enum! {
    pub enum HandshakeError {
        Unsupported = 0 => "unsupported",
        UnknownKey = 1 => "unknownKey",
        PairingFailed = 2 => "pairingFailed",
        PairingUnavailable = 3 => "pairingUnavailable",
        Malformed = 4 => "malformed",
        RemoteControlDisabled = 5 => "remoteControlDisabled",
        DoNotDisturb = 6 => "doNotDisturb",
    }
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct ControllerIntro {
    #[n(0)]
    pub version: u16,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub os: String,
    #[n(3)]
    pub settings: QualitySettings,
    #[n(4)]
    pub audio: bool,
    #[n(5)]
    pub view: Vec<crate::session::StreamView>,
    #[n(6)]
    pub privacy: bool,
    #[n(7)]
    pub mode: SessionMode,
    #[n(8)]
    pub virtual_display: Option<crate::session::VirtualDisplayConfig>,
}

/// 一次只允许一个明确的设备操作，不接受命令行或额外参数。不认识的操作必须拒绝。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, serde::Deserialize)]
#[cbor(index_only)]
#[serde(rename_all = "camelCase")]
pub enum DeviceAction {
    #[n(0)]
    LockScreen,
    #[n(1)]
    Restart,
    #[n(2)]
    Shutdown,
    /// 在 Android 上显示系统电源菜单，不等于关机。
    #[n(3)]
    PowerMenu,
}

/// 第 7 项原来是终端开关。保留桌面（false）、终端（true）的编码，应用用 2，仅观看用整数 3，设备操作用 [5, 操作]：
/// 不认识新模式的被控端必须解码失败，不能退回普通的桌面控制。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SessionMode {
    #[default]
    Desktop,
    Terminal,
    Application,
    /// 只看桌面、听声音。会话中不能切换为控制模式。
    ViewOnly,
    /// 仅限已配对或同账号绑定双方，解开本次握手的 Confirm 后执行一次，返回结果就结束。
    DeviceAction(DeviceAction),
}

impl<C> Encode<C> for SessionMode {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        match self {
            Self::Desktop => e.bool(false)?,
            Self::Terminal => e.bool(true)?,
            Self::Application => e.u8(2)?,
            Self::ViewOnly => e.u8(3)?,
            Self::DeviceAction(action) => e.array(2)?.u8(5)?.encode(action)?,
        };
        Ok(())
    }
}

impl<'b, C> Decode<'b, C> for SessionMode {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        if d.datatype()? == minicbor::data::Type::Bool {
            return Ok(if d.bool()? {
                Self::Terminal
            } else {
                Self::Desktop
            });
        }
        if d.datatype()? == minicbor::data::Type::Array {
            return match (d.array()?, d.u8()?) {
                (Some(2), 5) => Ok(Self::DeviceAction(d.decode()?)),
                _ => Err(minicbor::decode::Error::message("unknown session mode")),
            };
        }
        match d.u8()? {
            2 => Ok(Self::Application),
            3 => Ok(Self::ViewOnly),
            _ => Err(minicbor::decode::Error::message("unknown session mode")),
        }
    }
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct HostVerdict {
    #[n(0)]
    pub version: u16,
    #[n(1)]
    pub refused: Option<Refusal>,
}

open_enum! {
    pub enum Refusal {
        Incompatible = 0 => "incompatible",
        PairingRequired = 1 => "pairingRequired",
        TerminalUnavailable = 2 => "terminalUnavailable",
        RemoteControlDisabled = 3 => "remoteControlDisabled",
        DoNotDisturb = 4 => "doNotDisturb",
        ApplicationUnavailable = 5 => "applicationUnavailable",
    }
}

pub fn prologue(init: &HandshakeInit) -> Vec<u8> {
    let mut p = b"airhand e2e 3".to_vec();
    p.extend_from_slice(&init.pattern.code().to_le_bytes());
    if let Some(pake) = &init.pake {
        p.extend_from_slice(&(pake.len() as u32).to_le_bytes());
        p.extend_from_slice(pake);
    }
    p
}

pub fn pake_password(code: u32, pairing: &str) -> Vec<u8> {
    let mut p = b"airhand pairing 3".to_vec();
    p.extend_from_slice(&code.to_le_bytes());
    p.extend_from_slice(pairing.as_bytes());
    p
}

pub fn safety_code(seed: &[u8; 32]) -> String {
    let n = u64::from_le_bytes(seed[..8].try_into().unwrap()) % 1_000_000;
    format!("{:03}-{:03}", n / 1000, n % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prologue_binds_everything_but_the_noise_message() {
        let init = HandshakeInit {
            pattern: Pattern::Pairing,
            pake: Some(vec![1, 2, 3]),
            noise: vec![9; 32],
        };
        let p = prologue(&init);
        let other_noise = HandshakeInit {
            noise: vec![8; 32],
            ..init.clone()
        };
        assert_eq!(prologue(&other_noise), p);
        let other_pake = HandshakeInit {
            pake: Some(vec![1, 2, 4]),
            ..init.clone()
        };
        assert_ne!(prologue(&other_pake), p);
        let other_pattern = HandshakeInit {
            pattern: Pattern::First,
            pake: None,
            ..init
        };
        assert_ne!(prologue(&other_pattern), p);
        let no_pake = HandshakeInit {
            pake: None,
            ..other_pattern.clone()
        };
        assert_eq!(prologue(&no_pake), prologue(&other_pattern));
    }

    #[test]
    fn safety_codes_look_right() {
        let c = safety_code(&[0xab; 32]);
        assert_eq!(c.len(), 7);
        assert_eq!(&c[3..4], "-");
        assert_ne!(safety_code(&[1; 32]), safety_code(&[2; 32]));
        assert_eq!(safety_code(&[0; 32]), "000-000");
    }

    #[test]
    fn unknown_patterns_and_refusals_keep_their_values() {
        let mut e = minicbor::Encoder::new(Vec::new());
        e.array(3).unwrap();
        e.u32(9).unwrap().null().unwrap().bytes(&[1]).unwrap();
        let init: HandshakeInit = minicbor::decode(&e.into_writer()).unwrap();
        assert_eq!(init.pattern, Pattern::Unknown(9));
        assert_eq!(init.pattern.noise(), None);

        let v: HostVerdict = minicbor::decode(&[0x82, 3, 0x18, 50]).unwrap();
        assert_eq!((v.version, v.refused), (3, Some(Refusal::Unknown(50))));
    }
}
