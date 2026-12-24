//! Xbox Remote Play with the app's own player (the `vi-translator-xbox` crate), as the phone apps
//! have it: the player signs in with a code typed at microsoft.com/link (no password in the app),
//! chooses the console once, and from then on the Xbox is a picture source ("xbox:"): its picture
//! goes straight to the reading and the preview (Play shows it full screen), its sound to the
//! speakers, and this computer's controllers to it. Microsoft's web player (xbox.rs) stays as the
//! other way.
//!
//! What the app keeps (xbox.json in its data folder): Microsoft's refresh token (no password), the
//! gamertag, the chosen console and the settings. Tokens are never logged.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use vi_translator_ps as ps;
use vi_translator_xbox as xb;
use xb::play::Status;

use crate::capture::{Shared, YuvColor};
use crate::stream::{Out, Ticker};
use vi_translator_core::stream::StreamMeter;

/// The source value for the app's own Xbox player.
pub const PREFIX: &str = "xbox:";

/// The chosen console.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Console {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
}

/// xbox.json
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct Saved {
    /// Microsoft's refresh token (empty: signed out)
    #[serde(default)]
    pub refresh: String,
    #[serde(default)]
    pub gamertag: String,
    #[serde(default)]
    pub console: Option<Console>,
    /// the stream's height before it was a setting of config.json's (`xbox_resolution`): 1080
    /// or 720 (0: 1080). Read once, when it moves there (main.rs).
    #[serde(default)]
    pub resolution: u32,
    #[serde(default)]
    pub sound_off: bool,
    #[serde(default)]
    pub volume: Option<u32>,
    #[serde(default)]
    pub controllers_off: bool,
}

impl std::fmt::Debug for Saved {
    // (the refresh token stays out of any log)
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Saved {{ signed_in: {}, console: {:?}, resolution: {} }}", !self.refresh.is_empty(), self.console, self.resolution)
    }
}

/// A code being typed: what to show, and when it runs out.
#[derive(Clone)]
struct Code {
    user_code: String,
    uri: String,
    expires_at: Instant,
}

struct Global {
    app: AppHandle,
    file: PathBuf,
    saved: Mutex<Saved>,
    account: Mutex<Option<Arc<xb::auth::Account>>>,
    /// the code shown while signing in; a new sign-in (or Cancel) bumps `sign_in_run`
    code: Mutex<Option<Code>>,
    sign_in_run: AtomicU64,
    /// what the last sign-in or stream went wrong with (English; the page translates it)
    error: Mutex<String>,
    /// the stream starts again (its quality changed, or the console or account did)
    restart: AtomicBool,
    settings: Arc<xb::play::Settings>,
}

static G: OnceLock<Global> = OnceLock::new();

fn g() -> &'static Global {
    G.get().expect("xbox_native::init")
}

/// At startup: the app and its data folder.
pub fn init(app: AppHandle, data_dir: &Path) {
    let file = data_dir.join("xbox.json");
    let saved: Saved = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let _ = G.set(Global {
        app,
        file,
        account: Mutex::new(None),
        code: Mutex::new(None),
        sign_in_run: AtomicU64::new(0),
        error: Mutex::new(String::new()),
        restart: AtomicBool::new(false),
        settings: Arc::new(xb::play::Settings::new(!saved.sound_off, saved.volume.unwrap_or(100), !saved.controllers_off)),
        saved: Mutex::new(saved),
    });
}

fn write(s: &Saved) {
    if let Ok(t) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(&g().file, t);
    }
}

fn save(s: &Saved) {
    *g().saved.lock().unwrap() = s.clone();
    write(s);
    emit();
}

fn emit() {
    let _ = g().app.emit_to("main", "xbox", status());
}

pub fn saved() -> Saved {
    g().saved.lock().unwrap().clone()
}

fn set_error(e: impl Into<String>) {
    *g().error.lock().unwrap() = e.into();
    emit();
}

/// The Source tab's Xbox panel: signed in? the code to type? which console? the settings.
pub fn status() -> serde_json::Value {
    let g = g();
    let s = g.saved.lock().unwrap().clone();
    let code = g.code.lock().unwrap().clone().filter(|c| c.expires_at > Instant::now());
    serde_json::json!({
        "signed_in": !s.refresh.is_empty(),
        "gamertag": s.gamertag,
        "code": code.map(|c| serde_json::json!({ "code": c.user_code, "uri": c.uri, "seconds": c.expires_at.saturating_duration_since(Instant::now()).as_secs() })),
        "console": s.console,
        "sound": !s.sound_off,
        "volume": s.volume.unwrap_or(100),
        "controllers": !s.controllers_off,
        "error": g.error.lock().unwrap().clone(),
    })
}

/// Gamefa 0.2.68: the second way to Microsoft for a member whose network doesn't reach it (the core asks directly first; the
/// connection stays sealed between this computer and Microsoft).
fn second_way() {
    let key = crate::Config::load(&crate::config_path()).libre_key;
    xb::way::set(&format!("pc/{}", crate::GAMEFA_VERSION.trim()), &key);
}

/// The signed-in account (made from the saved refresh token once; new refresh tokens are kept).
fn account() -> Option<Arc<xb::auth::Account>> {
    let g = g();
    let mut a = g.account.lock().unwrap();
    if a.is_none() {
        let refresh = saved().refresh;
        if refresh.is_empty() {
            return None;
        }
        *a = Some(Arc::new(xb::auth::Account::new(&refresh, keep_refresh)));
    }
    a.clone()
}

fn keep_refresh(r: &str) {
    let mut s = saved();
    s.refresh = r.to_string();
    *g().saved.lock().unwrap() = s.clone();
    write(&s);
}

/// Microsoft no longer takes the sign-in: forgotten (the console stays chosen for the next one).
fn signed_out() {
    *g().account.lock().unwrap() = None;
    let mut s = saved();
    s.refresh.clear();
    save(&s);
}

// ---------------------------------------------------------------------------------------- signing in

/// A new code to type at microsoft.com/link; waits for it in the background (the page hears "xbox"
/// when it's done or fails).
pub async fn sign_in() -> Result<serde_json::Value, String> {
    let g = g();
    let run = g.sign_in_run.fetch_add(1, Ordering::Relaxed) + 1;
    *g.error.lock().unwrap() = String::new();
    second_way();
    let dc = xb::auth::request_code().await.map_err(|e| e.to_string())?;
    *g.code.lock().unwrap() = Some(Code { user_code: dc.user_code.clone(), uri: dc.verification_uri.clone(), expires_at: dc.expires_at });
    emit();
    tauri::async_runtime::spawn(async move {
        let mut interval = dc.interval;
        loop {
            tokio::time::sleep(Duration::from_secs(interval)).await;
            if g.sign_in_run.load(Ordering::Relaxed) != run {
                return;
            }
            match xb::auth::poll_code(&dc).await {
                Ok(xb::auth::Poll::Pending) => {}
                Ok(xb::auth::Poll::SlowDown) => interval += 5,
                Ok(xb::auth::Poll::Done(tokens)) => {
                    let refresh = tokens.refresh.clone();
                    let a = Arc::new(xb::auth::Account::with_tokens(tokens, keep_refresh));
                    let gamertag = a.gamertag().await.unwrap_or_default();
                    *g.account.lock().unwrap() = Some(a);
                    *g.code.lock().unwrap() = None;
                    let mut s = saved();
                    s.refresh = refresh;
                    s.gamertag = gamertag;
                    *g.error.lock().unwrap() = String::new();
                    save(&s);
                    g.restart.store(true, Ordering::Relaxed);
                    return;
                }
                Ok(xb::auth::Poll::Failed(why)) => {
                    *g.code.lock().unwrap() = None;
                    return set_error(if why == "expired_token" {
                        "The code expired. Get a new one.".to_string()
                    } else if why == "authorization_declined" {
                        "The sign-in was declined.".to_string()
                    } else {
                        format!("Microsoft refused the sign-in ({why}).")
                    });
                }
                // (no network for a moment: keep waiting)
                Err(_) => {}
            }
        }
    });
    Ok(status())
}

pub fn cancel_sign_in() {
    g().sign_in_run.fetch_add(1, Ordering::Relaxed);
    *g().code.lock().unwrap() = None;
    emit();
}

/// Opens the page the code is typed on (only Microsoft's own).
pub fn open_link() -> Result<(), String> {
    let uri = g().code.lock().unwrap().as_ref().map(|c| c.uri.clone()).unwrap_or_else(|| "https://www.microsoft.com/link".into());
    let ok = uri.parse::<tauri::Url>().ok().is_some_and(|u| {
        u.scheme() == "https" && u.host_str().is_some_and(|h| h == "microsoft.com" || h.ends_with(".microsoft.com") || h.ends_with(".live.com"))
    });
    crate::open_url(if ok { &uri } else { "https://www.microsoft.com/link" })
}

pub fn sign_out() {
    cancel_sign_in();
    *g().account.lock().unwrap() = None;
    let mut s = saved();
    s.refresh.clear();
    s.gamertag.clear();
    s.console = None;
    *g().error.lock().unwrap() = String::new();
    save(&s);
    g().restart.store(true, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------------------- consoles

/// A console on the account, as listed.
#[derive(Serialize)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub power: String,
}

/// The account's consoles.
pub async fn consoles() -> Result<Vec<Listed>, String> {
    let a = account().ok_or("Sign in first.")?;
    second_way();
    let r = async {
        let login = a.streaming().await?;
        xb::home::Home::new(login, 1080)?.consoles().await
    }
    .await;
    match r {
        Ok(l) => Ok(l.into_iter().map(|c| Listed { id: c.id, name: c.name, kind: c.kind, power: c.power }).collect()),
        Err(xb::Error::SignedOut) => {
            signed_out();
            Err(xb::play::SIGNED_OUT.into())
        }
        Err(e) => Err(e.to_string()),
    }
}

pub fn choose(console: Console) {
    let mut s = saved();
    s.console = Some(console);
    *g().error.lock().unwrap() = String::new();
    save(&s);
    g().restart.store(true, Ordering::Relaxed);
}

pub fn forget_console() {
    let mut s = saved();
    s.console = None;
    save(&s);
    g().restart.store(true, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------------------- settings

/// The Xbox's sound on this computer: on or off, and its volume (0–100); heard at once.
pub fn set_sound(on: bool, volume: u32) {
    let g = g();
    g.settings.sound.store(on, Ordering::Relaxed);
    g.settings.volume.store(volume.min(100), Ordering::Relaxed);
    let mut s = saved();
    s.sound_off = !on;
    s.volume = Some(volume.min(100));
    *g.saved.lock().unwrap() = s.clone();
    write(&s);
}

/// This computer's controllers play on the Xbox (or not); at once.
pub fn set_controllers(on: bool) {
    g().settings.controllers.store(on, Ordering::Relaxed);
    let mut s = saved();
    s.controllers_off = !on;
    *g().saved.lock().unwrap() = s.clone();
    write(&s);
}

// ---------------------------------------------------------------------------------------- playing

/// The Xbox's picture going to `Shared` while it lives (as the PS5's does).
pub struct XboxCapture {
    stop: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

impl XboxCapture {
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }
    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.handle.join();
    }
}

/// The picture into the app: every frame as YUY2 for the preview (at the preview rate) and as RGBA
/// for the reading (at the capture rate, or the stream's own: stream.rs). BT.709, studio range.
struct ToShared {
    out: Out,
}

/// The decoder the Streaming settings chose (stream.rs: OpenH264, or the graphics chip's), as the
/// Xbox player takes it.
struct XbDecoder(Box<dyn ps::decode::VideoDecoder>);

impl xb::play::Decoder for XbDecoder {
    fn decode(&mut self, au: &[u8], want: bool) -> Result<xb::play::Decoded, String> {
        Ok(match self.0.decode(au, want)? {
            ps::decode::Decoded::Nothing => xb::play::Decoded::Nothing,
            ps::decode::Decoded::Skipped { .. } => xb::play::Decoded::Skipped,
            ps::decode::Decoded::Picture(f) => {
                xb::play::Decoded::Picture(xb::play::I420 { w: f.w, h: f.h, y: f.y, u: f.u, v: f.v, y_stride: f.y_stride, uv_stride: f.uv_stride })
            }
        })
    }
}

const COLOR: YuvColor = YuvColor { bt709: true, full_range: false };

impl xb::play::Screen for ToShared {
    fn frame(&self, f: xb::play::I420) {
        self.out.frame(ps::play::I420 { w: f.w, h: f.h, y: f.y, u: f.u, v: f.v, y_stride: f.y_stride, uv_stride: f.uv_stride });
    }

    fn log(&self, level: i32, text: &str) {
        if level <= 2 || std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
            eprintln!("[xbox] {text}");
        }
    }
}

/// Minutes east of UTC here, as the session takes them.
fn tz_minutes() -> i32 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        let mut tz = TIME_ZONE_INFORMATION::default();
        let r = unsafe { GetTimeZoneInformation(&mut tz) };
        // (2: daylight saving time now)
        let bias = tz.Bias + if r == 2 { tz.DaylightBias } else { tz.StandardBias };
        -bias
    }
    #[cfg(not(windows))]
    {
        chrono::Local::now().offset().local_minus_utc() / 60
    }
}

/// The status line for where the stream is (English; the page translates it).
fn status_line(s: &Status, name: &str, pads: u64) -> String {
    match s {
        Status::Starting => format!("Starting the stream from {name} …"),
        Status::Waking => format!("Waking {name} …"),
        Status::Waiting => format!("Waiting for {name} to get ready …"),
        Status::Connecting => format!("Connecting to {name} …"),
        Status::Playing => format!("Playing on {name} ({pads} controller(s))"),
        Status::Ended(why) | Status::Failed(why) => why.clone(),
    }
}

/// Streams from the chosen console until stopped, the stream ends or it fails (the manager starts
/// it again; after a failure, not before 15 s, so a console that refuses isn't asked every second).
pub fn start(shared: Arc<Shared>) -> XboxCapture {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let handle = std::thread::spawn(move || {
        let set = |s: String| shared.set_status(s);
        let wait = |secs: u64| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(secs) && !s2.load(Ordering::Relaxed) && !g().restart.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        g().restart.store(false, Ordering::Relaxed);
        let Some(account) = account() else {
            set("Xbox: sign in with a code in Source first.".into());
            return wait(30);
        };
        let Some(c) = saved().console else {
            set("Xbox: choose your console in Source first.".into());
            return wait(30);
        };
        second_way();
        // the Streaming settings: the picture's size, its decoder, where it's converted, recovery
        // (the Xbox sends H.264 at a size of Microsoft's choosing for the resolution; no frame rate or bitrate)
        let opts = shared.stream_opts.lock().unwrap().clone();
        let meter = Arc::new(StreamMeter::new());
        let screen = Arc::new(ToShared { out: Out::new(shared.clone(), COLOR, false, opts.threaded, meter.clone()) });
        let res = opts.resolution(true);
        let play = || {
            let decoder = match crate::stream::decoder(&opts, false, meter.clone(), &|t| eprintln!("[xbox] {t}")) {
                Ok((d, _)) => Some(Box::new(XbDecoder(d)) as Box<dyn xb::play::Decoder>),
                // (the player's own OpenH264 then says what's wrong)
                Err(_) => None,
            };
            let options = xb::play::Options { decoder, wanted: screen.out.wanted().map(|w| Box::new(w) as Box<dyn Fn() -> bool + Send>), fast_recovery: opts.fast_recovery };
            xb::play::Player::start_with(account.clone(), &c.id, res, tz_minutes(), g().settings.clone(), screen.clone(), options)
        };
        let mut player = Some(play());
        let mut ticker = Ticker::new();
        // paused while the console shows Home (so the game keeps HDR and Atmos on the TV)
        let home = HomeWatch::start(account.clone(), c.id.clone());
        let mut last = None;
        let mut last_line = Instant::now() - Duration::from_secs(5);
        while !s2.load(Ordering::Relaxed) && !g().restart.load(Ordering::Relaxed) {
            let Some(p) = &player else {
                if home.take() == Some(xb::focus::Action::Resume) {
                    player = Some(play());
                    last = None;
                    continue;
                }
                if last_line.elapsed() > Duration::from_secs(1) {
                    set(format!("Paused while {} shows Home (so the game keeps HDR and Atmos)", c.name));
                    last_line = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            // (a Streaming setting the stream starts with changed: started again with it)
            if shared.stream_opts.lock().unwrap().restart_key(true) != opts.restart_key(true) {
                break;
            }
            ticker.tick(&shared, &meter, p.stats.lost.load(Ordering::Relaxed));
            let st = p.status();
            let pads = p.stats.controllers.load(Ordering::Relaxed);
            // (this computer's controllers in the stream: the game is played here, never paused)
            home.playing_here.store(pads > 0, Ordering::Relaxed);
            if home.take() == Some(xb::focus::Action::Pause) && pads == 0 {
                player = None;
                last_line = Instant::now() - Duration::from_secs(5);
                continue;
            }
            if last.as_ref() != Some(&st) || last_line.elapsed() > Duration::from_secs(1) {
                set(status_line(&st, &c.name, pads));
                last_line = Instant::now();
                if st == Status::Playing && last.as_ref() != Some(&Status::Playing) {
                    *g().error.lock().unwrap() = String::new();
                    emit();
                }
            }
            if st.over() {
                if let Status::Failed(why) = &st {
                    if why == xb::play::SIGNED_OUT {
                        signed_out();
                    }
                    set_error(why.clone());
                }
                drop(player);
                shared.stream_stats.lock().unwrap().clear();
                set(status_line(&st, &c.name, pads));
                return wait(if matches!(st, Status::Failed(_)) { 15 } else { 3 });
            }
            last = Some(st);
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(player);
        shared.stream_stats.lock().unwrap().clear();
    });
    XboxCapture { stop, handle }
}

/// Asks the console which app is in front while streaming (or paused), on its own thread: a game
/// that starts or comes back from the Xbox's Home while Remote Play is connected plays without HDR
/// and Dolby Atmos on the TV, so on Home the stream ends and it starts again a few seconds after a
/// game is back (the core's `focus::HomeWatch` decides). Not while this computer's controllers are
/// in the stream: then the game is played here, on the stream. Stops when dropped.
struct HomeWatch {
    /// the last decision not yet taken (0 none, 1 pause, 2 resume)
    action: Arc<std::sync::atomic::AtomicU8>,
    playing_here: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl HomeWatch {
    fn start(account: Arc<xb::auth::Account>, console: String) -> HomeWatch {
        let action = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let playing_here = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (a, here, st) = (action.clone(), playing_here.clone(), stop.clone());
        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            let mut w = xb::focus::HomeWatch::new();
            // (the console's status, else presence for a console whose status names no app)
            let mut front = xb::focus::Front::new();
            let mut focus: Option<String> = None;
            while !st.load(Ordering::Relaxed) {
                if !here.load(Ordering::Relaxed) || w.paused() {
                    let f = rt.block_on(front.ask(&account, &console));
                    if st.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(now) = &f {
                        if *now != focus {
                            focus = now.clone();
                            let by = if front.by_presence() { "presence: " } else { "" };
                            eprintln!("[xbox] in front: {by}{}", focus.as_deref().unwrap_or("?"));
                        }
                    }
                    match w.on_check(f.as_ref().map(|f| f.as_deref()), Instant::now()) {
                        xb::focus::Action::Pause => a.store(1, Ordering::Relaxed),
                        xb::focus::Action::Resume => a.store(2, Ordering::Relaxed),
                        xb::focus::Action::Keep => {}
                    }
                }
                let wait = if front.by_presence() { w.wait().max(xb::focus::CHECK_PRESENCE) } else { w.wait() };
                let until = Instant::now() + wait;
                while Instant::now() < until && !st.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        });
        HomeWatch { action, playing_here, stop }
    }

    /// The decision to act on now, if any.
    fn take(&self) -> Option<xb::focus::Action> {
        match self.action.swap(0, Ordering::Relaxed) {
            1 => Some(xb::focus::Action::Pause),
            2 => Some(xb::focus::Action::Resume),
            _ => None,
        }
    }
}

impl Drop for HomeWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_file_keeps_its_fields_and_hides_the_token_in_logs() {
        let s = Saved {
            refresh: "secret-refresh".into(),
            gamertag: "Player".into(),
            console: Some(Console { id: "F400".into(), name: "Living room".into(), kind: "XboxSeriesX".into() }),
            resolution: 720,
            ..Default::default()
        };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back == s);
        assert!(!format!("{s:?}").contains("secret"));
        // (an old or empty file is a signed-out default)
        let empty: Saved = serde_json::from_str("{}").unwrap();
        assert!(empty.refresh.is_empty() && empty.console.is_none());
    }

    #[test]
    fn status_lines_name_the_console() {
        assert_eq!(status_line(&Status::Waking, "Den", 0), "Waking Den …");
        assert_eq!(status_line(&Status::Playing, "Den", 2), "Playing on Den (2 controller(s))");
        assert_eq!(status_line(&Status::Failed("x".into()), "Den", 0), "x");
    }
}
