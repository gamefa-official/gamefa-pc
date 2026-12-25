//! gamefa (owner 2026-12-25): Gamefa's app put on a television from this computer, or opened in an LG TV's browser: every way
//! and its texts are in gamefa-tvinstall (core/tvinstall), the same for the phones; the window (ui/gamefa-tv.js) shows them.

use crate::{AppState, data_dir, main_only};
use gamefa_tvinstall as tvi;
use std::sync::Mutex;

/// the installation going on, or the last one (its log goes with a support message)
static JOB: Mutex<Option<tvi::Job>> = Mutex::new(None);

fn job<T>(f: impl FnOnce(&mut Option<tvi::Job>) -> T) -> T {
    f(&mut JOB.lock().unwrap_or_else(|e| e.into_inner()))
}

#[tauri::command]
pub fn gamefa_tv_ways(webview: tauri::Webview, state: tauri::State<AppState>) -> Result<String, String> {
    main_only(&webview)?;
    let port = state.cfg.lock().unwrap().lan_port;
    Ok(tvi::ways_json(port))
}

/// The TVs of this kind on the home network (a few seconds).
#[tauri::command]
pub async fn gamefa_tv_look(webview: tauri::Webview, kind: String) -> Result<String, String> {
    main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || tvi::find_json(&kind)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn gamefa_tv_start(webview: tauri::Webview, ask: serde_json::Value) -> Result<(), String> {
    main_only(&webview)?;
    let dir = data_dir().join("tvinstall");
    job(|j| {
        if let Some(j) = j {
            j.stop();
        }
        *j = Some(tvi::Job::start(&dir.to_string_lossy(), &ask.to_string()));
    });
    Ok(())
}

#[tauri::command]
pub fn gamefa_tv_state(webview: tauri::Webview) -> Result<Option<String>, String> {
    main_only(&webview)?;
    Ok(job(|j| j.as_ref().map(|j| j.state())))
}

#[tauri::command]
pub fn gamefa_tv_stop(webview: tauri::Webview) -> Result<(), String> {
    main_only(&webview)?;
    job(|j| if let Some(j) = j { j.stop() });
    Ok(())
}

/// Samsung's sign-in page in the default browser: only the address the installation itself asked for.
#[tauri::command]
pub fn gamefa_tv_page(webview: tauri::Webview) -> Result<(), String> {
    main_only(&webview)?;
    let url = field("open").as_str().unwrap_or_default().to_string();
    if url.starts_with("https://") || url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1") { crate::open_url(&url) } else { Err("no page".into()) }
}

fn field(name: &str) -> serde_json::Value {
    let s = job(|j| j.as_ref().map(|j| j.state())).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&s).map(|v| v[name].clone()).unwrap_or_default()
}

/// The last installation's steps and what the TV said (never a password or a key).
pub fn log() -> Vec<String> {
    field("log").as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}
