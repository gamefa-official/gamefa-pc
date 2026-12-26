//! Auto-update: "Version X is available — Update now".
//!
//! On start (after a short wait) and every hour, the app asks GitHub for the latest release of
//! the app. If it is newer than this build, the window shows a banner. "Update now" downloads this
//! platform's executable and its signature, checks the signature against the public key built in
//! below (the private key exists only as a secret of the release workflow), puts the new
//! executable in place of the running one (the old one is moved aside as "<name>.old" and removed
//! on the next start) and restarts. Anything that doesn't check out leaves the app as it is.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::config::Config;

/// Where releases are published.
const RELEASES: &str = "https://api.github.com/repos/vi-translator/vi-translator-desktop/releases/latest";
/// Gamefa (owner 2026-11-22: "the Windows app updates itself too"): the newest Gamefa PC is described on gamefa's
/// game server (~/.gamefa-translator/send-pc.sh writes it): {"version","url","mirror","sig","sha256","notes"}
/// (Gamefa for Mac, 0.2.32: its own mac.json, the same version as Windows' (one code, both built together))
const GAMEFA_DL: [&str; 4] = ["https://app.diginoy.com/dl", "https://app2.gamefa.net/dl", "https://app.gamefa.com/dl", "https://play.gamefa.com/gtr/dl"];
/// The Ed25519 key Gamefa PC's files are signed with (its private half only in ~/.gamefa-translator/pc-update-key.pem)
const GAMEFA_KEY: &str = "zupP7gF0zYAKcTrbNXFzi3+6MZzGfgjX1KWhcjKplrc=";
/// Ed25519 public key that release files are signed with, and the check (in the core: page
/// scripts are signed with the same key).
pub(crate) use vi_translator_core::sign::{PUBLIC_KEY, verify};
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
/// Gamefa (owner 2026-11-23: "the apps have come far and updates get fewer: check every 12 hours"): pc.json read at
/// most this often (kept across starts in update-checked beside the settings); «بررسی به‌روزرسانی» asks at once
const GAMEFA_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
/// how often the background thread looks whether the 12 hours have passed
const GAMEFA_LOOK: Duration = Duration::from_secs(30 * 60);

/// The release file for this platform: vi-translator-<windows|linux|macos>-<x64|arm64>[.exe]
pub fn asset_name() -> String {
    if cfg!(target_os = "macos") {
        return "gamefa-mac-universal.zip".into(); // (Gamefa.app zipped by ditto, Apple silicon and Intel in one)
    }
    let os = if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "macos" } else { "linux" };
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    format!("gamefa-pc-{os}-{arch}{}", if cfg!(windows) { ".exe" } else { "" })
}

/// "1.2.3" or "v1.2.3" -> (1, 2, 3)
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u64>().ok());
    let r = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(r)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    pub notes: String,
    /// The release's page (where VI Translator.app's new .dmg is).
    pub page: String,
    /// Running as VI Translator.app: the update is the new .dmg, from `page` (`in_app_bundle`).
    pub app_bundle: bool,
    #[serde(skip)]
    pub url: String,
    #[serde(skip)]
    pub sig_url: String,
    /// Gamefa: the signature itself (base64), from pc.json
    #[serde(skip)]
    pub sig: String,
}

/// The newest release, if it is newer than `current` and has a file (and signature) for this platform.
pub fn newer_release(json: &serde_json::Value, current: &str) -> Option<Update> {
    let tag = json["tag_name"].as_str()?;
    if json["draft"].as_bool() == Some(true) || json["prerelease"].as_bool() == Some(true) {
        return None;
    }
    if parse_version(tag)? <= parse_version(current)? {
        return None;
    }
    let assets = json["assets"].as_array()?;
    let url_of = |name: &str| {
        assets.iter().find(|a| a["name"].as_str() == Some(name)).and_then(|a| a["browser_download_url"].as_str()).map(String::from)
    };
    let name = asset_name();
    Some(Update {
        version: tag.trim_start_matches('v').to_string(),
        notes: json["body"].as_str().unwrap_or("").chars().take(2000).collect(),
        page: json["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
        app_bundle: in_app_bundle(),
        url: url_of(&name)?,
        sig_url: url_of(&format!("{name}.sig"))?,
        sig: String::new(),
    })
}

/// What a release file's signature (`.sig`) signs: what it's for, the file's name (its system), the
/// version and the file's SHA-256. So a signed file can't pass for another version (an older one)
/// or another system's, and nothing else signed with the same key (a page script) for an update.
pub fn signed_text(asset: &str, version: &str, data: &[u8]) -> String {
    use sha2::Digest as _;
    format!("gamefa-pc-update-v1\n{asset}\n{version}\n{:x}\n", sha2::Sha256::digest(data))
}

fn http() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("gamefa-pc/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        .build()
        .expect("http client")
}

/// The latest release, if newer than this build. Gamefa: gamefa's pc.json, against Gamefa PC's own version; with
/// «نسخهٔ آزمایشی (بتا)» on, pc-beta.json when that is newer. A downloaded version no longer offered (a beta taken back,
/// or betas switched off) is thrown away.
pub fn check(data: &Path) -> Result<Option<Update>> {
    let _ = RELEASES; // (vi-translator's GitHub: not asked)
    if crate::TEST {
        return Ok(None); // Gamefa PC Test: a new test is installed with its own Setup, never Gamefa's update
    }
    let name = if cfg!(target_os = "macos") { "mac" } else { "pc" };
    let Some(all) = read_offer(&format!("{name}.json"))? else { return Ok(None) }; // nothing published yet
    if let Some(v) = all["version"].as_str() {
        let _ = std::fs::write(data.join("public-version"), format!("{} {v}", crate::GAMEFA_VERSION.trim()));
    }
    // (the beta's file not read: everyone's version, as if there were no beta)
    let beta = if crate::gamefa::beta(data) { read_offer(&format!("{name}-beta.json")).ok().flatten() } else { None };
    let j = offered(all, beta);
    let cur = crate::GAMEFA_VERSION.trim();
    let _ = std::fs::write(data.join("update-news.json"), j["news"].to_string());
    if let Some(v) = j["version"].as_str() {
        drop_withdrawn(data, v);
        if crate::gamefa::beta_back(data) {
            if goes_back(v, cur) {
                return Ok(update_of(&j));
            }
            // (on everyone's version again)
            let mut p = crate::gamefa::load_prefs(data);
            p.beta_back = false;
            crate::gamefa::save_prefs(data, &p);
        }
    }
    Ok(gamefa_newer(&j, cur))
}

/// F266 (support #1765: "before installing, write what this version adds"): `news`, the server's {version: [lines]}, for whoever has
/// `cur` and is offered `to`: [[version, [lines]]], every version between, the newest first; none when going back.
pub fn news(news: &serde_json::Value, cur: &str, to: &str) -> Vec<(String, Vec<String>)> {
    let (Some(cur), Some(to), Some(all)) = (parse_version(cur), parse_version(to), news.as_object()) else { return Vec::new() };
    let mut v: Vec<_> = all.iter().filter_map(|(k, l)| parse_version(k).filter(|v| *v > cur && *v <= to).map(|v| (v, k, l))).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|(_, k, l)| (k.clone(), l.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect())).collect()
}

/// The version that asked last, and everyone's version as the server named it then.
fn heard(data: &Path) -> (String, String) {
    let s = std::fs::read_to_string(data.join("public-version")).unwrap_or_default();
    let mut it = s.split_whitespace().map(str::to_string);
    (it.next().unwrap_or_default(), it.next().unwrap_or_default())
}

/// 0.2.70 (owner 2026-12-25: "the version's number under Gamefa: if it is a beta, write so beside it"): this version is
/// newer than everyone's. The same file is later everyone's: the word then goes by itself. What an older version had
/// heard says nothing about this one.
pub fn is_beta(data: &Path) -> bool {
    let (by, all) = heard(data);
    let cur = crate::GAMEFA_VERSION.trim();
    !crate::TEST && by == cur && goes_back(&all, cur)
}

/// `v` is older than `cur`, this one: a beta left for everyone's version.
pub fn goes_back(v: &str, cur: &str) -> bool {
    parse_version(v).zip(parse_version(cur)).is_some_and(|(v, cur)| v < cur)
}

/// One of the update files (pc.json, mac.json, their -beta) from the first of gamefa's addresses that answers; None: 404.
fn read_offer(file: &str) -> Result<Option<serde_json::Value>> {
    let t = now_secs();
    // (0.2.21, owner 2026-12-16: "could not reach gamefa's server": every address of it, each once; why each failed is kept)
    let mut why = String::new();
    for base in GAMEFA_DL {
        match http().get(format!("{base}/{file}?t={t}")).timeout(Duration::from_secs(12)).send() {
            Ok(r) if r.status().as_u16() == 404 => return Ok(None),
            Ok(r) if r.status().as_u16() < 500 => return Ok(Some(r.error_for_status()?.json()?)),
            Ok(r) => why += &format!("{base}: HTTP {}; ", r.status().as_u16()),
            Err(e) => why += &format!("{base}: {e:?}; "),
        }
    }
    anyhow::bail!("{why}")
}

/// Everyone's version, or the beta when it is newer (a finished beta is the same version).
fn offered(all: serde_json::Value, beta: Option<serde_json::Value>) -> serde_json::Value {
    let v = |j: &serde_json::Value| j["version"].as_str().and_then(parse_version);
    match beta {
        Some(b) if v(&b).zip(v(&all)).is_some_and(|(x, y)| x > y) => b,
        _ => all,
    }
}

/// The downloaded versions newer than `offered`, the newest there is to have: taken back, they go.
fn drop_withdrawn(data: &Path, offered: &str) {
    let Some(top) = parse_version(offered) else { return };
    for e in std::fs::read_dir(ready_dir(data)).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        let v = n.strip_prefix("gamefa-pc-").and_then(|x| x.strip_suffix(".exe")).and_then(parse_version);
        if v.is_some_and(|v| v > top) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Gamefa: pc.json's version, if newer than `current` and with its file and signature.
pub fn gamefa_newer(j: &serde_json::Value, current: &str) -> Option<Update> {
    let v = j["version"].as_str()?;
    if parse_version(v)? <= parse_version(current)? {
        return None;
    }
    update_of(j)
}

fn update_of(j: &serde_json::Value) -> Option<Update> {
    let v = j["version"].as_str()?;
    Some(Update {
        version: v.to_string(),
        notes: j["notes"].as_str().unwrap_or("").chars().take(2000).collect(),
        page: "https://gamefa.net/app/".into(),
        app_bundle: false,
        url: j["url"].as_str()?.to_string(),
        sig_url: j["mirror"].as_str().unwrap_or("").to_string(),
        sig: j["sig"].as_str()?.to_string(),
    })
}

/// The releases, for a release without its own page.
const RELEASES_PAGE: &str = "https://github.com/vi-translator/vi-translator-desktop/releases/latest";

/// Running as VI Translator.app (the macOS .dmg's), not as the bare program. The app's program
/// can't be swapped for a release file: the app is signed as a whole (a new program, or the old one
/// left beside it, breaks its signature) and runs on both kinds of Mac (the release file is for
/// one). Its update is the new .dmg.
pub fn in_app_bundle() -> bool {
    std::env::current_exe().ok().is_some_and(|p| is_app_bundle_exe(&p))
}

fn is_app_bundle_exe(exe: &Path) -> bool {
    exe.to_str().is_some_and(|s| s.contains(".app/Contents/MacOS/"))
}

/// Download, verify, swap the executable. Returns the path of the new executable (to restart).
pub fn install(u: &Update) -> Result<PathBuf> {
    if in_app_bundle() {
        return install_bundle(&fetch_checked(u)?);
    }
    let data = fetch_checked(u)?;
    let exe = std::env::current_exe()?;
    replace_exe(&exe, &data)?;
    Ok(exe)
}

/// Gamefa: `text` signed with Gamefa PC's key (gamefa-chiaki's zip too)
pub fn verify_gamefa(text: &str, sig: &str) -> Result<()> {
    verify(text.as_bytes(), sig, GAMEFA_KEY)
}

/// Gamefa PC 0.1.31 (owner 2026-11-24: "when a new version comes the PC shows no download percent, only «wait»; it must
/// write the percent"): the update's download as the window sees it - busy, its version, bytes got and in all.
pub static DL_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static DL_GOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static DL_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static DL_VERSION: Mutex<String> = Mutex::new(String::new());

/// {busy, version, got, total} for the window's bar
pub fn progress() -> serde_json::Value {
    use std::sync::atomic::Ordering::Relaxed;
    serde_json::json!({
        "busy": DL_BUSY.load(Relaxed),
        "version": DL_VERSION.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        "got": DL_GOT.load(Relaxed),
        "total": DL_TOTAL.load(Relaxed),
    })
}

/// one address read a piece at a time, the bytes counted for [progress]; 45 minutes at most (the file is ~55 MB:
/// the 5 minutes of http() cut every slow line off)
fn get_counted(url: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    use std::sync::atomic::Ordering::Relaxed;
    let c = reqwest::blocking::Client::builder()
        .user_agent(concat!("gamefa-pc/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(45 * 60))
        .build()?;
    let mut r = c.get(url).send()?.error_for_status()?;
    DL_GOT.store(0, Relaxed);
    DL_TOTAL.store(r.content_length().unwrap_or(0), Relaxed);
    let mut out = Vec::with_capacity(r.content_length().unwrap_or(0) as usize);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        DL_GOT.store(out.len() as u64, Relaxed);
    }
    Ok(out)
}

/// Gamefa: the update's file, downloaded and checked against Gamefa's key (nothing unchecked is kept).
fn fetch_checked(u: &Update) -> Result<Vec<u8>> {
    use std::sync::atomic::Ordering::Relaxed;
    *DL_VERSION.lock().unwrap_or_else(|e| e.into_inner()) = u.version.clone();
    DL_GOT.store(0, Relaxed);
    DL_TOTAL.store(0, Relaxed);
    DL_BUSY.store(true, Relaxed);
    // Gamefa: the game server first, then app.gamefa.com (pc.json's mirror, kept in sig_url)
    let got = match get_counted(&u.url) {
        Ok(d) => Ok(d),
        Err(e) if !u.sig_url.is_empty() => get_counted(&u.sig_url)
            // (Gamefa PC 0.1.39: the mirror under app.diginoy.com while app.gamefa.com does not answer)
            .or_else(|_| get_counted(&u.sig_url.replace(vi_translator_core::gamefa_net::MAIN, vi_translator_core::gamefa_net::BACKUP)))
            .with_context(|| format!("download ({e})")),
        Err(e) => Err(e).context("download"),
    };
    DL_BUSY.store(false, Relaxed);
    let data = got?;
    let _ = PUBLIC_KEY; // (vi-translator's key: page scripts only)
    verify(signed_text(&asset_name(), &u.version, &data).as_bytes(), &u.sig, GAMEFA_KEY)
        .context("the downloaded update is not signed by Gamefa for this version and system")?;
    Ok(data)
}

// ---- Gamefa (owner 2026-11-22: "automatic updates: downloaded as soon as published, and only «نصب» for the
// player, every time the app opens, until it is installed"), as the phone app's

/// where a downloaded, checked version waits to be installed
pub fn ready_dir(data: &Path) -> PathBuf {
    data.join("update")
}

/// The newest downloaded and checked version newer than this one (or older, on the way back from a beta): (version, its file).
pub fn ready(data: &Path) -> Option<(String, PathBuf)> {
    let cur = parse_version(crate::GAMEFA_VERSION.trim())?;
    let back = crate::gamefa::beta_back(data);
    let mut best: Option<((u64, u64, u64), String, PathBuf)> = None;
    for e in std::fs::read_dir(ready_dir(data)).ok()?.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        let Some(v) = n.strip_prefix("gamefa-pc-").and_then(|x| x.strip_suffix(".exe")) else { continue };
        let Some(pv) = parse_version(v) else { continue };
        if (pv > cur || (back && pv < cur)) && best.as_ref().map_or(true, |(b, _, _)| pv > *b) {
            best = Some((pv, v.to_string(), e.path()));
        }
    }
    best.map(|(_, v, p)| (v, p))
}

/// Download and check `u` into the waiting folder, once per version (older waiting versions removed).
pub fn download(u: &Update, data: &Path) -> Result<PathBuf> {
    // (the hourly check and the manual «بررسی به‌روزرسانی» may meet here: one download at a time)
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = ready_dir(data);
    std::fs::create_dir_all(&dir)?;
    let f = dir.join(format!("gamefa-pc-{}.exe", u.version));
    if f.exists() {
        return Ok(f);
    }
    let bytes = fetch_checked(u)?;
    let tmp = dir.join(format!("gamefa-pc-{}.part", u.version));
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &f)?;
    for e in std::fs::read_dir(&dir)?.flatten() {
        if e.path() != f {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(f)
}

/// Put a waiting version in place of the running program; returns the program's path (to restart).
pub fn install_ready(file: &Path) -> Result<PathBuf> {
    let data = std::fs::read(file).context("read the downloaded version")?;
    if in_app_bundle() {
        let exe = install_bundle(&data)?;
        let _ = std::fs::remove_file(file);
        return Ok(exe);
    }
    let exe = std::env::current_exe()?;
    replace_exe(&exe, &data)?;
    let _ = std::fs::remove_file(file);
    Ok(exe)
}

/// {version, ready (downloaded: only «نصب» left), back (everyone's version, older than this beta)}
pub fn offer(version: &str, ready: bool) -> serde_json::Value {
    serde_json::json!({ "version": version, "ready": ready, "back": goes_back(version, crate::GAMEFA_VERSION.trim()) })
}

/// what the window is told
fn tell(app: &AppHandle, version: &str, ready: bool) {
    let _ = app.emit("gamefa-update", offer(version, ready));
}

/// Gamefa: when pc.json was last read and the version it named ("<unix secs> <version>"), kept across starts.
fn last_check(data: &Path) -> (u64, String) {
    let s = std::fs::read_to_string(data.join("update-checked")).unwrap_or_default();
    let mut it = s.split_whitespace();
    (it.next().and_then(|t| t.parse().ok()).unwrap_or(0), it.next().unwrap_or("").to_string())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Gamefa's background check: a version downloaded before is offered at once (every start, until installed);
/// then pc.json is read at most every 12 hours (also across starts), and a newer version downloaded and checked
/// at once when automatic updates are on (the default), or offered with «دانلود و نصب» when they are off (a newer
/// version named last time and not yet downloaded is asked again at each look, so its bar comes back).
pub fn run_gamefa(app: AppHandle, cfg: Arc<Mutex<Config>>, found: Arc<Mutex<Option<Update>>>, data: PathBuf) {
    clean_up();
    if let Some((v, _)) = ready(&data) {
        tell(&app, &v, true);
    }
    std::thread::sleep(Duration::from_secs(10));
    loop {
        if cfg.lock().unwrap().update_check {
            let (t, named) = last_check(&data);
            let pending = parse_version(&named).zip(parse_version(crate::GAMEFA_VERSION.trim())).is_some_and(|(a, b)| a > b)
                && ready(&data).is_none();
            let first = heard(&data).0 != crate::GAMEFA_VERSION.trim(); // (just installed)
            if now_secs().saturating_sub(t) >= GAMEFA_EVERY.as_secs() || pending || first {
                if let Ok(r) = check(&data) {
                    let _ = app.emit("gamefa-beta-version", is_beta(&data));
                    let v = r.as_ref().map(|u| u.version.clone()).unwrap_or_default();
                    let _ = std::fs::write(data.join("update-checked"), format!("{} {}", now_secs(), v));
                    *found.lock().unwrap() = r.clone(); // (none: what was offered before was taken back)
                    if let Some(u) = r {
                        if crate::gamefa::auto_update(&data) && download(&u, &data).is_ok() {
                            tell(&app, &u.version, true);
                        } else {
                            tell(&app, &u.version, ready(&data).is_some_and(|(v, _)| v == u.version));
                        }
                    }
                }
            }
        }
        std::thread::sleep(GAMEFA_LOOK);
    }
}


/// Put `data` in place of the executable at `exe`: the running file is renamed (allowed on
/// Windows while it runs) and the new one written under the original name.
fn replace_exe(exe: &Path, data: &[u8]) -> Result<()> {
    let old = old_path(exe);
    let _ = std::fs::remove_file(&old);
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, data).context("write the new version")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(exe, &old).context("move the old version aside")?;
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::rename(&old, exe); // put the old one back
        bail!("put the new version in place: {e}");
    }
    Ok(())
}

/// Gamefa for Mac (0.2.32): the running Gamefa.app (…/Gamefa.app/Contents/MacOS/Gamefa -> …/Gamefa.app).
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

/// Gamefa for Mac (0.2.32): a checked zip of the new Gamefa.app (ditto -c -k --keepParent) unpacked beside the running
/// one and swapped in whole: the app is signed as a whole, so its program alone is never replaced. The old one is moved
/// aside (a running app can be) and removed at the next start. Returns the program to restart.
fn install_bundle(zip: &[u8]) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let bundle = bundle_of(&exe).context("Gamefa.app not found")?;
    let parent = bundle.parent().context("Gamefa.app's folder")?.to_path_buf();
    let work = parent.join(".gamefa-update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).context("Gamefa.app's folder is not writable: drag Gamefa into Applications, or install the new version from gamefa.net/app")?;
    let done = (|| -> Result<PathBuf> {
        let z = work.join("new.zip");
        std::fs::write(&z, zip)?;
        let st = std::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(&z).arg(work.join("x")).status()?;
        if !st.success() {
            bail!("unpack the new version");
        }
        let new_app = std::fs::read_dir(work.join("x"))?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app") && p.join("Contents/MacOS").is_dir())
            .context("no app in the new version")?;
        let old = bundle_old(&bundle);
        let _ = std::fs::remove_dir_all(&old);
        std::fs::rename(&bundle, &old).context("move the old version aside")?;
        if let Err(e) = std::fs::rename(&new_app, &bundle) {
            let _ = std::fs::rename(&old, &bundle); // the old one back
            bail!("put the new version in place: {e}");
        }
        let name = exe.file_name().context("program's name")?;
        let mut new_exe = bundle.join("Contents/MacOS").join(name);
        if !new_exe.exists() {
            // (a renamed program: the bundle's only one)
            if let Some(p) = std::fs::read_dir(bundle.join("Contents/MacOS"))?.flatten().map(|e| e.path()).find(|p| p.is_file()) {
                new_exe = p;
            }
        }
        Ok(new_exe)
    })();
    let _ = std::fs::remove_dir_all(&work);
    done
}

fn bundle_old(bundle: &Path) -> PathBuf {
    let mut p = bundle.as_os_str().to_owned();
    p.push(".old");
    PathBuf::from(p)
}

fn old_path(exe: &Path) -> PathBuf {
    let mut p = exe.as_os_str().to_owned();
    p.push(".old");
    PathBuf::from(p)
}

/// Remove what the last update left behind.
pub fn clean_up() {
    if let Some(b) = std::env::current_exe().ok().as_deref().and_then(bundle_of) {
        let _ = std::fs::remove_dir_all(bundle_old(&b));
        if let Some(p) = b.parent() {
            let _ = std::fs::remove_dir_all(p.join(".gamefa-update"));
        }
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&exe));
        let _ = std::fs::remove_file(exe.with_extension("new"));
    }
}

/// Background check: on start (after a minute) and every hour; tells the window when an update exists.
pub fn run(app: AppHandle, cfg: Arc<Mutex<Config>>, found: Arc<Mutex<Option<Update>>>) {
    clean_up();
    std::thread::sleep(Duration::from_secs(60));
    loop {
        if cfg.lock().unwrap().update_check {
            if let Ok(Some(u)) = check(&crate::data_dir()) {
                *found.lock().unwrap() = Some(u.clone());
                let _ = app.emit("update-available", &u);
            }
        }
        std::thread::sleep(CHECK_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_mac_app_from_the_bare_program() {
        use std::path::Path;
        assert!(super::is_app_bundle_exe(Path::new("/Applications/VI Translator.app/Contents/MacOS/vi-translator")));
        assert!(!super::is_app_bundle_exe(Path::new("/Users/me/Downloads/vi-translator-macos-arm64")));
        assert!(!super::is_app_bundle_exe(Path::new(r"C:\Users\me\vi-translator-windows-x64.exe")));
    }

    /// F236 (owner 2026-12-25): a beta only when newer than everyone's; one taken back is not installed.
    #[test]
    fn betas() {
        let n = serde_json::json!({ "0.2.75": ["a"], "0.2.77": ["c", "d"], "0.2.76": ["b"], "0.2.78": ["e"], "x": ["f"] });
        let said = |cur: &str, to: &str| super::news(&n, cur, to).into_iter().map(|(v, l)| format!("{v}:{}", l.join(","))).collect::<Vec<_>>().join(" ");
        assert_eq!(said("0.2.75", "0.2.77"), "0.2.77:c,d 0.2.76:b", "F266");
        assert_eq!(said("0.2.77", "0.2.75"), "");
        assert!(super::news(&serde_json::Value::Null, "0.2.75", "0.2.77").is_empty());
        let j = |v: &str| serde_json::json!({ "version": v });
        let v = |a: &str, b: Option<&str>| offered(j(a), b.map(j))["version"].as_str().unwrap().to_string();
        assert_eq!(v("0.2.68", Some("0.2.69")), "0.2.69");
        assert_eq!(v("0.2.9", Some("0.2.10")), "0.2.10");
        assert_eq!(v("0.2.70", Some("0.2.69")), "0.2.70");
        assert_eq!(v("0.2.68", Some("")), "0.2.68");
        assert_eq!(v("0.2.68", None), "0.2.68");
        let data = std::env::temp_dir().join(format!("gf-beta-{}", std::process::id()));
        std::fs::create_dir_all(ready_dir(&data)).unwrap();
        let f = |v: &str| ready_dir(&data).join(format!("gamefa-pc-{v}.exe"));
        std::fs::write(f("99.0.0"), b"x").unwrap();
        drop_withdrawn(&data, "99.0.0");
        assert_eq!(ready(&data).map(|r| r.0).as_deref(), Some("99.0.0"), "still offered: kept");
        drop_withdrawn(&data, "not a version");
        assert!(f("99.0.0").exists());
        drop_withdrawn(&data, "98.0.0");
        assert!(ready(&data).is_none(), "taken back: gone");
        let _ = std::fs::remove_dir_all(data);
    }

    /// owner 2026-12-25: "the version's number under Gamefa: if it is a beta, write so beside it"
    #[test]
    fn a_beta_says_so() {
        let cur = crate::GAMEFA_VERSION.trim();
        let data = std::env::temp_dir().join(format!("gf-says-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        assert!(!is_beta(&data), "not asked yet");
        let is = |s: String| {
            std::fs::write(data.join("public-version"), s).unwrap();
            is_beta(&data)
        };
        assert_eq!(is(format!("{cur} 0.0.1")), !crate::TEST);
        assert!(!is(format!("{cur} {cur}")), "everyone's now");
        assert!(!is(format!("{cur} 99.0.0")));
        assert!(!is("0.0.2 0.0.1".into()), "an older version's answer");
        let _ = std::fs::remove_dir_all(data);
    }

    /// owner 2026-12-25: "switching the beta off installs the last version published for everyone"
    #[test]
    fn back_from_a_beta() {
        assert!(goes_back("0.2.68", "0.2.69") && goes_back("0.2.9", "0.2.10"));
        assert!(!goes_back("0.2.69", "0.2.69") && !goes_back("0.2.70", "0.2.69") && !goes_back("", "0.2.69"));
        let data = std::env::temp_dir().join(format!("gf-back-{}", std::process::id()));
        std::fs::create_dir_all(ready_dir(&data)).unwrap();
        std::fs::write(ready_dir(&data).join("gamefa-pc-0.0.1.exe"), b"x").unwrap();
        let set = |beta, beta_back| crate::gamefa::save_prefs(&data, &crate::gamefa::Prefs { beta, beta_back, ..Default::default() });
        assert!(ready(&data).is_none(), "an older one is never offered by itself");
        set(false, true);
        assert_eq!(ready(&data).map(|r| r.0), (!crate::TEST).then(|| "0.0.1".to_string()));
        assert_eq!(offer("0.0.1", true)["back"], true);
        set(true, true);
        assert!(ready(&data).is_none(), "the beta on again: not offered");
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.10.0"), Some((0, 10, 0)));
        assert!(parse_version("v1.2").is_none() && parse_version("1.2.3-beta").is_none() && parse_version("1.2.3.4").is_none());
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
    }

    fn release(tag: &str, with_sig: bool) -> serde_json::Value {
        let name = asset_name();
        let mut assets = vec![serde_json::json!({ "name": name, "browser_download_url": "https://x/bin" })];
        if with_sig {
            assets.push(serde_json::json!({ "name": format!("{name}.sig"), "browser_download_url": "https://x/sig" }));
        }
        serde_json::json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": "notes", "assets": assets })
    }

    #[test]
    fn only_newer_signed_releases() {
        let u = newer_release(&release("v0.2.0", true), "0.1.0").expect("newer");
        assert_eq!((u.version.as_str(), u.url.as_str(), u.sig_url.as_str()), ("0.2.0", "https://x/bin", "https://x/sig"));
        assert!(newer_release(&release("v0.1.0", true), "0.1.0").is_none(), "same version");
        assert!(newer_release(&release("v0.0.9", true), "0.1.0").is_none(), "older");
        assert!(newer_release(&release("v0.2.0", false), "0.1.0").is_none(), "no signature: no update");
        let mut pre = release("v0.2.0", true);
        pre["prerelease"] = serde_json::json!(true);
        assert!(newer_release(&pre, "0.1.0").is_none(), "pre-release");
    }

    #[test]
    fn signatures() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        let b64 = base64::engine::general_purpose::STANDARD;
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = b64.encode(key.verifying_key().to_bytes());
        let data = b"new version";
        let sig = b64.encode(key.sign(data).to_bytes());
        assert!(verify(data, &sig, &public).is_ok());
        assert!(verify(b"tampered", &sig, &public).is_err(), "changed file");
        assert!(verify(data, &sig, PUBLIC_KEY).is_err(), "signed with another key");
        assert!(verify(data, "not base64!", &public).is_err());
    }

    #[test]
    fn swaps_the_executable() {
        let dir = std::env::temp_dir().join(format!("vit-upd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("vi-translator.exe");
        std::fs::write(&exe, b"old").unwrap();
        replace_exe(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod openssl_signature {
    /// A file signed the way the release workflow signs (`signed_text` of it, with openssl pkeyutl
    /// -sign -rawin, base64): set VIT_SIGNED_FILE to its path (its signature is next to it,
    /// "<path>.sig", and the file keeps its release name) and VIT_SIGNED_VERSION to its version.
    #[test]
    #[ignore]
    fn verifies_with_the_built_in_key() {
        // VIT_SIGNED_FILE: a release file (its .sig next to it); VIT_SIGNED_VERSION: its version
        let path = std::env::var("VIT_SIGNED_FILE").expect("VIT_SIGNED_FILE");
        let version = std::env::var("VIT_SIGNED_VERSION").expect("VIT_SIGNED_VERSION");
        let name = std::path::Path::new(&path).file_name().unwrap().to_string_lossy().to_string();
        let data = std::fs::read(&path).unwrap();
        let sig = std::fs::read_to_string(format!("{path}.sig")).unwrap();
        super::verify(super::signed_text(&name, &version, &data).as_bytes(), &sig, super::PUBLIC_KEY).unwrap();
        let mut bad = data.clone();
        bad[0] ^= 1;
        assert!(super::verify(super::signed_text(&name, &version, &bad).as_bytes(), &sig, super::PUBLIC_KEY).is_err());
    }

    #[test]
    fn a_signature_is_for_one_file_version_and_system() {
        use base64::Engine as _;
        use ed25519_dalek::Signer as _;
        let b64 = base64::engine::general_purpose::STANDARD;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let public = b64.encode(key.verifying_key().to_bytes());
        let data = b"the new version".to_vec();
        let sig = b64.encode(key.sign(super::signed_text("vi-translator-windows-x64.exe", "1.2.0", &data).as_bytes()).to_bytes());
        let ok = |asset: &str, version: &str, data: &[u8]| super::verify(super::signed_text(asset, version, data).as_bytes(), &sig, &public).is_ok();
        assert!(ok("vi-translator-windows-x64.exe", "1.2.0", &data));
        assert!(!ok("vi-translator-linux-x64", "1.2.0", &data), "another system's file");
        assert!(!ok("vi-translator-windows-x64.exe", "1.1.0", &data), "another version");
        assert!(!ok("vi-translator-windows-x64.exe", "1.2.0", b"something else"), "another file");
        // a signature of the bare file (what a page script's is) doesn't do
        let raw = b64.encode(key.sign(&data).to_bytes());
        assert!(super::verify(super::signed_text("vi-translator-windows-x64.exe", "1.2.0", &data).as_bytes(), &raw, &public).is_err());
    }
}
