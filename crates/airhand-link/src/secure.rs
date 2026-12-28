use std::future::Future;
use std::time::Duration;

use crate::wire::{read_frame, write_msg};
use airhand_proto::framing::{self, PREFIX};
use airhand_proto::handshake::{
    self, ControllerIntro, HandshakeError, HandshakeFinish, HandshakeInit, HandshakeReply,
    HostVerdict, MAX_MSG, NONCE_LEN, PAKE_CONTROLLER, PAKE_HOST, Pattern, PublicKey, Refusal,
    SEAL_OVERHEAD, SessionMode,
};
use airhand_proto::minicbor::{self, Encode};
use airhand_proto::session::{QualitySettings, StreamView};
use airhand_proto::{Role, SESSION_VERSION, SessionLane, datagram};
use anyhow::{Context, Result, anyhow, bail};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::hkdf;
use spake2::{Ed25519Group, Identity as PakeId, Password, Spake2};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tracing::{debug, info};

use crate::Problem;

pub const STEP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Identity {
    private: [u8; 32],
    public: PublicKey,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("public", &hex(&self.public))
            .finish()
    }
}

impl Identity {
    pub fn generate() -> Self {
        Self::from_private(rand::random())
    }

    pub fn from_private(private: [u8; 32]) -> Self {
        let public = curve25519_dalek::MontgomeryPoint::mul_base_clamped(private).to_bytes();
        Self { private, public }
    }

    pub fn private(&self) -> &[u8; 32] {
        &self.private
    }

    pub fn public(&self) -> &PublicKey {
        &self.public
    }
}

fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned mutable reference within `buf`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

impl Drop for Identity {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.private);
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex32(s: &str) -> Option<[u8; 32]> {
    unhex(s)
}

pub fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.trim();
    if s.len() != N * 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn nonce(counter: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&counter.to_le_bytes());
    Nonce::assume_unique_for_key(n)
}

fn aead_key(raw: &[u8; 32]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, raw).expect("32-byte key"))
}

pub struct Sealer {
    key: LessSafeKey,
    counter: u64,
}

impl Sealer {
    pub fn seal_frame(&mut self, frame: &mut Vec<u8>) -> Result<()> {
        anyhow::ensure!(frame.len() >= PREFIX, "not a frame");
        self.seal_at(frame, PREFIX)?;
        let len = u32::try_from(frame.len() - PREFIX).context("frame exceeds u32 length")?;
        frame[..PREFIX].copy_from_slice(&len.to_le_bytes());
        Ok(())
    }

    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(plaintext.len() + SEAL_OVERHEAD);
        out.extend_from_slice(plaintext);
        self.seal_at(&mut out, 0)?;
        Ok(out)
    }

    pub fn seal_datagram(&mut self, session_id: u64, kind: u8, packet: &[u8]) -> Result<Vec<u8>> {
        let len = datagram::HEADER + packet.len() + SEAL_OVERHEAD;
        anyhow::ensure!(len <= datagram::MAX, "datagram payload too large");
        let mut d = Vec::with_capacity(len);
        d.extend_from_slice(&datagram::header(session_id, kind));
        d.extend_from_slice(packet);
        self.seal_at(&mut d, datagram::HEADER)?;
        Ok(d)
    }

    pub(crate) fn seal_control(
        &mut self,
        session_id: u64,
        msg: &impl Encode<()>,
    ) -> Result<Vec<u8>> {
        let mut d = Vec::with_capacity(64);
        d.extend_from_slice(&datagram::header(session_id, datagram::CONTROL));
        minicbor::encode(msg, &mut d).expect("writing to a Vec can't fail");
        anyhow::ensure!(
            d.len() + SEAL_OVERHEAD <= datagram::MAX,
            "datagram payload too large"
        );
        self.seal_at(&mut d, datagram::HEADER)?;
        Ok(d)
    }

    fn seal_at(&mut self, buf: &mut Vec<u8>, start: usize) -> Result<()> {
        let c = self.counter;
        self.counter = c.checked_add(1).context("nonce counter exhausted")?;
        let tag = self
            .key
            .seal_in_place_separate_tag(nonce(c), Aad::empty(), &mut buf[start..])
            .map_err(|_| anyhow!("encryption failed"))?;
        buf.extend_from_slice(tag.as_ref());
        buf.extend_from_slice(&c.to_le_bytes());
        Ok(())
    }
}

pub fn counter_of(sealed: &[u8]) -> Option<u64> {
    let at = sealed.len().checked_sub(NONCE_LEN)?;
    (sealed.len() >= SEAL_OVERHEAD).then(|| u64::from_le_bytes(sealed[at..].try_into().unwrap()))
}

pub struct Opener {
    key: LessSafeKey,
    order: Order,
}

enum Order {
    Next(u64),
    Window(ReplayWindow),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenError {
    #[error("a session frame is too short")]
    Short,
    #[error("a session frame was dropped, reordered or replayed")]
    Reordered,
    #[error("a session frame failed authentication")]
    Authentication,
}

impl Opener {
    pub(crate) fn expected(&self) -> u64 {
        match &self.order {
            Order::Next(n) => *n,
            Order::Window(w) => w.top,
        }
    }

    pub(crate) fn is_fresh(&self, c: u64) -> bool {
        if c == u64::MAX {
            return false;
        }
        match &self.order {
            Order::Next(n) => c == *n,
            Order::Window(w) => w.fresh(c),
        }
    }

    pub fn open(&mut self, buf: &mut Vec<u8>) -> Result<()> {
        let len = self.open_in_place(buf)?.len();
        buf.truncate(len);
        Ok(())
    }

    pub(crate) fn open_in_place<'a>(&mut self, buf: &'a mut [u8]) -> Result<&'a [u8], OpenError> {
        let c = counter_of(buf).ok_or(OpenError::Short)?;
        if !self.is_fresh(c) {
            return Err(OpenError::Reordered);
        }
        let at = buf.len() - NONCE_LEN;
        let plain = self
            .key
            .open_in_place(nonce(c), Aad::empty(), &mut buf[..at])
            .map_err(|_| OpenError::Authentication)?;
        match &mut self.order {
            Order::Next(next) => *next = c + 1,
            Order::Window(w) => w.accept(c),
        }
        Ok(plain)
    }
}

#[derive(Default)]
struct ReplayWindow {
    top: u64,
    seen: u128,
}

impl ReplayWindow {
    fn fresh(&self, c: u64) -> bool {
        if c == u64::MAX {
            return false;
        }
        if c >= self.top {
            return true;
        }
        let back = self.top - 1 - c;
        back < 128 && self.seen & (1 << back) == 0
    }

    fn accept(&mut self, c: u64) {
        debug_assert!(c < u64::MAX);
        if c >= self.top {
            let shift = c - self.top + 1;
            self.seen = if shift >= 128 { 0 } else { self.seen << shift };
            self.seen |= 1;
            self.top = c + 1;
        } else {
            self.seen |= 1 << (self.top - 1 - c);
        }
    }
}

pub struct LaneKeys {
    pub sealer: Sealer,
    pub opener: Opener,
}

pub struct Secured {
    pub peer: PublicKey,
    pub safety: String,
    pub video: Vec<LaneKeys>,
    pub bulk: LaneKeys,
    pub audio: LaneKeys,
    pub datagrams: LaneKeys,
    pub files: FileKeys,
    pub port_forward: PortForwardKeys,
}

pub struct PortForwardKeys {
    send: [u8; 32],
    recv: [u8; 32],
}

impl PortForwardKeys {
    pub fn sealer(&self, stream: u64) -> Sealer {
        let mut raw = [0; 32];
        derive(&stream.to_le_bytes(), &self.send, b"airhand port forward stream", &mut raw);
        let key = aead_key(&raw);
        zeroize_bytes(&mut raw);
        Sealer { key, counter: 0 }
    }

    pub fn opener(&self, stream: u64) -> Opener {
        let mut raw = [0; 32];
        derive(&stream.to_le_bytes(), &self.recv, b"airhand port forward stream", &mut raw);
        let key = aead_key(&raw);
        zeroize_bytes(&mut raw);
        Opener { key, order: Order::Next(0) }
    }
}

impl Drop for PortForwardKeys {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.send);
        zeroize_bytes(&mut self.recv);
    }
}

pub struct FileKeys {
    send: [u8; 32],
    recv: [u8; 32],
    last_send_fetch: std::sync::Mutex<Option<u32>>,
}

impl FileKeys {
    fn key(root: &[u8; 32], fetch: u32) -> LessSafeKey {
        let mut out = [0u8; 32];
        derive(
            root,
            root,
            format!("airhand file fetch {fetch}").as_bytes(),
            &mut out,
        );
        let key = aead_key(&out);
        zeroize_bytes(&mut out);
        key
    }

    pub fn sealer(&self, fetch: u32) -> Result<Sealer> {
        let mut last = self.last_send_fetch.lock().unwrap();
        if last.is_some_and(|prev| fetch <= prev) {
            bail!("reused file fetch id {fetch}");
        }
        *last = Some(fetch);
        drop(last);
        Ok(Sealer {
            key: Self::key(&self.send, fetch),
            counter: 0,
        })
    }

    pub fn opener(&self, fetch: u32) -> Opener {
        Opener {
            key: Self::key(&self.recv, fetch),
            order: Order::Next(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn test_pair() -> (Self, Self) {
        let (x, y) = ([1u8; 32], [2u8; 32]);
        (
            Self {
                send: x,
                recv: y,
                last_send_fetch: std::sync::Mutex::default(),
            },
            Self {
                send: y,
                recv: x,
                last_send_fetch: std::sync::Mutex::default(),
            },
        )
    }
}

impl Drop for FileKeys {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.send);
        zeroize_bytes(&mut self.recv);
    }
}

struct KeyMaterial {
    role: Role,
    i2r: [u8; 32],
    r2i: [u8; 32],
    h: [u8; 32],
    peer: PublicKey,
    safety: String,
}

impl Drop for KeyMaterial {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.i2r);
        zeroize_bytes(&mut self.r2i);
    }
}

fn label(lane: SessionLane) -> Vec<u8> {
    match lane {
        SessionLane::Control => b"airhand control".to_vec(),
        SessionLane::Video(0) => b"airhand video".to_vec(),
        SessionLane::Video(stream) => format!("airhand video {stream}").into_bytes(),
        SessionLane::Bulk => b"airhand bulk".to_vec(),
        SessionLane::File => b"airhand files".to_vec(),
        SessionLane::PortForward => b"airhand port forward".to_vec(),
    }
}

impl KeyMaterial {
    fn new(role: Role, hs: &mut snow::HandshakeState) -> Result<Self> {
        let peer: PublicKey = hs
            .get_remote_static()
            .context("the peer has no static key")?
            .try_into()
            .context("bad static key")?;
        let h: [u8; 32] = hs
            .get_handshake_hash()
            .try_into()
            .context("unexpected handshake hash length")?;
        let (i2r, r2i) = hs.dangerously_get_raw_split();
        let mut seed = [0u8; 32];
        derive(&h, &h, b"airhand safety code", &mut seed);
        let safety = handshake::safety_code(&seed);
        zeroize_bytes(&mut seed);
        Ok(Self {
            role,
            i2r,
            r2i,
            h,
            peer,
            safety,
        })
    }

    fn split(self) -> (Secured, LaneKeys) {
        let window = || Order::Window(ReplayWindow::default());
        (
            Secured {
                peer: self.peer,
                safety: self.safety.clone(),
                video: (0..airhand_proto::MAX_STREAMS)
                    .map(|s| self.keys(&label(SessionLane::Video(s)), window()))
                    .collect(),
                bulk: self.keys(&label(SessionLane::Bulk), Order::Next(0)),
                audio: self.keys(b"airhand audio", window()),
                datagrams: self.keys(b"airhand control datagram", window()),
                files: FileKeys {
                    send: self.raw(true, &label(SessionLane::File)),
                    recv: self.raw(false, &label(SessionLane::File)),
                    last_send_fetch: std::sync::Mutex::default(),
                },
                port_forward: PortForwardKeys {
                    send: self.raw(true, &label(SessionLane::PortForward)),
                    recv: self.raw(false, &label(SessionLane::PortForward)),
                },
            },
            self.keys(&label(SessionLane::Control), Order::Next(0)),
        )
    }

    fn raw(&self, sending: bool, label: &[u8]) -> [u8; 32] {
        let i2r = sending == (self.role == Role::Controller);
        let ikm = if i2r { &self.i2r } else { &self.r2i };
        let mut out = [0u8; 32];
        derive(&self.h, ikm, label, &mut out);
        out
    }

    fn key(&self, sending: bool, label: &[u8]) -> LessSafeKey {
        let mut raw = self.raw(sending, label);
        let key = aead_key(&raw);
        zeroize_bytes(&mut raw);
        key
    }

    fn keys(&self, label: &[u8], order: Order) -> LaneKeys {
        LaneKeys {
            sealer: Sealer {
                key: self.key(true, label),
                counter: 0,
            },
            opener: Opener {
                key: self.key(false, label),
                order,
            },
        }
    }
}

#[cfg(test)]
pub(crate) fn test_lane(ordered: bool) -> (Sealer, Opener) {
    let raw = [7u8; 32];
    let order = if ordered {
        Order::Next(0)
    } else {
        Order::Window(ReplayWindow::default())
    };
    (
        Sealer {
            key: aead_key(&raw),
            counter: 0,
        },
        Opener {
            key: aead_key(&raw),
            order,
        },
    )
}

fn derive(salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8; 32]) {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm);
    prk.expand(&[info], hkdf::HKDF_SHA256)
        .and_then(|okm| okm.fill(out))
        .expect("32 bytes is a valid HKDF-SHA256 output length");
}

fn noise(pattern: Pattern) -> Result<snow::params::NoiseParams> {
    let name = pattern
        .noise()
        .with_context(|| format!("unsupported handshake pattern {pattern:?}"))?;
    Ok(name.parse().expect("valid noise pattern"))
}

async fn read_step<R: AsyncRead + Unpin>(r: &mut R, buf: &mut Vec<u8>) -> Result<()> {
    let got = tokio::time::timeout(STEP_TIMEOUT, read_frame(r, MAX_MSG, buf))
        .await
        .context("the end-to-end handshake timed out")??;
    anyhow::ensure!(got, "the session closed during the end-to-end handshake");
    Ok(())
}

async fn send_step<W: AsyncWrite + Unpin, T: airhand_proto::minicbor::Encode<()>>(
    w: &mut W,
    msg: &T,
) -> Result<()> {
    tokio::time::timeout(STEP_TIMEOUT, write_msg(w, msg))
        .await
        .context("the end-to-end handshake writer timed out")??;
    Ok(())
}

fn noise_buf() -> Vec<u8> {
    vec![0; MAX_MSG]
}

pub struct Initiated {
    pub secured: Secured,
    pub opener: Opener,
    pub sealer: Sealer,
}

pub struct InitiatorParams<'a> {
    pub code: u32,
    pub me: &'a Identity,
    pub host_key: Option<PublicKey>,
    pub pairing: Option<&'a str>,
    pub intro: &'a ControllerIntro,
}

pub struct Initiator {
    hs: snow::HandshakeState,
    pattern: Pattern,
    pake: Option<Spake2<Ed25519Group>>,
    intro: Vec<u8>,
    version: u16,
}

pub fn initiate(p: InitiatorParams<'_>) -> Result<(Initiator, Vec<u8>)> {
    let pattern = match (p.pairing, p.host_key) {
        (Some(_), _) => Pattern::Pairing,
        (None, Some(_)) => Pattern::Known,
        (None, None) => Pattern::First,
    };
    let pake = p.pairing.map(|code| {
        let mut pw = handshake::pake_password(p.code, code);
        let res = Spake2::<Ed25519Group>::start_a(
            &Password::new(&pw),
            &PakeId::new(PAKE_CONTROLLER),
            &PakeId::new(PAKE_HOST),
        );
        zeroize_bytes(&mut pw);
        res
    });
    let mut init = HandshakeInit {
        pattern,
        pake: pake.as_ref().map(|(_, msg)| msg.clone()),
        noise: Vec::new(),
    };
    let prologue = handshake::prologue(&init);
    let mut builder = snow::Builder::new(noise(pattern)?)
        .local_private_key(p.me.private())?
        .prologue(&prologue)?;
    if let (Pattern::Known, Some(k)) = (pattern, &p.host_key) {
        builder = builder.remote_public_key(k)?;
    }
    let mut hs = builder.build_initiator()?;
    let intro = framing::to_vec(p.intro);
    let mut msg = noise_buf();
    let first: &[u8] = if pattern == Pattern::Known {
        &intro
    } else {
        &[]
    };
    let n = hs.write_message(first, &mut msg)?;
    msg.truncate(n);
    init.noise = msg;
    let init = framing::to_vec(&init);
    anyhow::ensure!(init.len() <= MAX_MSG, "the handshake message is too large");
    Ok((
        Initiator {
            hs,
            pattern,
            pake: pake.map(|(s, _)| s),
            intro,
            version: p.intro.version,
        },
        init,
    ))
}

impl Initiator {
    pub async fn finish<R, W>(self, recv: &mut R, send: &mut W) -> Result<Initiated>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let Self {
            mut hs,
            pattern,
            pake,
            intro,
            version,
        } = self;
        let mut buf = Vec::new();
        read_step(recv, &mut buf).await?;
        let reply: HandshakeReply = framing::decode_known(&buf)?;
        if let Some(e) = reply.error {
            return Err(handshake_problem(e, pattern).into());
        }
        if let Some(spake) = pake {
            let theirs = reply
                .pake
                .as_deref()
                .context("the host didn't answer the pairing")?;
            let mut psk = spake
                .finish(theirs)
                .map_err(|_| anyhow!("bad pairing message from the host"))?;
            let set_res = hs.set_psk(3, &psk);
            zeroize_bytes(&mut psk);
            set_res?;
        }
        let msg2 = reply
            .noise
            .as_deref()
            .context("the host sent no handshake message")?;
        let mut payload = noise_buf();
        hs.read_message(msg2, &mut payload)
            .map_err(|_| -> anyhow::Error {
                if pattern == Pattern::Known {
                    Problem::HostKeyChanged.into()
                } else {
                    anyhow!("the host's handshake message failed authentication")
                }
            })?;

        let verdict = if pattern == Pattern::Known {
            reply.verdict
        } else {
            let n = hs.write_message(&intro, &mut payload)?;
            payload.truncate(n);
            send_step(send, &HandshakeFinish { noise: payload }).await?;
            read_step(recv, &mut buf).await?;
            let reply: HandshakeReply = framing::decode_known(&buf)?;
            if let Some(e) = reply.error {
                return Err(handshake_problem(e, pattern).into());
            }
            reply.verdict
        };
        anyhow::ensure!(hs.is_handshake_finished(), "the handshake didn't finish");
        let (
            secured,
            LaneKeys {
                mut opener,
                mut sealer,
            },
        ) = KeyMaterial::new(Role::Controller, &mut hs)?.split();
        let mut verdict = verdict.context("the host sent no verdict")?;
        opener.open(&mut verdict)?;
        let verdict: HostVerdict = framing::decode_known(&verdict)?;
        if verdict.version != version {
            return Err(Problem::PeerIncompatible {
                peer: verdict.version,
                ours: version,
            }
            .into());
        }
        match verdict.refused {
            None => {}
            Some(Refusal::PairingRequired) => return Err(Problem::PairingRequired.into()),
            Some(Refusal::TerminalUnavailable) => {
                return Err(Problem::TerminalUnavailable.into());
            }
            Some(Refusal::ApplicationUnavailable) => {
                return Err(Problem::ApplicationUnavailable.into());
            }
            Some(Refusal::RemoteControlDisabled) => {
                return Err(Problem::RemoteControlDisabled.into());
            }
            Some(Refusal::DoNotDisturb) => {
                return Err(Problem::DoNotDisturb.into());
            }
            Some(r) => bail!("the host refused the connection ({r:?})"),
        }
        let mut confirm = Vec::with_capacity(PREFIX + SEAL_OVERHEAD);
        confirm.extend_from_slice(&[0u8; PREFIX]);
        sealer.seal_frame(&mut confirm)?;
        tokio::time::timeout(STEP_TIMEOUT, send.write_all(&confirm))
            .await
            .context("the handshake confirmation writer timed out")??;
        debug!(?pattern, version, safety = %secured.safety, "end-to-end handshake done");
        Ok(Initiated {
            secured,
            opener,
            sealer,
        })
    }
}

fn handshake_problem(e: HandshakeError, pattern: Pattern) -> Problem {
    match e {
        HandshakeError::UnknownKey if pattern == Pattern::Known => Problem::HostKeyChanged,
        HandshakeError::PairingFailed => Problem::PairingFailed,
        HandshakeError::PairingUnavailable => Problem::PairingUnavailable,
        HandshakeError::RemoteControlDisabled => Problem::RemoteControlDisabled,
        HandshakeError::DoNotDisturb => Problem::DoNotDisturb,
        e => Problem::failed(format!("end-to-end handshake failed: {e:?}")),
    }
}

pub trait PairingAttempt: Send {
    fn code(&self) -> &str;
    fn complete(self: Box<Self>, key: PublicKey, name: &str) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncomingPolicy {
    Allow,
    Disabled,
    DoNotDisturb,
}

pub trait Gate: Send + Sync + 'static {
    fn identity(&self) -> Identity;
    fn begin_pairing(&self) -> Option<Box<dyn PairingAttempt + '_>> {
        None
    }
    fn is_known(&self, key: &PublicKey) -> bool;
    fn allows_same_account(&self) -> bool {
        false
    }
    fn terminal(&self) -> bool {
        false
    }
    /// 必须有独立窗口采集路径，不能退回显示器采集。
    fn application(&self) -> bool {
        false
    }
    fn view_only_policy(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        None
    }
    fn incoming_policy(&self) -> IncomingPolicy {
        IncomingPolicy::Allow
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Paired,
    Known,
    SameAccount,
}

pub struct Responded {
    pub secured: Secured,
    pub sealer: Sealer,
    pub opener: Opener,
    pub intro: ControllerIntro,
    pub admission: Admission,
}

pub struct ResponderParams<'a> {
    pub code: u32,
    pub gate: &'a dyn Gate,
    pub same_account: bool,
}

pub async fn respond<W, R, F>(
    init: &[u8],
    send: &mut W,
    recv: F,
    p: ResponderParams<'_>,
) -> Result<(Responded, Option<R>)>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
    F: Future<Output = Result<R>>,
{
    if init.len() > MAX_MSG {
        fail(send, HandshakeError::Malformed).await;
        bail!("the controller's first handshake message is too large");
    }
    let init: HandshakeInit = match framing::decode_known(init) {
        Ok(i) => i,
        Err(e) => {
            fail(send, HandshakeError::Malformed).await;
            return Err(e.into());
        }
    };
    let pattern = init.pattern;
    if !pattern.is_known() {
        fail(send, HandshakeError::Unsupported).await;
        bail!("unsupported end-to-end handshake pattern {pattern:?}");
    }
    match p.gate.incoming_policy() {
        IncomingPolicy::Allow => {}
        IncomingPolicy::Disabled => {
            fail(send, HandshakeError::RemoteControlDisabled).await;
            bail!("remote control is disabled on this host");
        }
        IncomingPolicy::DoNotDisturb => {
            fail(send, HandshakeError::DoNotDisturb).await;
            bail!("host is in Do Not Disturb mode");
        }
    }
    let me = p.gate.identity();
    let mut reply = HandshakeReply::default();
    let mut psk = None;
    let mut pairing = None;
    if pattern == Pattern::Pairing {
        let Some(theirs) = init.pake.as_deref().filter(|b| !b.is_empty()) else {
            fail(send, HandshakeError::Malformed).await;
            bail!("missing pairing message");
        };
        let Some(attempt) = p.gate.begin_pairing() else {
            fail(send, HandshakeError::PairingUnavailable).await;
            bail!("a controller tried to pair, but pairing is off");
        };
        let mut password = handshake::pake_password(p.code, attempt.code());
        pairing = Some(attempt);
        let (spake, msg_b) = Spake2::<Ed25519Group>::start_b(
            &Password::new(&password),
            &PakeId::new(PAKE_CONTROLLER),
            &PakeId::new(PAKE_HOST),
        );
        zeroize_bytes(&mut password);
        match spake.finish(theirs) {
            Ok(k) => psk = Some(k),
            Err(_) => {
                fail(send, HandshakeError::Malformed).await;
                bail!("bad pairing message");
            }
        }
        reply.pake = Some(msg_b);
    }
    let prologue = handshake::prologue(&init);
    let mut hs = snow::Builder::new(noise(pattern)?)
        .local_private_key(me.private())?
        .prologue(&prologue)?
        .build_responder()?;
    if let Some(mut psk) = psk {
        let set_res = hs.set_psk(3, &psk);
        zeroize_bytes(&mut psk);
        set_res?;
    }
    let mut payload = noise_buf();
    let n = match hs.read_message(&init.noise, &mut payload) {
        Ok(n) => n,
        Err(_) => {
            let e = if pattern == Pattern::Known {
                HandshakeError::UnknownKey
            } else {
                HandshakeError::Malformed
            };
            fail(send, e).await;
            bail!("the controller's first handshake message failed authentication ({e:?})");
        }
    };
    let mut msg = noise_buf();
    let m = hs.write_message(&[], &mut msg)?;
    msg.truncate(m);
    reply.noise = Some(msg);

    let (n, stream) = if pattern == Pattern::Known {
        (n, None)
    } else {
        send_step(send, &reply).await?;
        reply = HandshakeReply::default();
        let mut r = recv.await?;
        let mut buf = Vec::new();
        read_step(&mut r, &mut buf).await?;
        let finish: HandshakeFinish = match framing::decode_known(&buf) {
            Ok(f) => f,
            Err(e) => {
                fail(send, HandshakeError::Malformed).await;
                return Err(e.into());
            }
        };
        match hs.read_message(&finish.noise, &mut payload) {
            Ok(n) => (n, Some(r)),
            Err(_) if pattern == Pattern::Pairing => {
                drop(pairing.take());
                fail(send, HandshakeError::PairingFailed).await;
                bail!("a controller entered a wrong pairing code");
            }
            Err(_) => {
                fail(send, HandshakeError::Malformed).await;
                bail!("the controller's last handshake message failed authentication");
            }
        }
    };
    anyhow::ensure!(hs.is_handshake_finished(), "the handshake didn't finish");
    let intro: ControllerIntro = match framing::decode_known(&payload[..n]) {
        Ok(i) => i,
        Err(e) => {
            fail(send, HandshakeError::Malformed).await;
            return Err(e.into());
        }
    };
    let (secured, LaneKeys { opener, mut sealer }) = KeyMaterial::new(Role::Host, &mut hs)?.split();

    let compatible = intro.version == SESSION_VERSION;
    let restricted = intro.mode != SessionMode::ViewOnly
        && p.gate.view_only_policy().is_some_and(|rx| *rx.borrow());
    let policy_refusal = match p.gate.incoming_policy() {
        IncomingPolicy::Allow if restricted => Some(Refusal::RemoteControlDisabled),
        IncomingPolicy::Allow => None,
        IncomingPolicy::Disabled => Some(Refusal::RemoteControlDisabled),
        IncomingPolicy::DoNotDisturb => Some(Refusal::DoNotDisturb),
    };
    let admission = if !compatible || policy_refusal.is_some() {
        None
    } else if pattern == Pattern::Pairing {
        Some(Admission::Paired)
    } else if p.gate.is_known(&secured.peer) {
        Some(Admission::Known)
    } else if p.same_account && p.gate.allows_same_account() {
        Some(Admission::SameAccount)
    } else {
        None
    };
    let refused = if !compatible {
        Some(Refusal::Incompatible)
    } else if let Some(r) = policy_refusal {
        Some(r)
    } else if admission.is_none()
        || (matches!(intro.mode, SessionMode::DeviceAction(_)) && pattern != Pattern::Known)
    {
        // 设备操作要求双方已有既有信任（Pattern::Known），不能顺带配对或重新信任另一台设备。
        Some(Refusal::PairingRequired)
    } else {
        None
    };
    if let (None, Some(attempt)) = (refused, pairing) {
        if !attempt.complete(secured.peer, &intro.name) {
            fail(send, HandshakeError::PairingUnavailable).await;
            bail!("pairing was revoked during the handshake");
        }
        info!(name = %intro.name, key = %hex(&secured.peer), "a controller paired with this host");
    }
    let refused = refused.or_else(|| match intro.mode {
        SessionMode::Terminal if !p.gate.terminal() => Some(Refusal::TerminalUnavailable),
        SessionMode::Application if !p.gate.application() => Some(Refusal::ApplicationUnavailable),
        _ => None,
    });
    let verdict = HostVerdict {
        version: SESSION_VERSION,
        refused,
    };
    reply.verdict = Some(sealer.seal(&framing::to_vec(&verdict))?);
    send_step(send, &reply).await?;
    if let Some(r) = refused {
        bail!("refused the controller: {r:?}");
    }
    Ok((
        Responded {
            secured,
            sealer,
            opener,
            intro,
            admission: admission.expect("checked above"),
        },
        stream,
    ))
}

async fn fail<W: AsyncWrite + Unpin>(send: &mut W, e: HandshakeError) {
    let _ = send_step(
        send,
        &HandshakeReply {
            error: Some(e),
            ..Default::default()
        },
    )
    .await;
}

pub fn controller_intro(
    name: &str,
    os: &str,
    settings: QualitySettings,
    audio: bool,
    view: Vec<StreamView>,
    privacy: bool,
) -> ControllerIntro {
    ControllerIntro {
        version: SESSION_VERSION,
        name: name.to_string(),
        os: os.to_string(),
        settings: settings.sanitized(),
        audio,
        view,
        privacy,
        mode: SessionMode::Desktop,
        virtual_display: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TestGate {
        me: Identity,
        code: Mutex<Option<String>>,
        failures: AtomicU32,
        known: Mutex<HashSet<PublicKey>>,
        terminal: std::sync::atomic::AtomicBool,
        application: std::sync::atomic::AtomicBool,
        same_account: std::sync::atomic::AtomicBool,
        policy: Mutex<IncomingPolicy>,
    }

    impl TestGate {
        fn new(code: Option<&str>) -> Self {
            Self {
                me: Identity::generate(),
                code: Mutex::new(code.map(Into::into)),
                failures: AtomicU32::new(0),
                known: Mutex::default(),
                terminal: Default::default(),
                application: Default::default(),
                same_account: Default::default(),
                policy: Mutex::new(IncomingPolicy::Allow),
            }
        }
    }

    impl Gate for TestGate {
        fn identity(&self) -> Identity {
            self.me.clone()
        }
        fn begin_pairing(&self) -> Option<Box<dyn PairingAttempt + '_>> {
            Some(Box::new(TestAttempt {
                gate: self,
                code: self.code.lock().unwrap().clone()?,
                completed: false,
            }))
        }
        fn is_known(&self, key: &PublicKey) -> bool {
            self.known.lock().unwrap().contains(key)
        }
        fn allows_same_account(&self) -> bool {
            self.same_account.load(Ordering::Relaxed)
        }
        fn terminal(&self) -> bool {
            self.terminal.load(Ordering::Relaxed)
        }
        fn application(&self) -> bool {
            self.application.load(Ordering::Relaxed)
        }
        fn incoming_policy(&self) -> IncomingPolicy {
            *self.policy.lock().unwrap()
        }
    }

    struct TestAttempt<'a> {
        gate: &'a TestGate,
        code: String,
        completed: bool,
    }
    impl PairingAttempt for TestAttempt<'_> {
        fn code(&self) -> &str {
            &self.code
        }
        fn complete(mut self: Box<Self>, key: PublicKey, _: &str) -> bool {
            self.gate.known.lock().unwrap().insert(key);
            self.completed = true;
            true
        }
    }
    impl Drop for TestAttempt<'_> {
        fn drop(&mut self) {
            if !self.completed {
                self.gate.failures.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    type Pipe = (
        tokio::io::ReadHalf<tokio::io::DuplexStream>,
        tokio::io::WriteHalf<tokio::io::DuplexStream>,
    );

    fn pipes() -> (Pipe, Pipe) {
        let (a, b) = tokio::io::duplex(1 << 20);
        (tokio::io::split(a), tokio::io::split(b))
    }

    fn params<'a>(
        me: &'a Identity,
        host_key: Option<PublicKey>,
        pairing: Option<&'a str>,
        intro: &'a ControllerIntro,
    ) -> InitiatorParams<'a> {
        InitiatorParams {
            code: 123_456,
            me,
            host_key,
            pairing,
            intro,
        }
    }

    fn responder(gate: &TestGate) -> ResponderParams<'_> {
        ResponderParams {
            code: 123_456,
            gate,
            same_account: false,
        }
    }

    async fn run(
        gate: &TestGate,
        me: &Identity,
        host_key: Option<PublicKey>,
        pairing: Option<&str>,
    ) -> (Result<Initiated>, Result<Responded>) {
        run_with(gate, me, host_key, pairing, test_intro()).await
    }

    async fn run_with(
        gate: &TestGate,
        me: &Identity,
        host_key: Option<PublicKey>,
        pairing: Option<&str>,
        intro: ControllerIntro,
    ) -> (Result<Initiated>, Result<Responded>) {
        run_with_account(gate, me, host_key, pairing, intro, false).await
    }

    async fn run_with_account(
        gate: &TestGate,
        me: &Identity,
        host_key: Option<PublicKey>,
        pairing: Option<&str>,
        intro: ControllerIntro,
        same_account: bool,
    ) -> (Result<Initiated>, Result<Responded>) {
        let ((mut cr, mut cw), (mut hr, mut hw)) = pipes();
        let (initiator, init) = initiate(params(me, host_key, pairing, &intro)).unwrap();
        let c = async move { initiator.finish(&mut cr, &mut cw).await };
        let h = async move {
            let rp = ResponderParams {
                same_account,
                ..responder(gate)
            };
            let (mut r, _) = respond(&init, &mut hw, async { Ok(&mut hr) }, rp).await?;
            let mut buf = Vec::new();
            read_frame(&mut hr, 1 << 16, &mut buf).await?;
            r.opener.open(&mut buf)?;
            anyhow::ensure!(buf.is_empty(), "expected empty handshake confirm");
            Ok(r)
        };
        tokio::join!(c, h)
    }

    fn problem(r: Result<Initiated>) -> Problem {
        Problem::from_error(r.err().expect("expected a failure"), Problem::failed)
    }

    fn test_intro() -> ControllerIntro {
        let settings = QualitySettings {
            fps: 60,
            ..QualitySettings::default()
        };
        controller_intro(
            "ctl",
            "test",
            settings,
            true,
            vec![StreamView::display(1)],
            false,
        )
    }

    #[tokio::test]
    async fn terminal_sessions_need_the_hosts_consent() {
        let gate = TestGate::new(Some("123456"));
        let me = Identity::generate();
        let terminal = || ControllerIntro {
            mode: SessionMode::Terminal,
            ..test_intro()
        };
        let (c, h) = run_with(&gate, &me, None, Some("123456"), terminal()).await;
        assert_eq!(problem(c), Problem::TerminalUnavailable);
        assert!(h.is_err());
        assert!(gate.known.lock().unwrap().contains(me.public()));
        assert_eq!(gate.failures.load(Ordering::Relaxed), 0);
        let (c, h) = run(&gate, &me, None, None).await;
        assert!(c.is_ok() && h.unwrap().intro.mode == SessionMode::Desktop);
        gate.terminal.store(true, Ordering::Relaxed);
        let (c, h) = run_with(&gate, &me, None, None, terminal()).await;
        assert!(c.is_ok());
        assert_eq!(h.unwrap().intro.mode, SessionMode::Terminal);
        let app = || ControllerIntro {
            mode: SessionMode::Application,
            ..test_intro()
        };
        let (c, h) = run_with(&gate, &me, None, None, app()).await;
        assert!(h.is_err());
        assert_eq!(problem(c), Problem::ApplicationUnavailable);
        gate.application.store(true, Ordering::Relaxed);
        let (c, h) = run_with(&gate, &me, None, None, app()).await;
        assert!(c.is_ok());
        assert_eq!(h.unwrap().intro.mode, SessionMode::Application);
    }

    #[tokio::test]
    async fn view_only_requires_pairing_and_survives_reconnect() {
        let gate = TestGate::new(Some("482913"));
        let me = Identity::generate();
        let viewer = || ControllerIntro {
            mode: SessionMode::ViewOnly,
            ..test_intro()
        };
        let (c, h) = run_with(&gate, &me, None, None, viewer()).await;
        assert_eq!(problem(c), Problem::PairingRequired);
        assert!(h.is_err());
        let (c, h) = run_with(&gate, &me, None, Some("482913"), viewer()).await;
        assert_eq!(h.unwrap().intro.mode, SessionMode::ViewOnly);
        let (c, h) = run_with(&gate, &me, Some(c.unwrap().secured.peer), None, viewer()).await;
        assert!(c.is_ok());
        assert_eq!(h.unwrap().intro.mode, SessionMode::ViewOnly);
    }

    #[tokio::test]
    async fn first_contact_then_known_key() {
        let gate = TestGate::new(None);
        let me = Identity::generate();
        gate.known.lock().unwrap().insert(*me.public());
        let (c, h) = run(&gate, &me, None, None).await;
        let (c, h) = (c.unwrap(), h.unwrap());
        assert_eq!(c.secured.peer, *gate.me.public());
        assert_eq!(h.secured.peer, *me.public());
        assert_eq!(c.secured.safety, h.secured.safety);
        assert_eq!(h.admission, Admission::Known);
        assert_eq!(h.intro.name, "ctl");
        assert_eq!((h.intro.settings.fps, h.intro.audio), (60, true));
        assert_eq!(h.intro.view, [StreamView::display(1)]);
        assert_eq!(h.intro.version, SESSION_VERSION);

        let mut c_send = c.secured.bulk.sealer;
        let mut h_recv = h.secured.bulk.opener;
        let mut frame = framing::encode_with_spare(
            &airhand_proto::session::ControllerMsg::Clipboard { text: "hi".into() },
            SEAL_OVERHEAD,
        );
        let cap = frame.capacity();
        c_send.seal_frame(&mut frame).unwrap();
        assert_eq!(frame.capacity(), cap, "sealing reallocated");
        let mut payload = frame[4..].to_vec();
        h_recv.open(&mut payload).unwrap();
        let (mut h_video, mut c_video) = (h.secured.video, c.secured.video);
        assert_eq!(h_video.len(), airhand_proto::MAX_STREAMS as usize);
        let mut frame = airhand_proto::media::frame(&[7; 24], &[b"hello"]);
        h_video[1].sealer.seal_frame(&mut frame).unwrap();
        let mut payload = frame[4..].to_vec();
        assert!(c_video[0].opener.open(&mut payload.clone()).is_err());
        c_video[1].opener.open(&mut payload).unwrap();
        assert_eq!(&payload[24..], b"hello");
        let mut frame = airhand_proto::media::frame(&[7; 24], &[b"first"]);
        h_video[0].sealer.seal_frame(&mut frame).unwrap();
        let mut payload = frame[4..].to_vec();
        c_video[0].opener.open(&mut payload).unwrap();
        assert_eq!(&payload[24..], b"first");
        let (mut h_send, mut c_recv) = (h.sealer, c.opener);
        let mut f = framing::encode(&airhand_proto::session::HostMsg::Bye(
            airhand_proto::session::ByeReason::Kicked,
        ));
        h_send.seal_frame(&mut f).unwrap();
        let mut p = f[4..].to_vec();
        c_recv.open(&mut p).unwrap();
        let (mut c_send, mut h_recv) = (c.sealer, h.opener);
        let mut f = framing::encode(&airhand_proto::session::ControllerMsg::RequestKeyframe {
            after: 1,
            stream: 0,
        });
        c_send.seal_frame(&mut f).unwrap();
        let mut p = f[4..].to_vec();
        h_recv.open(&mut p).unwrap();

        let (c, h) = run(&gate, &me, Some(*gate.me.public()), None).await;
        let (c, h) = (c.unwrap(), h.unwrap());
        assert_eq!(c.secured.safety, h.secured.safety);
        assert_eq!(h.secured.peer, *me.public());
    }

    #[tokio::test]
    async fn a_different_host_key_needs_pairing_again() {
        let gate = TestGate::new(Some("123456"));
        let me = Identity::generate();
        let stale = *Identity::generate().public();
        let (c, h) = run(&gate, &me, Some(stale), None).await;
        assert_eq!(problem(c), Problem::HostKeyChanged);
        assert!(h.is_err());
        let (c, _) = run(&gate, &me, Some(stale), Some("000000")).await;
        assert_eq!(problem(c), Problem::PairingFailed);
        let (c, h) = run(&gate, &me, Some(stale), Some("123456")).await;
        assert_eq!(c.unwrap().secured.peer, *gate.me.public());
        assert_eq!(h.unwrap().admission, Admission::Paired);
    }

    #[tokio::test]
    async fn pairing() {
        let gate = TestGate::new(Some("482913"));
        let me = Identity::generate();
        let (c, h) = run(&gate, &me, None, None).await;
        assert_eq!(problem(c), Problem::PairingRequired);
        assert!(h.is_err());
        let (c, h) = run(&gate, &me, None, Some("000000")).await;
        assert_eq!(problem(c), Problem::PairingFailed);
        assert!(h.is_err());
        assert_eq!(gate.failures.load(Ordering::Relaxed), 1);
        let (c, h) = run(&gate, &me, None, Some("482913")).await;
        let (c, h) = (c.unwrap(), h.unwrap());
        assert_eq!(h.admission, Admission::Paired);
        assert_eq!(c.secured.safety, h.secured.safety);
        let (c, h) = run(&gate, &me, Some(c.secured.peer), None).await;
        assert!(c.is_ok());
        assert_eq!(h.unwrap().admission, Admission::Known);
        let (c, _) = run(&gate, &Identity::generate(), Some(*gate.me.public()), None).await;
        assert_eq!(problem(c), Problem::PairingRequired);
        *gate.code.lock().unwrap() = None;
        let (c, _) = run(&gate, &Identity::generate(), None, Some("482913")).await;
        assert_eq!(problem(c), Problem::PairingUnavailable);
    }

    #[tokio::test]
    async fn a_replayed_first_message_cannot_confirm() {
        let gate = TestGate::new(None);
        let me = Identity::generate();
        gate.known.lock().unwrap().insert(*me.public());
        let intro = test_intro();
        let (initiator, first) =
            initiate(params(&me, Some(*gate.me.public()), None, &intro)).unwrap();
        let ((mut cr, mut cw), (hr, mut hw)) = pipes();
        let (c, h) = tokio::join!(
            initiator.finish(&mut cr, &mut cw),
            respond(&first, &mut hw, async { Ok(hr) }, responder(&gate))
        );
        assert!(c.is_ok());
        assert_eq!(h.unwrap().0.admission, Admission::Known);

        let ((mut fake_r, mut fake_w), (mut hr, mut hw)) = pipes();
        let (r, _) = respond(&first, &mut hw, async { Ok(&mut hr) }, responder(&gate))
            .await
            .unwrap();
        assert_eq!(r.admission, Admission::Known);
        let mut buf = Vec::new();
        read_frame(&mut fake_r, 1 << 16, &mut buf).await.unwrap();
        let reply: HandshakeReply = framing::decode_known(&buf).unwrap();
        assert!(reply.verdict.is_some() && reply.error.is_none());
        crate::wire::write_frame(&mut fake_w, &[0u8; 40])
            .await
            .unwrap();
        read_frame(&mut hr, 1 << 16, &mut buf).await.unwrap();
        let mut opener = r.opener;
        assert!(opener.open(&mut buf).is_err());
    }

    #[tokio::test]
    async fn a_session_version_mismatch_cannot_admit_or_pair() {
        let gate = TestGate::new(Some("123456"));
        let me = Identity::generate();
        for version in [SESSION_VERSION - 1, SESSION_VERSION + 1] {
            let intro = ControllerIntro {
                version,
                ..test_intro()
            };
            let (initiator, init) = initiate(params(&me, None, Some("123456"), &intro)).unwrap();
            let ((mut cr, mut cw), (hr, mut hw)) = pipes();
            let (controller, host) = tokio::join!(
                initiator.finish(&mut cr, &mut cw),
                respond(&init, &mut hw, async { Ok(hr) }, responder(&gate))
            );
            assert_eq!(
                problem(controller),
                Problem::PeerIncompatible {
                    peer: SESSION_VERSION,
                    ours: version
                }
            );
            assert!(host.is_err());
            assert!(!gate.is_known(me.public()));
        }
    }

    #[tokio::test]
    async fn bad_handshake_inits_are_rejected() {
        let gate = TestGate::new(None);
        let ((mut cr, _cw), (hr, mut hw)) = pipes();
        let init = framing::to_vec(&HandshakeInit {
            pattern: Pattern::Unknown(7),
            pake: None,
            noise: vec![1, 2, 3],
        });
        let h = respond(&init, &mut hw, async { Ok(hr) }, responder(&gate)).await;
        assert!(h.is_err());
        let mut buf = Vec::new();
        read_frame(&mut cr, 1 << 16, &mut buf).await.unwrap();
        let reply: HandshakeReply = framing::decode_known(&buf).unwrap();
        assert_eq!(reply.error, Some(HandshakeError::Unsupported));
        for bad in [vec![0xff; 3], vec![0x40; MAX_MSG + 1]] {
            let ((mut cr, _cw), (hr, mut hw)) = pipes();
            assert!(
                respond(&bad, &mut hw, async { Ok(hr) }, responder(&gate))
                    .await
                    .is_err()
            );
            read_frame(&mut cr, 1 << 16, &mut buf).await.unwrap();
            let reply: HandshakeReply = framing::decode_known(&buf).unwrap();
            assert_eq!(reply.error, Some(HandshakeError::Malformed));
        }
    }

    #[tokio::test]
    async fn tampering_is_detected() {
        let gate = TestGate::new(None);
        let me = Identity::generate();
        let intro = test_intro();
        let (initiator, init) = initiate(params(&me, None, None, &intro)).unwrap();
        let mut tampered: HandshakeInit = framing::decode_known(&init).unwrap();
        let last = tampered.noise.len() - 1;
        tampered.noise[last] ^= 1;
        let tampered = framing::to_vec(&tampered);
        let ((mut cr, mut cw), (hr, mut hw)) = pipes();
        let (c, h) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                async move { initiator.finish(&mut cr, &mut cw).await },
                async move {
                    let r = respond(&tampered, &mut hw, async { Ok(hr) }, responder(&gate)).await;
                    drop(hw);
                    r
                }
            )
        })
        .await
        .unwrap();
        assert!(c.is_err() && h.is_err());
    }

    fn materials() -> (KeyMaterial, KeyMaterial) {
        let a = Identity::generate();
        let b = Identity::generate();
        let mut i = snow::Builder::new(noise(Pattern::First).unwrap())
            .local_private_key(a.private())
            .unwrap()
            .build_initiator()
            .unwrap();
        let mut r = snow::Builder::new(noise(Pattern::First).unwrap())
            .local_private_key(b.private())
            .unwrap()
            .build_responder()
            .unwrap();
        let mut m = [0u8; 1024];
        let mut p = [0u8; 1024];
        let n = i.write_message(&[], &mut m).unwrap();
        r.read_message(&m[..n], &mut p).unwrap();
        let n = r.write_message(&[], &mut m).unwrap();
        i.read_message(&m[..n], &mut p).unwrap();
        let n = i.write_message(&[], &mut m).unwrap();
        r.read_message(&m[..n], &mut p).unwrap();
        (
            KeyMaterial::new(Role::Controller, &mut i).unwrap(),
            KeyMaterial::new(Role::Host, &mut r).unwrap(),
        )
    }

    #[test]
    fn frames_fail_when_dropped_reordered_or_moved() {
        let (ctl, host) = materials();
        let control = |m: &KeyMaterial| m.keys(&label(SessionLane::Control), Order::Next(0));
        let frames: Vec<Vec<u8>> = {
            let mut s = control(&ctl).sealer;
            (0..3u8)
                .map(|k| {
                    let mut f = framing::encode_with_spare(
                        &airhand_proto::session::ControllerMsg::RequestKeyframe {
                            after: k as u32,
                            stream: 0,
                        },
                        SEAL_OVERHEAD,
                    );
                    let cap = f.capacity();
                    s.seal_frame(&mut f).unwrap();
                    assert_eq!(f.capacity(), cap, "sealing reallocated");
                    assert_eq!(f[f.len() - NONCE_LEN..], u64::from(k).to_le_bytes());
                    f[4..].to_vec()
                })
                .collect()
        };
        let mut o = control(&host).opener;
        for f in &frames {
            o.open(&mut f.clone()).unwrap();
        }
        let mut o = control(&host).opener;
        o.open(&mut frames[0].clone()).unwrap();
        assert!(o.open(&mut frames[2].clone()).is_err());
        assert!(o.open(&mut frames[0].clone()).is_err());
        let mut forged = frames[2].clone();
        let at = forged.len() - NONCE_LEN;
        forged[at] = 1;
        assert!(o.open(&mut forged).is_err());
        o.open(&mut frames[1].clone()).unwrap();
        let mut o = host.keys(&label(SessionLane::Bulk), Order::Next(0)).opener;
        assert!(o.open(&mut frames[0].clone()).is_err());
        let back = control(&host).sealer.seal(b"x").unwrap();
        let mut o = control(&host).opener;
        assert!(o.open(&mut back.clone()).is_err());
        assert!(o.open(&mut vec![0; SEAL_OVERHEAD - 1]).is_err());

        let (ctl_keys, _) = ctl.split();
        let (host_keys, _) = host.split();
        let mut s = host_keys.audio.sealer;
        let mut o = ctl_keys.audio.opener;
        let d: Vec<Vec<u8>> = (0..4u8)
            .map(|k| {
                s.seal_datagram(7, airhand_proto::datagram::AUDIO, &[k; 10])
                    .unwrap()
            })
            .collect();
        assert_eq!(airhand_proto::datagram::session(&d[0]), Some(7));
        assert_eq!(
            airhand_proto::datagram::kind(&d[0]),
            Some(airhand_proto::datagram::AUDIO)
        );
        let body = |d: &Vec<u8>| d[airhand_proto::datagram::HEADER..].to_vec();
        assert_eq!(counter_of(&body(&d[2])), Some(2));
        assert_eq!(counter_of(&[0; SEAL_OVERHEAD - 1]), None);
        let open = |o: &mut Opener, mut b: Vec<u8>| o.open(&mut b).map(|()| b);
        assert_eq!(open(&mut o, body(&d[1])).unwrap(), [1; 10]);
        assert_eq!(open(&mut o, body(&d[0])).unwrap(), [0; 10]);
        assert!(open(&mut o, body(&d[1])).is_err());
        let mut bad = body(&d[3]);
        bad[2] ^= 1;
        assert!(open(&mut o, bad).is_err());
        assert_eq!(open(&mut o, body(&d[3])).unwrap(), [3; 10]);
        assert_eq!(open(&mut o, body(&d[2])).unwrap(), [2; 10]);
        let mut c = host_keys.datagrams.sealer;
        let control = c.seal(&[1]).unwrap();
        assert!(open(&mut o, control.clone()).is_err());
        let mut o = ctl_keys.datagrams.opener;
        assert_eq!(open(&mut o, control.clone()).unwrap(), [1]);
        assert!(open(&mut o, control).is_err());
    }

    #[test]
    fn replay_window() {
        let mut w = ReplayWindow::default();
        for c in [5, 3, 200, 199, 73] {
            assert!(w.fresh(c), "{c}");
            w.accept(c);
            assert!(!w.fresh(c), "{c}");
        }
        assert!(!w.fresh(5));
        assert!(w.fresh(198));
        assert!(w.fresh(1000));
    }

    #[test]
    fn identity_roundtrip() {
        let a = Identity::generate();
        let b = Identity::from_private(*a.private());
        assert_eq!(a.public(), b.public());
        assert_eq!(unhex32(&hex(a.public())), Some(*a.public()));
        assert_eq!(unhex32("zz"), None);
    }

    #[tokio::test]
    async fn same_account_admission_requires_both_server_attestation_and_host_consent() {
        let gate = TestGate::new(Some("482913"));
        let me = Identity::generate();

        let (c, h) = run_with_account(&gate, &me, None, None, test_intro(), true).await;
        assert_eq!(problem(c), Problem::PairingRequired);
        assert!(h.is_err());

        gate.same_account.store(true, Ordering::Relaxed);
        let (c, h) = run_with_account(&gate, &me, None, None, test_intro(), false).await;
        assert_eq!(problem(c), Problem::PairingRequired);
        assert!(h.is_err());

        let (c, h) = run_with_account(&gate, &me, None, None, test_intro(), true).await;
        let (c, h) = (c.unwrap(), h.unwrap());
        assert_eq!(h.admission, Admission::SameAccount);
        assert_eq!(c.secured.peer, *gate.me.public());

        let (c, h) = run_with_account(
            &gate,
            &me,
            Some(*gate.me.public()),
            None,
            test_intro(),
            true,
        )
        .await;
        assert!(c.is_ok());
        assert_eq!(h.unwrap().admission, Admission::SameAccount);
    }

    #[tokio::test]
    async fn incoming_policy_rejects_before_pairing_budget() {
        let gate = TestGate::new(Some("654321"));
        let me = Identity::generate();

        *gate.policy.lock().unwrap() = IncomingPolicy::Disabled;
        let (c, h) = run(&gate, &me, None, Some("654321")).await;
        assert_eq!(problem(c), Problem::RemoteControlDisabled);
        assert!(h.is_err());
        assert_eq!(gate.failures.load(Ordering::Relaxed), 0);
        assert!(!gate.known.lock().unwrap().contains(me.public()));

        *gate.policy.lock().unwrap() = IncomingPolicy::DoNotDisturb;
        let (c, h) = run(&gate, &me, None, Some("654321")).await;
        assert_eq!(problem(c), Problem::DoNotDisturb);
        assert!(h.is_err());
        assert_eq!(gate.failures.load(Ordering::Relaxed), 0);
        assert!(!gate.known.lock().unwrap().contains(me.public()));

        *gate.policy.lock().unwrap() = IncomingPolicy::Allow;
        let (c, h) = run(&gate, &me, None, Some("654321")).await;
        assert!(c.is_ok());
        assert_eq!(h.unwrap().admission, Admission::Paired);
    }

    #[test]
    fn replay_window_and_next_reject_u64_max() {
        let w = ReplayWindow::default();
        assert!(!w.fresh(u64::MAX));
        let o_next = Opener {
            key: aead_key(&[7u8; 32]),
            order: Order::Next(u64::MAX),
        };
        assert!(!o_next.is_fresh(u64::MAX));
        let o_win = test_lane(false).1;
        assert!(!o_win.is_fresh(u64::MAX));
    }

    #[test]
    fn unhex_rejects_non_hex_and_signs() {
        assert_eq!(unhex::<1>("+1"), None);
        assert_eq!(unhex::<1>("-1"), None);
        assert_eq!(unhex::<1>("0x"), None);
        assert_eq!(unhex::<1>("0f"), Some([0x0f]));
    }

    #[test]
    fn file_keys_sealer_rejects_duplicate_and_non_monotonic_fetch() {
        let (keys, _) = FileKeys::test_pair();
        assert!(keys.sealer(1).is_ok());
        assert!(keys.sealer(1).is_err());
        assert!(keys.sealer(0).is_err());
        assert!(keys.sealer(2).is_ok());
    }

    #[tokio::test]
    async fn empty_pake_rejected_without_burning_pairing_budget() {
        let gate = TestGate::new(Some("482913"));
        let bad = framing::to_vec(&HandshakeInit {
            pattern: Pattern::Pairing,
            pake: Some(Vec::new()),
            noise: Vec::new(),
        });
        let ((mut cr, _), (hr, mut hw)) = pipes();
        let res = respond(&bad, &mut hw, async { Ok(hr) }, responder(&gate)).await;
        assert!(res.is_err());
        assert_eq!(gate.failures.load(Ordering::Relaxed), 0);
        let mut buf = Vec::new();
        read_frame(&mut cr, 1 << 16, &mut buf).await.unwrap();
        let reply: HandshakeReply = framing::decode_known(&buf).unwrap();
        assert_eq!(reply.error, Some(HandshakeError::Malformed));
    }

    #[tokio::test]
    async fn device_actions_require_mutual_prior_pairing() {
        let gate = TestGate::new(Some("123456"));
        let me = Identity::generate();
        let key = Some(*gate.me.public());
        let intro = || ControllerIntro {
            mode: SessionMode::DeviceAction(handshake::DeviceAction::Restart),
            ..test_intro()
        };
        for (host, pairing) in [(key, None), (None, Some("123456")), (key, Some("123456"))] {
            let (c, h) = run_with(&gate, &me, host, pairing, intro()).await;
            assert_eq!(problem(c), Problem::PairingRequired);
            assert!(h.is_err() && !gate.is_known(me.public()));
        }
        gate.same_account.store(true, Ordering::Relaxed);
        let (c, h) = run_with_account(&gate, &me, None, None, intro(), true).await;
        assert_eq!(problem(c), Problem::PairingRequired);
        assert!(h.is_err());
        let (c, h) = run_with_account(&gate, &me, key, None, intro(), true).await;
        assert!(c.is_ok());
        assert_eq!(h.unwrap().admission, Admission::SameAccount);
        gate.same_account.store(false, Ordering::Relaxed);

        gate.known.lock().unwrap().insert(*me.public());
        let (c, _) = run_with(&gate, &me, None, None, intro()).await;
        assert_eq!(problem(c), Problem::PairingRequired);
        let (c, h) = run_with(&gate, &me, key, None, intro()).await;
        assert!(c.is_ok());
        let h = h.unwrap();
        assert_eq!(h.admission, Admission::Known);
        assert_eq!(h.intro.mode, intro().mode);

        *gate.policy.lock().unwrap() = IncomingPolicy::Disabled;
        let (c, h) = run_with(&gate, &me, key, None, intro()).await;
        assert_eq!(problem(c), Problem::RemoteControlDisabled);
        assert!(h.is_err());
    }
}
