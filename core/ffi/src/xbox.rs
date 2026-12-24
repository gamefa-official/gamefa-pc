//! Xbox Remote Play for the phone apps (`vi-translator-xbox`, as the desktop app uses it): the
//! Microsoft sign-in with a code, the account's consoles, a stream session's steps up to the console
//! being ready, the WebRTC offer and network candidates swapped through Microsoft's servers, and the
//! data channels' messages. The phones make the WebRTC peer itself with the system's libwebrtc
//! (hardware decoding into the reader's own frames, and the console's sound through WebRTC's audio
//! device) and send what these calls give over its channels.
//!
//! Every call blocks (Microsoft's servers, up to a couple of minutes for `XboxSession::prepare`): off
//! the main thread. Tokens never reach a log; the app keeps only Microsoft's refresh token, which
//! `XboxTokenListener` is told each time it changes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, Notify};
use vi_translator_xbox::{self as xb, auth, home, input, session};

/// The runtime every call runs on (two threads: the calls only wait on the network).
static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("xbox").enable_all().build().expect("the Xbox calls' runtime")
});

/// What a console's refusal comes down to (the app words it in the player's language).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum XboxRefusal {
    /// no reason the app knows: "The Xbox refused the stream." with the console's text
    Other,
    /// Remote features are off in the Xbox's settings
    RemoteFeaturesOff,
    /// the Xbox isn't connected to Xbox services (a restart helps)
    NotRegistered,
    /// the Xbox's streaming helper stopped (a restart helps)
    StreamingStopped,
}

impl From<home::Refusal> for XboxRefusal {
    fn from(r: home::Refusal) -> Self {
        match r {
            home::Refusal::Other => XboxRefusal::Other,
            home::Refusal::RemoteFeaturesOff => XboxRefusal::RemoteFeaturesOff,
            home::Refusal::NotRegistered => XboxRefusal::NotRegistered,
            home::Refusal::StreamingStopped => XboxRefusal::StreamingStopped,
        }
    }
}

/// What went wrong with Microsoft or the console.
#[derive(Debug, uniffi::Error)]
pub enum XboxError {
    /// Microsoft no longer takes the saved sign-in: forget it, sign in again
    SignedOut,
    /// Remote Play refused the sign-in (401/403): sign in again
    SignInRefused,
    /// the chosen console isn't on the account's list any more: choose it again
    NotListed,
    /// the console didn't get ready to stream in time (off, not asleep)
    NotReady,
    /// the console refused the stream: what it comes down to, and its own text
    Refused { kind: XboxRefusal, detail: Option<String> },
    /// stopped by the app (`XboxSession::stop`)
    Cancelled,
    /// anything else (the network, an unexpected answer): what went wrong, in English
    Failed { reason: String },
}

impl std::fmt::Display for XboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XboxError::SignedOut => f.write_str(xb::messages::SIGNED_OUT),
            XboxError::SignInRefused => f.write_str(xb::messages::REFUSED_SIGN_IN),
            XboxError::NotListed => f.write_str(xb::messages::NOT_LISTED),
            XboxError::NotReady => f.write_str(xb::messages::NOT_READY),
            XboxError::Refused { detail, .. } => f.write_str(&home::failure(detail.as_deref())),
            XboxError::Cancelled => f.write_str("stopped"),
            XboxError::Failed { reason } => f.write_str(reason),
        }
    }
}

impl std::error::Error for XboxError {}

impl From<xb::Error> for XboxError {
    fn from(e: xb::Error) -> Self {
        match e {
            xb::Error::SignedOut => XboxError::SignedOut,
            // (Gamefa, F145: the account's own problem in words, not only "refused")
            xb::Error::Http { code: 401 | 403, ref body, .. } => match xb::account_problem(body) {
                Some(m) => XboxError::Failed { reason: m.into() },
                None => XboxError::SignInRefused,
            },
            xb::Error::NotListed => XboxError::NotListed,
            xb::Error::NotReady => XboxError::NotReady,
            xb::Error::Refused(detail) => XboxError::Refused { kind: home::refusal(detail.as_deref()).into(), detail },
            xb::Error::Cancelled => XboxError::Cancelled,
            e => XboxError::Failed { reason: e.to_string() },
        }
    }
}

type Result<T> = std::result::Result<T, XboxError>;

// ---------------------------------------------------------------------------------------- signing in

/// A code for the player to type at `verification_uri` (microsoft.com/link) on any device.
#[derive(uniffi::Record, Clone)]
pub struct XboxDeviceCode {
    /// what `xbox_poll_code` asks with (not shown)
    pub device_code: String,
    /// what the player types
    pub user_code: String,
    pub verification_uri: String,
    /// seconds between asks (`XboxPoll::SlowDown`: 5 more)
    pub interval_s: u32,
    /// seconds until the code expires
    pub expires_in_s: u32,
}

/// What one ask for the code's sign-in said.
#[derive(uniffi::Enum, Clone)]
pub enum XboxPoll {
    /// not typed yet: ask again after the interval
    Pending,
    /// ask less often (5 s more)
    SlowDown,
    /// signed in: Microsoft's refresh token, for the app to keep (and give `XboxAccount`)
    Done { refresh_token: String },
    /// expired, declined or refused: Microsoft's reason ("expired_token", "access_denied" …)
    Failed { reason: String },
}

/// Gamefa: the app ("android/0.6.56") and the signed-in member's key, for the second way to Microsoft
/// when this network doesn't reach it (`vi_translator_xbox::way`); an empty key: directly only.
#[uniffi::export]
pub fn xbox_second_way(app: String, key: String) {
    xb::way::set(&app, &key);
}

/// Gamefa: which way is taken, and where the direct one failed, for the support report (no code or token).
#[uniffi::export]
pub fn xbox_way_log() -> String {
    xb::way::log()
}

/// A new code for the player to type.
#[uniffi::export]
pub fn xbox_request_code() -> Result<XboxDeviceCode> {
    let dc = RT.block_on(auth::request_code())?;
    Ok(XboxDeviceCode {
        device_code: dc.device_code,
        user_code: dc.user_code,
        verification_uri: dc.verification_uri,
        interval_s: dc.interval as u32,
        expires_in_s: dc.expires_at.saturating_duration_since(Instant::now()).as_secs() as u32,
    })
}

/// Has the player signed in with the code yet? One ask: the app waits `interval_s` between asks,
/// and stops at `expires_in_s`.
#[uniffi::export]
pub fn xbox_poll_code(device_code: String) -> Result<XboxPoll> {
    Ok(match RT.block_on(auth::poll_device_code(&device_code))? {
        auth::Poll::Pending => XboxPoll::Pending,
        auth::Poll::SlowDown => XboxPoll::SlowDown,
        auth::Poll::Done(t) => XboxPoll::Done { refresh_token: t.refresh },
        auth::Poll::Failed(reason) => XboxPoll::Failed { reason },
    })
}

/// Told each new refresh token Microsoft gives (the app keeps it in place of the old one).
#[uniffi::export(with_foreign)]
pub trait XboxTokenListener: Send + Sync {
    fn on_refresh_token(&self, refresh_token: String);
}

/// An Xbox the account can stream from.
#[derive(uniffi::Record, Clone, Debug)]
pub struct XboxConsoleInfo {
    /// its server id
    pub id: String,
    pub name: String,
    /// "XboxSeriesX", "XboxSeriesS", "XboxOne" …
    pub kind: String,
    /// "On", "ConnectedStandby", "Off", "Unknown"
    pub power: String,
    /// asleep or off: woken before a stream
    pub asleep: bool,
}

/// A signed-in Microsoft account (its refresh token), and the tokens made from it while it lives.
#[derive(uniffi::Object)]
pub struct XboxAccount {
    account: Arc<auth::Account>,
}

#[uniffi::export]
impl XboxAccount {
    /// The account as the app saved it (Microsoft's refresh token).
    #[uniffi::constructor]
    pub fn new(refresh_token: String, listener: Arc<dyn XboxTokenListener>) -> Arc<Self> {
        let account = auth::Account::new(&refresh_token, move |r| listener.on_refresh_token(r.to_string()));
        Arc::new(XboxAccount { account: Arc::new(account) })
    }

    /// The account's gamertag (to show who is signed in).
    pub fn gamertag(&self) -> Result<String> {
        Ok(RT.block_on(self.account.gamertag())?)
    }

    /// The consoles the account can stream from (from the first region that lists any).
    pub fn consoles(&self) -> Result<Vec<XboxConsoleInfo>> {
        let list = RT.block_on(async {
            let login = self.account.streaming().await?;
            home::Home::new(login, 1080)?.consoles().await
        })?;
        Ok(list
            .into_iter()
            .map(|c| XboxConsoleInfo { asleep: c.asleep(), id: c.id, name: c.name, kind: c.kind, power: c.power })
            .collect())
    }

    /// Wakes the console from sleep (Xbox's own remote power-on).
    pub fn wake(&self, console_id: String) -> Result<()> {
        Ok(RT.block_on(self.account.wake(&console_id))?)
    }
}

// ---------------------------------------------------------------------------------------- paused on Home

/// What the app does with its stream after a check of the console's app in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum XboxHomeAction {
    /// nothing changes
    Keep,
    /// end the stream (the console shows Home): the translation stays on, paused
    Pause,
    /// start the stream again (a game is back in front)
    Resume,
}

/// After a check: what to do, and when to check next.
#[derive(uniffi::Record, Clone, Debug)]
pub struct XboxHomeCheck {
    pub action: XboxHomeAction,
    /// paused now
    pub paused: bool,
    /// the console's app in front at the last check that answered (for the log)
    pub focus: Option<String>,
    /// milliseconds until the next check
    pub next_ms: u32,
    /// this check, for the status line: the app in front, "none" when the console names none, or the
    /// error asking for it (e.g. "HTTP 403 from xccs.xboxlive.com"); "presence: …" once asked
    /// through Xbox Live presence (a console whose status names no app)
    pub result: String,
}

/// The stream paused while the Xbox shows Home, so games keep HDR and Dolby Atmos on the TV (a game
/// that comes back from Home with a Remote Play client connected plays without them). While the
/// translation is on (streaming or paused), the app calls `check` again after each `next_ms`, ends
/// its stream on `Pause` and starts it again on `Resume`; `resumed` when it restarts the stream
/// itself.
#[derive(uniffi::Object)]
pub struct XboxHomeWatch {
    account: Arc<auth::Account>,
    console: String,
    watch: std::sync::Mutex<xb::focus::HomeWatch>,
    /// where the app in front is asked (the console's status, else presence)
    front: std::sync::Mutex<xb::focus::Front>,
}

#[uniffi::export]
impl XboxHomeWatch {
    #[uniffi::constructor]
    pub fn new(account: Arc<XboxAccount>, console_id: String) -> Arc<Self> {
        Arc::new(XboxHomeWatch {
            account: account.account.clone(),
            console: console_id,
            watch: std::sync::Mutex::new(xb::focus::HomeWatch::new()),
            front: std::sync::Mutex::new(xb::focus::Front::new()),
        })
    }

    /// Asks the console which app is in front (blocking: up to 20 s) and decides.
    pub fn check(&self) -> XboxHomeCheck {
        let mut front = self.front.lock().unwrap_or_else(|e| e.into_inner());
        let focus = RT.block_on(front.ask(&self.account, &self.console));
        let by_presence = front.by_presence();
        drop(front);
        let mut w = self.watch.lock().unwrap_or_else(|e| e.into_inner());
        let action = match w.on_check(focus.as_ref().map(|f| f.as_deref()), Instant::now()) {
            xb::focus::Action::Keep => XboxHomeAction::Keep,
            xb::focus::Action::Pause => XboxHomeAction::Pause,
            xb::focus::Action::Resume => XboxHomeAction::Resume,
        };
        let result = match &focus {
            Ok(Some(f)) => f.clone(),
            Ok(None) => "none".into(),
            Err(e) => e.to_string().chars().take(120).collect(),
        };
        let (result, wait) =
            if by_presence { (format!("presence: {result}"), w.wait().max(xb::focus::CHECK_PRESENCE)) } else { (result, w.wait()) };
        XboxHomeCheck { action, paused: w.paused(), focus: w.last().map(String::from), next_ms: wait.as_millis() as u32, result }
    }

    /// The stream was started again by the app itself (not on `Resume`).
    pub fn resumed(&self) {
        self.watch.lock().unwrap_or_else(|e| e.into_inner()).resumed();
    }

    pub fn paused(&self) -> bool {
        self.watch.lock().unwrap_or_else(|e| e.into_inner()).paused()
    }
}

// ---------------------------------------------------------------------------------------- a stream

/// A network candidate: its line ("candidate:…"), mid and m-line index.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct XboxCandidate {
    pub candidate: String,
    pub mid: String,
    pub mline: u16,
}

/// One console's stream session on Microsoft's servers, while the app's peer connects and plays.
/// `stop` ends it (and a `prepare` still waiting).
#[derive(uniffi::Object)]
pub struct XboxSession {
    account: Arc<auth::Account>,
    console: String,
    resolution: u32,
    tz_minutes: i32,
    home: Mutex<Option<home::Home>>,
    stopped: AtomicBool,
    wake: Notify,
}

struct NoSteps;
impl session::Steps for NoSteps {}

impl XboxSession {
    async fn until_stopped(&self) {
        while !self.stopped.load(Ordering::Relaxed) {
            let _ = tokio::time::timeout(Duration::from_millis(500), self.wake.notified()).await;
        }
    }

    /// `f` with the session started by `prepare`.
    fn with_home<T>(&self, f: impl AsyncFnOnce(&home::Home) -> xb::Result<T>) -> Result<T> {
        RT.block_on(async {
            let h = self.home.lock().await;
            let h = h.as_ref().ok_or_else(|| XboxError::Failed { reason: "no session: prepare it first".into() })?;
            Ok(f(h).await?)
        })
    }
}

#[uniffi::export]
impl XboxSession {
    /// A session with the console `console_id` (its server id) at `resolution` (1080 or 720; Microsoft
    /// picks the stream's size by the system the client says it is), in the phone's time zone.
    #[uniffi::constructor]
    pub fn new(account: Arc<XboxAccount>, console_id: String, resolution: u32, tz_minutes: i32) -> Arc<Self> {
        Arc::new(XboxSession {
            account: account.account.clone(),
            console: console_id,
            resolution,
            tz_minutes,
            home: Mutex::new(None),
            stopped: AtomicBool::new(false),
            wake: Notify::new(),
        })
    }

    /// Starts the session and waits for the console to be ready for the peer: Remote Play's login,
    /// the console (woken first when it sleeps: up to 45 s), the session, the console's sign-in
    /// (up to 90 s). The seconds between keep-alives (`keep_alive`).
    pub fn prepare(&self) -> Result<u32> {
        RT.block_on(async {
            let mut home = self.home.lock().await;
            if self.stopped.load(Ordering::Relaxed) {
                return Err(XboxError::Cancelled);
            }
            let r = tokio::select! {
                r = session::prepare(&self.account, &mut home, &self.console, self.resolution, self.tz_minutes, &NoSteps) => r,
                _ = self.until_stopped() => Err(xb::Error::Cancelled),
            };
            Ok(r? as u32)
        })
    }

    /// Sends the peer's WebRTC offer (as set as its local description: `xbox_stereo` it first);
    /// the console's answer SDP (up to 30 s).
    pub fn exchange_sdp(&self, offer: String) -> Result<String> {
        self.with_home(async |h| h.exchange_sdp(&offer).await)
    }

    /// Sends the peer's network candidates (all it gathered); the console's, with the IPv4 ones its
    /// Teredo address stands for, ready to add to the peer (lines without "a=", no end markers).
    pub fn exchange_ice(&self, mine: Vec<XboxCandidate>) -> Result<Vec<XboxCandidate>> {
        let mine: Vec<home::Candidate> = mine.into_iter().map(|c| home::Candidate { candidate: c.candidate, mid: c.mid, mline: c.mline }).collect();
        let theirs = self.with_home(async |h| session::swap_candidates(h, &mine).await)?;
        Ok(theirs.iter().map(|c| XboxCandidate { candidate: c.line().to_string(), mid: c.mid.clone(), mline: c.mline }).collect())
    }

    /// Tells Microsoft the stream is still watched (every `prepare`'s seconds).
    pub fn keep_alive(&self) -> Result<()> {
        self.with_home(async |h| h.keep_alive().await)
    }

    /// Ends the session on Microsoft's side (quietly: the console may have ended it already), and a
    /// `prepare` still waiting.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.wake.notify_waiters();
        RT.block_on(async {
            if let Some(mut h) = self.home.lock().await.take() {
                let _ = tokio::time::timeout(Duration::from_secs(5), h.stop()).await;
            }
        });
    }
}

// ---------------------------------------------------------------------------------------- the channels

/// One controller's state. Sticks −32767…32767 with up positive; triggers 0…65535; buttons as the
/// console's (A 16, B 32, X 64, Y 128, up 256 …: the desktop's `input::buttons`).
#[derive(uniffi::Record, Clone, Copy, Debug, Default)]
pub struct XboxGamepad {
    pub buttons: u16,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
    pub lt: u16,
    pub rt: u16,
}

/// The offer as the console takes it: its sound asked for in stereo, as the web player does (set
/// this as the peer's local description, and send it).
#[uniffi::export]
pub fn xbox_stereo(sdp: String) -> String {
    input::stereo(&sdp)
}

/// The message channel's greeting when it opens (`cv`: the message's number, from 1).
#[uniffi::export]
pub fn xbox_handshake(cv: u32) -> String {
    input::handshake(&cv.to_string())
}

/// Is this message (on the message channel) the console's HandshakeAck?
#[uniffi::export]
pub fn xbox_is_handshake_ack(text: String) -> bool {
    input::is_handshake_ack(&text)
}

/// The six messages for the message channel after the console's HandshakeAck, numbered from
/// `first_cv` (the app's count goes on from `first_cv + 6`).
#[uniffi::export]
pub fn xbox_greetings(install_id: String, first_cv: u32) -> Vec<String> {
    let mut n = first_cv;
    input::greetings(&install_id, || {
        let s = n.to_string();
        n += 1;
        s
    })
}

/// The control channel: allowed in (sent after the HandshakeAck).
#[uniffi::export]
pub fn xbox_authorization_request() -> String {
    input::authorization_request()
}

/// The control channel: controller `index` removed or added (the web player removes 0, then adds it
/// half a second later).
#[uniffi::export]
pub fn xbox_gamepad_changed(index: u8, added: bool) -> String {
    input::gamepad_changed(index, added)
}

/// The control channel: a whole picture, please.
#[uniffi::export]
pub fn xbox_keyframe_request() -> String {
    input::keyframe_request()
}

/// The input channel, when it opens: who this client is (no touch screen). `seq` counts the input
/// packets from 0; `ms` is the time since the stream started.
#[uniffi::export]
pub fn xbox_client_metadata(seq: u32, ms: f64) -> Vec<u8> {
    input::client_metadata(seq, ms)
}

/// The input channel's sign of life (every 10 s): one frame's made-up timings. `epoch_ms`: the Unix
/// time in ms (its low 32 bits).
#[uniffi::export]
pub fn xbox_metadata(seq: u32, ms: f64, epoch_ms: u32) -> Vec<u8> {
    input::metadata(seq, ms, epoch_ms)
}

/// The input channel: controller `index`'s state.
#[uniffi::export]
pub fn xbox_gamepad_packet(seq: u32, ms: f64, index: u8, pad: XboxGamepad) -> Vec<u8> {
    let g = input::Gamepad { buttons: pad.buttons, lx: pad.lx, ly: pad.ly, rx: pad.rx, ry: pad.ry, lt: pad.lt, rt: pad.rt };
    input::gamepad(seq, ms, index, &g)
}

/// What a console's error text (a session's "Failed" state) comes down to.
#[uniffi::export]
pub fn xbox_refusal(detail: Option<String>) -> XboxRefusal {
    home::refusal(detail.as_deref()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Keep;
    impl XboxTokenListener for Keep {
        fn on_refresh_token(&self, _: String) {}
    }

    #[test]
    fn the_greetings_go_on_from_the_app_s_count() {
        let g = xbox_greetings("id".into(), 2);
        assert_eq!(g.len(), 6);
        let cvs: Vec<String> = g.iter().map(|m| serde_json::from_str::<serde_json::Value>(m).unwrap()["cv"].as_str().unwrap().to_string()).collect();
        assert_eq!(cvs, ["2", "3", "4", "5", "6", "7"]);
        assert!(xbox_handshake(1).contains("\"cv\":\"1\""));
        assert!(xbox_is_handshake_ack(r#"{"type":"HandshakeAck"}"#.into()));
    }

    #[test]
    fn packets_are_the_desktop_s() {
        assert_eq!(xbox_client_metadata(0, 0.0).len(), 15);
        assert_eq!(xbox_metadata(1, 10.0, 5).len(), 43);
        assert_eq!(xbox_gamepad_packet(2, 0.0, 0, XboxGamepad { buttons: 16, ..Default::default() }).len(), 38);
        assert!(xbox_stereo("useinbandfec=1".into()).contains("stereo=1"));
    }

    #[test]
    fn errors_keep_what_the_app_words() {
        assert!(matches!(XboxError::from(xb::Error::SignedOut), XboxError::SignedOut));
        assert!(matches!(XboxError::from(xb::Error::Http { code: 401, host: "h".into(), body: String::new() }), XboxError::SignInRefused));
        match XboxError::from(xb::Error::Refused(Some("The user has disabled streaming".into()))) {
            XboxError::Refused { kind, detail } => {
                assert_eq!(kind, XboxRefusal::RemoteFeaturesOff);
                assert_eq!(detail.as_deref(), Some("The user has disabled streaming"));
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(xbox_refusal(Some("WaitingForServerToRegister".into())), XboxRefusal::NotRegistered);
        assert_eq!(xbox_refusal(None), XboxRefusal::Other);
    }

    /// Without a sign-in, a session says so at once; a stopped one doesn't start.
    #[test]
    fn a_session_without_a_sign_in_says_so() {
        let account = XboxAccount::new(String::new(), Arc::new(Keep));
        let s = XboxSession::new(account.clone(), "X".into(), 1080, 0);
        assert!(matches!(s.prepare(), Err(XboxError::SignedOut)));
        assert!(matches!(s.exchange_sdp("v=0".into()), Err(XboxError::Failed { .. })));
        s.stop();
        assert!(matches!(s.prepare(), Err(XboxError::Cancelled)));
        assert!(matches!(account.consoles(), Err(XboxError::SignedOut)));
    }
}
