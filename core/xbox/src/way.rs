//! Gamefa (2026-12-24: #1019, #1188, #1439, #1545, #1581): the second way to Microsoft, for a network
//! that doesn't reach it. Microsoft is always asked directly first; only when that fails does the same
//! request go through Gamefa's second server, an HTTPS proxy (`game2/xrelay.py`). The TLS is still
//! between this app and Microsoft: that server passes sealed bytes on and can read no code or token.
//! Only the sign-in, the consoles and a stream's start go this way; the picture stays at home.

use std::sync::RwLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::Error;

const SERVER: &str = "https://app2.gamefa.net:8443";
/// how long the second way is taken at once after it worked (Microsoft directly is then tried again)
const STAY: Duration = Duration::from_secs(1800);

struct Way {
    /// "android/0.6.56" and the member's Gamefa key; none: Microsoft directly, as before
    who: Option<(String, String)>,
    client: Option<reqwest::Client>,
    until: Option<Instant>,
    log: Vec<String>,
}

static WAY: RwLock<Way> = RwLock::new(Way { who: None, client: None, until: None, log: Vec::new() });

/// The app's name and version ("android/0.6.56") and the signed-in member's Gamefa key: with them
/// the second way is there. An empty key: gone.
pub fn set(app: &str, key: &str) {
    let who = (!key.trim().is_empty()).then(|| (app.to_string(), key.trim().to_string()));
    let mut w = WAY.write().unwrap_or_else(|e| e.into_inner());
    if w.who != who {
        w.client = who.as_ref().and_then(|(a, k)| client(a, k));
        w.until = None;
        w.who = who;
    }
}

fn client(app: &str, key: &str) -> Option<reqwest::Client> {
    let p = reqwest::Proxy::https(SERVER).ok()?.basic_auth(app, key);
    crate::builder(25, 15).proxy(p).build().ok()
}

pub(crate) fn ready() -> bool {
    second().is_some()
}

pub(crate) fn second() -> Option<reqwest::Client> {
    WAY.read().unwrap_or_else(|e| e.into_inner()).client.clone()
}

pub(crate) fn prefers_second() -> bool {
    WAY.read().unwrap_or_else(|e| e.into_inner()).until.is_some_and(|t| Instant::now() < t)
}

pub(crate) fn prefer(second: bool) {
    WAY.write().unwrap_or_else(|e| e.into_inner()).until = second.then(|| Instant::now() + STAY);
}

/// Is this failure one the network may be to blame for? No answer at all, or turned away (some of
/// Microsoft's servers refuse whole countries). Not Microsoft's own answers ("not typed yet": 400).
pub(crate) fn worth_another(e: &Error) -> bool {
    match e {
        Error::Other(s) => s.starts_with("network"),
        Error::Http { code, .. } => matches!(code, 401 | 403 | 451),
        _ => false,
    }
}

pub(crate) fn note(host: &str, what: &str) {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) % 86400;
    let mut w = WAY.write().unwrap_or_else(|e| e.into_inner());
    w.log.push(format!("{:02}:{:02}:{:02}Z {host}: {what}", s / 3600, s / 60 % 60, s % 60));
    if w.log.len() > 6 {
        w.log.remove(0);
    }
}

/// For the support report: which way is taken now, and where the direct one failed (never a token).
pub fn log() -> String {
    let w = WAY.read().unwrap_or_else(|e| e.into_inner());
    let now = match (&w.client, w.until.is_some_and(|t| Instant::now() < t)) {
        (None, _) => "direct only",
        (_, true) => "second way",
        _ => "direct",
    };
    std::iter::once(now.to_string()).chain(w.log.iter().cloned()).collect::<Vec<_>>().join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_network_s_failures_go_the_second_way() {
        let http = |code| Error::Http { code, host: "h".into(), body: String::new() };
        assert!(worth_another(&Error::Other("network: error sending request: dns error".into())));
        assert!(worth_another(&http(403)) && worth_another(&http(401)) && worth_another(&http(451)));
        // ("authorization_pending", a server's hiccup, an answer that can't be read)
        assert!(!worth_another(&http(400)) && !worth_another(&http(500)) && !worth_another(&http(429)));
        assert!(!worth_another(&Error::Other("unexpected answer: x".into())) && !worth_another(&Error::SignedOut));
    }

    /// Microsoft made unreachable (its name sent to a closed port here): the code still comes, through the
    /// real second server, and the next call goes there at once. Network; `XR_TEST_KEY` = a member's key:
    /// `cargo test -p vi-translator-xbox way -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn a_network_without_microsoft_still_gets_a_code() {
        let shut = || {
            crate::builder(15, 8).resolve("login.microsoftonline.com", "127.0.0.1:9".parse().unwrap()).build().unwrap()
        };
        let ask = |c: reqwest::Client| {
            c.post("https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(crate::form(&[("client_id", "1f907974-e22b-4810-a9de-d9647380c97e"), ("scope", "xboxlive.signin openid profile offline_access")]))
        };
        set("test/1.0", "");
        assert!(matches!(crate::send(ask(shut())).await, Err(Error::Other(s)) if s.starts_with("network")));
        set("test/1.0", "nobody-s-key");
        let e = crate::send(ask(shut())).await;
        assert!(matches!(&e, Err(Error::Other(s)) if s.starts_with("network")), "{e:?}");
        assert!(!prefers_second());
        set("test/1.0", &std::env::var("XR_TEST_KEY").unwrap());
        let body = crate::send(ask(shut())).await.unwrap();
        assert!(body.contains("user_code") && prefers_second());
        // not typed yet: Microsoft's own answer, through the second way too
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let p = crate::auth::poll_device_code(v["device_code"].as_str().unwrap()).await;
        assert!(matches!(p, Ok(crate::auth::Poll::Pending)), "{p:?}");
        let l = log();
        assert!(l.starts_with("second way | ") && l.contains("login.microsoftonline.com: network") && l.contains("second: ok") && !l.contains("user_code"), "{l}");
        println!("{l}");
    }
}
