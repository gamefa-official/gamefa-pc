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
        "cheats.js" => ("application/javascript; charset=utf-8", include_bytes!("../../ui/map/cheats.js")),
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

/// One gfmap: request: (status, content type, body). [path] may carry its query (dl/...).
pub fn answer(data: &Path, token: &str, path: &str) -> (u16, &'static str, Vec<u8>) {
    let full = path.trim_start_matches('/');
    let (p, query) = full.split_once('?').unwrap_or((full, ""));
    if let Some(rest) = p.strip_prefix("dl/") {
        return dl(data, token, rest, query);
    }
    // 0.1.70 (N3, owner 2026-12-05: "ticks and trophies kept on the server: deleting the app loses nothing"): the map's
    // «پیدا کردم» and the trophies/achievements got, through gtr's /map/done with the member's key
    if p == "done" {
        if token.is_empty() {
            return (403, "application/json", Vec::new());
        }
        if query.contains("key=") {
            return (400, "application/json", Vec::new());
        }
        let key: String = token.bytes().map(|c| if c.is_ascii_alphanumeric() || c == b'_' || c == b'-' { (c as char).to_string() } else { format!("%{c:02X}") }).collect();
        let url = format!("{}/map/done?key={key}&{query}", vi_translator_core::gamefa_net::base());
        return match http().get(url).timeout(Duration::from_secs(12)).send() {
            Ok(r) => {
                let code = r.status().as_u16();
                (code, "application/json", r.bytes().map(|b| b.to_vec()).unwrap_or_default())
            }
            Err(_) => (503, "application/json", Vec::new()),
        };
    }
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
    // (0.2.62, F222: tiles repaired on the server - black round some maps - stayed as they were where they had been seen: one
    // kept from before its map's repair comes again when it is looked at, the kept one without internet)
    let game = p.split('/').nth(1).unwrap_or("").to_string();
    let tv = dir.join(format!("{game}.tv"));
    let old = p.starts_with("t/") && stale(std::fs::metadata(&cache).and_then(|m| m.modified()).ok(), std::fs::read_to_string(&tv).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0));
    let mut body = if p.starts_with("f/") || old { fetch(&http, data, token, p, &cache, &none, true).1 } else { None };
    let fresh = body.is_some();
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
        if fresh && p.starts_with("f/") && p.ends_with("/data.json") {
            let _ = std::fs::write(&tv, repaired_at(&plain).to_string());
        }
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

/// when this map's tiles were last repaired on the server (view.tv of its data.json, seconds); 0 = never
fn repaired_at(plain: &[u8]) -> u64 {
    let head = String::from_utf8_lossy(&plain[..plain.len().min(4000)]).to_string();
    head.split("\"tv\":").nth(1).map(|t| t.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect::<String>()).and_then(|t| t.parse().ok()).unwrap_or(0)
}

/// a tile kept from before its map's repair
fn stale(kept: Option<SystemTime>, repaired: u64) -> bool {
    repaired > 0 && kept.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).is_some_and(|d| d.as_secs() < repaired)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F222: a tile kept from before its map was repaired is asked again; the others never
    #[test]
    fn repaired_tiles_come_again() {
        assert_eq!(repaired_at("{\"game\":\"w3mists\",\"view\":{\"lat\":83.9,\"bg\":\"#868a82\",\"tv\":1798106400}}".as_bytes()), 1798106400);
        assert_eq!(repaired_at(b"{\"game\":\"gta6\",\"view\":{\"lat\":1}}"), 0);
        let at = |s| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        assert!(stale(at(1798106399), 1798106400));
        assert!(!stale(at(1798106401), 1798106400) && !stale(at(5), 0) && !stale(None, 1798106400));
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
    // (owner 2026-12-05: "«امروز بیش از حد از نقشه…» for no one"): 429 is only the server's tiles-a-second limit:
    // asked again a moment later, never shown
    for i in 1..=4u64 {
        if code != 429 {
            break;
        }
        std::thread::sleep(Duration::from_millis(600 * i));
        let again = http
            .get(format!("{}/map/{p}", vi_translator_core::gamefa_net::base()))
            .timeout(Duration::from_secs(if quick { 10 } else { 30 }))
            .header("X-Gtr-Key", token)
            .header("X-Gtr-Dev", vi_translator_core::gamefa_dev::dev_id(http, data, token).unwrap_or_default())
            .send();
        let Ok(a) = again else { return (0, None) };
        if a.status().as_u16() != 429 {
            return keep(a, p, cache, none, data);
        }
    }
    keep(r, p, cache, none, data)
}

fn keep(r: reqwest::blocking::Response, p: &str, cache: &PathBuf, none: &PathBuf, data: &Path) -> (u16, Option<Vec<u8>>) {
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

// ---- Gamefa PC 0.1.68 (owner 2026-12-05: "the whole map downloadable on the PC too, but no one able to copy it"): the
// map page's «دانلود همهٔ نقشه» through gfmap: dl/state|start|stop|drop. The tiles go where the map keeps the ones it
// saw (map-cache), as gtr sent them: sealed for this computer's own map key (gamefa_dev, its private key behind
// DPAPI), so a copy on another computer or account opens nothing. One download at a time.
struct Dl {
    game: String,
    running: bool,
    total: usize,
    error: String,
}
static DL: Mutex<Dl> = Mutex::new(Dl { game: String::new(), running: false, total: 0, error: String::new() });
static DL_GOT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DL_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn ok_game(g: &str) -> bool {
    (2..=12).contains(&g.len()) && g.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

fn dl_saved(data: &Path, g: &str) -> serde_json::Value {
    std::fs::read(data.join("map-cache").join(format!("dl-{g}.json")))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

fn dl_save(data: &Path, g: &str, got: usize, total: usize) {
    let d = data.join("map-cache");
    let _ = std::fs::create_dir_all(&d);
    let _ = std::fs::write(d.join(format!("dl-{g}.json")), serde_json::json!({ "got": got, "total": total, "done": got >= total }).to_string());
}

fn dl(data: &Path, token: &str, what: &str, query: &str) -> (u16, &'static str, Vec<u8>) {
    use std::sync::atomic::Ordering;
    let q: std::collections::HashMap<String, String> = tauri::Url::parse(&format!("http://x/?{query}"))
        .map(|u| u.query_pairs().into_owned().collect())
        .unwrap_or_default();
    let g = q.get("g").cloned().unwrap_or_default();
    let json = |v: serde_json::Value| (200u16, "application/json", v.to_string().into_bytes());
    match what {
        "state" => {
            if !ok_game(&g) {
                return (404, "text/plain", Vec::new());
            }
            let d = DL.lock().unwrap();
            let saved = dl_saved(data, &g);
            let mine = d.game == g;
            json(serde_json::json!({
                "running": mine && d.running,
                "got": if mine { DL_GOT.load(Ordering::Relaxed) as u64 } else { saved["got"].as_u64().unwrap_or(0) },
                "total": if mine { d.total as u64 } else { saved["total"].as_u64().unwrap_or(0) },
                "done": saved["done"].as_bool().unwrap_or(false),
                "error": if mine { d.error.clone() } else { String::new() },
                "free": -1,
            }))
        }
        "stop" => {
            DL_STOP.store(true, Ordering::Relaxed);
            json(serde_json::json!({ "ok": true }))
        }
        "drop" => {
            let busy = { let d = DL.lock().unwrap(); d.running && d.game == g };
            if !ok_game(&g) || busy {
                return (409, "text/plain", Vec::new());
            }
            let _ = std::fs::remove_dir_all(data.join("map-cache").join("t").join(&g));
            let _ = std::fs::remove_file(data.join("map-cache").join(format!("dl-{g}.json")));
            json(serde_json::json!({ "ok": true }))
        }
        "start" => {
            if !ok_game(&g) || token.is_empty() {
                return (403, "text/plain", Vec::new());
            }
            let zooms: Vec<[i64; 5]> = serde_json::from_str(q.get("z").map(String::as_str).unwrap_or("[]")).unwrap_or_default();
            let total: usize = q.get("n").and_then(|n| n.parse().ok()).unwrap_or(0);
            {
                let mut d = DL.lock().unwrap();
                if d.running {
                    return json(serde_json::json!({ "ok": false }));
                }
                d.running = true;
                d.game = g.clone();
                d.total = total;
                d.error.clear();
            }
            DL_STOP.store(false, Ordering::Relaxed);
            DL_GOT.store(0, Ordering::Relaxed);
            let (data, token) = (data.to_path_buf(), token.to_string());
            std::thread::spawn(move || {
                let dir = data.join("map-cache");
                let mut todo = Vec::new();
                for [z, x0, x1, y0, y1] in zooms {
                    if !(0..=20).contains(&z) || x1 - x0 > 4096 || y1 - y0 > 4096 {
                        continue;
                    }
                    for x in x0..=x1 {
                        for y in y0..=y1 {
                            let t = format!("t/{g}/{z}/{x}/{y}");
                            if dir.join(format!("{t}.gfm")).exists() || dir.join(format!("{t}.none")).exists() {
                                DL_GOT.fetch_add(1, Ordering::Relaxed);
                            } else {
                                todo.push(t);
                            }
                        }
                    }
                }
                let todo = std::sync::Arc::new(todo);
                let next = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let failed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let workers: Vec<_> = (0..4)
                    .map(|_| {
                        let (todo, next, failed, dir, data, token) = (todo.clone(), next.clone(), failed.clone(), dir.clone(), data.clone(), token.clone());
                        std::thread::spawn(move || {
                            let http = http();
                            loop {
                                if DL_STOP.load(Ordering::Relaxed) || failed.load(Ordering::Relaxed) >= 30 {
                                    break;
                                }
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                let Some(t) = todo.get(i) else { break };
                                let (cache, none) = (dir.join(format!("{t}.gfm")), dir.join(format!("{t}.none")));
                                match fetch(&http, &data, &token, t, &cache, &none, false).0 {
                                    200 | 404 => {
                                        DL_GOT.fetch_add(1, Ordering::Relaxed);
                                        failed.store(0, Ordering::Relaxed);
                                    }
                                    _ => {
                                        failed.fetch_add(1, Ordering::Relaxed);
                                        std::thread::sleep(Duration::from_secs(1));
                                    }
                                }
                            }
                        })
                    })
                    .collect();
                for w in workers {
                    let _ = w.join();
                }
                let got = DL_GOT.load(Ordering::Relaxed);
                dl_save(&data, &g, got, total);
                let mut d = DL.lock().unwrap();
                if failed.load(Ordering::Relaxed) >= 30 {
                    d.error = "دانلود قطع شد (اینترنت یا سرور). دوباره «ادامهٔ دانلود» را بزنید.".into();
                }
                d.running = false;
            });
            json(serde_json::json!({ "ok": true }))
        }
        _ => (404, "text/plain", Vec::new()),
    }
}
