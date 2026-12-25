//! PS5 Remote Play inside VI Translator (chiaki-ng, through the `vi-translator-ps` crate; the PSN
//! sign-in and the linked PS5's keys as every app has them, `vi-translator-psn` from the core): the
//! player signs in to PSN on Sony's own page (for the account ID registering needs), the app finds
//! the PS5 on the home network and registers with it using the PIN the PS5 shows, and from then on
//! the PS5 is a picture source ("ps5:"): its picture goes straight to the reading and the preview
//! (Play shows it full screen), its sound to the speakers, and this computer's controllers to it.
//!
//! What the app keeps (ps5.json in its data folder): the PSN account ID (a number, no password or
//! token) and the PS5's registration keys.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use vi_translator_ps as ps;
use vi_translator_psn as psn;

use crate::capture::{Shared, YuvColor};
use crate::stream::{Out, Ticker};
use vi_translator_core::stream::StreamMeter;

/// The source value for the PS5.
pub const PREFIX: &str = "ps5:";
const PSN_LABEL: &str = "psn";

/// The registered PS5 (its keys in base64, as every app keeps them).
pub use psn::Console;

/// ps5.json
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Saved {
    /// the PSN account ID (8 bytes, base64)
    #[serde(default)]
    pub account_id: String,
    /// the PSN account's online name, if Sony said
    #[serde(default)]
    pub account_name: String,
    #[serde(default)]
    pub console: Option<Console>,
    /// the stream's height before it was a setting of config.json's (`ps5_resolution`): 1080
    /// or 720 (0: 1080). Read once, when it moves there (main.rs).
    #[serde(default)]
    pub resolution: u32,
    /// the PS5's sound on this computer: off, and its volume (0–100; none: 100)
    #[serde(default)]
    pub sound_off: bool,
    #[serde(default)]
    pub volume: Option<u32>,
}

struct Global {
    app: AppHandle,
    file: PathBuf,
    saved: Mutex<Saved>,
    /// the stream asks for the account's login passcode (Some(wrong))
    pin_wanted: Mutex<Option<bool>>,
    pin: Mutex<Option<String>>,
    /// what the last PSN sign-in or registering went wrong with
    error: Mutex<String>,
    /// the stream starts again (its quality changed, or the PS5 was unlinked)
    restart: AtomicBool,
    /// a resting PS5 may be woken to play: at the app's start, after Wake, after the source was
    /// changed. Not after a stream ended (the PS5 put into rest mode stays resting).
    may_wake: AtomicBool,
    /// the sound as the settings say, read by the playing stream
    sound: Arc<ps::play::Sound>,
}

static G: OnceLock<Global> = OnceLock::new();

fn g() -> &'static Global {
    G.get().expect("ps5::init")
}

/// At startup: the app and its data folder.
pub fn init(app: AppHandle, data_dir: &Path) {
    let file = data_dir.join("ps5.json");
    let saved: Saved = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let _ = G.set(Global {
        app,
        file,
        pin_wanted: Mutex::new(None),
        pin: Mutex::new(None),
        error: Mutex::new(String::new()),
        restart: AtomicBool::new(false),
        may_wake: AtomicBool::new(true),
        sound: Arc::new(ps::play::Sound::new(!saved.sound_off, saved.volume.unwrap_or(100))),
        saved: Mutex::new(saved),
    });
}

fn save(s: &Saved) {
    let g = g();
    *g.saved.lock().unwrap() = s.clone();
    if let Ok(t) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(&g.file, t);
    }
    let _ = g.app.emit_to("main", "ps5", status());
}

pub fn saved() -> Saved {
    g().saved.lock().unwrap().clone()
}

/// The Source tab's PS5 panel: signed in? which PS5? does the stream want the login passcode?
pub fn status() -> serde_json::Value {
    let g = g();
    let s = g.saved.lock().unwrap().clone();
    serde_json::json!({
        "signed_in": !s.account_id.is_empty(),
        "account": s.account_name,
        "account_id": s.account_id,
        "sound": !s.sound_off,
        "volume": s.volume.unwrap_or(100),
        "console": s.console.as_ref().map(|c| serde_json::json!({ "name": c.nickname, "host": c.host })),
        "pin_wanted": *g.pin_wanted.lock().unwrap(),
        "error": g.error.lock().unwrap().clone(),
    })
}

fn set_error(e: impl Into<String>) {
    *g().error.lock().unwrap() = e.into();
    let _ = g().app.emit_to("main", "ps5", status());
}

// ---------------------------------------------------------------------------------------- PSN

/// The account ID (and online name) for the code Sony's page sent back (`psn`: the token is dropped).
fn account_from_code(code: &str) -> Result<([u8; 8], String), String> {
    psn::account_from_code(code).map(|a| (a.id, a.online_id)).map_err(|e| e.to_string())
}

/// Opens Sony's sign-in page in a window of the app. When Sony sends back its code, the account ID
/// is kept and the window closes (the password stays on Sony's page; the token is dropped).
pub fn sign_in(data_dir: &Path) -> Result<(), String> {
    let app = g().app.clone();
    if let Some(w) = app.get_webview_window(PSN_LABEL) {
        let _ = w.set_focus();
        return Ok(());
    }
    set_error("");
    let url: tauri::Url = psn::login_url().parse().map_err(|e| format!("{e}"))?;
    let done = Arc::new(AtomicBool::new(false));
    let b = WebviewWindowBuilder::new(&app, PSN_LABEL, WebviewUrl::External(url))
        .title("PlayStation Network — Gamefa")
        .inner_size(520.0, 760.0)
        .center()
        .on_navigation(move |u| {
            if !psn::is_redirect(u.as_str()) {
                return true;
            }
            if done.swap(true, Ordering::Relaxed) {
                return false;
            }
            let address = u.to_string();
            std::thread::spawn(move || {
                let g = g();
                match psn::code_in(&address) {
                    Some(code) => match account_from_code(&code) {
                        Ok((id, name)) => {
                            let mut s = saved();
                            s.account_id = psn::account_id_text(id);
                            s.account_name = name;
                            set_error("");
                            save(&s);
                        }
                        Err(e) => set_error(format!("PSN: {e}")),
                    },
                    None => set_error(format!("PSN: {}", psn::refusal_in(&address))),
                }
                if let Some(w) = g.app.get_webview_window(PSN_LABEL) {
                    let _ = w.close();
                }
            });
            false
        });
    // (its own browser profile on Windows, apart from the app's pages and the Xbox player's)
    #[cfg(windows)]
    let b = b.data_directory(data_dir.join("psn-web"));
    #[cfg(not(windows))]
    let _ = data_dir;
    b.build().map_err(|e| e.to_string())?;
    Ok(())
}

/// Sony's sign-in page, for signing in with a browser instead (its bot check sometimes refuses the
/// app's window): the browser ends on the redirect address, which the player pastes back.
pub fn login_url_for_browser() -> String {
    psn::login_url()
}

/// Signs in with the address a browser ended on. Blocking.
pub fn sign_in_with_address(address: &str) -> Result<(), String> {
    let code = psn::code_in(address).ok_or("no code")?;
    let (id, name) = account_from_code(&code)?;
    let mut s = saved();
    s.account_id = psn::account_id_text(id);
    s.account_name = name;
    set_error("");
    save(&s);
    Ok(())
}

/// A PSN account ID (8 bytes in base64, 12 characters), typed or pasted.
pub fn set_account_id(id: &str) -> Result<(), String> {
    if !psn::valid_account_id(id) {
        return Err("bad account ID".into());
    }
    let mut s = saved();
    s.account_id = id.trim().to_string();
    s.account_name.clear();
    save(&s);
    Ok(())
}

/// Gamefa (checklist W3, owner 2026-12-06): the account found by its Online ID on gamefa.com, with no Sony sign-in
/// (as Gamefa's phone app); another account than the linked one drops the old link.
pub fn set_account(id: &str, name: &str) -> Result<(), String> {
    if !psn::valid_account_id(id) {
        return Err("bad account ID".into());
    }
    let mut s = saved();
    if s.account_id != id.trim() && s.console.is_some() {
        s.console = None;
        g().restart.store(true, Ordering::Relaxed);
    }
    s.account_id = id.trim().to_string();
    s.account_name = name.to_string();
    set_error("");
    save(&s);
    Ok(())
}

/// The PS5's sound on this computer: on or off, and its volume (0–100); heard at once.
pub fn set_sound(on: bool, volume: u32) {
    let g = g();
    g.sound.on.store(on, Ordering::Relaxed);
    g.sound.volume.store(volume.min(100), Ordering::Relaxed);
    let mut s = saved();
    s.sound_off = !on;
    s.volume = Some(volume.min(100));
    *g.saved.lock().unwrap() = s.clone();
    if let Ok(t) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::write(&g.file, t);
    }
}

/// Wakes the linked PS5 from rest mode.
pub fn wake() -> Result<(), String> {
    let c = saved().console.ok_or("no PS5 linked")?;
    g().may_wake.store(true, Ordering::Relaxed);
    let (rk, _) = c.keys().ok_or("bad keys")?;
    let cred = psn::credential(&rk).ok_or("bad keys")?;
    ps::wakeup(&c.host, cred).map_err(|e| e.to_string())
}

pub fn sign_out() {
    let mut s = saved();
    s.account_id.clear();
    s.account_name.clear();
    save(&s);
}

// ---------------------------------------------------------------------------------------- finding and linking

#[derive(Serialize, Clone)]
pub struct Found {
    pub host: String,
    pub name: String,
    pub on: bool,
    pub standby: bool,
}

/// The PS5s that answer on the home network within a few seconds.
pub fn find() -> Result<Vec<Found>, String> {
    let known: Vec<std::net::Ipv4Addr> = saved().console.and_then(|c| c.host.parse().ok()).into_iter().collect();
    let list = Arc::new(Mutex::new(Vec::new()));
    let l = list.clone();
    let d = ps::Discovery::start(&known, move |h| *l.lock().unwrap() = h, Arc::new(|_, _| {})).map_err(|e| e.to_string())?;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(100));
        // (one answer is usually all there is: stop waiting a little after it)
        if !list.lock().unwrap().is_empty() && t.elapsed() > Duration::from_millis(1500) {
            break;
        }
    }
    drop(d);
    let hosts = list.lock().unwrap().clone();
    Ok(hosts.into_iter().filter(|h| h.ps5).map(|h| Found { host: h.addr, name: h.name, on: h.ready, standby: h.standby }).collect())
}

/// Registers with the PS5 at `host` with the PIN it shows; keeps its keys. Blocking (up to ~30 s).
pub fn link(host: &str, pin: &str) -> Result<String, String> {
    let s = saved();
    let id = psn::parse_account_id(&s.account_id).ok_or("Sign in to PlayStation Network first.")?;
    let pin = psn::pin_of(pin).ok_or("The PIN is the 8 digits the PS5 shows.")?;
    let (tx, rx) = std::sync::mpsc::channel();
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = log.clone();
    let r = ps::Regist::start(
        host,
        id,
        pin,
        move |res| {
            let _ = tx.send(res);
        },
        Arc::new(move |level, t| {
            // (warnings and errors, and the Application Reason the PS5 gave, which tells why)
            if level <= 2 || t.contains("Application Reason") {
                l.lock().unwrap().push(t.to_string());
            }
        }),
    )
    .map_err(|e| e.to_string())?;
    let res = rx.recv_timeout(Duration::from_secs(30));
    drop(r);
    match res {
        Ok(ps::RegistResult::Done(reg)) => {
            let mut s = saved();
            s.console = Some(Console::new(host, &reg.nickname, &reg.mac, &reg.regist_key, &reg.rp_key));
            set_error("");
            save(&s);
            Ok(reg.nickname)
        }
        Ok(ps::RegistResult::Cancelled) => Err("Linking was cancelled.".into()),
        _ => {
            let log = log.lock().unwrap();
            match psn::link_failure(&log) {
                // (nothing the log explains: its last line, for whoever looks into it)
                psn::LinkFailure::Other => Err(format!("{} {}", psn::link_failure_text(psn::LinkFailure::Other), log.last().cloned().unwrap_or_default()).trim().to_string()),
                f => Err(psn::link_failure_text(f).to_string()),
            }
        }
    }
}

/// The PS5 is the source again (after another): a resting PS5 may be woken.
pub fn may_wake_again() {
    g().may_wake.store(true, Ordering::Relaxed);
}

pub fn forget() {
    let mut s = saved();
    s.console = None;
    save(&s);
    g().restart.store(true, Ordering::Relaxed);
}

/// The login passcode the stream asked for.
pub fn give_pin(pin: &str) {
    *g().pin.lock().unwrap() = Some(pin.trim().to_string());
}

// ---------------------------------------------------------------------------------------- playing

/// The PS5's picture going to `Shared` while it lives (as a capture card's does).
pub struct Ps5Capture {
    stop: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

impl Ps5Capture {
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }
    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.handle.join();
    }
}

/// The picture into the app: every frame as YUY2 for the preview (at the preview rate) and as RGBA
/// for the reading (at the capture rate, or the stream's own: stream.rs). The colour is BT.709
/// studio range once the PS5's own second studio range is stretched out (play::i420_to_yuy2).
struct ToShared {
    out: Out,
    state: Mutex<Option<ps::Event>>,
}

const COLOR: YuvColor = YuvColor { bt709: true, full_range: false };

impl ps::play::Screen for ToShared {
    fn frame(&self, f: ps::play::I420) {
        self.out.frame(f);
    }

    fn event(&self, e: &ps::Event) {
        match e {
            ps::Event::LoginPin { wrong } => {
                *g().pin_wanted.lock().unwrap() = Some(*wrong);
                let _ = g().app.emit_to("main", "ps5", status());
            }
            ps::Event::Connected => {
                *g().pin_wanted.lock().unwrap() = None;
                let _ = g().app.emit_to("main", "ps5", status());
            }
            _ => {}
        }
        *self.state.lock().unwrap() = Some(e.clone());
    }

    fn log(&self, level: i32, text: &str) {
        if level <= 2 || std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
            eprintln!("[ps5] {text}");
            crate::capture::say(&format!("[ps5] {text}"));
        }
    }
}

/// Connects to the registered PS5 (waking it if it rests) and plays until stopped, the stream ends
/// or it fails (the manager starts it again).
pub fn start(shared: Arc<Shared>) -> Ps5Capture {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let handle = std::thread::spawn(move || {
        let set = |s: String| shared.set_status(s);
        let Some(c) = saved().console else {
            set("PS5: link your PS5 in Source first.".into());
            std::thread::sleep(Duration::from_secs(2));
            return;
        };
        let Some((rk, rp)) = c.keys() else {
            set("PS5: its saved keys are damaged; link it again.".into());
            std::thread::sleep(Duration::from_secs(2));
            return;
        };
        let near = find().unwrap_or_default();
        // F240 (0.2.71): no PS5 on this network (the computer on another one, or the PS5 off): said, and looked for again
        if near.is_empty() && !s2.load(Ordering::Relaxed) {
            if let Some(why) = crate::gamefa_lan::no_ps5(&c.host) {
                set(why.into());
                std::thread::sleep(Duration::from_secs(3));
                return;
            }
        }
        let mut state = near.into_iter().find(|f| f.host == c.host || f.name == c.nickname);
        // put into rest mode while playing: it stays resting until it's turned on (Wake, or its
        // controller) instead of being woken again right away
        if state.as_ref().is_some_and(|f| !f.on) && !g().may_wake.load(Ordering::Relaxed) {
            set(format!("{} is resting. Wake the PS5 in Source to play again.", c.nickname));
            while !s2.load(Ordering::Relaxed) && !g().may_wake.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(3));
                state = find().unwrap_or_default().into_iter().find(|f| f.host == c.host || f.name == c.nickname);
                if state.as_ref().is_none_or(|f| f.on) {
                    break;
                }
            }
            if s2.load(Ordering::Relaxed) {
                return;
            }
        }
        // asleep? wake it, and wait until it answers as on
        let host = state.as_ref().map(|f| f.host.clone()).unwrap_or(c.host.clone());
        if state.as_ref().is_some_and(|f| !f.on) {
            set(format!("Waking {} …", c.nickname));
            if let Some(cred) = psn::credential(&rk) {
                let _ = ps::wakeup(&host, cred);
            }
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(40) && !s2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(2));
                if find().unwrap_or_default().iter().any(|f| f.host == host && f.on) {
                    break;
                }
            }
        }
        if s2.load(Ordering::Relaxed) {
            return;
        }
        set(format!("Connecting to {} …", c.nickname));
        // the Streaming settings: the picture asked for, its decoder, where it's converted, recovery
        let opts = shared.stream_opts.lock().unwrap().clone();
        let meter = Arc::new(StreamMeter::new());
        let (decoder, h265) = match crate::stream::decoder(&opts, true, meter.clone(), &|t| {
            eprintln!("[ps5] {t}");
            crate::capture::say(&format!("[ps5] {t}"));
        }) {
            Ok(d) => d,
            Err(e) => {
                set(format!("PS5: {e}"));
                std::thread::sleep(Duration::from_secs(3));
                return;
            }
        };
        let out = Out::new(shared.clone(), COLOR, true, opts.threaded, meter.clone());
        let wanted = out.wanted();
        let screen = Arc::new(ToShared { out, state: Mutex::new(None) });
        let (width, height) = opts.size(false);
        let video = ps::Video { width, height, fps: opts.fps, bitrate: opts.bitrate, h265 };
        let options = ps::play::Options { decoder: Some(decoder), wanted, fast_recovery: opts.fast_recovery };
        let player = match ps::play::Player::start_with(&host, &rk, &rp, video, g().sound.clone(), screen.clone(), options) {
            Ok(p) => p,
            Err(e) => {
                set(format!("PS5: {e}"));
                std::thread::sleep(Duration::from_secs(3));
                return;
            }
        };
        let mut last_status = Instant::now() - Duration::from_secs(5);
        let mut ticker = Ticker::new();
        g().restart.store(false, Ordering::Relaxed);
        g().may_wake.store(true, Ordering::Relaxed);
        while !s2.load(Ordering::Relaxed) && !g().restart.swap(false, Ordering::Relaxed) {
            // (a Streaming setting the stream starts with changed: started again with it)
            if shared.stream_opts.lock().unwrap().restart_key(false) != opts.restart_key(false) {
                break;
            }
            ticker.tick(&shared, &meter, player.stats.lost.load(Ordering::Relaxed));
            if let Some(pin) = g().pin.lock().unwrap().take() {
                player.login_pin(&pin);
            }
            let ev = screen.state.lock().unwrap().clone();
            if let Some(ps::Event::Quit { error, why }) = ev {
                // (rest mode, turned off, or the network: the next start doesn't wake it)
                g().may_wake.store(false, Ordering::Relaxed);
                set(if error { format!("PS5: the stream ended ({why})") } else { format!("PS5: {why}") });
                *g().pin_wanted.lock().unwrap() = None;
                std::thread::sleep(Duration::from_secs(3));
                break;
            }
            if last_status.elapsed() > Duration::from_secs(1) {
                last_status = Instant::now();
                let frames = player.stats.frames.load(Ordering::Relaxed);
                let pads = player.stats.controllers.load(Ordering::Relaxed);
                match ev {
                    Some(ps::Event::LoginPin { .. }) => set(format!("{}: enter your PlayStation login passcode in Source", c.nickname)),
                    _ if frames > 0 => set(format!("Playing on {} ({} controller(s))", c.nickname, pads)),
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(player);
        shared.stream_stats.lock().unwrap().clear();
    });
    Ps5Capture { stop, handle }
}
