//! Gamefa PC 0.1.61 (owner 2026-12-04: "the new maps and the old ones in the Windows app too"): the phone's map page
//! (ui/map, the same files as the Android app's assets/map) in a window of its own, served by the gfmap: protocol. Its
//! games' data (f/), tiles (t/) and pictures (i/) come from gtr's /map/ for this computer only (X-Gtr-Key, X-Gtr-Dev,
//! the device of gamefa_dev): kept on disk as they came (encrypted) and opened here with the map's key, in memory only.
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

static MAP_KEY: Mutex<Option<Vec<u8>>> = Mutex::new(None);

pub const WINDOW: &str = "gamefa-map";

fn page(name: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match name {
        "" | "index.html" => ("text/html; charset=utf-8", include_bytes!("../../ui/map/index.html")),
        "map.js" => ("application/javascript; charset=utf-8", include_bytes!("../../ui/map/map.js")),
        "map.css" => ("text/css; charset=utf-8", include_bytes!("../../ui/map/map.css")),
        "leaflet.js" => ("application/javascript; charset=utf-8", include_bytes!("../../ui/map/leaflet.js")),
        "leaflet.css" => ("text/css; charset=utf-8", include_bytes!("../../ui/map/leaflet.css")),
        "fonts/BYekan.ttf" => ("font/ttf", include_bytes!("../../ui/map/fonts/BYekan.ttf")),
        _ => return None,
    })
}

fn http() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(format!("gamefa-pc/{}", crate::GAMEFA_VERSION.trim()))
        .build()
        .expect("http client")
}

fn ok_path(p: &str) -> bool {
    let b = p.as_bytes();
    p.len() <= 64
        && matches!(b.first(), Some(b't' | b'f' | b'i'))
        && b.get(1) == Some(&b'/')
        && !p.contains("..")
        && p.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'/' | b'.' | b'-'))
}

/// One gfmap: request: (status, content type, body).
pub fn answer(data: &Path, token: &str, path: &str) -> (u16, &'static str, Vec<u8>) {
    let p = path.trim_start_matches('/');
    if let Some((ct, b)) = page(p) {
        return (200, ct, b.to_vec());
    }
    if !ok_path(p) {
        return (404, "text/plain", Vec::new());
    }
    if token.is_empty() {
        return (403, "text/plain", Vec::new());
    }
    let ct = if p.starts_with("t/") || p.starts_with("i/") {
        "image/jpeg"
    } else if p.ends_with(".png") {
        "image/png"
    } else {
        "application/json"
    };
    let dir = data.join("map-cache");
    let cache = dir.join(format!("{p}.gfm"));
    let none = dir.join(format!("{p}.none"));
    // (a tile the server had not, the sea: not asked again for 3 days)
    if p.starts_with("t/") {
        if let Ok(t) = std::fs::metadata(&none).and_then(|m| m.modified()) {
            if SystemTime::now().duration_since(t).unwrap_or_default() < Duration::from_secs(3 * 24 * 3600) {
                return (404, "text/plain", Vec::new());
            }
            let _ = std::fs::remove_file(&none);
        }
    }
    let http = http();
    // (as the phone: a game's data fresh each time the map opens, the kept copy without the internet; tiles and
    // pictures from the disk once they are there)
    let mut body = if p.starts_with("f/") { fetch(&http, data, token, p, &cache, &none, true).1 } else { None };
    if body.is_none() {
        body = std::fs::read(&cache).ok();
    }
    let body = match body {
        Some(b) => b,
        None => match fetch(&http, data, token, p, &cache, &none, false) {
            (_, Some(b)) => b,
            (code, None) => return (code, "text/plain", Vec::new()),
        },
    };
    if let Some(plain) = open(&http, data, token, p, &body) {
        return (200, ct, plain);
    }
    // (kept from before and no longer opens - a new key: fetched again at once)
    let _ = std::fs::remove_file(&cache);
    *MAP_KEY.lock().unwrap() = None;
    match fetch(&http, data, token, p, &cache, &none, false) {
        (_, Some(b)) => match open(&http, data, token, p, &b) {
            Some(plain) => (200, ct, plain),
            None => (409, "text/plain", Vec::new()),
        },
        (code, None) => (code, "text/plain", Vec::new()),
    }
}

fn open(http: &reqwest::blocking::Client, data: &Path, token: &str, p: &str, body: &[u8]) -> Option<Vec<u8>> {
    let k = map_key(http, data, token)?;
    vi_translator_core::gamefa_dev::map_open(&k, p, body)
}

fn map_key(http: &reqwest::blocking::Client, data: &Path, token: &str) -> Option<Vec<u8>> {
    if let Some(k) = MAP_KEY.lock().unwrap().clone() {
        return Some(k);
    }
    let dev = vi_translator_core::gamefa_dev::dev_id(http, data, token)?;
    let r = http
        .post(format!("{}/map/key", vi_translator_core::gamefa_net::base()))
        .timeout(Duration::from_secs(20))
        .json(&serde_json::json!({ "key": token, "dev": dev }))
        .send()
        .ok()?;
    if r.status().as_u16() == 409 {
        vi_translator_core::gamefa_dev::forget(data);
        return None;
    }
    let j: serde_json::Value = r.json().ok()?;
    let k = vi_translator_core::gamefa_dev::unwrap(data, j["k"].as_str()?)?;
    *MAP_KEY.lock().unwrap() = Some(k.clone());
    Some(k)
}

/// One file from gtr's /map/, kept as it came: (HTTP code, the body or None). 0 = no answer.
fn fetch(http: &reqwest::blocking::Client, data: &Path, token: &str, p: &str, cache: &PathBuf, none: &PathBuf, quick: bool) -> (u16, Option<Vec<u8>>) {
    let Some(dev) = vi_translator_core::gamefa_dev::dev_id(http, data, token) else { return (409, None) };
    let r = http
        .get(format!("{}/map/{p}", vi_translator_core::gamefa_net::base()))
        .timeout(Duration::from_secs(if quick { 10 } else { 30 }))
        .header("X-Gtr-Key", token)
        .header("X-Gtr-Dev", dev)
        .send();
    let Ok(r) = r else { return (0, None) };
    let code = r.status().as_u16();
    if code == 404 && p.starts_with("t/") {
        if let Some(d) = none.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(none, b"");
    }
    if code == 409 {
        vi_translator_core::gamefa_dev::forget(data);
    }
    if code != 200 {
        return (code, None);
    }
    let Ok(b) = r.bytes() else { return (0, None) };
    if let Some(d) = cache.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = cache.with_extension("tmp");
    if std::fs::write(&tmp, &b).is_ok() {
        let _ = std::fs::rename(&tmp, cache);
    }
    (200, Some(b.to_vec()))
}

/// The map's window (one): shown again if it is open.
pub fn open_window(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
    if let Some(w) = app.get_webview_window(WINDOW) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    // (WebView2 serves a custom protocol as http://<name>.localhost/)
    #[cfg(windows)]
    let url = "http://gfmap.localhost/index.html";
    #[cfg(not(windows))]
    let url = "gfmap://localhost/index.html";
    let u = tauri::Url::parse(url).map_err(|e| e.to_string())?;
    WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::External(u))
        .title(format!("{} - نقشهٔ بازی‌ها", crate::APP_TITLE))
        .inner_size(1200.0, 820.0)
        .min_inner_size(600.0, 480.0)
        .center()
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}
