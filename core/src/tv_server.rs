//! The TV side of the home-network server: what the VI Translator app on a TV (Android TV, LG
//! webOS, Samsung Tizen) loads from the "PC" it was connected to (tv.rs) — which may as well be a
//! phone running this core.
//!
//! - `/tv?t=<key>`: the TV page (web/tv.html, with web/common.js, fonts.css and the fonts, bundled here);
//!   a browser older than Chromium 68 (LG webOS 3 and 4) gets the same page made for it (web/legacy/,
//!   tools/legacy-tv-page), with `/legacy/common.js` and `/legacy/polyfills.js`;
//! - `/tv.json?t=<key>&h=<version>`: what the overlays show now (`live::overlay_state`), long-polled;
//! - `/tv/forget?t=<key>`: the TV disconnected itself;
//! - `POST /vit-tv/offer` (with `X-VIT`): a Samsung TV offering the code it shows (see tv.rs).
//!
//! The desktop app serves these on its own home-network page server through `route`; a phone runs
//! `TvServer`, which serves them and, while `lan_page` is on, the live page (lan_page.rs).

use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::config::Config;
use crate::lan_page::LivePage;
use crate::live::Live;
use crate::net::{Request, Slot, host_is_address, param, read_request, respond};

/// The page's files, bundled: (path, MIME type, bytes).
const ASSETS: &[(&str, &str, &[u8])] = &[
    ("tv.html", "text/html", include_bytes!("../web/tv.html")),
    ("common.js", "text/javascript", include_bytes!("../web/common.js")),
    ("fonts.css", "text/css", include_bytes!("../web/fonts.css")),
    // the TV page for old TV browsers (tools/legacy-tv-page)
    ("legacy/tv.html", "text/html", include_bytes!("../web/legacy/tv.html")),
    ("legacy/common.js", "text/javascript", include_bytes!("../web/legacy/common.js")),
    ("legacy/polyfills.js", "text/javascript", include_bytes!("../web/legacy/polyfills.js")),
    // the live page (lan_page.rs)
    ("live.html", "text/html", include_bytes!("../web/live.html")),
    ("snapshot.js", "text/javascript", include_bytes!("../web/snapshot.js")),
    ("i18n.js", "text/javascript", include_bytes!("../web/i18n.js")),
    // (Gamefa 2026-12-25: an LG TV's own browser, nothing installed)
    ("lg.html", "text/html; charset=utf-8", include_bytes!("../web/lg.html")),
    ("door.html", "text/html; charset=utf-8", include_bytes!("../web/door.html")),
    ("i18n/ar.js", "text/javascript", include_bytes!("../web/i18n/ar.js")),
    ("i18n/bn.js", "text/javascript", include_bytes!("../web/i18n/bn.js")),
    ("i18n/cs.js", "text/javascript", include_bytes!("../web/i18n/cs.js")),
    ("i18n/de.js", "text/javascript", include_bytes!("../web/i18n/de.js")),
    ("i18n/el.js", "text/javascript", include_bytes!("../web/i18n/el.js")),
    ("i18n/es-ES.js", "text/javascript", include_bytes!("../web/i18n/es-ES.js")),
    ("i18n/es-MX.js", "text/javascript", include_bytes!("../web/i18n/es-MX.js")),
    ("i18n/fa.js", "text/javascript", include_bytes!("../web/i18n/fa.js")),
    ("i18n/fil.js", "text/javascript", include_bytes!("../web/i18n/fil.js")),
    ("i18n/fr.js", "text/javascript", include_bytes!("../web/i18n/fr.js")),
    ("i18n/hi.js", "text/javascript", include_bytes!("../web/i18n/hi.js")),
    ("i18n/id.js", "text/javascript", include_bytes!("../web/i18n/id.js")),
    ("i18n/it.js", "text/javascript", include_bytes!("../web/i18n/it.js")),
    ("i18n/ja.js", "text/javascript", include_bytes!("../web/i18n/ja.js")),
    ("i18n/ko.js", "text/javascript", include_bytes!("../web/i18n/ko.js")),
    ("i18n/mr.js", "text/javascript", include_bytes!("../web/i18n/mr.js")),
    ("i18n/ms.js", "text/javascript", include_bytes!("../web/i18n/ms.js")),
    ("i18n/nl.js", "text/javascript", include_bytes!("../web/i18n/nl.js")),
    ("i18n/pl.js", "text/javascript", include_bytes!("../web/i18n/pl.js")),
    ("i18n/pt-BR.js", "text/javascript", include_bytes!("../web/i18n/pt-BR.js")),
    ("i18n/ro.js", "text/javascript", include_bytes!("../web/i18n/ro.js")),
    ("i18n/ru.js", "text/javascript", include_bytes!("../web/i18n/ru.js")),
    ("i18n/sw.js", "text/javascript", include_bytes!("../web/i18n/sw.js")),
    ("i18n/ta.js", "text/javascript", include_bytes!("../web/i18n/ta.js")),
    ("i18n/te.js", "text/javascript", include_bytes!("../web/i18n/te.js")),
    ("i18n/th.js", "text/javascript", include_bytes!("../web/i18n/th.js")),
    ("i18n/tr.js", "text/javascript", include_bytes!("../web/i18n/tr.js")),
    ("i18n/uk.js", "text/javascript", include_bytes!("../web/i18n/uk.js")),
    ("i18n/ur.js", "text/javascript", include_bytes!("../web/i18n/ur.js")),
    ("i18n/vi.js", "text/javascript", include_bytes!("../web/i18n/vi.js")),
    ("i18n/zh-Hans.js", "text/javascript", include_bytes!("../web/i18n/zh-Hans.js")),
    ("i18n/zh-Hant.js", "text/javascript", include_bytes!("../web/i18n/zh-Hant.js")),
    ("fonts/Cairo.ttf", "font/ttf", include_bytes!("../web/fonts/Cairo.ttf")),
    ("fonts/Changa.ttf", "font/ttf", include_bytes!("../web/fonts/Changa.ttf")),
    ("fonts/Lalezar-Regular.ttf", "font/ttf", include_bytes!("../web/fonts/Lalezar-Regular.ttf")),
    ("fonts/NotoSansArabic.ttf", "font/ttf", include_bytes!("../web/fonts/NotoSansArabic.ttf")),
    ("fonts/Tajawal-Bold.ttf", "font/ttf", include_bytes!("../web/fonts/Tajawal-Bold.ttf")),
    ("fonts/Tajawal-ExtraBold.ttf", "font/ttf", include_bytes!("../web/fonts/Tajawal-ExtraBold.ttf")),
    ("fonts/Tajawal-Regular.ttf", "font/ttf", include_bytes!("../web/fonts/Tajawal-Regular.ttf")),
    // (the phone's emojis, drawn sharp: common.js declares it — not a font for the translations)
    ("fonts/NotoColorEmoji-COLRv1.ttf", "font/ttf", include_bytes!("../web/fonts/NotoColorEmoji-COLRv1.ttf")),
    ("fonts/NotoColorEmoji-OFL.txt", "text/plain", include_bytes!("../web/fonts/NotoColorEmoji-OFL.txt")),
    ("fonts/Cairo-OFL.txt", "text/plain", include_bytes!("../web/fonts/Cairo-OFL.txt")),
    ("fonts/Changa-OFL.txt", "text/plain", include_bytes!("../web/fonts/Changa-OFL.txt")),
    ("fonts/Lalezar-OFL.txt", "text/plain", include_bytes!("../web/fonts/Lalezar-OFL.txt")),
    ("fonts/NotoSansArabic-OFL.txt", "text/plain", include_bytes!("../web/fonts/NotoSansArabic-OFL.txt")),
    ("fonts/Tajawal-OFL.txt", "text/plain", include_bytes!("../web/fonts/Tajawal-OFL.txt")),
];

/// A bundled file of the TV page: its MIME type and bytes.
pub fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    ASSETS.iter().find(|(p, _, _)| *p == path).map(|(_, m, b)| (*m, *b))
}

/// Answer with a bundled file of the TV page (404 when there is none of that name).
pub fn serve_bundled(s: TcpStream, path: &str) {
    match asset(path) {
        Some((mime, bytes)) => respond(s, "200 OK", mime, bytes),
        None => respond(s, "404 Not Found", "text/plain", b"not found"),
    }
}

/// The TV routes. `serve` answers with one of the page's files by name ("tv.html"). The stream back
/// when the request is for something else (the caller answers it).
pub fn route(req: &Request, s: TcpStream, cfg: &Mutex<Config>, live: &Live, serve: &dyn Fn(TcpStream, &str)) -> Option<TcpStream> {
    let (path, query) = (page_named(req), req.query.as_str());
    match path {
        // the TV app's page: the overlays over the whole picture, for a connected TV only (its key in t=)
        "/tv" | "/tv.json" | "/tv/forget" if !live.tvs.allowed(param(query, "t")) => respond(s, "403 Forbidden", "text/plain", b"not connected"),
        "/tv" => {
            live.tvs.touch(param(query, "t"));
            serve(s, if old_browser(&req.user_agent) { "legacy/tv.html" } else { "tv.html" })
        }
        // An LG TV's own browser (owner 2026-12-25: "open in the browser" too): the page that plays the console's input and is
        // connected with the code it shows. The bare address, typed on the TV, is enough there.
        "/lg" => serve(s, "lg.html"),
        "/" if req.method == "GET" && lg_browser(&req.user_agent) => serve(s, "lg.html"),
        // (the old browsers' page's scripts: the same code as common.js, nothing private)
        "/legacy/common.js" | "/legacy/polyfills.js" => serve(s, path.trim_start_matches('/')),
        "/tv.json" => {
            live.tvs.touch(param(query, "t"));
            tv_state(cfg, live, s, param(query, "t"), param(query, "h"))
        }
        // the TV disconnected itself: its key is forgotten
        "/tv/forget" => {
            live.tvs.remove_token(param(query, "t"));
            respond(s, "200 OK", "text/plain", b"ok")
        }
        // a Samsung TV showing a code offers it here (it can't be called: see tv.rs); only the
        // TV app sends X-VIT (a web page can't, and gets nothing)
        "/vit-tv/offer" if req.method == "POST" && req.vit => {
            let (status, body) = live.tvs.offer(&req.body);
            let status = match status {
                200 => "200 OK",
                400 => "400 Bad Request",
                403 => "403 Forbidden",
                429 => "429 Too Many Requests",
                _ => "404 Not Found",
            };
            respond(s, status, "application/json", body.as_bytes())
        }
        _ => return Some(s),
    }
    None
}

/// The newest Chromium that gets the page made for old browsers (web/legacy/): LG webOS 3 has 38,
/// webOS 4 has 53, and an Android TV whose System WebView was never updated can have anything older
/// than the 84 the Android TV app used to ask for (it now shows the page when this app says it serves
/// `legacy_page`). The page made for old browsers runs on all of them.
const OLD_CHROMIUM: u32 = 83;

/// Is this browser too old for the TV page (`web/tv.html`)? A Chromium that says its version, or a
/// Samsung TV from before Chromium (Tizen 2.3 and 2.4, 2015–2016: WebKit, "SamsungBrowser/1.1"):
/// anything else (Safari, Firefox, an unknown one) gets the usual page.
pub fn old_browser(user_agent: &str) -> bool {
    match chromium_major(user_agent) {
        Some(major) => major <= OLD_CHROMIUM,
        None => user_agent.contains("Tizen"),
    }
}

/// The page a browser asks for, as it may be typed with a TV's remote: "/LG", "/lg/", "/play " are those pages too (F327).
fn page_named(req: &Request) -> &str {
    let typed = req.path.replace("%20", "").trim_end_matches(['/', '.']).to_ascii_lowercase();
    match typed.as_str() {
        _ if req.method != "GET" => req.path.as_str(),
        "/lg" => "/lg",
        _ => req.path.as_str(),
    }
}

/// F327 (#2145): a browser at the bare address, or at one that is nothing here, with the live page off: not a white "not found"
/// but the ways there are, to be chosen on the TV. Only for what a person opens (a page, no file and no question of a program).
pub fn door(req: &Request) -> bool {
    req.method == "GET" && !req.path.starts_with("/tv") && !req.path.starts_with("/vit-tv") && !req.path.trim_start_matches('/').contains(['/', '.'])
}

/// Is it an LG TV's browser ("Web0S" in its user agent, with a zero)? (F307, #2003: a 2026 LG was given the plain page: any spelling of
/// the system's name, and the browser's own name, are enough; for one that says nothing the plain page has a button to this one.)
fn lg_browser(user_agent: &str) -> bool {
    let ua = user_agent.to_ascii_lowercase();
    ["web0s", "webos", "lg browser", "netcast", "lge;", "lge ", "linux/smarttv"].iter().any(|x| ua.contains(x))
        && !["android", "tizen", "vidaa", "hisense"].iter().any(|x| ua.contains(x))
}

/// The Chromium version in a user agent: "Chrome/53.0…", or a Samsung (Tizen) TV's, which gives it
/// without the name ("Tizen 4.0) AppleWebKit/537.36 (KHTML, like Gecko) 56.0.2924.0/4.0 TV Safari").
fn chromium_major(user_agent: &str) -> Option<u32> {
    let version = if let Some(v) = user_agent.split("Chrome/").nth(1) {
        v
    } else if user_agent.contains("Tizen") {
        user_agent.split("like Gecko) ").nth(1)?
    } else {
        return None;
    };
    version.split('.').next()?.parse().ok()
}

/// What the overlays show now, for the TV page, with its version in `X-State`: when the page
/// already has this version (`seen`), the answer waits up to a second for a change (a new line is
/// on the TV at once, and nothing is sent while nothing changes), then is 204 if there was none.
/// A TV switched off in the app (`Tvs::set_on`) gets the state with the overlays off: it draws nothing,
/// and draws again as soon as it's switched on. So does this device's own viewer (a phone's overlay
/// over its picture) with `device_overlays` off.
pub fn tv_state(cfg: &Mutex<Config>, live: &Live, mut s: TcpStream, token: &str, seen: &str) {
    use std::hash::{Hash, Hasher};
    use std::io::Write;
    let start = std::time::Instant::now();
    loop {
        let mut state = crate::live::overlay_state(cfg, live);
        let off = if live.tvs.is_local(token) { !cfg.lock().unwrap_or_else(|e| e.into_inner()).device_overlays } else { !live.tvs.showing(token) };
        if off {
            state["overlays"] = serde_json::Value::Bool(false);
        }
        let body = state.to_string();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        body.hash(&mut h);
        let version = format!("{:016x}", h.finish());
        if version != seen {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nX-State: {version}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.set_nodelay(true);
            let _ = s.write_all(head.as_bytes()).and_then(|_| s.write_all(body.as_bytes()));
            return;
        }
        if start.elapsed() >= Duration::from_secs(1) {
            let _ = s.write_all(b"HTTP/1.1 204 No Content\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The font families the pages have (fonts.css): what an area's font can be on a device without
/// its own font list.
pub fn bundled_fonts() -> Vec<String> {
    let css = asset("fonts.css").map(|(_, b)| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for part in css.split("font-family:").skip(1) {
        let name = part.split(';').next().unwrap_or("").trim().trim_matches('"').trim().to_string();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// A request to the standalone server (`TvServer`): the TV routes, the live page while it's on,
/// and the pages' files.
fn handle(cfg: &Mutex<Config>, live: &Live, page: Option<&LivePage>, s: TcpStream) {
    let Some(req) = read_request(&s) else { return };
    // Asked for by an address (this device's, as the TV opens it), not a name: a website can't point a
    // name of its own here and read the page from a browser ("DNS rebinding").
    if !host_is_address(&req.host) {
        return respond(s, "403 Forbidden", "text/plain", b"not allowed");
    }
    let Some(s) = route(&req, s, cfg, live, &serve_bundled) else { return };
    let page = page.filter(|_| cfg.lock().unwrap_or_else(|e| e.into_inner()).lan_page);
    let Some(s) = (match page {
        Some(p) => p.route(&req, s, &serve_bundled),
        None => Some(s),
    }) else {
        return;
    };
    match req.path.as_str() {
        "/common.js" | "/fonts.css" => serve_bundled(s, req.path.trim_start_matches('/')),
        p if p.starts_with("/fonts/") && !p.contains("..") => serve_bundled(s, p.trim_start_matches('/')),
        _ if door(&req) => serve_bundled(s, "door.html"),
        _ => respond(s, "404 Not Found", "text/plain", b"not found"),
    }
}

/// The TV page served on the home network, on its own (a phone as the "PC"). Stops when dropped
/// (or `stop`).
pub struct TvServer {
    stop: Arc<AtomicBool>,
    pub port: u16,
}

impl TvServer {
    /// Listen on all addresses at `port` (the desktop's default is 8791), in a thread of its own;
    /// with `page`, the live page too while the settings' `lan_page` is on.
    pub fn start(port: u16, cfg: Arc<Mutex<Config>>, live: Arc<Live>, page: Option<Arc<LivePage>>) -> std::io::Result<TvServer> {
        let listener = match TcpListener::bind(("0.0.0.0", port)) {
            Ok(l) => l,
            Err(e) => {
                *live.lan_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("port {port}: {e}"));
                live.lan_running.store(false, Ordering::Relaxed);
                return Err(e);
            }
        };
        listener.set_nonblocking(true)?;
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        *live.lan_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        live.lan_running.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            static ACTIVE: AtomicUsize = AtomicUsize::new(0);
            while !flag.load(Ordering::Relaxed) {
                // accept everything waiting, then look at the stop flag again
                while let Ok((s, _)) = listener.accept() {
                    // (too many at once: closed)
                    let Some(slot) = Slot::take(&ACTIVE) else { continue };
                    let _ = s.set_nonblocking(false);
                    let (c, l, p) = (cfg.clone(), live.clone(), page.clone());
                    std::thread::spawn(move || {
                        let _slot = slot;
                        handle(&c, &l, p.as_deref(), s);
                    });
                }
                std::thread::sleep(Duration::from_millis(60));
            }
            live.lan_running.store(false, Ordering::Relaxed);
        });
        Ok(TvServer { stop, port })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for TvServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn get(port: u16, target: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).unwrap();
        let mut all = Vec::new();
        c.read_to_end(&mut all).unwrap();
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&all[..at]).to_string(), all[at + 4..].to_vec())
    }

    #[test]
    fn an_lg_tvs_browser_gets_its_page_at_the_bare_address() {
        let cfg = Arc::new(Mutex::new(Config::default()));
        let server = TvServer::start(0, cfg, Arc::new(Live::default()), None).unwrap();
        let page = asset("lg.html").unwrap().1;
        let lg = "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/79.0.3945.79 Safari/537.36 WebAppManager";
        assert_eq!(get_as(server.port, "/", lg).1, page);
        assert_eq!(get(server.port, "/lg").1, page);
        // (F307, #2003: a 2026 LG was given the plain page)
        for ua in ["Mozilla/5.0 (Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/132.0.0.0 Safari/537.36", "Mozilla/5.0 (X11; Linux) AppleWebKit/537.36 Chrome/132 Safari/537.36 LG Browser/9.0"] {
            assert_eq!(get_as(server.port, "/", ua).1, page, "{ua}");
        }
        for ua in ["Mozilla/5.0 (Linux; Android 14; LGE Build) Chrome/130", "Mozilla/5.0 (SMART-TV; LINUX; Tizen 8.0) Chrome/108", "Mozilla/5.0 (Linux/SmartTV; VIDAA/7.0(Hisense;SmartTV)) Chrome/88", "Mozilla/5.0 (Windows NT 10.0) Chrome/130"] {
            assert!(!lg_browser(ua), "{ua}");
        }
        // any other browser there (F327): the ways to choose from, never a white "not found"; a page typed with a remote's keys too
        let ways = asset("door.html").unwrap().1;
        for p in ["/", "/1", "/index", "/gamefa"] {
            assert_eq!(get(server.port, p).1, ways, "{p}");
        }
        for p in ["/LG", "/lg/", "/Lg%20"] {
            assert_eq!(get(server.port, p).1, page, "{p}");
        }
        for p in ["/favicon.ico", "/live.json", "/vit-tv", "/fonts/none.ttf", "/../etc/passwd"] {
            assert!(get(server.port, p).0.starts_with("HTTP/1.1 404"), "{p}");
        }
    }

    #[test]
    fn serves_the_tv_page_to_connected_tvs_only() {
        let cfg = Arc::new(Mutex::new(Config::default()));
        let live = Arc::new(Live::default());
        let dir = std::env::temp_dir().join(format!("vit-tvserver-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        live.tvs.load(dir.join("tvs.json"));
        live.tvs.add(crate::tv::PairedTv { id: "tv1".into(), name: "Living room".into(), token: "key1".into(), off: false });
        let server = TvServer::start(0, cfg, live.clone(), None).unwrap();
        assert!(live.lan_running.load(Ordering::Relaxed));
        // not online until its page asks
        assert!(!live.tvs.list()[0].online);
        let (head, _) = get(server.port, "/tv?t=nope");
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
        assert!(!live.tvs.list()[0].online);
        let (head, body) = get(server.port, "/tv?t=key1");
        assert!(head.starts_with("HTTP/1.1 200") && head.contains("text/html"), "{head}");
        assert_eq!(body, asset("tv.html").unwrap().1);
        let (head, body) = get(server.port, "/tv.json?t=key1&h=");
        assert!(head.contains("X-State: "), "{head}");
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(v.get("areas").is_some() && v.get("shown").is_some());
        assert!(live.tvs.list()[0].online);
        // the same version again: nothing new within a second
        let version = head.lines().find_map(|l| l.strip_prefix("X-State: ")).unwrap().trim().to_string();
        let (head, _) = get(server.port, &format!("/tv.json?t=key1&h={version}"));
        assert!(head.starts_with("HTTP/1.1 204"), "{head}");
        // switched off in the app: the waiting page gets the overlays off at once, and on again
        assert_eq!(v["overlays"], true);
        live.tvs.set_on("tv1", false);
        let (head, body) = get(server.port, &format!("/tv.json?t=key1&h={version}"));
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let off: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(off["overlays"], false);
        let off_version = head.lines().find_map(|l| l.strip_prefix("X-State: ")).unwrap().trim().to_string();
        live.tvs.set_on("tv1", true);
        let (head, body) = get(server.port, &format!("/tv.json?t=key1&h={off_version}"));
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["overlays"], true);
        let (head, body) = get(server.port, "/fonts/Cairo.ttf");
        assert!(head.starts_with("HTTP/1.1 200") && body.len() > 1000, "{head}");
        let (head, _) = get(server.port, "/live.json");
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        let (head, _) = get(server.port, "/tv/forget?t=key1");
        assert!(head.starts_with("HTTP/1.1 200"));
        assert!(!live.tvs.allowed("key1"));
        server.stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_local_viewer_key_opens_the_tv_page() {
        let live = Arc::new(Live::default());
        let cfg = Arc::new(Mutex::new(Config::default()));
        let server = TvServer::start(0, cfg.clone(), live.clone(), None).unwrap();
        let key = live.tvs.local_key();
        assert_eq!(key, live.tvs.local_key(), "the same key for the run");
        assert!(get(server.port, &format!("/tv?t={key}")).0.starts_with("HTTP/1.1 200"));
        assert!(live.tvs.list().is_empty(), "not a connected TV");
        let _ = get(server.port, &format!("/tv/forget?t={key}"));
        assert!(live.tvs.allowed(&key), "not forgotten");
        // this device's own overlay switched off: its viewer draws nothing (the TVs go on)
        let state = |k: &str| -> serde_json::Value { serde_json::from_slice(&get(server.port, &format!("/tv.json?t={k}&h=")).1).unwrap() };
        assert_eq!(state(&key)["overlays"], true);
        cfg.lock().unwrap_or_else(|e| e.into_inner()).device_overlays = false;
        assert_eq!(state(&key)["overlays"], false);
    }

    #[test]
    fn the_live_page_is_served_while_it_is_on() {
        let cfg = Arc::new(Mutex::new(Config::default()));
        let live = Arc::new(Live::default());
        let dir = std::env::temp_dir().join(format!("vit-livepage-{}", uuid::Uuid::new_v4().simple()));
        let paths = crate::Paths { data: dir.clone(), db: dir.clone(), config: dir.join("config.json") };
        let page = Arc::new(LivePage { cfg: cfg.clone(), live: live.clone(), paths, sink: Arc::new(crate::NoSink), snapshot: Box::new(|| anyhow::bail!("no picture")) });
        let server = TvServer::start(0, cfg.clone(), live.clone(), Some(page)).unwrap();
        assert!(get(server.port, "/live.json").0.starts_with("HTTP/1.1 404"), "off by default");
        cfg.lock().unwrap_or_else(|e| e.into_inner()).lan_page = true;
        crate::live::push(&live, "subtitles", "Okay...", &[], &[("حسنًا...".into(), None)], 5);
        let (head, body) = get(server.port, "/live.json?after=0");
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["lines"][0]["text"], "حسنًا...");
        let (head, body) = get(server.port, "/");
        assert!(head.starts_with("HTTP/1.1 200") && body == asset("live.html").unwrap().1, "{head}");
        assert!(get(server.port, "/i18n/ar.js").0.starts_with("HTTP/1.1 200"));
        assert!(bundled_fonts().iter().any(|f| f == "Cairo"), "{:?}", bundled_fonts());
        server.stop();
    }

    fn get_as(port: u16, target: &str, user_agent: &str) -> (String, Vec<u8>) {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUser-Agent: {user_agent}\r\n\r\n").as_bytes()).unwrap();
        let mut all = Vec::new();
        c.read_to_end(&mut all).unwrap();
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&all[..at]).to_string(), all[at + 4..].to_vec())
    }

    const WEBOS_3: &str = "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) QtWebEngine/5.2.1 Chrome/38.0.2125.122 Safari/537.36 WebAppManager";
    const WEBOS_4: &str = "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/53.0.2785.34 Safari/537.36 WebAppManager";
    const WEBOS_5: &str = "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/68.0.3440.106 Safari/537.36 WebAppManager";

    #[test]
    fn old_tv_browsers_get_the_page_made_for_them() {
        assert!(old_browser(WEBOS_3) && old_browser(WEBOS_4));
        // webOS 5 (68) too, and an Android TV's WebView up to 83; 84 and newer get the page itself
        assert!(old_browser(WEBOS_5));
        assert!(old_browser("Mozilla/5.0 (Linux; Android 9; BRAVIA 4K GB Build/PTT1.190515.001.S52; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/83.0.4103.106 Mobile Safari/537.36"));
        assert!(!old_browser("Mozilla/5.0 (Linux; Android 9; BRAVIA 4K GB; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/84.0.4147.125 Mobile Safari/537.36"));
        assert!(!old_browser("Mozilla/5.0 (Linux; Android 12; BRAVIA 4K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.6099.230 Safari/537.36"));
        // Samsung (Tizen) TVs say their Chromium without its name: 2018's 56 to 2020's 76; 2021's 85 not
        assert!(old_browser("Mozilla/5.0 (SMART-TV; LINUX; Tizen 4.0) AppleWebKit/537.36 (KHTML, like Gecko) 56.0.2924.0/4.0 TV Safari/537.36"));
        assert!(old_browser("Mozilla/5.0 (SMART-TV; Linux; Tizen 5.5) AppleWebKit/537.36 (KHTML, like Gecko) 69.0.3497.106.1/5.5 TV Safari/537.36"));
        assert!(old_browser("Mozilla/5.0 (SMART-TV; Linux; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) 76.0.3809.146/6.0 TV Safari/537.36"));
        assert!(!old_browser("Mozilla/5.0 (SMART-TV; Linux; Tizen 6.5) AppleWebKit/537.36 (KHTML, like Gecko) 85.0.4183.93/6.5 TV Safari/537.36"));
        // and 2015–2017's: WebKit (2.3, 2.4) and Chromium 47 (3.0)
        assert!(old_browser("Mozilla/5.0 (SMART-TV; Linux; Tizen 2.3) AppleWebkit/538.1 (KHTML, like Gecko) SamsungBrowser/1.0 TV Safari/538.1"));
        assert!(old_browser("Mozilla/5.0 (SMART-TV; Linux; Tizen 2.4.0) AppleWebkit/538.1 (KHTML, like Gecko) SamsungBrowser/1.1 TV Safari/538.1"));
        assert!(old_browser("Mozilla/5.0 (SMART-TV; LINUX; Tizen 3.0) AppleWebKit/537.36 (KHTML, like Gecko) Version/3.0 TV Safari/537.36"));
        assert!(old_browser("Mozilla/5.0 (SMART-TV; LINUX; Tizen 3.0) AppleWebKit/537.36 (KHTML, like Gecko) 47.0.2526.69/3.0 TV Safari/537.36"));
        assert!(!old_browser("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15"));
        assert!(!old_browser("") && !old_browser("Chrome/") && !old_browser("Chrome/x.1"));

        let cfg = Arc::new(Mutex::new(Config::default()));
        let live = Arc::new(Live::default());
        let dir = std::env::temp_dir().join(format!("vit-tvlegacy-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        live.tvs.load(dir.join("tvs.json"));
        live.tvs.add(crate::tv::PairedTv { id: "tv1".into(), name: "Bedroom".into(), token: "key1".into(), off: false });
        let server = TvServer::start(0, cfg, live.clone(), None).unwrap();
        let (head, body) = get_as(server.port, "/tv?t=key1", WEBOS_3);
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, asset("legacy/tv.html").unwrap().1);
        assert!(live.tvs.list()[0].online, "online from its page");
        assert_eq!(get_as(server.port, "/tv?t=key1", WEBOS_5).1, asset("legacy/tv.html").unwrap().1);
        assert_eq!(get(server.port, "/tv?t=key1").1, asset("tv.html").unwrap().1);
        // still for connected TVs only
        assert!(get_as(server.port, "/tv?t=nope", WEBOS_3).0.starts_with("HTTP/1.1 403"));
        for f in ["/legacy/common.js", "/legacy/polyfills.js"] {
            let (head, body) = get_as(server.port, f, WEBOS_3);
            assert!(head.starts_with("HTTP/1.1 200") && body.len() > 10_000, "{f}: {head}");
        }
        assert!(get(server.port, "/legacy/tv.html").0.starts_with("HTTP/1.1 404"), "only as /tv, with a key");
        // the TV app learns from tv.json that this app has the page (an older one doesn't say so)
        let state: serde_json::Value = serde_json::from_slice(&get_as(server.port, "/tv.json?t=key1&h=", WEBOS_3).1).unwrap();
        assert_eq!(state["legacy_page"], true);
        server.stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// web/legacy/ is made from web/tv.html and web/common.js (tools/legacy-tv-page): each of its files
    /// says the sha256 of the sources it came from, which must be the current ones.
    #[test]
    fn the_old_browsers_page_is_made_from_the_current_page() {
        use sha2::{Digest, Sha256};
        let web = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
        let lf = |f: &str| std::fs::read_to_string(web.join(f)).unwrap().replace("\r\n", "\n");
        let hash: String = Sha256::digest(format!("{}\n--\n{}", lf("tv.html"), lf("common.js"))).iter().map(|b| format!("{b:02x}")).collect();
        for f in ["legacy/tv.html", "legacy/common.js", "legacy/polyfills.js"] {
            let text = std::str::from_utf8(asset(f).unwrap().1).unwrap();
            assert!(
                text.contains(&format!("sha256 {hash}")),
                "web/{f} was made from an older web/tv.html or web/common.js: cd tools/legacy-tv-page && npm ci && npm run build"
            );
        }
    }

    #[test]
    fn every_font_of_the_page_is_bundled() {
        let css = std::str::from_utf8(asset("fonts.css").unwrap().1).unwrap();
        for part in css.split("url(\"").skip(1) {
            let file = part.split('"').next().unwrap();
            assert!(asset(file).is_some(), "{file}");
        }
    }
}
