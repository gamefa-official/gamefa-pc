//! Gamefa, owner 2026-12-16 ("while we play on the computer no screen saver and no screen going dark"): the game is played
//! with the controller on the console, so for Windows nobody touches this PC, and after some minutes it darkened the game.
//! While a game's picture is coming, Windows is told the screen is in use. Nothing of the player's settings is changed,
//! and it ends with the thread that asked (the app closed or stopped).
//! (No other file of the app is used: tools/capture-check builds it by itself.)

use std::time::{Duration, Instant};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

#[derive(Default)]
pub struct Awake {
    on: bool,
    told: Option<Instant>,
}

impl Awake {
    /// Called every second or so, always from the same thread.
    pub fn set(&mut self, on: bool) {
        unsafe {
            if on != self.on {
                self.on = on;
                self.told = None;
                SetThreadExecutionState(if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
            }
            // (and its idle clock set back now and then, as a touch of the mouse would)
            if on && self.told.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
                self.told = Some(Instant::now());
                SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
            }
        }
    }
}
