//! Gamefa (owner 2026-11-22: "no capture card; the second account to Remote Play, without Sony's sign-in, in a
//! section of the app: the account, then pair, exactly as Android"): the PS5 connection of Gamefa PC.
//!
//! 1. The second account's PSN Online ID -> its account ID by gamefa.com (gamefa::psn_lookup), as the phone
//!    app does; 2. the PS5 found on the home network (the console's own discovery: SRCH on UDP 9302);
//! 3. its Pair Device PIN -> gamefa-chiaki (chiaki-ng with Gamefa's command line: regist / wakeup /
//!    stream --ps5) pairs and keeps the keys here (gamefa-ps5.json); 4. «شروع»: the PS5 woken if it rests,
//!    the game opened in gamefa-chiaki's window, and that window becomes this app's source.

#![allow(dead_code)] // (the pairing of 0.1.x stays for reference; the app links itself)

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The PS5's discovery port and protocol version (as chiaki's discovery)
const PS5_PORT: u16 = 9302;
const PROTOCOL: &str = "00030010";
/// gamefa-chiaki's own settings profile (apart from a chiaki-ng the player may have) and so its window's
/// title ("chiaki-ng:<profile>"): this app's source
const PROFILE: &str = "gamefa";
pub const CHIAKI_WINDOW: &str = "chiaki-ng:gamefa";

/// A console that answered on the home network.
#[derive(Serialize, Clone, Debug)]
pub struct Console {
    pub host: String,
    pub name: String,
    /// "on" (ready) or "standby" (rest mode)
    pub status: String,
    pub id: String,
}

/// The paired PS5 and what gamefa-chiaki needs to reach it.
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Paired {
    pub host: String,
    pub nickname: String,
    pub mac: String,
    pub online_id: String,
    pub regist_key_hex: String,
    pub morning: String,
    /// the second account's Account-ID (base64), kept for pairing again
    pub account: String,
}

fn paired_path(data: &Path) -> PathBuf {
    data.join("gamefa-ps5.json")
}

pub fn load(data: &Path) -> Paired {
    std::fs::read_to_string(paired_path(data)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(data: &Path, p: &Paired) {
    if let Ok(s) = serde_json::to_string(p) {
        let _ = std::fs::write(paired_path(data), s);
    }
}

pub fn forget(data: &Path) {
    let _ = std::fs::remove_file(paired_path(data));
}

/// F141 (owner 2026-12-07: "everything of the app in the package, only subtitles and maps downloaded"): gamefa-chiaki
/// in the installer, beside the app (`<install>/chiaki/…/chiaki.exe`, the workflow's "Bundled files"); a new build
/// comes with the app's own update. None for a build without it (then fetched as before).
fn bundled_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) { "chiaki.exe" } else { "chiaki" };
    let root = std::env::current_exe().ok()?.parent()?.join("chiaki");
    let direct = root.join(name);
    if direct.exists() {
        return Some(direct);
    }
    std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path().join(name)).find(|p| p.exists())
}

/// The version of the installer's gamefa-chiaki ("" for one from before its version was written beside it).
fn bundled_version() -> String {
    let at = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("chiaki").join("gamefa-chiaki-version.txt")));
    at.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default().trim().to_string()
}

/// Is gamefa-chiaki `a` newer than `b` ("2026.12.17-50099033003": its day, then its build)? One with no version is older.
fn chiaki_newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.split(['.', '-']).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    !a.is_empty() && (b.is_empty() || parts(a) > parts(b))
}

/// Where gamefa-chiaki is: the installer's (F141) or a newer one fetched since (0.2.31), else <settings>/chiaki/…/chiaki.exe
/// (the portable build's folder, as unpacked)
pub fn chiaki_exe(data: &Path) -> PathBuf {
    let name = if cfg!(windows) { "chiaki.exe" } else { "chiaki" };
    let root = data.join("chiaki");
    let direct = root.join(name);
    let fetched = if direct.exists() {
        Some(direct.clone())
    } else {
        std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path().join(name)).find(|p| p.exists())
    };
    match (bundled_exe(), fetched) {
        (Some(b), Some(f)) => {
            let have = std::fs::read_to_string(chiaki_version_path(data)).unwrap_or_default();
            if chiaki_newer(have.trim(), &bundled_version()) { f } else { b }
        }
        (Some(b), None) => b,
        (None, Some(f)) => f,
        (None, None) => direct,
    }
}

/// The version of the gamefa-chiaki a game starts with: the one fetched since, or the installer's (0.2.32, for the stats).
pub fn chiaki_in_use(data: &Path) -> String {
    let v = if chiaki_exe(data).starts_with(data) {
        std::fs::read_to_string(chiaki_version_path(data)).unwrap_or_default()
    } else {
        bundled_version()
    };
    let v = v.trim();
    if v.is_empty() { "?".into() } else { v.chars().take(24).collect() }
}

/// gamefa's description of the current gamefa-chiaki build: {version, url, sha256, size, sig}
const CHIAKI_JSON: &str = "https://app.diginoy.com/dl/chiaki.json";

/// gamefa-chiaki's description on gamefa's server (chiaki.json).
fn chiaki_json(c: &reqwest::blocking::Client) -> Result<serde_json::Value, String> {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // (Gamefa PC 0.1.39: else from gamefa's server as it is now, app.gamefa.com or app.diginoy.com)
    c.get(format!("{CHIAKI_JSON}?t={t}"))
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .or_else(|_| c.get(format!("{}/dl/chiaki.json?t={t}", vi_translator_core::gamefa_net::base())).send().and_then(|r| r.error_for_status()).and_then(|r| r.json()))
        .map_err(|_| "برنامهٔ ریموت روی سرور گیمفا پیدا نشد؛ کمی بعد دوباره امتحان کنید.".to_string())
}

/// The gamefa-chiaki version unpacked here ("" for one from before Gamefa PC 0.1.43, which didn't write it down).
fn chiaki_version_path(data: &Path) -> PathBuf {
    data.join("chiaki-version.txt")
}

/// Gamefa PC 0.1.43 (owner 2026-11-24: "the remote window sometimes shows chiaki's logo: only Gamefa's, always"; the
/// logo is now in gamefa-chiaki itself): gamefa-chiaki was fetched once and never again, so a new build on gamefa's
/// server is fetched by itself (at start and every 12 hours), unpacked beside the old one and swapped in only when the
/// remote isn't running (else tried again later). Only for a PC that has it already. False: to be tried again soon.
pub fn update_chiaki(data: &Path) -> bool {
    let r = update_chiaki_now(data);
    CHIAKI_GETTING.store(0, std::sync::atomic::Ordering::Relaxed);
    r
}

/// 0.2.32: a newer gamefa-chiaki being fetched in the background: its percent + 1 (0: none). A game started meanwhile
/// runs the old one (which blinked on Windows 10): the start says so, with the percent.
pub static CHIAKI_GETTING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What the start adds while a newer gamefa-chiaki is still coming ("" when none is).
pub fn getting_note() -> String {
    let p = CHIAKI_GETTING.load(std::sync::atomic::Ordering::Relaxed);
    if p == 0 {
        return String::new();
    }
    let pc: String = (p - 1).min(100).to_string().chars().map(|c| char::from_u32('۰' as u32 + c.to_digit(10).unwrap_or(0)).unwrap_or(c)).collect();
    format!("نسخهٔ جدید «ریموت گیمفا» هنوز در حال دریافت است ({pc}٪). تا تمام نشده ممکن است ترجمه گاهی چشمک بزند؛ بعد از تمام شدن، بازی را یک بار ببندید (Ctrl+Q) و دوباره از برنامه شروع کنید.")
}

fn update_chiaki_now(data: &Path) -> bool {
    // (F141: the installer's one is used, and one fetched before deleted (~113 MB), unless running)
    // (0.2.31, owner 2026-12-17, "the blinking is still there": an update of the app itself never touched the installer's
    // gamefa-chiaki, so the one that gives its own picture never came: a newer one is fetched beside it, and used)
    let running = || {
        #[cfg(windows)]
        return crate::capture::find_window(CHIAKI_WINDOW).is_some_and(|h| h != 0);
        #[cfg(not(windows))]
        false
    };
    let fetched = std::fs::read_to_string(chiaki_version_path(data)).unwrap_or_default().trim().to_string();
    let bundled = bundled_exe().is_some().then(bundled_version);
    let mut have = fetched.clone();
    if let Some(b) = &bundled {
        if !chiaki_newer(&fetched, b) {
            have = b.clone();
            if data.join("chiaki").exists() {
                if running() {
                    return false;
                }
                for d in ["chiaki", "chiaki.new", "chiaki.old"] {
                    let _ = std::fs::remove_dir_all(data.join(d));
                }
                let _ = std::fs::remove_file(chiaki_version_path(data));
            }
        }
    }
    if !chiaki_exe(data).exists() {
        return true;
    }
    let Ok(c) = reqwest::blocking::Client::builder().timeout(Duration::from_secs(1800)).build() else { return false };
    let Ok(j) = chiaki_json(&c) else { return false };
    let want = j["version"].as_str().unwrap_or("");
    if want.is_empty() || (if bundled.is_some() { !chiaki_newer(want, &have) } else { have == want }) {
        return true;
    }
    // (the one running is the one to be replaced: later. The installer's stays where it is: at once)
    if (bundled.is_none() || !fetched.is_empty()) && running() {
        return false;
    }
    CHIAKI_GETTING.store(1, std::sync::atomic::Ordering::Relaxed);
    fetch_chiaki(data, &|p| CHIAKI_GETTING.store(p.min(100) + 1, std::sync::atomic::Ordering::Relaxed)).is_ok()
}

/// Gamefa: gamefa-chiaki fetched from gamefa's server (its zip checked against Gamefa's key, the same as the app's own
/// updates) and unpacked beside the settings. `progress` gets the percent.
pub fn fetch_chiaki(data: &Path, progress: &dyn Fn(u32)) -> Result<(), String> {
    use std::io::Read as _;
    let c = reqwest::blocking::Client::builder().timeout(Duration::from_secs(1800)).build().map_err(|e| e.to_string())?;
    let j = chiaki_json(&c)?;
    let (url, version, sig) = (j["url"].as_str().unwrap_or(""), j["version"].as_str().unwrap_or(""), j["sig"].as_str().unwrap_or(""));
    if url.is_empty() || sig.is_empty() {
        return Err("برنامهٔ ریموت هنوز آماده نیست.".into());
    }
    let mirror = j["mirror"].as_str().unwrap_or(url);
    let mut r = c.get(url).send().and_then(|r| r.error_for_status()).or_else(|_| c.get(mirror).send().and_then(|r| r.error_for_status())).map_err(|_| "دانلود برنامهٔ ریموت انجام نشد؛ اینترنت را بررسی کنید.".to_string())?;
    let total = r.content_length().unwrap_or(0);
    let mut bytes = Vec::with_capacity(total as usize);
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = r.read(&mut buf).map_err(|_| "دانلود برنامهٔ ریموت نیمه‌کاره ماند؛ دوباره امتحان کنید.".to_string())?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if total > 0 {
            progress((bytes.len() as u64 * 100 / total) as u32);
        }
    }
    crate::updater::verify_gamefa(&crate::updater::signed_text("gamefa-chiaki-windows-x64.zip", version, &bytes), sig)
        .map_err(|_| "فایل برنامهٔ ریموت امضای گیمفا را نداشت؛ نصب نشد.".to_string())?;
    // (0.1.43: unpacked beside the one in use, then swapped: a remote that's running keeps its files)
    let root = data.join("chiaki");
    let fresh = data.join("chiaki.new");
    let _ = std::fs::remove_dir_all(&fresh);
    std::fs::create_dir_all(&fresh).map_err(|e| e.to_string())?;
    let zip = data.join("gamefa-chiaki.zip");
    std::fs::write(&zip, &bytes).map_err(|e| e.to_string())?;
    // (Windows 10 and 11 have bsdtar, which unpacks a zip)
    let mut tar = Command::new("tar");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        tar.creation_flags(0x0800_0000);
    }
    let ok = tar.arg("-xf").arg(&zip).arg("-C").arg(&fresh).status().map(|s| s.success()).unwrap_or(false);
    let _ = std::fs::remove_file(&zip);
    let unpacked = |dir: &Path| {
        let name = if cfg!(windows) { "chiaki.exe" } else { "chiaki" };
        dir.join(name).exists() || std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.path().join(name).exists())
    };
    if !ok || !unpacked(&fresh) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err("باز کردن برنامهٔ ریموت انجام نشد.".into());
    }
    let old = data.join("chiaki.old");
    let _ = std::fs::remove_dir_all(&old);
    if root.exists() && std::fs::rename(&root, &old).is_err() {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err("برنامهٔ ریموت باز است؛ آن را ببندید و دوباره امتحان کنید.".into());
    }
    if std::fs::rename(&fresh, &root).is_err() {
        let _ = std::fs::rename(&old, &root);
        return Err("باز کردن برنامهٔ ریموت انجام نشد.".into());
    }
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::write(chiaki_version_path(data), version);
    Ok(())
}

/// "HTTP/1.1 200 Ok\nhost-id:…\nhost-name:…\nhost-type:PS5\n…" -> the console
fn parse(reply: &str, from: Ipv4Addr) -> Option<Console> {
    let mut lines = reply.lines();
    let first = lines.next()?;
    let status = if first.contains(" 200") {
        "on"
    } else if first.contains(" 620") {
        "standby"
    } else {
        return None;
    };
    let mut name = String::new();
    let mut id = String::new();
    let mut kind = String::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            match k.trim() {
                "host-name" => name = v.trim().to_string(),
                "host-id" => id = v.trim().to_string(),
                "host-type" => kind = v.trim().to_string(),
                _ => {}
            }
        }
    }
    if !kind.eq_ignore_ascii_case("PS5") {
        return None;
    }
    Some(Console { host: from.to_string(), name: if name.is_empty() { "PS5".into() } else { name }, status: status.into(), id })
}

/// The PS5s on the home network (asked by broadcast, and at `also` directly), within `wait`.
pub fn discover(also: Option<&str>, wait: Duration) -> Vec<Console> {
    let Ok(sock) = UdpSocket::bind(("0.0.0.0", 0)) else { return Vec::new() };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let msg = format!("SRCH * HTTP/1.1\ndevice-discovery-protocol-version:{PROTOCOL}\n");
    let mut found: Vec<Console> = Vec::new();
    let until = Instant::now() + wait;
    let mut next_send = Instant::now();
    let mut buf = [0u8; 2048];
    while Instant::now() < until {
        if Instant::now() >= next_send {
            let _ = sock.send_to(msg.as_bytes(), (Ipv4Addr::BROADCAST, PS5_PORT));
            if let Some(h) = also.and_then(|h| h.parse::<Ipv4Addr>().ok()) {
                let _ = sock.send_to(msg.as_bytes(), (h, PS5_PORT));
            }
            next_send = Instant::now() + Duration::from_millis(600);
        }
        if let Ok((n, SocketAddr::V4(from))) = sock.recv_from(&mut buf) {
            if let Some(c) = parse(&String::from_utf8_lossy(&buf[..n]), *from.ip()) {
                if !found.iter().any(|x| x.host == c.host) {
                    found.push(c);
                }
            }
        }
    }
    found
}

/// Gamefa PC 0.1.10 (owner 2026-11-23: "after the 8-digit number it says not connected, get the number again;
/// I took it several times"): gamefa-chiaki reads its options only BEFORE the command (Qt's
/// ParseAsPositionalArguments, as chiaki-ng's own `chiaki --registkey … stream <nickname> <host>`): after it they
/// were taken as names, so regist got no host, no PIN and no --out file, and every pairing ended as «وصل نشد»
/// (wakeup and stream the same). Every option first, then the command, then the stream's nickname and host.
fn regist_args(host: &str, account: &str, pin: &str, out: &Path) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> = ["--ps5", "--host", host, "--accountid", account, "--pin", pin, "--out"].iter().map(|s| std::ffi::OsString::from(*s)).collect();
    a.push(out.as_os_str().to_owned());
    a.push("regist".into());
    a
}

fn wakeup_args(host: &str, regist_key_hex: &str) -> Vec<String> {
    ["--ps5", "--host", host, "--registkeyhex", regist_key_hex, "wakeup"].iter().map(|s| s.to_string()).collect()
}

/// Gamefa PC 0.1.13 (owner 2026-11-23: "the chiaki window's quality is better"; "no black bars"; the owner chose
/// chiaki full screen with Gamefa's Persian over it): gamefa-chiaki opens full screen, its picture filling the
/// screen (`--zoom`, no black bars; on a 16:10 screen `--stretch`, see [fill_for]); on a much wider screen (21:9)
/// `--fullscreen`, so the subtitles at the bottom are never cut off.
/// (#1357, 3:2 screens: not fitted there, as the picture is read as the window shows it: bands above and below would move
/// GTA VI's subtitles out of their reading areas; «نمایش تمام‌صفحه داخل برنامه» shows all of it)
/// 0.1.63 (owner 2026-12-04: "full screen was good before; two buttons: «شروع بازی (تمام‌صفحه)» as before, and
/// «شروع بازی (صفحهٔ کوچک)»: only a square of the game that can be made bigger or smaller"): [full] false = no option,
/// a normal window with its title bar (0.1.62's, minimise, maximise, its edges to resize).
fn fill_option(full: bool) -> &'static str {
    if full { fill_for(screen_size()) } else { "" }
}

/// F256 (#1742, a 16:10 MacBook: "the left and the right of the game are cut", the first letters of its menu with them): there the
/// picture takes the shape of the screen (a tenth taller): nothing is cut, and still no black bars.
fn fill_for((w, h): (u32, u32)) -> &'static str {
    match w as f64 / h.max(1) as f64 {
        r if h > 0 && r > 1.95 => "--fullscreen",
        // (1.6; a MacBook with a notch says 1.54 and gives the game what is under the notch, 1.6 again)
        r if h > 0 && (1.52..1.72).contains(&r) => "--stretch",
        _ => "--zoom",
    }
}

/// The main screen's size; (0, 0): not known.
fn screen_size() -> (u32, u32) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        (w.max(0) as u32, h.max(0) as u32)
    }
    #[cfg(not(windows))]
    {
        let all = xcap::Monitor::all().unwrap_or_default();
        let main = all.iter().find(|m| m.is_primary().unwrap_or(false)).or(all.first());
        main.map_or((0, 0), |m| (m.width().unwrap_or(0), m.height().unwrap_or(0)))
    }
}

fn stream_args(p: &Paired, resolution: u32, fps: u32, fill: &str) -> Vec<String> {
    let res = if resolution == 720 { "720" } else { "1080" };
    let fps = if fps == 30 { "30" } else { "60" };
    let nickname = if p.nickname.is_empty() { "PS5" } else { p.nickname.as_str() };
    // (--exit-app-on-stream-exit, owner 2026-11-23: "closing the chiaki window closes it fully": not back to its own window)
    ["--profile", PROFILE, "--ps5", "--registkeyhex", &p.regist_key_hex, "--morning", &p.morning, "--resolution", res, "--fps", fps, "--exit-app-on-stream-exit", fill, "stream", nickname, &p.host]
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// Gamefa PC 0.1.15 (owner 2026-11-23: "chiaki's icon isn't nice: Gamefa's icon in another colour"; a PlayStation logo
/// would be Sony's trademark): gamefa-chiaki's window gets Gamefa's icon in blue (its title bar, the taskbar, Alt+Tab),
/// set from here as soon as the window is there (no new gamefa-chiaki build), for a minute (a new window too).
/// 0.1.64 (owner 2026-12-04: "I opened full screen, then «صفحهٔ کوچک», and it was full screen again"): the minute of the
/// last start's window watch ended by a new start (its full screen no longer put on the new small window)
#[cfg(windows)]
static BRAND_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(windows)]
pub fn brand_window(full: bool) {
    const ICON: &[u8] = include_bytes!("../icons/chiaki-icon.png");
    use std::sync::atomic::Ordering;
    let mine = BRAND_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, SendMessageW, ICON_BIG, ICON_SMALL, LR_DEFAULTCOLOR, WM_SETICON};
        let mut done: Vec<isize> = Vec::new();
        let mut first: Option<Instant> = None;
        for _ in 0..120 {
            std::thread::sleep(Duration::from_millis(500));
            if BRAND_GEN.load(Ordering::SeqCst) != mine {
                return;
            }
            let Some(hwnd) = crate::capture::find_window(CHIAKI_WINDOW) else { continue };
            if hwnd == 0 {
                continue;
            }
            // (0.1.19: full screen, kept so for the minute: chiaki puts its window back after its own full screen;
            // 0.1.63: only for «تمام‌صفحه»; 0.1.64 (owner: "the small one must open at 50% of the monitor"): the small
            // window half the monitor, in its middle, with its frame, for its first 8 seconds (then as the player sizes it)
            if full {
                cover_screen(HWND(hwnd as *mut _));
            } else if first.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(8) {
                half_screen(HWND(hwnd as *mut _));
            }
            if done.contains(&hwnd) {
                continue;
            }
            done.push(hwnd);
            let h = HWND(hwnd as *mut _);
            for (which, size) in [(ICON_BIG, 48), (ICON_SMALL, 16)] {
                // (a PNG inside an icon resource: Windows Vista and later)
                if let Ok(icon) = unsafe { CreateIconFromResourceEx(ICON, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR) } {
                    unsafe {
                        SendMessageW(h, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(icon.0 as isize)));
                    }
                }
            }
        }
    });
}

#[cfg(not(windows))]
pub fn brand_window(_full: bool) {}

/// Gamefa PC 0.1.19 (owner 2026-11-23, picture F010: "the taskbar shows; «شروع بازی» must be a whole full screen, no green
/// line or margin at the top"): chiaki-ng goes full screen for --zoom, then shows its window again as a normal one
/// (its RunStream: main_window.show() after the full screen), so the title bar and the taskbar stayed. Its window is
/// made borderless over its monitor's whole rectangle and brought to the front (Windows then hides the taskbar, as for a
/// game), unless it already is.
/// 0.1.64: chiaki's window framed (title bar, edges to resize) at half its monitor's work area, in the middle, unless it is.
#[cfg(windows)]
fn half_screen(h: windows::Win32::Foundation::HWND) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, GetWindowRect, IsZoomed, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_STYLE, HWND_TOP, SWP_FRAMECHANGED,
        SWP_SHOWWINDOW, SW_RESTORE, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
    };
    unsafe {
        if IsZoomed(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let m = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(m, &mut mi).as_bool() {
            return;
        }
        let r = mi.rcWork;
        let (w, hh) = ((r.right - r.left) / 2, (r.bottom - r.top) / 2);
        let (x, y) = (r.left + (r.right - r.left - w) / 2, r.top + (r.bottom - r.top - hh) / 2);
        let frame = (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0) as isize;
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        let mut now = RECT::default();
        let _ = GetWindowRect(h, &mut now);
        if style & frame == frame && now.left == x && now.top == y && now.right == x + w && now.bottom == y + hh {
            return;
        }
        if style & frame != frame {
            SetWindowLongPtrW(h, GWL_STYLE, style | frame);
        }
        let _ = SetWindowPos(h, Some(HWND_TOP), x, y, w, hh, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
    }
}

#[cfg(windows)]
fn cover_screen(h: windows::Win32::Foundation::HWND) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, GetWindowRect, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, HWND_TOP, SWP_FRAMECHANGED, SWP_SHOWWINDOW,
        WS_CAPTION, WS_THICKFRAME,
    };
    unsafe {
        let m = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(m, &mut mi).as_bool() {
            return;
        }
        let r = mi.rcMonitor;
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        let framed = style & ((WS_CAPTION.0 | WS_THICKFRAME.0) as isize) != 0;
        let mut now = RECT::default();
        let _ = GetWindowRect(h, &mut now);
        if !framed && now.left == r.left && now.top == r.top && now.right == r.right && now.bottom == r.bottom {
            return;
        }
        if framed {
            SetWindowLongPtrW(h, GWL_STYLE, style & !((WS_CAPTION.0 | WS_THICKFRAME.0) as isize));
        }
        let _ = SetWindowPos(h, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(h);
    }
}

/// Gamefa PC 0.1.15 (owner 2026-11-23: "«شروع بازی» opens another chiaki window when one is open: the old one should
/// close, then the new one open"): every gamefa-chiaki window (its own profile's title) asked to close, and its
/// process ended if it is still there after 3 s. True when one was there. (Two windows of the same title could
/// also leave the picture read from the old, disconnected one.)
#[cfg(windows)]
fn close_running() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
    let start = Instant::now();
    let mut asked: Vec<isize> = Vec::new();
    while let Some(hwnd) = crate::capture::find_window(CHIAKI_WINDOW).filter(|h| *h != 0) {
        let h = HWND(hwnd as *mut _);
        if start.elapsed() > Duration::from_secs(6) {
            break; // (cannot be ended: let the new one start anyway)
        }
        if start.elapsed() > Duration::from_secs(3) {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid != 0 {
                    if let Ok(proc_) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                        let _ = TerminateProcess(proc_, 0);
                        let _ = CloseHandle(proc_);
                    }
                }
            }
        } else if !asked.contains(&hwnd) {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            asked.push(hwnd);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    !asked.is_empty()
}

#[cfg(not(windows))]
fn close_running() -> bool {
    false
}

/// Gamefa PC 0.1.15 (owner 2026-11-23: "closing the chiaki window: closed fully, no sleep message"): gamefa-chiaki's
/// own profile (Qt's settings in the registry: HKCU\Software\Chiaki\Chiaki-gamefa) set to do nothing when the
/// stream ends: no «put the PS5 to sleep?» question, the PS5 stays as it is.
#[cfg(windows)]
fn quiet_disconnect() {
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    let v: Vec<u16> = "nothing".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Chiaki\\Chiaki-gamefa\\settings"),
            windows::core::w!("disconnect_action"),
            REG_SZ.0,
            Some(v.as_ptr() as *const core::ffi::c_void),
            (v.len() * 2) as u32,
        );
    }
}

#[cfg(not(windows))]
fn quiet_disconnect() {}

/// gamefa-chiaki's command, without a console window of its own
fn chiaki(data: &Path) -> Result<Command, String> {
    let exe = chiaki_exe(data);
    if !exe.exists() {
        return Err("برنامهٔ ریموت (gamefa-chiaki) هنوز روی این کامپیوتر نیست.".into());
    }
    // F136: the remote's video (libplacebo) needs Vulkan, which the graphics card's driver installs
    // (System32\vulkan-1.dll); without it Windows only says "vulkan-1.dll was not found"
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let sys = Path::new(&root).join("System32").join("vulkan-1.dll");
        let near = exe.parent().map(|d| d.join("vulkan-1.dll").exists()).unwrap_or(false);
        if !sys.exists() && !near {
            return Err("درایور کارت گرافیک این کامپیوتر کامل نیست (Vulkan ندارد) و ریموت بدون آن تصویر بازی را نشان نمی‌دهد.\n\
                        راه حل: درایور تازهٔ کارت گرافیک را از سایت سازنده‌اش نصب کنید (Intel، AMD یا NVIDIA؛ \
                        نام کارت در Device Manager › Display adapters است)، بعد کامپیوتر را ری‌استارت کنید و دوباره «شروع بازی» را بزنید.\n\
                        (کارت‌های خیلی قدیمی Vulkan ندارند؛ آن‌وقت از گوشی استفاده کنید.)\n\
                        The graphics driver has no Vulkan (vulkan-1.dll). Install the latest Intel/AMD/NVIDIA driver and restart."
                .into());
        }
    }
    #[allow(unused_mut)]
    let mut c = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(c)
}

/// Pair with the PS5 at `host` by its Pair Device PIN: the keys kept here.
pub fn pair(data: &Path, host: &str, online_id: &str, account: &str, pin: &str) -> Result<Paired, String> {
    let pin: String = pin.chars().filter(|c| c.is_ascii_digit()).collect();
    if pin.len() != 8 {
        return Err("عدد Pair Device باید ۸ رقم باشد.".into());
    }
    let out = data.join("chiaki-regist.json");
    let _ = std::fs::remove_file(&out);
    // (what gamefa-chiaki said, kept beside the settings for the next problem: chiaki-regist.log)
    let log = std::fs::File::create(data.join("chiaki-regist.log")).ok();
    let mut cmd = chiaki(data)?;
    cmd.args(regist_args(host, account, &pin, &out));
    if let Some(f) = log {
        if let Ok(f2) = f.try_clone() {
            cmd.stdout(f).stderr(f2);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("برنامهٔ ریموت باز نشد: {e}"))?;
    let until = Instant::now() + Duration::from_secs(80);
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        if Instant::now() > until {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let answer = std::fs::read_to_string(&out).ok();
    let j: serde_json::Value = answer.as_deref().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    if answer.is_none() {
        return Err("برنامهٔ ریموت جواب نداد. برنامهٔ گیمفا را ببندید، دوباره باز کنید و با عدد تازهٔ Pair Device دوباره امتحان کنید.".into());
    }
    if j["ok"].as_bool() != Some(true) {
        return Err(match j["error"].as_str() {
            Some("timeout") => "PS5 جواب نداد. این‌ها را بررسی کنید: ۱) PS5 روشن و روی همین شبکه باشد (نه «شبکهٔ مهمان»، VPN خاموش)؛ ۲) صفحهٔ Pair Device باز بماند تا وصل شود.".into(),
            Some("args") => "آیدی یا عدد درست نبود.".into(),
            _ => "PS5 وصل نشد. عدد Pair Device را دوباره بگیرید (هر عدد ۵ دقیقه کار می‌کند) و مطمئن شوید در PS5 با همان حسابی وارد شده‌اید که آیدی‌اش را این‌جا نوشتید: حساب اصلی (دستهٔ PS5 وصل به کامپیوتر) یا حساب دوم (دسته وصل به PS5).".into(),
        });
    }
    let p = Paired {
        host: host.into(),
        nickname: j["nickname"].as_str().unwrap_or("PS5").into(),
        mac: j["mac"].as_str().unwrap_or("").into(),
        online_id: online_id.into(),
        regist_key_hex: j["regist_key_hex"].as_str().unwrap_or("").into(),
        morning: j["morning"].as_str().unwrap_or("").into(),
        account: account.into(),
    };
    if p.regist_key_hex.is_empty() || p.morning.is_empty() {
        return Err("PS5 کلید وصل شدن را نداد؛ دوباره امتحان کنید.".into());
    }
    save(data, &p);
    Ok(p)
}

/// Each «شروع» counts one: the watch over the last start's window ends with it.
static GAME_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// «شروع»: the game in gamefa-chiaki's window; F221 (2026-12-24, support #1548 on the phone): when the network drops it
/// (the Wi-Fi gone for some seconds: the PS5 ends the session, the window closes), it is opened again by itself, as on
/// Android, the iPhone and in the app's own player. Not when the player closed it, the PS5 was put to rest or the source
/// is another by now (`still`). `say`: (try, of how many), then (0, 0) when the picture is back or it was given up.
pub fn start(data: &Path, resolution: u32, fps: u32, full: bool, still: impl Fn() -> bool + Send + 'static, say: impl Fn(Again) + Send + 'static) -> Result<String, String> {
    use std::sync::atomic::Ordering;
    let mine = GAME_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let opened = open_game(data, resolution, fps, full, true).map_err(|e| e.text)?;
    let host = opened.host.clone();
    let data = data.to_path_buf();
    std::thread::spawn(move || {
        let current = || GAME_GEN.load(Ordering::SeqCst) == mine && still();
        let mut rule = AgainRule::default();
        let mut game = Some(opened);
        while let Some(g) = game.take() {
            let began = Instant::now();
            if !watch_game(g, &current) {
                return; // (closed by the player, ended by the PS5, or another start)
            }
            rule.streamed(began.elapsed());
            while let Some((n, wait)) = rule.next() {
                say(Again::Trying(n, AGAIN_WAITS.len() as u32));
                let until = Instant::now() + wait;
                while Instant::now() < until {
                    if !current() {
                        return say(Again::Stopped);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                match open_game(&data, resolution, fps, full, false) {
                    Ok(o) => {
                        say(Again::Back);
                        game = Some(o);
                        break;
                    }
                    Err(e) if e.last => return say(Again::Failed(e.text)),
                    Err(_) if !current() => return say(Again::Stopped),
                    Err(e) if rule.used as usize >= AGAIN_WAITS.len() => return say(Again::Failed(e.text)),
                    Err(_) => {}
                }
            }
            if game.is_none() {
                say(Again::Failed(start_failed("", true)));
            }
        }
    });
    Ok(host)
}

/// What the watch tells the page.
#[derive(Debug, Clone, PartialEq)]
pub enum Again {
    /// connecting again: this try, of how many
    Trying(u32, u32),
    /// the picture is back
    Back,
    /// given up: why, and what to check
    Failed(String),
    /// the player went on with something else
    Stopped,
}

/// The waits before each try, as Android's Reconnect.kt: about a minute in all.
const AGAIN_WAITS: [Duration; 6] = [Duration::from_secs(3), Duration::from_secs(5), Duration::from_secs(8), Duration::from_secs(12), Duration::from_secs(15), Duration::from_secs(20)];

/// How often in a row the window is opened again: six times, counted anew after a minute of picture.
#[derive(Default)]
struct AgainRule {
    used: u32,
}

impl AgainRule {
    fn streamed(&mut self, long: Duration) {
        if long >= Duration::from_secs(60) {
            self.used = 0;
        }
    }
    fn next(&mut self) -> Option<(u32, Duration)> {
        let w = *AGAIN_WAITS.get(self.used as usize)?;
        self.used += 1;
        Some((self.used, w))
    }
}

/// The game's window while it lives: true when the network ended it. A dead socket with the window still there (the
/// picture frozen on it) counts too: that stream never comes back.
fn watch_game(mut g: Opened, current: &impl Fn() -> bool) -> bool {
    let mut read = 0u64;
    let mut tail = String::new();
    loop {
        std::thread::sleep(Duration::from_millis(700));
        if !current() {
            return false;
        }
        let gone = matches!(g.child.try_wait(), Ok(Some(_)));
        if gone {
            std::thread::sleep(Duration::from_millis(300)); // (its last lines)
        }
        if let Some(f) = &g.log {
            more_of(f, &mut read, &mut tail);
        }
        if gone || socket_dead(&tail) {
            return network_ended(&tail);
        }
    }
}

/// What was written to the log since `read`, added to `tail` (its last 16 KB kept).
fn more_of(f: &Path, read: &mut u64, tail: &mut String) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut h) = std::fs::File::open(f) else { return };
    let mut b = Vec::new();
    if h.seek(SeekFrom::Start(*read)).is_ok() && h.read_to_end(&mut b).is_ok() {
        *read += b.len() as u64;
        tail.push_str(&String::from_utf8_lossy(&b));
        if tail.len() > 32_768 {
            let cut = (tail.len() - 16_384..).find(|i| tail.is_char_boundary(*i)).unwrap_or(0);
            tail.drain(..cut);
        }
    }
}

/// The stream's socket failed (takion.c): nothing is received any more.
fn socket_dead(log: &str) -> bool {
    log.contains("Takion recv failed") || log.contains("Takion select failed")
}

/// How the stream ended, from the end of its log: true when the network lost it (the PS5 no longer hears this computer:
/// «heartbeat», or the socket failed), false when the player closed it, the PS5 rests or anything else.
fn network_ended(log: &str) -> bool {
    if log.contains("StreamConnection was requested to stop") {
        return false;
    }
    socket_dead(log) || log.lines().any(|l| l.contains("Remote disconnected from StreamConnection with reason") && l.to_ascii_lowercase().contains("heartbeat"))
}

/// gamefa-chiaki showing the game.
struct Opened {
    host: String,
    child: std::process::Child,
    log: Option<PathBuf>,
}

/// Why it did not open; `last`: no use trying again (the player closed it, the PS5 rests).
struct NotOpened {
    text: String,
    last: bool,
}

impl From<String> for NotOpened {
    fn from(text: String) -> Self {
        NotOpened { text, last: false }
    }
}

/// The window opened and waited for until it shows the game. `wake`: a resting PS5 is woken (not when connecting again:
/// it was put to rest meanwhile).
fn open_game(data: &Path, resolution: u32, fps: u32, full: bool, wake: bool) -> Result<Opened, NotOpened> {
    let mut p = load(data);
    if p.regist_key_hex.is_empty() {
        return Err(NotOpened { text: "اول PS5 را وصل کنید.".into(), last: true });
    }
    quiet_disconnect();
    // (the old window first; the PS5 a moment to let its session go)
    if close_running() {
        std::thread::sleep(Duration::from_secs(2));
    }
    let mut seen = discover(Some(&p.host), Duration::from_millis(1500));
    if !seen.iter().any(|c| c.host == p.host) {
        // (the router may have given the PS5 another address: the one PS5 on the network, if only one)
        if let [only] = seen.as_slice() {
            p.host = only.host.clone();
            save(data, &p);
        }
    }
    let rests = seen.iter().any(|c| c.host == p.host && c.status == "standby");
    if rests && !wake {
        return Err(NotOpened { text: "PS5 در حالت استراحت است. برای ادامه «شروع بازی» را بزنید.".into(), last: true });
    }
    if rests {
        let _ = chiaki(data)?.args(wakeup_args(&p.host, &p.regist_key_hex)).status();
        let until = Instant::now() + Duration::from_secs(40);
        while Instant::now() < until {
            seen = discover(Some(&p.host), Duration::from_millis(1500));
            if seen.iter().any(|c| c.host == p.host && c.status == "on") {
                break;
            }
        }
    }
    let found = seen.iter().any(|c| c.host == p.host);
    let since = std::time::SystemTime::now() - Duration::from_secs(2);
    let mut game = chiaki(data)?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // (owner 2026-12-16, "still frame drops": the game's picture before everything else on the processor, the reading of its
        // text too: CREATE_NO_WINDOW | ABOVE_NORMAL_PRIORITY_CLASS)
        game.creation_flags(0x0800_8000);
    }
    let mut child = game
        .args(stream_args(&p, resolution, fps, fill_option(full)))
        .spawn()
        .map_err(|e| format!("برنامهٔ ریموت باز نشد: {e}"))?;
    brand_window(full);
    // Gamefa PC 0.1.48 (owner 2026-11-24: "«شروع بازی»: a timeout and an error message with a list of what the player
    // should check"): the start waits for gamefa-chiaki's own session log (a line written and flushed at a time) to say
    // the picture comes, or why the PS5 said no; at most START_WAIT, then the window is closed and the player told why.
    let until = Instant::now() + START_WAIT;
    loop {
        std::thread::sleep(Duration::from_millis(700));
        let file = newest_session_log(since);
        let log = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        match log.as_deref().map(outcome) {
            Some(Outcome::Streaming) => return Ok(Opened { host: p.host, child, log: file }),
            Some(Outcome::Failed(why)) => {
                close_running();
                return Err(start_failed(&why, found).into());
            }
            _ => {}
        }
        if let Ok(Some(_)) = child.try_wait() {
            let why = log.as_deref().map(failure_reason).unwrap_or_default();
            // (gone before its session ended: closed by the player)
            return Err(NotOpened { text: start_failed(&why, found), last: log.is_some_and(|l| !l.contains("Session has quit")) });
        }
        if Instant::now() > until {
            if log.is_none() {
                // (no log to read on this computer: as before 0.1.48, the window left to the player)
                return Ok(Opened { host: p.host, child, log: None });
            }
            close_running();
            return Err(start_failed("PS5 در زمان مشخص (حدود ۴۰ ثانیه) جواب نداد.", found).into());
        }
    }
}

/// How long «شروع بازی» waits for the picture after gamefa-chiaki opens (the wake-up's own wait comes before).
const START_WAIT: Duration = Duration::from_secs(40);

#[derive(Debug, PartialEq)]
enum Outcome {
    Waiting,
    Streaming,
    Failed(String),
}

/// What gamefa-chiaki's session log says so far (lib/src: session.c, streamconnection.c).
fn outcome(log: &str) -> Outcome {
    if log.contains("StreamConnection successfully received streaminfo") {
        Outcome::Streaming
    } else if log.contains("Session has quit") || log.contains("Session request connect failed eventually") {
        Outcome::Failed(failure_reason(log))
    } else {
        Outcome::Waiting
    }
}

/// The PS5's answer in Persian (the application reasons of lib/include/chiaki/session.h), or "" when none is known.
fn failure_reason(log: &str) -> String {
    let l = log.to_ascii_lowercase();
    if l.contains("0x80108b10") || l.contains("already in use") {
        "ریموت پلی همین الان جای دیگری روی این PS5 باز است (برنامهٔ گیمفا روی گوشی، PS Remote Play سونی یا دستگاهی دیگر). آن را ببندید و دوباره «شروع بازی» را بزنید.".into()
    } else if l.contains("0x80108b09") || l.contains("0x80108b02") || l.contains("registration using psn has failed") {
        "PS5 این کامپیوتر را دیگر نمی‌شناسد. «قطع اتصال و وصل کردن دوباره» را بزنید و با «حساب دوم» دوباره Pair Device کنید.".into()
    } else if l.contains("0x80108b12") {
        // (0.1.49, owner 2026-11-25: 9 phone reports with this code; Remote Play off for the paired account)
        "Remote Play برای «حساب دوم» روشن نیست. در PS5: Settings › System › Remote Play › Enable Remote Play را روشن کنید و کلید کنار «حساب دوم» (همان حسابی که با آن Pair Device زدید) را هم روشن کنید؛ هر حساب کلید جدای خودش را دارد.".into()
    } else if l.contains("0x80108b11") || l.contains("version mismatch") {
        "نسخهٔ ریموت پلی PS5 با برنامه جور نیست. PS5 را به‌روز کنید (Settings › System › System Software).".into()
    } else if l.contains("0x80108b15") || l.contains("has crashed") {
        "ریموت پلی روی PS5 خطا داد. PS5 را یک بار کامل خاموش و روشن کنید (Power › Restart PS5).".into()
    } else if l.contains("connection refused") {
        "PS5 پیدا شد ولی ریموت پلی را قبول نکرد: در PS5 Settings › System › Remote Play › Enable Remote Play روشن باشد؛ اگر PS5 را تازه روشن کرده‌اید یک دقیقه صبر کنید.".into()
    } else if l.contains("connect failed") {
        // (0.2.15: the modem may have given the PS5 a new address)
        "PS5 در آدرس قبلی‌اش جواب نداد. PS5 روشن و روی همین مودم باشد؛ اگر مودم عوض یا ری‌استارت شده، در «منبع» › PS5 دوباره PS5 را پیدا کنید.".into()
    } else if l.contains("reported application reason") || l.contains("session request error") {
        "PS5 شروع ریموت پلی را قبول نکرد.".into()
    } else {
        String::new()
    }
}

/// The error for «شروع بازی»: the reason, then what the player checks.
fn start_failed(why: &str, found: bool) -> String {
    let mut m = String::from("بازی باز نشد.");
    if !found {
        m.push_str(" PS5 روی شبکه پیدا نشد.");
    }
    if !why.is_empty() {
        m.push(' ');
        m.push_str(why);
    }
    m.push_str(
        "\nاین‌ها را بررسی کنید:\n\
         ۱) PS5 روشن یا در حالت استراحت باشد (نه کاملاً خاموش).\n\
         ۲) کامپیوتر و PS5 به یک مودم (یا یک هات‌اسپات) وصل باشند و VPN کامپیوتر خاموش باشد.\n\
         ۳) در PS5: Settings › System › Remote Play › Enable Remote Play روشن باشد، و کلید کنار «حساب دوم» هم روشن باشد.\n\
         ۴) ریموت پلی جای دیگری باز نباشد (برنامهٔ گیمفا روی گوشی یا PS Remote Play سونی).\n\
         ۵) PS5 را یک بار کامل خاموش و روشن کنید و دوباره «شروع بازی» را بزنید.\n\
         اگر باز هم نشد: «راهنما» › «پشتیبانی»، متن همین پیام را برای ما بفرستید.",
    );
    m
}

/// gamefa-chiaki's last session log of the past day, for the support report.
pub fn last_session_log() -> Option<String> {
    let since = std::time::SystemTime::now().checked_sub(Duration::from_secs(86_400))?;
    std::fs::read(newest_session_log(since)?).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// gamefa-chiaki's newest session log written since `since` (Qt AppDataLocation: %APPDATA%\Chiaki\Chiaki\log,
/// chiaki_session_<time>.log, sessionlog.cpp), or None.
fn newest_session_log(since: std::time::SystemTime) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for var in ["APPDATA", "LOCALAPPDATA"] {
        let Some(base) = std::env::var_os(var) else { continue };
        let dir = PathBuf::from(base).join("Chiaki").join("Chiaki").join("log");
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("chiaki_session_") && name.ends_with(".log")) {
                continue;
            }
            let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
            if t >= since && best.as_ref().map_or(true, |(b, _)| t > *b) {
                best = Some((t, e.path()));
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.2.31: the installer's gamefa-chiaki or one fetched since
    #[test]
    fn the_newer_gamefa_chiaki() {
        assert!(chiaki_newer("2026.12.17-50099033003", "2026.11.24-45471966135"));
        assert!(chiaki_newer("2026.12.17-50099033003", ""));
        assert!(!chiaki_newer("", ""));
        assert!(!chiaki_newer("2026.12.17-50099033003", "2026.12.17-50099033003"));
        assert!(!chiaki_newer("2026.11.24-45471966135", "2026.12.17-50099033003"));
        assert!(chiaki_newer("2026.12.2-9", "2026.11.24-45471966135"));
    }

    /// Gamefa PC 0.1.48: the session log read for «شروع بازی»
    #[test]
    fn reads_the_session_log() {
        assert_eq!(outcome("[I] Starting session request for PS5\n[I] Connected to 1.2.3.4:9295\n"), Outcome::Waiting);
        assert_eq!(outcome("[I] Session request successful\n[I] StreamConnection successfully received streaminfo\n"), Outcome::Streaming);
        match outcome("[E] Reported Application Reason: 0x80108b10 (In Use)\n[I] Session has quit\n") {
            Outcome::Failed(w) => assert!(w.contains("جای دیگری")),
            o => panic!("{o:?}"),
        }
        match outcome("[E] Reported Application Reason: 0x80108b12 (unknown)\n[I] Session has quit\n") {
            Outcome::Failed(w) => assert!(w.contains("حساب دوم")),
            o => panic!("{o:?}"),
        }
        match outcome("[E] Reported Application Reason: 0x80108b13 (unknown)\n[I] Session has quit\n") {
            Outcome::Failed(w) => assert!(w.contains("قبول نکرد")),
            o => panic!("{o:?}"),
        }
        assert!(start_failed("", false).contains("پیدا نشد"));
        assert!(start_failed("", true).contains("۵)"));
    }

    #[test]
    fn reads_a_ps5_reply() {
        let c = parse("HTTP/1.1 620 Server Standby\nhost-id:ABC\nhost-type:PS5\nhost-name:My PS5\n", Ipv4Addr::new(192, 168, 1, 5)).unwrap();
        assert_eq!((c.host.as_str(), c.name.as_str(), c.status.as_str()), ("192.168.1.5", "My PS5", "standby"));
        assert!(parse("HTTP/1.1 200 Ok\nhost-type:PS4\n", Ipv4Addr::LOCALHOST).is_none());
    }

    /// F221: opened again only when the network ended the stream
    #[test]
    fn f221_opened_again_only_after_a_lost_network() {
        let on = "[I] StreamConnection successfully received streaminfo\n";
        let quit = "[I] StreamConnection is disconnecting\n[I] StreamConnection closing after Remote disconnected\n[E] Remote disconnected from StreamConnection\n[I] Session has quit\n";
        let by = |r: &str| format!("{on}[I] Remote disconnected from StreamConnection with reason \"{r}\"\n{quit}");
        assert!(network_ended(&by("heartbeat failure")));
        assert!(network_ended(&format!("{on}[E] Takion recv failed: 10054\n")) && socket_dead("[E] Takion select failed: 10038\n"));
        // the PS5 put to rest or turned off, another device, the player's own closing (after a lost packet too), a crash
        assert!(!network_ended(&by("Server shutting down")) && !network_ended(&by("")));
        assert!(!network_ended(&format!("{on}[I] StreamConnection is disconnecting\n[I] StreamConnection was requested to stop\n[I] Session has quit\n")));
        assert!(!network_ended(&format!("{on}[E] StreamConnection failed to send heartbeat\n[I] StreamConnection was requested to stop\n")));
        assert!(!network_ended(on) && !network_ended(""));
    }

    /// F221: six tries, longer each time, about a minute; counted anew only after a minute of picture
    #[test]
    fn f221_six_tries_then_told() {
        let mut r = AgainRule::default();
        let w: Vec<_> = std::iter::from_fn(|| r.next()).collect();
        assert_eq!(w.iter().map(|x| (x.0, x.1.as_secs())).collect::<Vec<_>>(), [(1, 3), (2, 5), (3, 8), (4, 12), (5, 15), (6, 20)]);
        r.streamed(Duration::from_secs(20));
        assert!(r.next().is_none());
        r.streamed(Duration::from_secs(61));
        assert_eq!(r.next(), Some((1, Duration::from_secs(3))));
    }

    /// F221: the log followed from where it was read, its end kept, Persian letters never cut in the middle
    #[test]
    fn f221_follows_the_log() {
        let f = std::env::temp_dir().join(format!("gf-f221-{}.log", std::process::id()));
        let (mut read, mut tail) = (0, String::new());
        std::fs::write(&f, "one\n").unwrap();
        more_of(&f, &mut read, &mut tail);
        std::fs::write(&f, format!("one\n{}\nTakion recv failed: 10054\n", "بازی ".repeat(9000))).unwrap();
        more_of(&f, &mut read, &mut tail);
        assert!(tail.len() <= 32_768 && socket_dead(&tail) && read == std::fs::metadata(&f).unwrap().len());
        more_of(&f, &mut read, &mut tail);
        assert_eq!(tail.matches("Takion").count(), 1);
        let _ = std::fs::remove_file(&f);
    }

    /// F221, the whole way with a stand-in for gamefa-chiaki: its 1st window is lost by the network, the 2nd cannot connect,
    /// the 3rd shows the game until the player closes it: then nothing is opened any more. A new «شروع» ends the old watch.
    #[cfg(unix)]
    #[test]
    fn f221_the_window_comes_back_and_a_closed_one_stays_closed() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::{Arc, Mutex};
        let d = std::env::temp_dir().join(format!("gf-f221-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("chiaki")).unwrap();
        std::fs::create_dir_all(d.join("Chiaki/Chiaki/log")).unwrap();
        unsafe { std::env::set_var("APPDATA", &d) };
        let exe = d.join("chiaki/chiaki");
        std::fs::write(&exe, format!(r#"#!/bin/bash
cd "{}"; n=$(( $(cat n 2>/dev/null || echo 0) + 1 )); echo $n > n; L=Chiaki/Chiaki/log/chiaki_session_$n.log
on() {{ echo "[I] StreamConnection successfully received streaminfo" >> $L; sleep 1.5; }}
case $n in
1) on; echo '[I] Remote disconnected from StreamConnection with reason "heartbeat failure"' >> $L; echo "[I] Session has quit" >> $L;;
2) echo "[E] Session request connect failed eventually." >> $L; echo "[I] Session has quit" >> $L;;
*) on; echo "[I] StreamConnection was requested to stop" >> $L; echo "[I] Session has quit" >> $L;;
esac
"#, d.display())).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        save(&d, &Paired { host: "127.0.0.1".into(), nickname: "PS5".into(), regist_key_hex: "ab".into(), morning: "m".into(), ..Default::default() });
        let told = Arc::new(Mutex::new(Vec::new()));
        let t2 = told.clone();
        assert_eq!(start(&d, 720, 30, false, || true, move |x| t2.lock().unwrap().push(x)).unwrap(), "127.0.0.1");
        let runs = || std::fs::read_to_string(d.join("n")).unwrap_or_default().trim().to_string();
        let until = Instant::now() + Duration::from_secs(40);
        while runs() != "3" && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(200));
        }
        std::thread::sleep(Duration::from_secs(6)); // (closed by the player: a fourth would have come)
        assert_eq!(runs(), "3");
        assert_eq!(*told.lock().unwrap(), [Again::Trying(1, 6), Again::Trying(2, 6), Again::Back]);
        // the source changed while it waits: told so, nothing opened
        let _ = std::fs::remove_file(d.join("n"));
        let (on, told) = (Arc::new(std::sync::atomic::AtomicBool::new(true)), Arc::new(Mutex::new(Vec::new())));
        let (o2, t2) = (on.clone(), told.clone());
        start(&d, 720, 30, false, move || o2.load(std::sync::atomic::Ordering::SeqCst), move |x| t2.lock().unwrap().push(x)).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while told.lock().unwrap().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        on.store(false, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(4));
        assert_eq!((runs().as_str(), told.lock().unwrap().clone()), ("1", vec![Again::Trying(1, 6), Again::Stopped]));
        unsafe { std::env::remove_var("APPDATA") };
        let _ = std::fs::remove_dir_all(&d);
    }

    /// gamefa-chiaki reads options only before its command: the command is after every option
    #[test]
    fn options_before_the_command() {
        let r: Vec<String> = regist_args("192.168.1.5", "AAAAAAAAAAA=", "12345678", Path::new("out.json")).iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(r.last().map(String::as_str), Some("regist"));
        assert!(r.windows(2).any(|w| w[0] == "--pin" && w[1] == "12345678"));
        assert_eq!(wakeup_args("h", "k").last().map(String::as_str), Some("wakeup"));
        let p = Paired { host: "192.168.1.5".into(), nickname: "My PS5".into(), regist_key_hex: "ab".into(), morning: "m".into(), ..Default::default() };
        let s = stream_args(&p, 720, 30, "--zoom");
        assert_eq!(s[s.len() - 4], "--zoom");
        assert_eq!(&s[s.len() - 3..], ["stream", "My PS5", "192.168.1.5"]);
        assert!(s.windows(2).any(|w| w[0] == "--resolution" && w[1] == "720"));
        // (F256: the shape of the screen decides: 16:9 filled, 16:10 its shape taken, 21:9 fitted; 3:2 as before)
        let shape = [(1920, 1080), (2560, 1440), (1366, 768), (2880, 1800), (1440, 900), (1920, 1200), (1512, 982), (3440, 1440), (2160, 1440), (0, 0)].map(fill_for);
        assert_eq!(shape, ["--zoom", "--zoom", "--zoom", "--stretch", "--stretch", "--stretch", "--stretch", "--fullscreen", "--zoom", "--zoom"]);
        // (0.1.61: a normal window, no empty argument)
        let s = stream_args(&p, 720, 30, fill_option(false));
        assert!(!s.iter().any(|a| a.is_empty() || a == "--zoom" || a == "--fullscreen"));
        assert_eq!(s[s.len() - 4], "--exit-app-on-stream-exit");
    }
}

/// Gamefa Test 0.2.12 (owner 2026-12-06: "three buttons: separate full screen (best), full screen inside the app, a small
/// separate window"): the PS5 the app linked (its keys, VI Translator's ps5.json) as gamefa-chiaki wants them - the
/// registration key in hex, the Remote Play key ("morning") in base64 - so no pairing again for the separate window.
pub fn paired_from_app() -> Option<Paired> {
    use base64::Engine as _;
    let s = crate::ps5::saved();
    let c = s.console?;
    let rk = base64::engine::general_purpose::STANDARD.decode(&c.regist_key).ok()?;
    let mac = base64::engine::general_purpose::STANDARD.decode(&c.mac).unwrap_or_default();
    Some(Paired {
        host: c.host.clone(),
        nickname: c.nickname.clone(),
        mac: mac.iter().map(|b| format!("{b:02x}")).collect(),
        online_id: s.account_name.clone(),
        regist_key_hex: rk.iter().map(|b| format!("{b:02x}")).collect(),
        morning: c.rp_key.clone(),
        account: s.account_id.clone(),
    })
}

/// The separate window («شروع» of 0.1.x) with the app's own linked PS5: its keys written where [start] reads them.
pub fn start_from_app(data: &Path, resolution: u32, fps: u32, full: bool, still: impl Fn() -> bool + Send + 'static, say: impl Fn(Again) + Send + 'static) -> Result<String, String> {
    let p = paired_from_app().ok_or_else(|| "اول PS5 را با Pair Device وصل کنید.".to_string())?;
    save(data, &p);
    start(data, resolution, fps, full, still, say)
}
