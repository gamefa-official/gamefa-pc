//! 0.1.71 (owner 2026-12-05, F120: "a user installed it, double-clicks it, nothing comes up"): the app closed
//! without a word when it could not start (no WebView2 on that Windows, or a failure before the window). Now it
//! says why, in Persian, and keeps what happened in a file beside its data for «پیام به پشتیبانی».

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// Set once the window's page is up (its first question to the app, `get_config`).
static SHOWN: AtomicBool = AtomicBool::new(false);
/// This start's way (see `next_way`).
static WAY: AtomicU8 = AtomicU8::new(0);
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// 0.2.16 (owner 2026-12-11: "some install it on Windows, click it, no message, it does not run; we must see the error"):
/// besides a panic, a failure inside Windows' or a driver's own code (no panic, nothing shown) and a window that never
/// comes up are written down, told in Persian and sent to support by themselves.
/// 0.2.61 (#1490, #1495, #1521, #1531, Windows 10: "the blue circle turns, then nothing"): two ways to end without a word were
/// left: a start that hangs while WebView2 makes the window (no window, and every next click waits for the same folder), and a
/// library that ends the program at once (a "fast fail" passes every handler). A second copy of the program now looks on from
/// outside (`look_on`): it writes down what happened, ends a start that hangs and opens the app again the safe way by itself.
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
    let _ = std::fs::write(dir.join(ERROR), format!("{what}\n{} v{} shown={} safe={}\n", now(), crate::GAMEFA_VERSION.trim(), SHOWN.load(Ordering::SeqCst), is_safe(WAY.load(Ordering::SeqCst))));
}

fn write_state(text: &str) {
    if let Some(dir) = DIR.get() {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(STATE), text);
    }
}

/// start-state.txt: (what: starting / shown / closed / failed, when, fails in a row, way, version, process)
fn read_state() -> (String, u64, u32, u8, String, u32) {
    let t = DIR.get().and_then(|d| std::fs::read_to_string(d.join(STATE)).ok()).unwrap_or_default();
    let mut w = t.split_whitespace();
    let what = w.next().unwrap_or("").to_string();
    let at = w.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let fails = w.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let way = w.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let version = w.next().unwrap_or("").to_string();
    (what, at, fails, way, version, w.next().and_then(|x| x.parse().ok()).unwrap_or(0))
}

fn line(what: &str, fails: u32, way: u8) -> String {
    format!("{what} {} {fails} {} {} {}", now(), way, crate::GAMEFA_VERSION.trim(), std::process::id())
}

/// What the start before this one was, when it never came to its window.
#[derive(Debug, PartialEq)]
enum Before {
    /// it came up, or was closed, or there was none
    Fine,
    /// still on its way (clicked twice)
    OnItsWay,
    /// it ended without a word
    Ended,
    /// it is there and will not come up: it holds the page's folder, so it goes first
    Hangs,
}

/// `alive`: its process is still there (None: a version that did not keep it, only the time says).
fn before(what: &str, age: u64, alive: Option<bool>) -> Before {
    match (what, alive) {
        ("starting", Some(false)) => Before::Ended,
        ("starting", Some(true)) if age > 60 => Before::Hangs,
        ("starting", None) if age > 30 => Before::Ended,
        ("starting", _) => Before::OnItsWay,
        _ => Before::Fine,
    }
}

/// The ways to start: 0 the normal one, 1 the safe one after a failure, 3 the normal one tried again after that, 2 the safe
/// one for good (the normal one failed twice). One slow or broken start (the computer switched off in the middle, a
/// virus scan) so costs one safe start, not the graphics card for the whole version. A new version tries the normal one again.
fn next_way(way: u8, same_version: bool, failed: bool, on_its_way: bool) -> u8 {
    match way {
        _ if on_its_way => way,
        0 if failed => 1,
        _ if failed => 2,
        1 => 3,
        2 if same_version => 2,
        2 => 3,
        _ => 0,
    }
}

fn is_safe(way: u8) -> bool {
    way == 1 || way == 2
}

/// A start after one that did not come up goes the safe way: WebView2 without the graphics card and with a fresh folder
/// of its own (a broken driver or a damaged folder leaves an empty window, or none). What stays: `next_way`.
fn begin() {
    let (what, at, mut fails, was, version, pid) = read_state();
    let last = before(&what, now().saturating_sub(at), (pid != 0).then(|| alive(pid)));
    match last {
        Before::Ended => fails += 1,
        Before::Hangs => {
            end(pid);
            fails += 1;
        }
        _ => {}
    }
    let failed = what == "failed" || matches!(last, Before::Ended | Before::Hangs);
    let way = next_way(was, version == crate::GAMEFA_VERSION.trim(), failed, last == Before::OnItsWay);
    WAY.store(way, Ordering::SeqCst);
    if is_safe(way) {
        // (before any other thread: the environment is this process's own)
        unsafe {
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--disable-gpu");
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", PathBuf::from(local).join(crate::IDENTIFIER).join("EBWebView-safe"));
            }
        }
    }
    write_state(&line("starting", fails, way));
}

/// The page is up: this start went well.
pub fn shown() {
    if !SHOWN.swap(true, Ordering::SeqCst) {
        write_state(&line("shown", 0, WAY.load(Ordering::SeqCst)));
    }
}

/// Closed by the player (also before the page was up: no failure).
pub fn closed() {
    let (_, _, _, way, _, _) = read_state();
    write_state(&line("closed", 0, way));
}

/// One more start that failed, for `begin`.
fn failed() {
    let (_, _, fails, _, _, _) = read_state();
    write_state(&line("failed", fails + 1, WAY.load(Ordering::SeqCst)));
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    native::is_gamefa(pid)
}

#[cfg(not(windows))]
fn alive(_pid: u32) -> bool {
    false
}

/// Ends a start that hangs, with the WebView2 processes it began.
#[cfg(windows)]
fn end(pid: u32) {
    use std::os::windows::process::CommandExt;
    if native::is_gamefa(pid) {
        let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000).status();
    }
}

#[cfg(not(windows))]
fn end(_pid: u32) {}

/// From outside (a second copy of the program): until the page of `pid` is up. A start that ends before it, or hangs, is
/// written down and handed to `after_failure`.
#[cfg(windows)]
fn look_on(pid: u32) {
    let Some(process) = native::Watched::open(pid) else { return };
    let since = std::time::Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(700));
        let ended = process.ended();
        if ended.is_some() {
            // (its own last words, a panic's or a native failure's, are written first)
            std::thread::sleep(Duration::from_millis(1500));
        }
        let (what, _, fails, way, _, of) = read_state();
        // (up, closed, told already, or another start's turn)
        if what != "starting" || of != pid {
            return;
        }
        let why = match ended {
            // (3: no WebView2, told; 0: a normal end)
            Some(0 | 3) => return,
            Some(code) => format!("StartError: the program ended before its window (code {code:x})"),
            None if since.elapsed() > Duration::from_secs(120) => {
                end(pid);
                "StartError: the window did not come up in 120 s (it hung)".to_string()
            }
            None => continue,
        };
        WAY.store(way, Ordering::SeqCst);
        write_error(&why);
        write_state(&line("failed", fails + 1, way));
        after_failure();
        return;
    }
}

/// The report goes to support; the first time the app opens again by itself, the safe way; when that did not help either,
/// the player is told what to do.
fn after_failure() {
    let what = DIR.get().and_then(|d| std::fs::read_to_string(d.join(ERROR)).ok()).unwrap_or_default();
    let (_, _, fails, _, _, _) = read_state();
    let send = {
        let what = what.clone();
        std::thread::spawn(move || send_report(&what))
    };
    if fails < 2 {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
    } else {
        tell(&what);
    }
    let _ = send.join();
}

/// With the window made: a page that is still not up a minute and a half later is told, and the next start counts it.
/// (Windows: `look_on` sees it from outside.)
pub fn watch() {
    if cfg!(windows) {
        return;
    }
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
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
        fn GetExitCodeProcess(h: *mut c_void, code: *mut u32) -> i32;
        fn QueryFullProcessImageNameW(h: *mut c_void, flags: u32, out: *mut u16, n: *mut u32) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }

    /// Another process, kept in sight.
    pub struct Watched(*mut c_void);

    impl Watched {
        pub fn open(pid: u32) -> Option<Self> {
            // (SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION)
            let h = unsafe { OpenProcess(0x0010_0000 | 0x1000, 0, pid) };
            (!h.is_null()).then_some(Watched(h))
        }

        /// its exit code, once it has ended
        pub fn ended(&self) -> Option<u32> {
            unsafe {
                if WaitForSingleObject(self.0, 0) != 0 {
                    return None;
                }
                let mut code = 0;
                GetExitCodeProcess(self.0, &mut code);
                Some(code)
            }
        }

        fn file(&self) -> String {
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            if unsafe { QueryFullProcessImageNameW(self.0, 0, buf.as_mut_ptr(), &mut n) } == 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..n as usize])
        }
    }

    impl Drop for Watched {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// This program's own process, still running (a number is given again to another program later).
    pub fn is_gamefa(pid: u32) -> bool {
        let own = std::env::current_exe().map(|e| e.display().to_string().to_lowercase()).unwrap_or_default();
        pid != std::process::id() && Watched::open(pid).is_some_and(|p| p.ended().is_none() && p.file().to_lowercase() == own)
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
    ["https://app.diginoy.com/report", "https://app2.gamefa.net/report", "https://app.gamefa.info/report", "https://app.gamefa.com/report"].iter().any(|u| client.post(*u).json(&body).send().is_ok_and(|r| r.status().is_success()))
}

/// The words for the player: what it was, what to do, in both languages.
fn tell(what: &str) {
    let why = what.lines().take(2).collect::<Vec<_>>().join("\n");
    let file = DIR.get().map(|d| d.join(ERROR).display().to_string()).unwrap_or_default();
    say(
        &format!(
            "گیمفا باز نشد. گزارش خطا برای پشتیبانی گیمفا فرستاده می‌شود.\n\n{}\n\nراه حل، به ترتیب:\n۱. ویندوز را ری‌استارت کنید و گیمفا را دوباره باز کنید (گیمفا خودش «حالت امن»، بدون کارت گرافیک، را هم امتحان کرده است).\n۲. نسخهٔ تازه را از gamefa.net/app بگیرید و روی همین نسخه نصب کنید.\n۳. ویندوز و درایور کارت گرافیک را به‌روز کنید.\n۴. اگر آنتی‌ویروس دارید، گیمفا را در فهرست استثنای آن بگذارید.\n۵. «Microsoft Edge WebView2» را دوباره نصب کنید: app.diginoy.com/dl/WebView2-x64.exe\nاگر باز هم نشد، از این پیام عکس بگیرید و برای پشتیبانی بفرستید.\n\nپرونده: {file}\n\n----------\nGamefa could not start. The error is sent to Gamefa's support.\n1. Restart Windows and open Gamefa again (it has already tried its safe mode, without the graphics card).\n2. Install the newest version from gamefa.net/app over this one.\n3. Update Windows and the graphics driver.\n4. If you have an antivirus, add Gamefa to its exceptions.\n5. Install Microsoft Edge WebView2 again: app.diginoy.com/dl/WebView2-x64.exe",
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
    if arg == "--start-failed" {
        after_failure();
        std::process::exit(0);
    }
    if arg == "--crashed" {
        send_report(&std::fs::read_to_string(dir.join(ERROR)).unwrap_or_default());
        std::process::exit(0);
    }
    #[cfg(windows)]
    if arg == "--start-watch" {
        if let Some(pid) = std::env::args().nth(2).and_then(|p| p.parse().ok()) {
            look_on(pid);
        }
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
    if arg.starts_with("--") && arg != "--xbox" && !arg.starts_with("--test-start-") {
        return;
    }
    begin();
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(["--start-watch", &std::process::id().to_string()]).spawn();
    }
    // (for the build's own check: a library that ends the program at once, a start that hangs)
    if arg == "--test-start-abort" {
        std::process::abort();
    }
    if arg == "--test-start-hang" {
        std::thread::sleep(Duration::from_secs(600));
    }
    // (and what a failure in native code does)
    if arg == "--test-start-crash" {
        unsafe { std::ptr::null_mut::<u32>().write_volatile(1) };
    }
    // (the window is drawn by Microsoft Edge WebView2: on a Windows without it nothing can open)
    if tauri::webview_version().is_err() {
        if say(
            "گیمفا باز نمی‌شود چون «Microsoft Edge WebView2» (بخشی از ویندوز که صفحهٔ برنامه را نشان می‌دهد) روی این کامپیوتر نصب نیست.\n\nراه حل:\n۱. «Yes» را بزنید: نصب‌کنندهٔ اصلی مایکروسافت از سرور گیمفا دانلود می‌شود (حدود ۳۰۰ مگابایت، بدون نیاز به VPN).\n۲. فایل دانلودشده (WebView2-x64.exe) را باز کنید و صبر کنید تا نصب تمام شود.\n۳. دوباره گیمفا را باز کنید.\n\nگیمفا فقط روی ویندوز ۱۰ و ۱۱ (۶۴ بیتی) کار می‌کند.\n\n----------\nGamefa cannot open: Microsoft Edge WebView2 (the part of Windows that draws the app's pages) is not installed on this computer.\nFix:\n1. Press «Yes»: Microsoft's own installer downloads from Gamefa's server (about 300 MB, no VPN needed).\n2. Open the downloaded file (WebView2-x64.exe) and wait until it finishes.\n3. Open Gamefa again.\nGamefa works on Windows 10 and 11 (64-bit) only.",
            true,
        ) {
            open("https://dl.gamefa.net/WebView2-x64.exe");
        }
        std::process::exit(3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_ended_or_hangs_is_seen() {
        // closed at once by a library, and clicked again after three seconds: counted (it was not, before 0.2.61)
        assert_eq!(before("starting", 3, Some(false)), Before::Ended);
        assert_eq!(before("starting", 70, Some(true)), Before::Hangs);
        // (a slow computer still opening it)
        assert_eq!(before("starting", 50, Some(true)), Before::OnItsWay);
        // clicked twice
        assert_eq!(before("starting", 5, Some(true)), Before::OnItsWay);
        // a file of a version before this
        assert_eq!(before("starting", 60, None), Before::Ended);
        assert_eq!(before("starting", 5, None), Before::OnItsWay);
        for w in ["shown", "closed", "failed", ""] {
            assert_eq!(before(w, 1000, Some(false)), Before::Fine);
        }
    }

    #[test]
    fn one_bad_start_costs_one_safe_start() {
        // a failure, the safe way, the normal one again: it works, and stays
        assert_eq!(next_way(0, true, true, false), 1);
        assert_eq!(next_way(1, true, false, false), 3);
        assert_eq!(next_way(3, true, false, false), 0);
        assert_eq!(next_way(0, true, false, false), 0);
        // it fails again: the safe way for good, until a new version, which goes back to it at the first failure
        assert_eq!(next_way(3, true, true, false), 2);
        assert_eq!(next_way(2, true, false, false), 2);
        assert_eq!(next_way(2, false, false, false), 3);
        // the safe one failed too
        assert_eq!(next_way(1, true, true, false), 2);
        // clicked twice: the same way (and the same folder) as the one still coming
        for w in 0..4 {
            assert_eq!(next_way(w, true, false, true), w);
        }
        assert!(is_safe(1) && is_safe(2) && !is_safe(0) && !is_safe(3));
    }
}
