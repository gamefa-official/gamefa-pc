//! 0.1.71 (owner 2026-12-05, F120: "a user installed it, double-clicks it, nothing comes up"): the app closed
//! without a word when it could not start (no WebView2 on that Windows, or a failure before the window). Now it
//! says why, in Persian, and keeps what happened in a file beside its data for «پیام به پشتیبانی».

use std::sync::atomic::{AtomicBool, Ordering};

/// set once the main window is made: a later failure (a thread) is only written down, never a box
pub static STARTED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn say(text: &str, ask: bool) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONERROR, MB_OK, MB_RTLREADING, MB_RIGHT, MB_YESNO};
    let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (t, c) = (w(text), w("گیمفا"));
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

/// Before anything else in main: a failure on the way up is written to start-error.txt and told in a box.
pub fn guard(dir: std::path::PathBuf) {
    let file = dir.join("start-error.txt");
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let started = STARTED.load(Ordering::SeqCst);
        let _ = std::fs::create_dir_all(file.parent().unwrap_or(std::path::Path::new(".")));
        let _ = std::fs::write(&file, format!("{when} v{} started={started} {at}\n{msg}\n", crate::GAMEFA_VERSION.trim()));
        if !started {
            say(
                &format!(
                    "گیمفا باز نشد.\n\n{}\n\nیک بار ویندوز را ری‌استارت کنید و دوباره امتحان کنید. اگر باز هم نشد، این پیام را عکس بگیرید و برای پشتیبانی گیمفا (app.gamefa.com) بفرستید.\n\nپرونده: {}",
                    msg.chars().take(300).collect::<String>(),
                    file.display()
                ),
                false,
            );
        }
    }));
    // (the window is drawn by Microsoft Edge WebView2: on a Windows without it nothing can open)
    if tauri::webview_version().is_err() {
        if say(
            "برای باز شدن گیمفا، برنامهٔ «Microsoft Edge WebView2» باید روی ویندوز نصب باشد و روی این کامپیوتر نیست.\n\n«Yes» را بزنید تا صفحهٔ دانلود آن (از سایت مایکروسافت) باز شود؛ «Evergreen Bootstrapper» یا «x64 Standalone Installer» را نصب کنید و دوباره گیمفا را باز کنید.\n\nگیمفا فقط روی ویندوز ۱۰ و ۱۱ کار می‌کند.",
            true,
        ) {
            open("https://developer.microsoft.com/microsoft-edge/webview2/");
        }
        std::process::exit(3);
    }
}
