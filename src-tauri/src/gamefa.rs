//! Gamefa (owner 2026-11-22, step 3 of the PC version): the member logs in with their gamefa.com account, as
//! in the phone app. The app listens once on 127.0.0.1 (a free port) and opens the site's login in the
//! browser with its state and that port; after «ورود و بازگشت به برنامه» the site (gft-app-login 1.9.0)
//! sends the browser back to http://127.0.0.1:<port>/gfapp-login?token=&state=&name= (RFC 8252's loopback).
//! The key becomes the translator's key (gamefa's server, LibreTranslate's API); the name is kept beside the
//! settings. No password or number ever reaches the app.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::config::Config;

/// gamefa's site (the login page and the key's routes)
pub const SITE: &str = "https://gamefa.com";
/// how long the login waits for the browser to come back (0.1.24: 10 minutes, then «دوباره» with a message)
const WAIT: Duration = Duration::from_secs(10 * 60);
/// Gamefa PC 0.1.24: the login now running; a new login or «لغو» moves it on and the older one stops
static LOGIN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The member signed in here (the key itself is in the settings, as the translator's key).
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Account {
    pub name: String,
}

fn account_path(data: &Path) -> PathBuf {
    data.join("gamefa-account.json")
}

pub fn load_account(data: &Path) -> Account {
    std::fs::read_to_string(account_path(data)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_account(data: &Path, a: &Account) {
    if let Ok(s) = serde_json::to_string(a) {
        let _ = std::fs::write(account_path(data), s);
    }
}

/// The app's own choices (gamefa-prefs.json): automatic updates (on unless turned off).
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Prefs {
    pub auto_update: bool,
    /// the PS5's picture: 1080 or 720 lines, 60 or 30 frames a second (owner 2026-11-22: 1080 and 60 first;
    /// 2026-11-23: "GTA VI is 30 frames: 30 and 1080 by default")
    pub ps5_resolution: u32,
    pub ps5_fps: u32,
    /// 0.1.16: the 30-frame default applied once to settings from before (60 then): the owner's "always 30 and 1080"
    pub fps30_done: bool,
    /// 0.1.17 (owner 2026-11-23: "Sony's own Remote Play as well as chiaki: the player chooses"): "gamefa" (gamefa-chiaki,
    /// no Sony sign-in) or "sony" (Sony's PS Remote Play app, its window read)
    pub ps5_app: String,
    /// 0.2.68 (owner 2026-12-25): beta updates, the player's own switch
    pub beta: bool,
    /// (owner 2026-12-25: "switching the beta off installs the last version published for everyone"): it was switched off,
    /// and everyone's version is wanted even when it is older than this one; until it is installed
    pub beta_back: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { auto_update: true, ps5_resolution: 1080, ps5_fps: 30, fps30_done: true, ps5_app: "gamefa".into(), beta: false, beta_back: false }
    }
}

fn prefs_path(data: &Path) -> PathBuf {
    data.join("gamefa-prefs.json")
}

pub fn load_prefs(data: &Path) -> Prefs {
    let mut p: Prefs = std::fs::read_to_string(prefs_path(data)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // (settings from before 0.1.16: 30 frames and 1080 once; a later 60 is the player's own choice)
    if !p.fps30_done {
        p.fps30_done = true;
        p.ps5_fps = 30;
        p.ps5_resolution = 1080;
        save_prefs(data, &p);
    }
    p
}

pub fn save_prefs(data: &Path, p: &Prefs) {
    if let Ok(s) = serde_json::to_string(p) {
        let _ = std::fs::write(prefs_path(data), s);
    }
}

/// automatic updates on (downloaded as soon as they are published)
pub fn auto_update(data: &Path) -> bool {
    load_prefs(data).auto_update
}

/// «نسخهٔ آزمایشی (بتا)» on: a beta is offered when newer than everyone's version
pub fn beta(data: &Path) -> bool {
    load_prefs(data).beta
}

/// the beta was switched off: everyone's version, older or not
pub fn beta_back(data: &Path) -> bool {
    let p = load_prefs(data);
    !p.beta && p.beta_back
}

/// Gamefa PC 0.1.17 (owner 2026-11-23: "sending a message to support and getting its answer, in the Windows app too;
/// support apart in the guide, its answer there; a number or a message at the top when it is answered"): gtr's own
/// support, as the phone's: /report (kind support, platform pc), /replies (the answers not seen yet), /reply-seen.
#[allow(dead_code)]
pub const GTR: &str = "https://app.diginoy.com";

/// The end of a text, at most `max` bytes, from the start of a line.
pub fn tail_of(t: &str, max: usize) -> String {
    if t.len() <= max {
        return t.to_string();
    }
    let mut from = t.len() - max;
    while !t.is_char_boundary(from) {
        from += 1;
    }
    let part = &t[from..];
    part.split_once('\n').map_or(part, |(_, rest)| rest).to_string()
}

/// A log without what could be a key: the rest of a line after a key's or an account's name, and any run of 16 or more
/// hex digits (the PS5's registration and session keys).
pub fn clean_log(t: &str) -> String {
    const NAMES: [&str; 7] = ["regist", "morning", "rp-key", "account", "token", "nonce", "auth"];
    let mut out = String::with_capacity(t.len());
    for line in t.lines() {
        let low = line.to_ascii_lowercase();
        let keyed = NAMES.iter().any(|n| low.contains(n)) && low.contains([':', '=']);
        let mut run = String::new();
        let mut flush = |run: &mut String, out: &mut String| {
            if run.len() >= 16 || (keyed && run.len() >= 8) { out.push_str("***") } else { out.push_str(run) }
            run.clear();
        };
        for ch in line.chars() {
            if ch.is_ascii_hexdigit() || (keyed && (ch.is_ascii_alphanumeric() || "+/=".contains(ch)) && !run.is_empty()) {
                run.push(ch);
            } else {
                flush(&mut run, &mut out);
                out.push(ch);
            }
        }
        flush(&mut run, &mut out);
        out.push('\n');
    }
    out
}

/// Gamefa PC 0.2.24 (owner 2026-12-17: "players can send a picture or a video up to 10 MB too; kept 15 days, then deleted
/// by itself"): one piece of a file for support (gtr POST /attach, 0.50.0). {id, got, done}; `retry` = the piece did not
/// arrive (no connection, the CDN), the page sends it again; Err = gtr's own refusal, in Persian.
pub fn support_attach(token: &str, id: &str, size: u64, at: u64, piece: Vec<u8>) -> Result<serde_json::Value, String> {
    let mut url = format!("{}/attach?key={}&size={size}&at={at}", vi_translator_core::gamefa_net::base(), token.trim());
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()) {
        url.push_str("&id=");
        url.push_str(id);
    }
    let retry = || serde_json::json!({ "retry": true });
    let r = match reqwest::blocking::Client::new().post(url).timeout(Duration::from_secs(45)).header("Content-Type", "application/octet-stream").body(piece).send() {
        Ok(r) => r,
        Err(_) => {
            vi_translator_core::gamefa_net::failed();
            return Ok(retry());
        }
    };
    let code = r.status().as_u16();
    let j = r.json::<serde_json::Value>().unwrap_or_default();
    match code {
        // (409: the piece did not follow what is there; `got` says where to go on)
        200 | 409 if j["id"].is_string() => Ok(serde_json::json!({ "id": j["id"], "got": j["got"], "done": j["done"], "retry": code == 409 })),
        403 | 413 | 415 | 429 | 507 if j["error"].is_string() => Err(j["error"].as_str().unwrap_or_default().to_string()),
        404 => Ok(serde_json::json!({ "id": "", "got": 0, "done": false, "retry": true })),
        _ => Ok(retry()),
    }
}

pub fn support_send(token: &str, message: &str, version: &str, log: &str, diag: serde_json::Value, attach: &[String]) -> Result<(), String> {
    let device = format!("{} {}", os_name(), std::env::consts::ARCH);
    let r = reqwest::blocking::Client::new()
        .post(format!("{}/report", vi_translator_core::gamefa_net::base()))
        .timeout(Duration::from_secs(30))
        .json(&serde_json::json!({ "key": token, "kind": "support", "message": message, "v": version, "device": device, "platform": "pc", "text": log, "diag": diag, "attach": attach }))
        .send()
        .map_err(|_| "به سرور گیمفا وصل نشد؛ اینترنت را بررسی کنید.".to_string())?;
    if r.status().is_success() {
        Ok(())
    } else {
        Err(format!("پیام فرستاده نشد (کد {})؛ دوباره امتحان کنید.", r.status().as_u16()))
    }
}

/// Gamefa PC 0.1.22 (owner 2026-11-23: "the support history is not in the PC app"): every answer this member had, seen or
/// not, the newest first, as the phone's «تاریخچهٔ جواب‌های پشتیبانی» (gtr /replies?all=1, 0.29.4): {"replies": [{id, at,
/// text, question, asked}]}.
pub fn support_history(token: &str) -> Result<serde_json::Value, String> {
    let r = reqwest::blocking::Client::new()
        .get(format!("{}/replies?key={}&all=1", vi_translator_core::gamefa_net::base(), token.trim()))
        .timeout(Duration::from_secs(30))
        .send()
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("تاریخچه نیامد (کد {})؛ دوباره امتحان کنید.", r.status().as_u16()));
    }
    r.json::<serde_json::Value>().map_err(|e| e.to_string())
}

/// Gamefa PC 0.2.46 (owner 2026-12-22: "news in place of the poll"): gtr /news {items: [{title, day, text, points}]}.
pub fn news(token: &str) -> Result<serde_json::Value, String> {
    let url = format!("{}/news?key={}&v=pc-{}", vi_translator_core::gamefa_net::base(), token.trim(), crate::GAMEFA_VERSION.trim());
    let r = reqwest::blocking::Client::new().get(url).timeout(Duration::from_secs(30)).send().map_err(|_| "خبرها گرفته نشد؛ اینترنت را بررسی کنید.".to_string())?;
    if !r.status().is_success() {
        return Err(format!("خبرها نیامد (کد {})؛ دوباره امتحان کنید.", r.status().as_u16()));
    }
    r.json::<serde_json::Value>().map_err(|e| e.to_string())
}

/// Gamefa PC 0.2.87 (owner 2026-12-29: "a part for the names of suggested games"): gtr /wish (0.83.0): this member's own list; `add`
/// names one more game, `del` takes one back.
pub fn wish(token: &str, add: &str, del: &str) -> Result<serde_json::Value, String> {
    let mut u = reqwest::Url::parse(&format!("{}/wish", vi_translator_core::gamefa_net::base())).map_err(|e| e.to_string())?;
    u.query_pairs_mut().append_pair("p", if cfg!(target_os = "macos") { "mac" } else { "pc" }).append_pair("key", token.trim());
    for (k, v) in [("add", add), ("del", del)] {
        if !v.is_empty() {
            u.query_pairs_mut().append_pair(k, v);
        }
    }
    let r = reqwest::blocking::Client::new().get(u).timeout(Duration::from_secs(30)).send().map_err(|_| "انجام نشد؛ اینترنت را بررسی کنید و دوباره امتحان کنید.".to_string())?;
    let code = r.status().as_u16();
    match r.json::<serde_json::Value>() {
        Ok(j) if code == 200 && j["mine"].is_array() => Ok(j),
        _ => Err(format!("جواب نیامد (کد {code})؛ دوباره امتحان کنید.")),
    }
}

/// Gamefa PC 0.2.43 (owner 2026-12-22: "the subscription part in the test app"): gtr /sub (0.55.0): the plans, the card to
/// pay to and this member's subscription; `pay` = a payment made ({plan, attach, card, note}), its receipt sent before.
pub fn sub_shop(token: &str, pay: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let (code, j) = sub_ask(token, pay, true)?;
    match (code, j["error"].as_str()) {
        (200, _) if j["ok"] == true => Ok(j),
        (404, _) if j.is_object() => Ok(serde_json::json!({ "closed": true })),
        // (0.2.67, F219: this login has ended: why, and the page's button to log in again)
        (403, _) if gone_text(code, &j).is_some() => Ok(serde_json::json!({ "gone": gone_text(code, &j) })),
        (_, Some(e)) if !e.is_ascii() => Err(e.to_string()),
        _ => Err(format!("جواب نیامد (کد {code})؛ دوباره امتحان کنید.")),
    }
}

/// gtr's /help: its answer, or why not, in Persian.
pub fn help(token: &str, mut ask: serde_json::Value) -> Result<serde_json::Value, String> {
    ask["key"] = token.trim().into();
    let r = reqwest::blocking::Client::new()
        .post(format!("{}/help", vi_translator_core::gamefa_net::base()))
        .json(&ask)
        .timeout(Duration::from_secs(75))
        .send()
        .map_err(|_| {
            vi_translator_core::gamefa_net::failed();
            "به سرور گیمفا نرسیدیم؛ اینترنت را بررسی کنید و دوباره بزنید.".to_string()
        })?;
    let code = r.status().as_u16();
    let j: serde_json::Value = r.json().unwrap_or_default();
    help_answer(code, j)
}

fn help_answer(code: u16, j: serde_json::Value) -> Result<serde_json::Value, String> {
    match (code, j["error"].as_str()) {
        (200, None) if j.is_object() => Ok(j),
        (_, Some(e)) if !e.is_empty() && !e.is_ascii() => Err(e.to_string()),
        (429, _) => Err("کمی صبر کنید و دوباره بزنید.".into()),
        _ => Err("سرور گیمفا جواب نداد؛ چند ثانیه بعد دوباره بزنید.".into()),
    }
}

/// Gamefa PC 0.2.74 (owner 2026-12-25: "the member must be able to see their own receipt, with a button on the subscription page"):
/// the picture of this member's payment `id`, for the page's <img> (gtr 0.76.9 gives it to the one who sent it only).
pub fn sub_receipt(token: &str, id: i64) -> Result<String, String> {
    use base64::Engine as _;
    let r = reqwest::blocking::Client::new()
        .get(format!("{}/sub?pic={id}&key={}", vi_translator_core::gamefa_net::base(), token.trim()))
        .timeout(Duration::from_secs(60))
        .send()
        .map_err(|_| {
            vi_translator_core::gamefa_net::failed();
            "به سرور گیمفا وصل نشد؛ اینترنت را بررسی کنید.".to_string()
        })?;
    let code = r.status().as_u16();
    let mime = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if code != 200 || !mime.starts_with("image/") {
        return Err(if code == 404 { "عکس این رسید پیدا نشد.".into() } else { format!("عکس رسید نیامد (کد {code})؛ دوباره امتحان کنید.") });
    }
    let b = r.bytes().map_err(|_| "عکس رسید کامل نیامد؛ دوباره امتحان کنید.".to_string())?;
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&b)))
}

/// Gamefa PC 0.2.67 (F219: "a member who is logged in, why does it say log in?"): the server's word that this login has ended
/// (another computer took its place; gtr 0.74.0 says why); None: it said nothing of the kind (the CDN's own 403 page too).
pub fn gone_text(code: u16, j: &serde_json::Value) -> Option<String> {
    if code != 403 || !j.is_object() {
        return None;
    }
    Some(j["gone"]["text"].as_str().filter(|t| !t.is_empty()).unwrap_or("ورود شما روی این دستگاه تمام شده است. دوباره با همان حساب گیمفا وارد شوید.").to_string())
}

/// /sub: the member's subscription, or a payment sent; the status and the answer.
fn sub_ask(token: &str, pay: Option<serde_json::Value>, shop: bool) -> Result<(u16, serde_json::Value), String> {
    // (pay=1: the shop is drawn: the banks' logos too) (t=1: the test app, where the subscription is needed already, for the accounts that try it)
    // (0.2.56: tg=1, nc=1: this app draws the Telegram button and a newcomer's free hours itself)
    let url = format!("{}/sub?tg=1&nc=1&pp=1&num=1&pay={}&t=0", vi_translator_core::gamefa_net::base(), shop as u8);
    let c = reqwest::blocking::Client::new();
    let r = match pay {
        Some(mut b) if b.is_object() => {
            b["key"] = token.trim().into();
            b["v"] = crate::GAMEFA_VERSION.trim().into();
            b["platform"] = "pc".into();
            c.post(url).json(&b)
        }
        _ => c.get(format!("{url}&key={}", token.trim())),
    };
    let r = r.timeout(Duration::from_secs(30)).send().map_err(|_| {
        vi_translator_core::gamefa_net::failed();
        "به سرور گیمفا وصل نشد؛ اینترنت را بررسی کنید.".to_string()
    })?;
    let code = r.status().as_u16();
    Ok((code, r.json::<serde_json::Value>().unwrap_or_default()))
}

pub fn support_replies(token: &str) -> Result<serde_json::Value, String> {
    let r = reqwest::blocking::Client::new()
        .get(format!("{}/replies?key={}", vi_translator_core::gamefa_net::base(), token.trim()))
        .timeout(Duration::from_secs(30))
        .send()
        .map_err(|e| e.to_string())?;
    r.json::<serde_json::Value>().map_err(|e| e.to_string())
}

/// The system's name in reports and the stats (0.2.32: Gamefa for Mac is the same app).
pub fn os_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(windows) {
        "Windows"
    } else {
        "Linux"
    }
}

/// The way of taking the picture last said by `seen` (0.2.32).
static SAID_HOW: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// A game's picture now taken another way than last said (0.2.32: said at once, not 3 hours later, as most games are
/// shorter than that).
pub fn how_changed() -> bool {
    let now = crate::capture::LAST_CAPTURE_HOW.lock().map(|s| s.clone()).unwrap_or_default();
    !now.is_empty() && *SAID_HOW.lock().unwrap_or_else(|e| e.into_inner()) != now
}

/// Gamefa PC 0.1.18 (owner 2026-11-23: "in the plugin's report the total users of Windows, Android and TV"): the app
/// says it was opened (gtr /me with p=pc: the member, the version, "Windows"), so its users are counted as Windows'.
/// (0.1.40: whether the site no longer knows this key; 0.2.67: with why)
pub fn seen(token: &str, version: &str) -> Option<String> {
    // (0.2.32: with the remote in use and how the last game's picture was taken: "own" = the remote's own frames, no
    // blinking; "window" = a picture of its window, the old remote's way that blinked)
    let raw = crate::capture::LAST_CAPTURE_HOW.lock().map(|s| s.clone()).unwrap_or_default();
    *SAID_HOW.lock().unwrap_or_else(|e| e.into_inner()) = raw.clone();
    let how = match raw.as_str() {
        "" => "-",
        "the remote's own frames" => "own",
        "the window's own picture" => "window",
        "windows capture" => "wgc",
        "windows capture, framed" => "wgc-framed",
        "screen" => "screen",
        _ => "other",
    };
    let d = format!("{} {}, r{}, {}", os_name(), std::env::consts::ARCH, crate::gamefa_ps5::chiaki_in_use(&crate::data_dir()), how);
    // (this reqwest has no .query(): the device's text percent-encoded by hand)
    let enc: String = d.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    reqwest::blocking::Client::new()
        .get(format!("{}/me?key={}&v={}&d={}&p=pc", vi_translator_core::gamefa_net::base(), token.trim(), version.trim(), enc))
        .timeout(Duration::from_secs(30))
        .send()
        .ok()
        .and_then(|r| gone_text(r.status().as_u16(), &r.json::<serde_json::Value>().unwrap_or_default()))
}

/// Gamefa PC 0.2.58 (owner 2026-12-23: "a statistic of how many hours each game was played"): a minute in which the game was read, told
/// as the phone tells it (gtr /beat): Windows' hours were never counted.
pub fn minute(token: &str, version: &str, game: &str) {
    let reads = vi_translator_core::perf::perf_status()["read"]["n"].as_u64().unwrap_or(0);
    if reads < 20 || token.trim().is_empty() {
        return;
    }
    let _ = reqwest::blocking::Client::new()
        .post(format!("{}/beat", vi_translator_core::gamefa_net::base()))
        .timeout(Duration::from_secs(15))
        .json(&serde_json::json!({ "key": token.trim(), "seconds": 60, "platform": "pc", "v": version.trim(), "device": os_name(), "game": game }))
        .send();
}

/// Gamefa PC 0.1.40 (owner 2026-11-24: "when it happens, the app logs out by itself and the login page comes"): the key
/// the site no longer knows (a login on a sixth device drops the oldest; «خروج» elsewhere) is forgotten here, as
/// «خروج» does (the site has already forgotten it), and the page shows the login screen with why.
pub fn key_rejected(app: &AppHandle, cfg: &Arc<Mutex<Config>>, config_path: &PathBuf, data: &Path, why: &str) {
    {
        let mut c = cfg.lock().unwrap();
        if c.libre_key.is_empty() {
            return;
        }
        c.libre_key.clear();
        let _ = c.save(config_path);
        let _ = app.emit("config", &c.redacted());
    }
    let _ = std::fs::remove_file(account_path(data));
    let _ = app.emit("gamefa-logged-out", why);
}

pub fn reply_seen(token: &str, id: i64) {
    let _ = reqwest::blocking::Client::new()
        .post(format!("{}/reply-seen", vi_translator_core::gamefa_net::base()))
        .timeout(Duration::from_secs(30))
        .json(&serde_json::json!({ "key": token, "id": id }))
        .send();
}

/// A PSN account number as chiaki-ng wants it: its 8 bytes, little-endian, in base64 (as the phone app does)
pub fn account_b64(n: u64) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(n.to_le_bytes())
}

/// Gamefa (owner 2026-11-22: "no capture card; I want Remote Play with my second account" - without Sony's
/// sign-in): a PSN Online ID -> its account ID, by gamefa.com (gft-app-login's msg/psn, the member's key), as
/// chiaki-ng's «PSN Account-ID (base64)». Ok((online id, account id in base64)), or the site's message.
pub fn psn_lookup(token: &str, online_id: &str) -> Result<(String, String), String> {
    let r = reqwest::blocking::Client::new()
        .post(format!("{SITE}/wp-json/gfapp/v1/msg/psn"))
        // (0.1.78, F138: the site asks Sony through its relay, up to 30 s a call, 60 with a new Sony token)
        .timeout(Duration::from_secs(75))
        .header("X-Gfapp-Token", token)
        .json(&serde_json::json!({ "online_id": online_id }))
        .send()
        .map_err(|e| {
            if e.is_timeout() {
                "جواب سونی دیر آمد (اینترنت شما وصل است). یک دقیقه بعد دوباره «پیدا کردن حساب» را بزنید.".to_string()
            } else {
                "به سایت گیمفا وصل نشد. اینترنت را بررسی کنید؛ اگر VPN یا پراکسی روشن است، یک بار خاموشش کنید و دوباره امتحان کنید.".to_string()
            }
        })?;
    let code = r.status().as_u16();
    let j: serde_json::Value = r.json().unwrap_or_default();
    if code == 401 || code == 403 {
        return Err("ورود شما معتبر نیست؛ از «خروج» بیرون بیایید و دوباره وارد شوید.".into());
    }
    let id = j["account_id"].as_str().unwrap_or("").trim().to_string();
    if code != 200 || id.is_empty() {
        return Err(j["message"].as_str().map(String::from).unwrap_or_else(|| format!("پیدا نشد (کد {code}).")));
    }
    let n: u64 = id.parse().map_err(|_| "شمارهٔ حساب درست نبود.".to_string())?;
    Ok((j["online_id"].as_str().unwrap_or(online_id).to_string(), account_b64(n)))
}

/// "a%20b+c" -> "a b c" (the site's query is RFC 3986; a + is taken as a space too)
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|x| u8::from_str_radix(x, 16).ok());
                match h {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter_map(|kv| {
            let mut it = kv.splitn(2, '=');
            let k = it.next()?;
            Some((decode(k), decode(it.next().unwrap_or(""))))
        })
        .collect()
}

/// A small page in the browser after the login (Persian, like the site's).
fn page(ok: bool, text: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"fa\" dir=\"rtl\"><head><meta charset=\"utf-8\"><title>ورود به برنامهٔ گیمفا</title>\
         <style>body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0f1115;color:#e9ecf1;font-family:Tahoma,system-ui,sans-serif}}\
         .c{{width:min(420px,92vw);background:#181b22;border:1px solid #262b35;border-radius:18px;padding:28px 24px;text-align:center}}\
         h1{{font-size:20px;margin:6px 0 10px;color:{}}}p{{color:#a7afbd;line-height:1.9;font-size:14px;margin:0}}</style></head>\
         <body><div class=\"c\"><h1>{}</h1><p>{}</p></div></body></html>",
        if ok { "#7ce38b" } else { "#ff6b6b" },
        if ok { "ورود انجام شد" } else { "ورود انجام نشد" },
        text
    )
}

fn answer(mut s: &TcpStream, code: &str, body: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {code}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = s.flush();
}

/// The browser's request line: "GET /gfapp-login?token=…&state=…&name=… HTTP/1.1" -> the path and its query.
fn read_request(mut s: &TcpStream) -> Option<(String, HashMap<String, String>)> {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 8192];
    let mut got = Vec::new();
    while !got.windows(4).any(|w| w == b"\r\n\r\n") && got.len() < 16384 {
        let n = s.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&got);
    let line = head.lines().next()?;
    let target = line.split(' ').nth(1)?;
    let (path, q) = target.split_once('?').unwrap_or((target, ""));
    Some((path.to_string(), query(q)))
}

/// The key arrived (by the browser on 127.0.0.1 or by asking the site): kept, and the app told. Only once a login.
fn finish(app: &AppHandle, cfg: &Arc<Mutex<Config>>, config_path: &PathBuf, data: &Path, done: &std::sync::atomic::AtomicBool, token: String, name: String) {
    if done.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    keep(app, cfg, config_path, data, token, name);
}

/// The key kept and the app told (the window's login, or the app's own screens, 0.1.57).
pub fn keep(app: &AppHandle, cfg: &Arc<Mutex<Config>>, config_path: &PathBuf, data: &Path, token: String, name: String) {
    {
        let mut c = cfg.lock().unwrap();
        c.libre_key = token;
        let _ = c.save(config_path);
        let _ = app.emit("config", &c.redacted());
    }
    save_account(data, &Account { name: name.clone() });
    let _ = app.emit("gamefa-login", &name);
    if let Some(w) = app.get_webview_window(LOGIN_WINDOW) {
        let _ = w.close();
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Gamefa PC 0.1.57 (owner 2026-11-29: "the phone login a part of the app itself, not a site page loading"): one step of
/// the site's own login (gft-sms-login: phone, code, verify, password, register, setpass) through gft-app-login 1.9.8's
/// POST /wp-json/gfapp/v1/native, drawn by the app's own screens (ui/gamefa.js). The status and the site's answer; with
/// step "done" it carries the key.
pub fn native(step: &str, fields: &serde_json::Value) -> Result<(u16, serde_json::Value), String> {
    let mut body = serde_json::Map::new();
    if let Some(o) = fields.as_object() {
        for (k, v) in o {
            if let Some(t) = v.as_str() {
                body.insert(k.clone(), serde_json::Value::String(t.to_string()));
            }
        }
    }
    body.insert("step".into(), serde_json::Value::String(step.to_string()));
    let r = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?
        .post(format!("{SITE}/wp-json/gfapp/v1/native"))
        .timeout(Duration::from_secs(30))
        .header("User-Agent", format!("gamefa-pc/{}", env!("CARGO_PKG_VERSION")))
        .json(&serde_json::Value::Object(body))
        .send()
        .map_err(|_| "به سایت گیمفا وصل نشد؛ اینترنت را بررسی کنید و دوباره بزنید.".to_string())?;
    let code = r.status().as_u16();
    let j = r.json::<serde_json::Value>().unwrap_or(serde_json::Value::Null);
    Ok((code, j))
}

const LOGIN_WINDOW: &str = "gamefa-login";

/// Gamefa PC 0.1.57: the site's login (gft-sms-login: number, SMS code, sign-up with a username, like the site) in a
/// window of the app. Once logged in, the site's «ورود و بازگشت به برنامه» page is pressed by this window itself (only
/// here, never by a link) and its answer comes back to the app's own 127.0.0.1 (and /claim) as before.
fn login_window(app: &AppHandle, url: &str) -> Result<(), String> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    if let Some(w) = app.get_webview_window(LOGIN_WINDOW) {
        let _ = w.close();
        std::thread::sleep(Duration::from_millis(300));
    }
    let u = tauri::Url::parse(url).map_err(|e| e.to_string())?;
    WebviewWindowBuilder::new(app, LOGIN_WINDOW, WebviewUrl::External(u))
        .title("ورود به گیمفا")
        .inner_size(480.0, 780.0)
        .center()
        .initialization_script(
            "(function(){if(!/[?&]gfapp_login=1/.test(location.search))return;document.addEventListener('DOMContentLoaded',function(){\
             var f=document.querySelector('form[action*=\"gfapp_login\"]');if(f)f.submit();});})();",
        )
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Gamefa PC 0.1.24: «لغو» - the login now running stops (its browser page no longer counts).
pub fn cancel() {
    LOGIN_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Starts a login: the listener, then the browser at the site. `open` opens an address in the default browser.
///
/// Gamefa PC 0.1.24 (owner 2026-11-23: "the Windows login does not work: the site opens but does not come back to the
/// app, and it is very slow; when it fails the app seems hung: a timeout, or a way to close it and try again"): besides
/// the browser coming back to 127.0.0.1 (which a browser may refuse), the app asks the site every 2 seconds whether this
/// login was confirmed (gft-app-login 1.9.4 /wp-json/gfapp/v1/claim), so it comes back even when the browser does not;
/// a new login or «لغو» ends the one before; after 10 minutes "gamefa-login-failed" with what to do.
pub fn start(app: AppHandle, cfg: Arc<Mutex<Config>>, config_path: PathBuf, data: PathBuf, open: fn(&str) -> Result<(), String>, site: bool) -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let login_gen = LOGIN_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = l.local_addr().map_err(|e| e.to_string())?.port();
    let state = uuid::Uuid::new_v4().simple().to_string();
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    let done = Arc::new(AtomicBool::new(false));
    let until = Instant::now() + WAIT;
    // ---- asking the site (the way that does not need the browser to come back)
    {
        let (app, cfg, config_path, data, done, state) = (app.clone(), cfg.clone(), config_path.clone(), data.clone(), done.clone(), state.clone());
        std::thread::spawn(move || {
            let http = reqwest::blocking::Client::new();
            std::thread::sleep(Duration::from_secs(3));
            while Instant::now() < until && LOGIN_GEN.load(Ordering::SeqCst) == login_gen && !done.load(Ordering::SeqCst) {
                if let Ok(r) = http
                    .post(format!("{SITE}/wp-json/gfapp/v1/claim"))
                    .timeout(Duration::from_secs(15))
                    .json(&serde_json::json!({ "state": state }))
                    .send()
                {
                    if let Ok(j) = r.json::<serde_json::Value>() {
                        let token = j["token"].as_str().unwrap_or("").to_string();
                        if token.starts_with("gfa_") && token.len() <= 80 {
                            let name = j["name"].as_str().unwrap_or("").to_string();
                            finish(&app, &cfg, &config_path, &data, &done, token, name);
                            break;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            if !done.load(Ordering::SeqCst) && LOGIN_GEN.load(Ordering::SeqCst) == login_gen {
                let _ = app.emit(
                    "gamefa-login-failed",
                    "ورود در ۱۰ دقیقه کامل نشد. دوباره «ورود با حساب گیمفا» را بزنید و در سایت «ورود و بازگشت به برنامه» را بزنید.",
                );
            }
        });
    }
    // Gamefa PC 0.1.57 (owner 2026-11-29: "log in or sign up with the phone number and SMS code inside the app, exactly
    // like the site; the app never logs out by itself"): the site's own login page in a window of the app, not the
    // browser; only if that window cannot open, the browser as before
    let url = format!("{SITE}/?gfapp_login=1&state={state}&port={port}");
    // (0.1.61, «ورود از طریق سایت»: the browser itself, where the member may be logged in already)
    if site || login_window(&app, &url).is_err() {
        open(&url)?;
    }
    std::thread::spawn(move || {
        while Instant::now() < until && LOGIN_GEN.load(Ordering::SeqCst) == login_gen {
            let s = match l.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
            };
            let _ = s.set_nonblocking(false);
            let Some((path, q)) = read_request(&s) else { continue };
            if path != "/gfapp-login" {
                answer(&s, "404 Not Found", &page(false, "نشانی نادرست است."));
                continue;
            }
            let token = q.get("token").cloned().unwrap_or_default();
            if q.get("state").map(String::as_str) != Some(state.as_str()) || !token.starts_with("gfa_") || token.len() > 80 {
                answer(&s, "400 Bad Request", &page(false, "این ورود از همین برنامه شروع نشده بود؛ در برنامهٔ گیمفا دوباره «ورود با حساب گیمفا» را بزنید."));
                continue;
            }
            let name = q.get("name").cloned().unwrap_or_default();
            answer(&s, "200 OK", &page(true, "به برنامهٔ گیمفا روی کامپیوتر برگردید؛ این صفحه را می‌توانید ببندید."));
            finish(&app, &cfg, &config_path, &data, &done, token, name);
            break;
        }
    });
    Ok(())
}

/// Logs out: the key is forgotten on the site (best effort) and here.
pub fn logout(app: &AppHandle, cfg: &Arc<Mutex<Config>>, config_path: &PathBuf, data: &Path) {
    let token = std::mem::take(&mut cfg.lock().unwrap().libre_key);
    if !token.is_empty() {
        let t = token.clone();
        std::thread::spawn(move || {
            let _ = reqwest::blocking::Client::new()
                .post(format!("{SITE}/wp-json/gfapp/v1/logout"))
                .timeout(Duration::from_secs(10))
                .json(&serde_json::json!({ "token": t }))
                .send();
        });
    }
    {
        let c = cfg.lock().unwrap();
        let _ = c.save(config_path);
        let _ = app.emit("config", &c.redacted());
    }
    let _ = std::fs::remove_file(account_path(data));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_sites_query() {
        let q = query("token=gfa_ab12&state=xyz&name=%D8%B9%D9%84%DB%8C%20Ali");
        assert_eq!(q["token"], "gfa_ab12");
        assert_eq!(q["state"], "xyz");
        assert_eq!(q["name"], "علی Ali");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("a+b"), "a b");
    }
}

/// The member's subscription, as gamefa's server says it (gtr 0.58.0, GET /sub), kept in gamefa-sub.json so a PC without the
/// internet keeps the last answer. Gamefa PC 0.2.48 (owner 2026-12-23: "nobody may use it for free, all must buy a
/// subscription", and "bought on the phone, it did not come to Windows"): before, gamefa.com's msg/me was asked, which knows
/// only «free for all». `free`: the owner's switch is not on (the test app: always on for the accounts that try it).
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Sub {
    /// may translate now
    pub active: bool,
    pub free: bool,
    pub until: i64,
    /// until when a receipt that still waits opens the app (0: none)
    pub trial: i64,
    /// 0.2.56: a newcomer's free hours (gtr 0.61.0): given now, and begun (they count from the first login after the installation)
    pub newcomer: bool,
    pub begun: bool,
    pub waiting: bool,
    /// the shop is open to this member
    pub open: bool,
    /// nothing heard from the server for too long: the internet is needed once
    pub stale: bool,
    pub offline_days: i64,
    /// when the server last answered (unix seconds; 0 = never)
    pub checked: i64,
    /// 0.2.88: the member's subscription number (gtr 0.84.0), shown under the account; 0: not told yet
    pub number: i64,
}

impl Default for Sub {
    fn default() -> Self {
        Sub { active: true, free: true, until: 0, trial: 0, newcomer: false, begun: false, waiting: false, open: false, stale: false, offline_days: 14, checked: 0, number: 0 }
    }
}

/// How long the last «free for all» is believed without a word from the server.
const FREE_DAYS: i64 = 30;

impl Sub {
    /// What the last answer means now: a subscription ends by itself, and an answer is not good for ever.
    fn at(mut self, now: i64) -> Sub {
        let days = if self.free { FREE_DAYS } else { self.offline_days.clamp(1, 60) };
        // (a clock put back to before the last answer is no answer either; a day's difference is nothing)
        self.stale = now - self.checked > days * 86400 || self.checked - now > 86400;
        self.active = !self.stale && (self.free || self.until > now);
        self
    }

    /// The server's answer; None when it said nothing about the subscription.
    fn of(code: u16, j: &serde_json::Value, now: i64) -> Option<Sub> {
        match code {
            200 if j["ok"] == true => Some(Sub {
                free: !j["required"].as_bool().unwrap_or(false),
                until: j["until"].as_i64().unwrap_or(0),
                trial: j["trial"].as_i64().unwrap_or(0),
                newcomer: j["newcomer"]["until"].as_i64().unwrap_or(0) > now,
                begun: j["newcomer"]["start"].as_i64().unwrap_or(0) > 0,
                waiting: j["waiting"].as_bool().unwrap_or(false),
                offline_days: j["offline_days"].as_i64().unwrap_or(14),
                open: true,
                checked: now,
                number: j["number"].as_i64().unwrap_or(0),
                ..Sub::default()
            }),
            // (not open to this member yet: the translation is free for all)
            404 if j.is_object() => Some(Sub { checked: now, ..Sub::default() }),
            _ => None,
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn sub_path(data: &Path) -> PathBuf {
    data.join("gamefa-sub.json")
}

fn save_sub(data: &Path, s: &Sub) {
    if let Ok(t) = serde_json::to_string(s) {
        let _ = std::fs::write(sub_path(data), t);
    }
}

pub fn load_sub(data: &Path) -> Sub {
    let now = unix_now();
    let mut s: Sub = std::fs::read_to_string(sub_path(data)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if s.checked == 0 {
        // (never answered: counted from now)
        s.checked = now;
        save_sub(data, &s);
    }
    let s = s.at(now);
    crate::config::GAMEFA_NO_SUB.store(!s.active, std::sync::atomic::Ordering::Relaxed);
    s
}

/// Asks gamefa's server; the last answer kept when it does not answer.
pub fn sub_check(data: &Path, token: &str) -> Sub {
    if token.trim().is_empty() {
        return load_sub(data);
    }
    if let Ok((code, j)) = sub_ask(token, None, false) {
        if let Some(s) = Sub::of(code, &j, unix_now()) {
            save_sub(data, &s);
        }
    }
    load_sub(data)
}

#[cfg(test)]
mod sub_tests {
    use super::*;
    use serde_json::json;

    /// 0.2.88: the subscription number, shown under the account, is kept between runs; an older server or file has none
    #[test]
    fn the_members_number_is_kept() {
        let s = Sub::of(200, &json!({"ok": true, "number": 219872}), 5).unwrap();
        assert_eq!(serde_json::from_value::<Sub>(serde_json::to_value(&s).unwrap()).unwrap().number, 219872);
        assert_eq!(Sub::of(200, &json!({"ok": true}), 5).unwrap().number, 0);
        assert_eq!(serde_json::from_value::<Sub>(json!({"until": 7})).unwrap().number, 0);
    }

    #[test]
    fn the_games_help_says_the_servers_own_words() {
        assert_eq!(help_answer(200, json!({"text": "برو سمت در."})).unwrap()["text"], "برو سمت در.");
        assert_eq!(help_answer(429, json!({"error": "بعدی از ساعت ۱۸:۰۰"})).unwrap_err(), "بعدی از ساعت ۱۸:۰۰");
        assert!(help_answer(502, serde_json::Value::Null).unwrap_err().contains("دوباره"));
        assert!(help_answer(400, json!({"error": "bad"})).unwrap_err().contains("دوباره"));
    }

    /// F219: "log in first" beside the plan: the login had ended, another computer had taken its place
    #[test]
    fn a_login_that_ended_says_why() {
        assert_eq!(gone_text(403, &json!({ "error": "e", "gone": { "kind": "pc", "moved": true, "text": "روی یک کامپیوتر دیگر" } })).as_deref(), Some("روی یک کامپیوتر دیگر"));
        // (a server from before gtr 0.74.0)
        assert!(gone_text(403, &json!({ "ok": false })).unwrap().contains("دوباره"));
        // (the CDN's or the network's own page, and every other answer: no word on the login)
        assert!(gone_text(403, &json!(null)).is_none() && gone_text(402, &json!({ "error": "e" })).is_none() && gone_text(200, &json!({ "ok": true })).is_none() && gone_text(0, &json!(null)).is_none());
    }

    #[test]
    fn the_servers_word_on_the_subscription() {
        let now = 1_800_000_000;
        let s = |code, j: serde_json::Value| Sub::of(code, &j, now).map(|s| s.at(now));
        // bought on the phone: open here too
        let a = s(200, json!({"ok": true, "required": true, "until": now + 86400 * 180, "trial": 0, "offline_days": 14})).unwrap();
        assert!(a.active && !a.free && a.open);
        // without one: closed; not required yet: open
        assert!(!s(200, json!({"ok": true, "required": true, "until": 0})).unwrap().active);
        assert!(s(200, json!({"ok": true, "required": false, "until": 0})).unwrap().active);
        assert!(s(404, json!({"ok": false})).unwrap().active);
        // no answer, or an error of the network's: nothing said
        assert!(s(0, json!(null)).is_none() && s(502, json!(null)).is_none() && s(404, json!(null)).is_none() && s(403, json!({})).is_none());
        // it ends by itself, also without the internet; and the last answer is not good for ever, nor with the clock put back
        assert!(!a.clone().at(now + 86400 * 13).stale && a.clone().at(now + 86400 * 13).active);
        assert!(a.clone().at(now + 86400 * 15).stale && !a.clone().at(now + 86400 * 15).active);
        assert!(!a.clone().at(now - 86400 * 3).active);
        // a newcomer's free hours (0.2.56): open, and known from a receipt's hours; none once a receipt is sent
        let n = s(200, json!({"ok": true, "required": true, "until": now + 43200, "trial": now + 43200, "newcomer": {"until": now + 43200, "start": 0}})).unwrap();
        assert!(n.active && n.newcomer && !n.begun && !n.waiting);
        let n = s(200, json!({"ok": true, "required": true, "until": now + 600, "trial": now + 600, "newcomer": {"until": now + 600, "start": now - 60}})).unwrap();
        assert!(n.active && n.newcomer && n.begun);
        assert!(!s(200, json!({"ok": true, "required": true, "until": now + 600, "trial": now + 600, "waiting": true, "newcomer": null})).unwrap().newcomer);
        let hours = Sub { until: now + 3600, trial: now + 3600, ..a };
        assert!(hours.clone().at(now + 3500).active && !hours.at(now + 3700).active);
    }
}

/// Gamefa PC 0.1.35 (owner 2026-11-24: "a forced update in the apps: one day we may want it; until updated, the app
/// does not open"): the lowest version that may be used, from gtr's /dl/min.json ("pc"), and its message; the last
/// answer kept in gamefa-min.json, so turning the internet off does not get round it. "0.0.0": nothing forced.
pub fn min_version(data: &Path) -> (String, String) {
    let path = data.join("gamefa-min.json");
    let got = reqwest::blocking::Client::new()
        .get(format!("{}/dl/min.json", vi_translator_core::gamefa_net::base()))
        .timeout(Duration::from_secs(15))
        .send()
        .ok()
        .filter(|r| r.status().is_success())
        .and_then(|r| r.json::<serde_json::Value>().ok());
    let j = match got {
        Some(j) => {
            let _ = std::fs::write(&path, j.to_string());
            j
        }
        None => std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
    };
    (j["pc"].as_str().unwrap_or("0.0.0").to_string(), j["msg"].as_str().unwrap_or("").to_string())
}
