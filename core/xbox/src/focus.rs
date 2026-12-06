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
//! sign-in that wakes the console). Some consoles' status names no app at all (webos-tv #2: "none"
//! from the stream's first check, so the stream never paused); [`Front`] then asks the account's
//! Xbox Live presence instead ([`Account::presence_focus`]: the title in "Full" placement on the
//! console, Home being title 750323071). [`HomeWatch`] decides; each app asks it after each check and
//! stops or starts its stream. When the console can't be asked, nothing changes, and a stream paused
//! for a while that can't be checked starts again (translations never stay off for good).

use std::time::{Duration, Instant};

use crate::auth::Account;
use crate::{Error, Result, client, send};

/// How often the console is asked while streaming or paused.
pub const CHECK: Duration = Duration::from_secs(3);
/// How often presence is asked (its limits are tighter than the console status's).
pub const CHECK_PRESENCE: Duration = Duration::from_secs(4);
/// A game this long in front before the stream starts again (the game sets HDR first).
pub const SETTLE: Duration = Duration::from_secs(3);
/// Paused, and the console unanswered this long: the stream starts again anyway.
pub const GIVE_UP: Duration = Duration::from_secs(60);
/// The Xbox's Home in presence.
pub const HOME_TITLE: &str = "750323071";

impl Account {
    /// The console's app in front (its AUMID, e.g. "Xbox.Dashboard_8wekyb3d8bbwe!Xbox.Dashboard.Application"
    /// on Home), or None when the console doesn't say (off, asleep, or a console that never says).
    pub async fn focus(&self, console: &str) -> Result<Option<String>> {
        let (token, uhs, _) = self.xsts("http://xboxlive.com").await?;
        console_focus(&format!("XBL3.0 x={uhs};{token}"), console).await
    }

    /// The title in front on the account's Xbox, from Xbox Live presence: "Home (title 750323071)",
    /// "Grand Theft Auto VI (title 1234)", or None when no console of the account shows one.
    pub async fn presence_focus(&self) -> Result<Option<String>> {
        let (token, uhs, _) = self.xsts("http://xboxlive.com").await?;
        presence(&format!("XBL3.0 x={uhs};{token}")).await
    }
}

async fn console_focus(auth: &str, console: &str) -> Result<Option<String>> {
    let body = send(
        client()?
            .get(format!("https://xccs.xboxlive.com/consoles/{console}"))
            .header("Authorization", auth)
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

async fn presence(auth: &str) -> Result<Option<String>> {
    let body = send(
        client()?
            .get("https://userpresence.xboxlive.com/users/me?level=all")
            .header("Authorization", auth)
            .header("x-xbl-contract-version", "3")
            .header("Accept-Language", "en-US"),
    )
    .await?;
    presence_of(&body)
}

/// Where the app in front is asked, kept for a watch: the console's status first; once it names no
/// app while the stream is on (the console is on, so it never will), presence from then on.
#[derive(Debug, Default)]
pub struct Front {
    presence: bool,
}

impl Front {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asking presence now (for the status line, and the wait: [`CHECK_PRESENCE`]).
    pub fn by_presence(&self) -> bool {
        self.presence
    }

    /// The app in front now (one sign-in token for both questions).
    pub async fn ask(&mut self, account: &Account, console: &str) -> Result<Option<String>> {
        let (token, uhs, _) = account.xsts("http://xboxlive.com").await?;
        let auth = format!("XBL3.0 x={uhs};{token}");
        if !self.presence {
            match console_focus(&auth, console).await {
                Ok(Some(f)) => return Ok(Some(f)),
                // (no app named, or remote management refused for this console)
                Ok(None) | Err(Error::Http { code: 400..=404, .. }) => self.presence = true,
                Err(e) => return Err(e),
            }
        }
        presence(&auth).await
    }
}

/// `focusAppAumid` in the console status answer (None when missing or empty).
pub fn focus_of(body: &str) -> Result<Option<String>> {
    let o: serde_json::Value = serde_json::from_str(body)?;
    Ok(o["focusAppAumid"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
}

/// The title in "Full" placement on a console in a presence answer, as "<name> (title <id>)"; Home
/// when no other title is in "Full" placement (a game over Home when both say "Full": a pause by
/// mistake would stop the translation).
pub fn presence_of(body: &str) -> Result<Option<String>> {
    let o: serde_json::Value = serde_json::from_str(body)?;
    // (users/me answers one user; users/batch a list)
    let users = o.as_array().cloned().unwrap_or_else(|| vec![o]);
    let mut home = None;
    for d in users.iter().flat_map(|u| u["devices"].as_array().cloned().unwrap_or_default()) {
        let kind = d["type"].as_str().unwrap_or_default();
        if !(kind.starts_with("Xbox") || kind == "Scarlett" || kind == "Durango") {
            continue;
        }
        for t in d["titles"].as_array().into_iter().flatten() {
            let id = match &t["id"] {
                serde_json::Value::Number(n) => n.to_string(),
                v => v.as_str().unwrap_or_default().to_string(),
            };
            let name = format!("{} (title {id})", t["name"].as_str().unwrap_or("?"));
            if id == HOME_TITLE {
                // (Home in any placement: in front when no other title is)
                home = Some(name);
            } else if t["placement"].as_str().unwrap_or_default().eq_ignore_ascii_case("Full") {
                return Ok(Some(name));
            }
        }
    }
    Ok(home)
}

/// One of the Xbox's own screens (Home, Settings, the Store), not a game or another app.
pub fn is_system(aumid: &str) -> bool {
    const SYSTEM: [&str; 4] = ["Xbox.", "Microsoft.Xbox.Settings", "Microsoft.WindowsStore_", "Microsoft.StorePurchaseApp_"];
    SYSTEM.iter().any(|p| aumid.starts_with(p)) || aumid.ends_with(&format!("(title {HOME_TITLE})"))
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
    fn reads_the_title_in_front_from_presence() {
        let on = |titles: &str| format!(r#"{{"xuid":"1","state":"Online","devices":[{{"type":"Android","titles":[{{"id":"328178078","name":"Xbox App","placement":"Full","state":"Active"}}]}},{{"type":"Scarlett","titles":[{titles}]}}]}}"#);
        let home_full = r#"{"id":"750323071","name":"Home","placement":"Full","state":"Active"}"#;
        let home_bg = r#"{"id":"750323071","name":"Home","placement":"Background","state":"Active"}"#;
        let game_full = r#"{"id":"1784227389","name":"Grand Theft Auto VI","placement":"Full","state":"Active"}"#;
        let game_bg = r#"{"id":"1784227389","name":"Grand Theft Auto VI","placement":"Background","state":"Active"}"#;
        // on Home: the phone's own "Full" title doesn't count
        let home = presence_of(&on(&format!("{home_full},{game_bg}"))).unwrap().unwrap();
        assert_eq!(home, "Home (title 750323071)");
        assert!(is_system(&home));
        let game = presence_of(&on(&format!("{home_bg},{game_full}"))).unwrap().unwrap();
        assert_eq!(game, "Grand Theft Auto VI (title 1784227389)");
        assert!(!is_system(&game));
        // both "Full": the game
        assert_eq!(presence_of(&on(&format!("{home_full},{game_full}"))).unwrap().as_deref(), Some(game.as_str()));
        // numbers as ids, and an Xbox One
        assert_eq!(
            presence_of(r#"{"devices":[{"type":"XboxOne","titles":[{"id":750323071,"name":"Home","placement":"Full"}]}]}"#).unwrap().as_deref(),
            Some("Home (title 750323071)")
        );
        // the game in the background, Home not said to be "Full": Home
        assert_eq!(presence_of(&on(&format!("{home_bg},{game_bg}"))).unwrap().as_deref(), Some("Home (title 750323071)"));
        assert_eq!(presence_of(r#"{"xuid":"1","state":"Offline"}"#).unwrap(), None);
        assert_eq!(presence_of(&on(game_bg)).unwrap(), None);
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
