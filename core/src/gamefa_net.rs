//! Gamefa PC 0.1.39 (owner 2026-11-24: "if app.gamefa.com is not found, the app checks app.diginoy.com; always two
//! addresses, if one breaks the second works - only when app.gamefa.com does not answer"): gamefa's server under its own
//! name, or its backup name for an hour after the first did not answer (no connection, a timeout, the CDN's 5xx) and the
//! backup did. Looked at every 10 minutes and whenever a request fails; back to the first as soon as it answers again.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

// (owner 2026-12-07: "the app's data from app.diginoy.com, gamefa.com out of it")
pub const MAIN: &str = "https://app.diginoy.com";
pub const BACKUP: &str = "https://app.gamefa.com";
const HOLD_SECS: u64 = 3600;

static BACKUP_UNTIL: AtomicU64 = AtomicU64::new(0);
static LAST_LOOK: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static LOOKING: AtomicBool = AtomicBool::new(false);

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// the address to use now
pub fn base() -> &'static str {
    if now() < BACKUP_UNTIL.load(Relaxed) { BACKUP } else { MAIN }
}

/// an app.gamefa.com address as it is now (a mirror)
pub fn swap(u: &str) -> String {
    if base() == BACKUP { u.replace(MAIN, BACKUP) } else { u.replace(BACKUP, MAIN) }
}

/// is this gamefa's server's answer saying the CDN could not reach it
pub fn cdn_failed(code: u16) -> bool {
    code == 502 || code == 504 || code >= 520
}

pub fn start() {
    if STARTED.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(|| loop {
        look(true);
        std::thread::sleep(Duration::from_secs(600));
    });
}

/// A request to gamefa's server failed: look again (at most once a minute).
pub fn failed() {
    std::thread::spawn(|| look(false));
}

fn look(force: bool) {
    let t = now();
    if !force && t.saturating_sub(LAST_LOOK.load(Relaxed)) < 60 {
        return;
    }
    if LOOKING.swap(true, Relaxed) {
        return;
    }
    LAST_LOOK.store(t, Relaxed);
    if answers(MAIN) {
        BACKUP_UNTIL.store(0, Relaxed);
    } else if answers(BACKUP) {
        BACKUP_UNTIL.store(now() + HOLD_SECS, Relaxed);
    }
    LOOKING.store(false, Relaxed);
}

/// the server answers (any answer but the CDN's own 5xx)
fn answers(base: &str) -> bool {
    let Ok(c) = reqwest::blocking::Client::builder().timeout(Duration::from_secs(8)).build() else { return false };
    match c.get(format!("{base}/dl/min.json")).send() {
        Ok(r) => r.status().as_u16() < 500,
        Err(_) => false,
    }
}
