//! Gamefa PC 0.1.39 (owner 2026-11-24: "always two addresses, if one breaks the second works"): gamefa's server by the
//! first of its addresses that answers; looked at every 10 minutes and whenever a request fails, back to the first as soon
//! as it answers again. 0.2.47 (owner 2026-12-22: "two servers, the player can choose the server"): server 1 (Iran; two
//! names, the second through the CDN) and server 2 (Turkey: the same translations and voices, all that is new made by
//! server 1). The choice says which goes first; the other takes over by itself when it does not answer; "auto" measures both.
//! 0.2.60 (owner 2026-12-23: "one more address; app.diginoy.com and app2.diginoy.com first, then app2.gamefa.net, the last
//! app.gamefa.com"): NET is server 2 under a name of another domain, for the day diginoy.com does not work.
//! 0.2.88 (owner 2027-01-01): INFO, server 2 once more, under a domain whose DNS is with another company than all the others'.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

// (owner 2026-12-07: "the app's data from app.diginoy.com, gamefa.com out of it")
pub const MAIN: &str = "https://app.diginoy.com";
pub const BACKUP: &str = "https://app.gamefa.com";
pub const TURKEY: &str = "https://app2.diginoy.com";
pub const NET: &str = "https://app2.gamefa.net";
pub const INFO: &str = "https://app.gamefa.info";
const ALL: [&str; 5] = [MAIN, TURKEY, NET, INFO, BACKUP];

static NOW: AtomicUsize = AtomicUsize::new(0);
/// 0 = server 1 first, 1 = server 2 first, 2 = by itself
static CHOICE: AtomicUsize = AtomicUsize::new(0);
static MS: Mutex<BTreeMap<&'static str, i64>> = Mutex::new(BTreeMap::new());
static LAST_LOOK: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static LOOKING: Mutex<()> = Mutex::new(());

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// the address to use now
pub fn base() -> &'static str {
    ALL[NOW.load(Relaxed).min(ALL.len() - 1)]
}

/// one of gamefa's own addresses as it is now (a mirror)
pub fn swap(u: &str) -> String {
    match ALL.iter().find(|a| u.starts_with(**a)) {
        Some(a) => format!("{}{}", base(), &u[a.len()..]),
        None => u.to_string(),
    }
}

/// is this gamefa's server's answer saying the CDN could not reach it
pub fn cdn_failed(code: u16) -> bool {
    code == 502 || code == 504 || code >= 520
}

/// the player's choice: "ir", "tr" or "auto" (kept by the app; only the test app shows it for now)
pub fn choice() -> &'static str {
    ["ir", "tr", "auto"][CHOICE.load(Relaxed).min(2)]
}

pub fn set_choice(c: &str) {
    CHOICE.store(match c { "tr" => 1, "auto" => 2, _ => 0 }, Relaxed);
}

/// a new choice, with both servers looked at before it returns (not on the window's thread)
pub fn choose(c: &str) {
    set_choice(c);
    look(true);
}

/// the choice, the server used now and its last measure, for the page and support reports
pub fn status() -> serde_json::Value {
    let ms = MS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    serde_json::json!({ "choice": choice(), "now": if base() == TURKEY || base() == NET || base() == INFO { "tr" } else { "ir" }, "url": base(), "ms": ms.get(base()), "all": ms })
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
    let _one = LOOKING.lock().unwrap_or_else(|e| e.into_inner());
    let t = now();
    if !force && t.saturating_sub(LAST_LOOK.load(Relaxed)) < 60 {
        return;
    }
    LAST_LOOK.store(t, Relaxed);
    let to = pick(choice(), base(), |a| {
        let ms = measure(a);
        MS.lock().unwrap_or_else(|e| e.into_inner()).insert(a, ms);
        ms
    });
    NOW.store(ALL.iter().position(|a| *a == to).unwrap_or(0), Relaxed);
}

/// The address to use: `measured` gives an address's ms, -1 for no answer. The first of the choice's order that answers;
/// "auto": server 2 only when it is clearly faster (a quarter and 20 ms), so it does not go back and forth.
fn pick(choice: &str, now: &'static str, mut measured: impl FnMut(&'static str) -> i64) -> &'static str {
    if choice != "auto" {
        let order = if choice == "tr" { [TURKEY, MAIN, NET, INFO, BACKUP] } else { [MAIN, TURKEY, NET, INFO, BACKUP] };
        return order.into_iter().find(|a| measured(a) >= 0).unwrap_or(now);
    }
    let (a, b) = (measured(MAIN), measured(TURKEY));
    if a >= 0 && b >= 0 {
        let faster = if now == TURKEY { b <= a } else { b * 4 <= a * 3 && a - b >= 20 };
        return if faster { TURKEY } else { MAIN };
    }
    if a >= 0 {
        MAIN
    } else if b >= 0 {
        TURKEY
    } else {
        [NET, INFO, BACKUP].into_iter().find(|a| measured(a) >= 0).unwrap_or(now)
    }
}

/// ms of an answer over an open connection (any answer but the CDN's own 5xx), or -1
fn measure(base: &str) -> i64 {
    let Ok(c) = reqwest::blocking::Client::builder().timeout(Duration::from_secs(8)).build() else { return -1 };
    let mut best = -1i64;
    for _ in 0..3 {
        let t0 = Instant::now();
        // (read to its end: the connection stays open for the next one, which is the one that counts)
        let Ok(r) = c.get(format!("{base}/dl/min.json")).send() else { return -1 };
        if r.status().as_u16() >= 500 || r.bytes().is_err() {
            return -1;
        }
        let ms = (t0.elapsed().as_millis() as i64).max(1);
        if best < 0 || ms < best {
            best = ms;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(c: &str, now: &'static str, ir: i64, cdn: i64, tr: i64) -> &'static str {
        p4(c, now, ir, tr, -1, cdn)
    }

    fn p4(c: &str, now: &'static str, ir: i64, tr: i64, net: i64, cdn: i64) -> &'static str {
        pick(c, now, |a| if a == MAIN { ir } else if a == BACKUP { cdn } else if a == NET { net } else { tr })
    }

    /// owner 2026-12-23: app.diginoy.com and app2.diginoy.com, then app2.gamefa.net, the last app.gamefa.com
    #[test]
    fn the_third_address_when_neither_of_the_first_two_answers() {
        for c in ["ir", "tr", "auto"] {
            assert_eq!(p4(c, MAIN, -1, -1, 80, 20), NET, "{c}");
            assert_eq!(p4(c, MAIN, -1, -1, -1, 20), BACKUP, "{c}");
            assert_eq!(p4(c, NET, 90, -1, 20, 20), MAIN, "{c}: back by itself");
            assert_eq!(p4(c, NET, -1, 90, 20, 20), TURKEY, "{c}: back by itself");
            assert_eq!(p4(c, NET, -1, -1, -1, -1), NET, "{c}: no internet, nothing changes");
        }
    }

    /// owner 2027-01-01: app.gamefa.info between app2.gamefa.net and app.gamefa.com
    #[test]
    fn the_address_with_a_dns_of_its_own_before_the_last() {
        let p5 = |c: &str, now, net: i64, info: i64, cdn: i64| pick(c, now, |a| if a == NET { net } else if a == INFO { info } else if a == BACKUP { cdn } else { -1 });
        for c in ["ir", "tr", "auto"] {
            assert_eq!(p5(c, MAIN, -1, 80, 20), INFO, "{c}");
            assert_eq!(p5(c, INFO, 90, 80, 20), NET, "{c}");
            assert_eq!(p5(c, INFO, -1, -1, 20), BACKUP, "{c}");
        }
        assert_eq!(swap("https://app.gamefa.info/dl/x"), format!("{}/dl/x", base()));
    }

    #[test]
    fn the_chosen_server_first_the_other_when_it_is_down() {
        assert_eq!(p("ir", MAIN, 90, 200, 20), MAIN);
        assert_eq!(p("ir", MAIN, -1, 200, 20), TURKEY);
        assert_eq!(p("ir", MAIN, -1, 200, -1), BACKUP);
        assert_eq!(p("ir", MAIN, -1, -1, 20), TURKEY);
        assert_eq!(p("tr", MAIN, 20, 200, 90), TURKEY);
        assert_eq!(p("tr", TURKEY, 20, 200, -1), MAIN);
        assert_eq!(p("tr", TURKEY, -1, -1, -1), TURKEY);
    }

    #[test]
    fn by_itself_the_faster_server_without_going_back_and_forth() {
        assert_eq!(p("auto", MAIN, 60, 200, 50), MAIN);
        assert_eq!(p("auto", MAIN, 100, 200, 50), TURKEY);
        assert_eq!(p("auto", TURKEY, 60, 200, 55), TURKEY);
        assert_eq!(p("auto", TURKEY, 50, 200, 60), MAIN);
        assert_eq!(p("auto", MAIN, -1, -1, 300), TURKEY);
        assert_eq!(p("auto", TURKEY, 300, 200, -1), MAIN);
        assert_eq!(p("auto", MAIN, -1, 200, -1), BACKUP);
    }

    #[test]
    fn only_gamefas_own_addresses_are_swapped() {
        assert_eq!(swap("https://app.gamefa.com/dl/x"), format!("{}/dl/x", base()));
        assert_eq!(swap("https://dl.gamefa.com/x"), "https://dl.gamefa.com/x");
    }
}
