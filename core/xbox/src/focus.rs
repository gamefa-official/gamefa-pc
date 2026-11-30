//! The stream paused while the Xbox shows its Home screen, so the game keeps HDR and Dolby Atmos on
//! the TV (webos-tv issue #2).
//!
//! A game that starts, or comes back from Home, while a Remote Play client is connected sets its
//! picture and sound for the stream: no HDR, no Atmos, on the TV too. A game that comes back with no
//! client connected plays HDR and Atmos, and keeps them when a client joins later. So while the
//! console's app in front is Home (or another of the Xbox's own screens), the app ends its stream,
//! and starts it again a few seconds after a game is back in front.
//!
//! The app in front comes from Xbox's remote management ([`Account::focus`], the same service and
//! sign-in that wakes the console). [`HomeWatch`] decides; each app asks it after each check and
//! stops or starts its stream. When the console can't be asked, nothing changes, and a stream paused
//! for a while that can't be checked starts again (translations never stay off for good).

use std::time::{Duration, Instant};

use crate::auth::Account;
use crate::{Error, Result, client, send};

/// How often the console is asked while streaming or paused.
pub const CHECK: Duration = Duration::from_secs(3);
/// A game this long in front before the stream starts again (the game sets HDR first).
pub const SETTLE: Duration = Duration::from_secs(3);
/// Paused, and the console unanswered this long: the stream starts again anyway.
pub const GIVE_UP: Duration = Duration::from_secs(60);

impl Account {
    /// The console's app in front (its AUMID, e.g. "Xbox.Dashboard_8wekyb3d8bbwe!Xbox.Dashboard.Application"
    /// on Home), or None when the console doesn't say (off, asleep).
    pub async fn focus(&self, console: &str) -> Result<Option<String>> {
        let (token, uhs, _) = self.xsts("http://xboxlive.com").await?;
        let body = send(
            client()?
                .get(format!("https://xccs.xboxlive.com/consoles/{console}"))
                .header("Authorization", format!("XBL3.0 x={uhs};{token}"))
                .header("skillplatform", "RemoteManagement")
                .header("x-xbl-contract-version", "4")
                .header("x-xbl-client-name", "XboxApp")
                .header("x-xbl-client-type", "UWA")
                .header("x-xbl-client-version", "39.39.22001.0")
                .header("Accept-Language", "en-US"),
        )
        .await?;
        focus_of(&body)
    }
}

/// `focusAppAumid` in the console status answer (None when missing or empty).
pub fn focus_of(body: &str) -> Result<Option<String>> {
    let o: serde_json::Value = serde_json::from_str(body)?;
    Ok(o["focusAppAumid"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
}

/// One of the Xbox's own screens (Home, Settings, the Store), not a game or another app.
pub fn is_system(aumid: &str) -> bool {
    const SYSTEM: [&str; 4] = ["Xbox.", "Microsoft.Xbox.Settings", "Microsoft.WindowsStore_", "Microsoft.StorePurchaseApp_"];
    SYSTEM.iter().any(|p| aumid.starts_with(p))
}

/// What the app does with its stream after a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// nothing changes
    Keep,
    /// end the stream (the console shows Home); the translation stays on, paused
    Pause,
    /// start the stream again (a game is back in front)
    Resume,
}

/// Decides when the stream pauses and starts again, from the checks of the app in front.
#[derive(Debug, Default)]
pub struct HomeWatch {
    paused: bool,
    /// paused: since when a non-system app is in front
    back_since: Option<Instant>,
    /// paused: since when no check answered
    unanswered_since: Option<Instant>,
    /// checks in a row that failed (for the wait before the next)
    failures: u32,
    /// the last app in front (for the app's log and status line)
    last: Option<String>,
}

impl HomeWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Paused now (the stream ended for Home).
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// The app in front at the last check that answered.
    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }

    /// How long until the next check: [`CHECK`], longer after failures (10 s, then 30 s).
    pub fn wait(&self) -> Duration {
        match self.failures {
            0 | 1 => CHECK,
            2..=4 => Duration::from_secs(10),
            _ => Duration::from_secs(30),
        }
    }

    /// A check's result at `now`: the app in front (`Ok(None)` when the console doesn't say), or the
    /// error asking for it. What the app does with its stream.
    pub fn on_check(&mut self, focus: std::result::Result<Option<&str>, &Error>, now: Instant) -> Action {
        let focus = match focus {
            Ok(Some(f)) => f,
            Ok(None) | Err(_) => {
                self.failures += 1;
                if !self.paused {
                    return Action::Keep;
                }
                let since = *self.unanswered_since.get_or_insert(now);
                if now.duration_since(since) >= GIVE_UP {
                    return self.resume();
                }
                return Action::Keep;
            }
        };
        self.failures = 0;
        self.unanswered_since = None;
        self.last = Some(focus.to_string());
        let system = is_system(focus);
        if !self.paused {
            if system {
                self.paused = true;
                self.back_since = None;
                return Action::Pause;
            }
            return Action::Keep;
        }
        if system {
            self.back_since = None;
            return Action::Keep;
        }
        let since = *self.back_since.get_or_insert(now);
        if now.duration_since(since) >= SETTLE { self.resume() } else { Action::Keep }
    }

    /// The stream started again (for any reason: also when the app restarts it itself).
    pub fn resumed(&mut self) {
        self.paused = false;
        self.back_since = None;
        self.unanswered_since = None;
    }

    fn resume(&mut self) -> Action {
        self.resumed();
        Action::Resume
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "Xbox.Dashboard_8wekyb3d8bbwe!Xbox.Dashboard.Application";
    const GAME: &str = "Microsoft.254428597CFE2_8wekyb3d8bbwe!Game";

    #[test]
    fn reads_the_app_in_front() {
        assert_eq!(focus_of(&format!(r#"{{"powerState":"On","focusAppAumid":"{HOME}"}}"#)).unwrap().as_deref(), Some(HOME));
        assert_eq!(focus_of(r#"{"powerState":"ConnectedStandby","focusAppAumid":""}"#).unwrap(), None);
        assert_eq!(focus_of(r#"{"status":{"errorCode":"OK"}}"#).unwrap(), None);
    }

    #[test]
    fn home_settings_and_store_are_the_xboxs_own() {
        assert!(is_system(HOME));
        assert!(is_system("Xbox.Settings_8wekyb3d8bbwe!Xbox.Settings.Application"));
        assert!(is_system("Microsoft.WindowsStore_8wekyb3d8bbwe!App"));
        assert!(!is_system(GAME));
        assert!(!is_system("RockstarGames.GTAVI_abc!App"));
    }

    #[test]
    fn pauses_on_home_and_resumes_once_the_game_settles() {
        let t = Instant::now();
        let s = |n: u64| t + Duration::from_secs(n);
        let mut w = HomeWatch::new();
        assert_eq!(w.on_check(Ok(Some(GAME)), s(0)), Action::Keep);
        assert_eq!(w.on_check(Ok(Some(HOME)), s(3)), Action::Pause);
        assert!(w.paused());
        assert_eq!(w.on_check(Ok(Some(HOME)), s(6)), Action::Keep);
        // back in the game: not at once, after SETTLE
        assert_eq!(w.on_check(Ok(Some(GAME)), s(9)), Action::Keep);
        // Home again meanwhile: the wait starts over
        assert_eq!(w.on_check(Ok(Some(HOME)), s(10)), Action::Keep);
        assert_eq!(w.on_check(Ok(Some(GAME)), s(12)), Action::Keep);
        assert_eq!(w.on_check(Ok(Some(GAME)), s(15)), Action::Resume);
        assert!(!w.paused());
        assert_eq!(w.on_check(Ok(Some(GAME)), s(18)), Action::Keep);
    }

    #[test]
    fn started_on_home_pauses_at_once() {
        let mut w = HomeWatch::new();
        assert_eq!(w.on_check(Ok(Some(HOME)), Instant::now()), Action::Pause);
    }

    #[test]
    fn unanswered_checks_change_nothing_and_a_long_pause_ends() {
        let t = Instant::now();
        let s = |n: u64| t + Duration::from_secs(n);
        let e = Error::Http { code: 429, host: "xccs.xboxlive.com".into(), body: String::new() };
        let mut w = HomeWatch::new();
        assert_eq!(w.on_check(Err(&e), s(0)), Action::Keep);
        assert_eq!(w.on_check(Ok(None), s(3)), Action::Keep);
        assert!(!w.paused());
        assert_eq!(w.wait(), Duration::from_secs(10));
        assert_eq!(w.on_check(Ok(Some(HOME)), s(6)), Action::Pause);
        assert_eq!(w.wait(), CHECK);
        assert_eq!(w.on_check(Err(&e), s(10)), Action::Keep);
        assert_eq!(w.on_check(Err(&e), s(40)), Action::Keep);
        assert_eq!(w.on_check(Err(&e), s(70)), Action::Resume);
        assert!(!w.paused());
    }
}
