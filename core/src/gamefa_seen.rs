//! Gamefa PC 0.1.42 (owner 2026-11-24: "use the games of those who play offline to make our offline pack bigger"):
//! an English line in no pack on this PC, seen offline with no internet, is kept (only the English, nothing about the
//! player; in `gamefa-offline-seen.json`, at most 5,000) and sent to gtr's /offline-seen when the internet is back.
//! gtr never pays for them: it keeps them for a translation the owner starts later, and then they come to every PC
//! and phone with the pack. The same as the phone's OfflineSeen (Android 0.4.81).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Duration;

const MAX: usize = 5000;
const BATCH: usize = 500;

/// the kept lines, oldest first, and whether the file must be written again
static KEPT: Mutex<(Vec<String>, bool)> = Mutex::new((Vec::new(), false));
static LOADED: AtomicBool = AtomicBool::new(false);
/// a line just went through to gtr: the internet is there
pub static ONLINE_AGAIN: AtomicBool = AtomicBool::new(false);

fn path(data: &Path) -> PathBuf {
    data.join("gamefa-offline-seen.json")
}

/// (0.2.82, owner 2026-12-27: "the lines players send kept too, our pack more complete day by day") another game's line, with its game.
fn mark(game: &str, line: &str) -> String {
    if game.is_empty() || game == "gta6" { line.to_string() } else { format!("{game}\t{line}") }
}

/// The first `n` kept lines that are all of one game: (the game, them as they are kept).
fn batch(kept: &[String], n: usize) -> (String, Vec<String>) {
    let game = |s: &str| s.split_once('\t').map_or("gta6", |(g, _)| g).to_string();
    let Some(g) = kept.first().map(|s| game(s)) else { return ("gta6".into(), Vec::new()) };
    let own = kept.iter().filter(|s| game(s) == g).take(n).cloned().collect();
    (g, own)
}

/// A line the PC could not translate with no internet (from the engine).
pub fn add(game: &str, en: &str) {
    let t = en.trim().replace('\t', " ");
    if t.chars().count() < 2 || t.chars().count() > 400 {
        return;
    }
    let t = mark(game, &t);
    let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if k.0.iter().any(|s| *s == t) {
        return;
    }
    k.0.push(t);
    let n = k.0.len();
    if n > MAX {
        k.0.drain(..n - MAX);
    }
    k.1 = true;
}

/// Read the kept lines once (lines added before it are kept too), and write them when changed.
pub fn save(data: &Path) {
    if !LOADED.swap(true, Relaxed) {
        let old: Vec<String> = std::fs::read_to_string(path(data)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = old;
        for s in k.0.drain(..) {
            if !all.contains(&s) {
                all.push(s);
            }
        }
        let n = all.len();
        if n > MAX {
            all.drain(..n - MAX);
        }
        k.0 = all;
    }
    let text = {
        let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if !k.1 {
            return;
        }
        k.1 = false;
        serde_json::to_string(&k.0).unwrap_or_default()
    };
    let _ = crate::config::write_atomic(&path(data), text.as_bytes());
}

/// Send what is kept to gtr (500 at a time); what gtr took is dropped here. False when it did not go.
pub fn flush(data: &Path, key: &str) -> bool {
    save(data);
    if key.trim().is_empty() {
        return false;
    }
    let http = reqwest::blocking::Client::new();
    loop {
        let (game, batch) = batch(&KEPT.lock().unwrap_or_else(|e| e.into_inner()).0, BATCH);
        if batch.is_empty() {
            return true;
        }
        let ok = http
            .post(format!("{}/offline-seen", crate::gamefa_net::base()))
            .timeout(Duration::from_secs(30))
            .json(&serde_json::json!({ "key": key.trim(), "p": "pc", "game": game, "lines": batch.iter().map(|s| s.split_once('\t').map_or(s.as_str(), |(_, l)| l)).collect::<Vec<_>>() }))
            .send()
            .is_ok_and(|r| r.status().as_u16() == 200);
        if !ok {
            return false;
        }
        {
            let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner());
            k.0.retain(|s| !batch.contains(s));
            k.1 = true;
        }
        save(data);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_line_met_offline_goes_with_its_own_game() {
        let kept: Vec<String> = [("gta6", "One."), ("rdr2", "Two."), ("gta6", "Three.")].iter().map(|(g, l)| super::mark(g, l)).collect();
        assert_eq!(super::batch(&kept, 500), ("gta6".to_string(), vec!["One.".to_string(), "Three.".to_string()]));
        assert_eq!(super::batch(&kept[1..], 500), ("rdr2".to_string(), vec!["rdr2\tTwo.".to_string()]));
        assert_eq!(super::batch(&[], 500).1.len(), 0);
    }
}
