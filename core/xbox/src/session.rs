//! A stream session's steps in the order xbox.com's player takes them, up to the console being
//! ready for the WebRTC peer, and the swap of network candidates once the peer has its own. The same
//! for every app: the desktop's peer is webrtc-rs ([`crate::transport`]), the phones' the system's
//! libwebrtc, and only the peer differs.

use std::time::{Duration, Instant};

use crate::auth::Account;
use crate::home::{Candidate, Home, with_teredo};
use crate::{Error, Result};

/// Where getting the console ready is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// the console was asleep: woken, waiting for it
    Waking,
    /// the session started: waiting for the console to get ready
    Waiting,
}

/// What the steps tell as they go.
pub trait Steps: Send + Sync {
    fn step(&self, _s: Step) {}
    /// 1 error, 2 warning, 3 info, 4 debug
    fn log(&self, _level: i32, _text: &str) {}
}

/// Remote Play's session with the console `console` (its server id), up to the console being ready
/// for the peer: Remote Play's login, the console (woken first when it sleeps, and the region that
/// lists it), the session started at `resolution` (1080 or 720), and the console given the user's
/// sign-in when it asks. The session is kept in `home` as soon as it exists, so the caller closes it
/// ([`Home::stop`]) whatever happens next. The seconds between keep-alives.
pub async fn prepare(account: &Account, home: &mut Option<Home>, console: &str, resolution: u32, tz_minutes: i32, steps: &dyn Steps) -> Result<u64> {
    let login = account.streaming().await?;
    let home = home.insert(Home::new(login, resolution)?);
    // the console now (and the region that lists it): asleep, it's woken first
    let now = home.consoles().await?.into_iter().find(|c| c.id == console).ok_or(Error::NotListed)?;
    if now.asleep() {
        steps.step(Step::Waking);
        if let Err(e) = account.wake(console).await {
            steps.log(2, &format!("wake: {e}"));
        }
        let until = Instant::now() + Duration::from_secs(45);
        while Instant::now() < until {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if home.consoles().await.ok().and_then(|l| l.into_iter().find(|c| c.id == console)).is_some_and(|c| !c.asleep()) {
                break;
            }
        }
    }

    steps.step(Step::Waiting);
    home.play(console, tz_minutes).await?;
    let mut connected = false;
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        if Instant::now() > until {
            return Err(Error::NotReady);
        }
        let st = home.state().await?;
        match st.state.as_str() {
            "Provisioned" => break,
            "ReadyToConnect" if !connected => {
                home.connect(&account.transfer_token().await?).await?;
                connected = true;
            }
            "Failed" => return Err(Error::Refused(st.error)),
            _ => {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(home.keep_alive_seconds().await)
}

/// This device's network candidates (as the peer gathered them) sent to the console, and the
/// console's back, with the IPv4 ones its Teredo address stands for: those the peer should add
/// (neither side's end markers or UDP lines with a TCP type).
pub async fn swap_candidates(home: &Home, mine: &[Candidate]) -> Result<Vec<Candidate>> {
    let mine: Vec<Candidate> = mine.iter().filter(|c| !c.skip()).cloned().collect();
    Ok(with_teredo(home.exchange_ice(&mine).await?).into_iter().filter(|c| !c.skip()).collect())
}
