//! 0.1.71 (owner 2026-12-05, F120: "a user installed it, double-clicks it, nothing comes up"): the app closed
//! without a word when it could not start (no WebView2 on that Windows, or a failure before the window). Now it
//! says why, in Persian, and keeps what happened in a file beside its data for «پیام به پشتیبانی».

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// Set once the window's page is up (its first question to the app, `get_config`).
static SHOWN: AtomicBool = AtomicBool::new(false);
/// This start's "safe" ways (see `begin`), kept for the next ones when they were what worked.
static SAFE: AtomicBool = AtomicBool::new(false);
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// 0.2.16 (owner 2026-12-11: "some install it on Windows, click it, no message, it does not run; we must see the error"):
/// besides a panic, a failure inside Windows' or a driver's own code (no panic, nothing shown) and a window that never
/// comes up are written down, told in Persian and sent to support by themselves.
const STATE: &str = "start-state.txt";
const ERROR: &str = "start-error.txt";

#[cfg(windows)]
fn say(text: &str, ask: bool) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONERROR, MB_OK, MB_RTLREADING, MB_RIGHT, MB_YESNO};
    let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (t, c) = (w(text), w("Gamefa"));
    let flags = MB_ICONERROR | MB_RTLREADING | MB_RIGHT | if ask { MB_YESNO } else { MB_OK };
    unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), flags) == IDYES }
}

#[cfg(not(windows))]
fn say(_text: &str, _ask: bool) -> bool {
    false
}

#[cfg(windows)]
fn open(url: &str) {
    let _ = std::process::Command::new("explorer").arg(url).spawn();
}

#[cfg(not(windows))]
fn open(_url: &str) {}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What happened, in start-error.txt: the first line names it (gtr counts the same one together by it).
fn write_error(what: &str) {
    let Some(dir) = DIR.get() else { return };
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(ERROR), format!("{what}\n{} v{} shown={} safe={}\n", now(), crate::GAMEFA_VERSION.trim(), SHOWN.load(Ordering::SeqCst), SAFE.load(Ordering::SeqCst)));
}

fn write_state(text: &str) {
    if let Some(dir) = DIR.get() {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(STATE), text);
    }
}

/// start-state.txt: (what: starting / shown / closed, when, fails in a row, safe, version)
fn read_state() -> (String, u64, u32, bool, String) {
    let t = DIR.get().and_then(|d| std::fs::read_to_string(d.join(STATE)).ok()).unwrap_or_default();
    let mut w = t.split_whitespace();
    let what = w.next().unwrap_or("").to_string();
    let at = w.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let fails = w.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let safe = w.next() == Some("1");
    (what, at, fails, safe, w.next().unwrap_or("").to_string())
}

fn line(what: &str, fails: u32, safe: bool) -> String {
    format!("{what} {} {fails} {} {}", now(), u8::from(safe), crate::GAMEFA_VERSION.trim())
}

/// A start that did not come up twice in a row is tried the safe way: WebView2 without the graphics card and with a
/// fresh folder of its own (a broken driver or a damaged folder leaves an empty window, or none). What worked stays for
/// this version. A start still on its way (clicked twice) is no failure.
fn begin() {
    let (what, at, mut fails, was_safe, version) = read_state();
    if what == "starting" && now().saturating_sub(at) > 30 {
        fails += 1;
    }
    let safe = fails >= 2 || (was_safe && what != "starting" && version == crate::GAMEFA_VERSION.trim());
    if safe {
        SAFE.store(true, Ordering::SeqCst);
        // (before any other thread: the environment is this process's own)
        unsafe {
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--disable-gpu");
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", PathBuf::from(local).join(crate::IDENTIFIER).join("EBWebView-safe"));
            }
        }
    }
    write_state(&line("starting", fails, safe));
}

/// The page is up: this start went well.
pub fn shown() {
    if !SHOWN.swap(true, Ordering::SeqCst) {
        write_state(&line("shown", 0, SAFE.load(Ordering::SeqCst)));
    }
}

/// Closed by the player (also before the page was up: no failure).
pub fn closed() {
    let (_, _, _, safe, _) = read_state();
    write_state(&line("closed", 0, safe));
}

/// One more start that failed, for `begin`.
fn failed() {
    let (_, _, fails, _, _) = read_state();
    write_state(&line("failed", fails + 1, SAFE.load(Ordering::SeqCst)));
}

/// With the window made: a page that is still not up a minute and a half later is told, and the next start counts it.
pub fn watch() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(90));
        if !SHOWN.load(Ordering::SeqCst) {
            write_error("StartError: the window's page did not come up in 90 s");
            failed();
            hand_over(true);
        }
    });
}

/// Another copy of the program sends the report and says it (this one may be too broken to).
fn hand_over(tell: bool) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(if tell { "--start-failed" } else { "--crashed" }).spawn();
    }
}

#[cfg(windows)]
mod native {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[repr(C)]
    struct Record {
        code: u32,
        flags: u32,
        next: *const Record,
        address: *const c_void,
    }
    #[repr(C)]
    struct Pointers {
        record: *const Record,
        context: *const c_void,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetUnhandledExceptionFilter(f: Option<unsafe extern "system" fn(*const Pointers) -> i32>) -> *const c_void;
        fn GetModuleHandleExW(flags: u32, at: *const c_void, module: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(module: *mut c_void, out: *mut u16, n: u32) -> u32;
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
    }

    /// The file a place in memory belongs to, and how far in it.
    fn place(at: *const c_void) -> String {
        unsafe {
            let mut m: *mut c_void = std::ptr::null_mut();
            // (FROM_ADDRESS | UNCHANGED_REFCOUNT)
            if GetModuleHandleExW(4 | 2, at, &mut m) == 0 || m.is_null() {
                return "no module".into();
            }
            let mut buf = [0u16; 512];
            let n = GetModuleFileNameW(m, buf.as_mut_ptr(), buf.len() as u32) as usize;
            let full = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
            let name = full.rsplit(['\\', '/']).next().unwrap_or("").to_string();
            format!("{name}\nat {full} + {:#x}", at as usize - m as usize)
        }
    }

    unsafe extern "system" fn on_crash(p: *const Pointers) -> i32 {
        static ONCE: AtomicBool = AtomicBool::new(false);
        if !ONCE.swap(true, Ordering::SeqCst) && !p.is_null() {
            let (code, at) = unsafe { ((*(*p).record).code, (*(*p).record).address) };
            let why = match code {
                0xC000_0005 => "access violation",
                0xC000_001D => "a processor instruction this PC does not have",
                0xC000_00FD => "stack overflow",
                0xC000_0409 => "stopped by a library (fast fail)",
                0xC06D_007E => "a Windows library is missing",
                0xC06D_007F => "a Windows library is too old",
                _ => "stopped",
            };
            super::write_error(&format!("NativeError: {why} (code {code:x}) in {}", place(at)));
            let early = !super::SHOWN.load(Ordering::SeqCst);
            if early {
                super::failed();
            }
            super::hand_over(early);
        }
        // (Windows goes on as it would: the failure is in its own event log too)
        0
    }

    pub fn install() {
        unsafe {
            SetUnhandledExceptionFilter(Some(on_crash));
        }
    }

    pub fn has_library(name: &str) -> bool {
        let w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { !LoadLibraryW(w.as_ptr()).is_null() }
    }
}

/// Windows' own media libraries (Media Foundation): not on the "N" editions until Microsoft's free Media Feature Pack is
/// added. They are loaded when first used (build.rs, /DELAYLOAD), so the app opens without them.
#[cfg(windows)]
pub fn has_media() -> bool {
    static HAS: OnceLock<bool> = OnceLock::new();
    *HAS.get_or_init(|| ["mfplat.dll", "mf.dll", "mfreadwrite.dll"].iter().all(|n| native::has_library(n)))
}

/// What support needs to know of this PC.
fn about_pc() -> String {
    let mut s = format!("{}: {}\nWebView: {}\n", crate::gamefa::os_name(), crate::sysinfo_line(), tauri::webview_version().unwrap_or_else(|e| format!("none ({e})")));
    #[cfg(target_arch = "x86_64")]
    {
        s.push_str(&format!(
            "CPU: sse4.2={} avx={} avx2={} cores={}\n",
            std::is_x86_feature_detected!("sse4.2"),
            std::is_x86_feature_detected!("avx"),
            std::is_x86_feature_detected!("avx2"),
            std::thread::available_parallelism().map_or(0, |n| n.get())
        ));
    }
    let own = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
    let system = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32"));
    for name in ["msvcp140.dll", "vcruntime140.dll", "DirectML.dll", "d3d12.dll", "mfplat.dll", "vulkan-1.dll"] {
        for (w, dir) in [("app", &own), ("system", &system)] {
            if let Some(m) = dir.as_ref().and_then(|d| std::fs::metadata(d.join(name)).ok()) {
                s.push_str(&format!("{name} ({w}): {} bytes\n", m.len()));
            }
        }
    }
    s
}

/// The report, as the phone's (gtr /report, kind crash): counted on the stats page and told on Telegram.
fn send_report(what: &str) -> bool {
    if std::env::var_os("GAMEFA_NO_REPORT").is_some() {
        return false;
    }
    let Some(dir) = DIR.get() else { return false };
    let panics = std::fs::read(dir.join("panics.log")).map(|b| crate::gamefa::tail_of(&String::from_utf8_lossy(&b), 12_000)).unwrap_or_default();
    let text = format!("{what}\n{}\n== panics.log\n{panics}", about_pc());
    // (the member's key says whose it is; without one it goes all the same)
    let key = std::panic::catch_unwind(|| crate::Config::load(&crate::config_path()).libre_key).unwrap_or_default();
    let body = serde_json::json!({ "key": key, "kind": "crash", "v": crate::GAMEFA_VERSION.trim(), "device": format!("{} {}", crate::gamefa::os_name(), std::env::consts::ARCH), "platform": "pc", "text": text });
    let Ok(client) = reqwest::blocking::Client::builder().timeout(Duration::from_secs(20)).build() else { return false };
    ["https://app.diginoy.com/report", "https://app2.gamefa.net/report", "https://app.gamefa.com/report"].iter().any(|u| client.post(*u).json(&body).send().is_ok_and(|r| r.status().is_success()))
}

/// The words for the player: what it was, what to do, in both languages.
fn tell(what: &str) {
    let why = what.lines().take(2).collect::<Vec<_>>().join("\n");
    let file = DIR.get().map(|d| d.join(ERROR).display().to_string()).unwrap_or_default();
    say(
        &format!(
            "گیمفا باز نشد. گزارش خطا برای پشتیبانی گیمفا فرستاده می‌شود.\n\n{}\n\nراه حل، به ترتیب:\n۱. گیمفا را یک بار دیگر باز کنید؛ اگر دو بار باز نشود، خودش با «حالت امن» (بدون کارت گرافیک) امتحان می‌کند.\n۲. نسخهٔ تازه را از gamefa.net/app بگیرید و روی همین نسخه نصب کنید.\n۳. ویندوز و درایور کارت گرافیک را به‌روز کنید و ویندوز را ری‌استارت کنید.\n۴. اگر آنتی‌ویروس دارید، گیمفا را در فهرست استثنای آن بگذارید.\n۵. «Microsoft Edge WebView2» را دوباره نصب کنید: app.diginoy.com/dl/WebView2-x64.exe\nاگر باز هم نشد، از این پیام عکس بگیرید و برای پشتیبانی بفرستید.\n\nپرونده: {file}\n\n----------\nGamefa could not start. The error is sent to Gamefa's support.\n1. Open Gamefa once more; after two failed starts it tries a safe mode (without the graphics card).\n2. Install the newest version from gamefa.net/app over this one.\n3. Update Windows and the graphics driver, then restart.\n4. If you have an antivirus, add Gamefa to its exceptions.\n5. Install Microsoft Edge WebView2 again: app.diginoy.com/dl/WebView2-x64.exe",
            why.chars().take(400).collect::<String>(),
        ),
        false,
    );
}

/// Before anything else in main: a failure on the way up is written to start-error.txt, told in a box and reported.
pub fn guard(dir: PathBuf) {
    let _ = DIR.set(dir.clone());
    let arg = std::env::args().nth(1).unwrap_or_default();
    // (this copy only sends and says what stopped the one before)
    if arg == "--start-failed" || arg == "--crashed" {
        let what = std::fs::read_to_string(dir.join(ERROR)).unwrap_or_default();
        let send = {
            let what = what.clone();
            std::thread::spawn(move || send_report(&what))
        };
        if arg == "--start-failed" {
            tell(&what);
        }
        let _ = send.join();
        std::process::exit(0);
    }
    std::panic::set_hook(Box::new(move |info| {
        // (a thread's failure is written down by log_panics; only the main one's ends the program)
        if std::thread::current().name() != Some("main") {
            return;
        }
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let early = !SHOWN.load(Ordering::SeqCst);
        write_error(&format!("StartError: {}\nat {at}", msg.replace('\n', " ")));
        if early {
            failed();
        }
        hand_over(early);
    }));
    #[cfg(windows)]
    native::install();
    // (the command-line tools are no start of the window)
    if arg.starts_with("--") && arg != "--xbox" && arg != "--test-start-crash" {
        return;
    }
    begin();
    // (for the build's own check: what a failure in native code does)
    if arg == "--test-start-crash" {
        unsafe { std::ptr::null_mut::<u32>().write_volatile(1) };
    }
    // (the window is drawn by Microsoft Edge WebView2: on a Windows without it nothing can open)
    if tauri::webview_version().is_err() {
        if say(
            "گیمفا باز نمی‌شود چون «Microsoft Edge WebView2» (بخشی از ویندوز که صفحهٔ برنامه را نشان می‌دهد) روی این کامپیوتر نصب نیست.\n\nراه حل:\n۱. «Yes» را بزنید: نصب‌کنندهٔ اصلی مایکروسافت از سرور گیمفا دانلود می‌شود (حدود ۳۰۰ مگابایت، بدون نیاز به VPN).\n۲. فایل دانلودشده (WebView2-x64.exe) را باز کنید و صبر کنید تا نصب تمام شود.\n۳. دوباره گیمفا را باز کنید.\n\nگیمفا فقط روی ویندوز ۱۰ و ۱۱ (۶۴ بیتی) کار می‌کند.\n\n----------\nGamefa cannot open: Microsoft Edge WebView2 (the part of Windows that draws the app's pages) is not installed on this computer.\nFix:\n1. Press «Yes»: Microsoft's own installer downloads from Gamefa's server (about 300 MB, no VPN needed).\n2. Open the downloaded file (WebView2-x64.exe) and wait until it finishes.\n3. Open Gamefa again.\nGamefa works on Windows 10 and 11 (64-bit) only.",
            true,
        ) {
            open("https://play.gamefa.com/gtr/dl/WebView2-x64.exe");
        }
        std::process::exit(3);
    }
}
