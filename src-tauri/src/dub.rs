//! Gamefa PC 0.1.30 (owner 2026-11-24: "add the dub to Windows too"): the Persian dub, as on the phone. Every named
//! line ("Lucia: …") has one voice on gamefa's server, made once (gtr /dub, Gemini TTS) and kept as
//! <k>.m4a, k = sha1("gta6|fa|" + norm(English)) as gtr's line_key. Here: the voice from this PC's own copy, else
//! from the game server (play.gamefa.com), else made now; kept in <data>/dub (60 MB at most, the oldest go first).
//! The lines most likely to come next (gtr /next, the order players saw them in) are fetched ahead, so a voice
//! plays at once. The page plays them (ui/gamefa-dub.js), in order, a little faster while it is behind.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;
use sha1::{Digest, Sha1};


/// where the voices are: the game server first (nearer the players), then gamefa's server as it is now (app.gamefa.com,
/// or app.diginoy.com while the first does not answer: Gamefa PC 0.1.39)
fn audio_bases() -> [String; 2] {
    [format!("{}/audio/", vi_translator_core::gamefa_net::base()), "https://play.gamefa.com/gtr/audio/".to_string()]
}
/// gtr 0.30.2's VOICE_REV: the voices without their silence, under the same names (a new address past any cache)
const VOICE_REV: u32 = 4;
const KEEP_BYTES: u64 = 60 * 1024 * 1024;

static AHEAD_GEN: AtomicU64 = AtomicU64::new(0);

/// gtr's norm(): quotes and dashes plain, spaces one, the final full stops off, lower case
pub fn norm(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| match c {
            '‘' | '’' => '\'',
            '“' | '”' => '"',
            '–' | '—' => '-',
            '\u{a0}' => ' ',
            c => c,
        })
        .collect();
    let one = t.split(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    one.trim_end_matches('.').to_lowercase()
}

/// gtr's line_key for the Persian of a game's line
pub fn key(game: &str, en: &str) -> String {
    format!("{:x}", Sha1::digest(format!("{game}|fa|{}", norm(en)).as_bytes()))
}

fn dir(data: &Path) -> PathBuf {
    data.join("dub")
}

fn file(data: &Path, k: &str) -> PathBuf {
    dir(data).join(format!("{k}.m4a"))
}

fn ok_key(k: &str) -> bool {
    k.len() == 40 && k.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 0.2.21: voices gamefa's server replaced under the same name (gtr /voices-gone: {rev, k}): this PC's copies of them dropped
/// once, and from then on asked for at a new address (a cache on the way had the old one too). Looked at each start.
static GONE: std::sync::Mutex<Option<(u32, std::collections::HashSet<String>)>> = std::sync::Mutex::new(None);

fn gone_rev(k: &str) -> u32 {
    GONE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(_, l)| l.contains(k)).map_or(0, |(r, _)| *r)
}

pub fn drop_gone(data: PathBuf) {
    let path = data.join("voices-gone.json");
    let take = |j: &serde_json::Value| -> Option<(u32, std::collections::HashSet<String>)> {
        Some((j["rev"].as_u64()? as u32, j["k"].as_array()?.iter().filter_map(|k| k.as_str()).filter(|k| ok_key(k)).map(String::from).collect()))
    };
    let had = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).and_then(|j: serde_json::Value| take(&j));
    let had_rev = had.as_ref().map_or(0, |h| h.0);
    *GONE.lock().unwrap_or_else(|e| e.into_inner()) = had;
    std::thread::spawn(move || {
        let Ok(r) = reqwest::blocking::Client::new().get(format!("{}/voices-gone", vi_translator_core::gamefa_net::base())).timeout(Duration::from_secs(30)).send() else { return };
        if r.status().as_u16() != 200 {
            return;
        }
        let Ok(j) = r.json::<serde_json::Value>() else { return };
        let Some((rev, keys)) = take(&j).filter(|(rev, _)| *rev > had_rev) else { return };
        for k in &keys {
            let _ = std::fs::remove_file(file(&data, k));
        }
        let _ = std::fs::create_dir_all(dir(&data));
        let _ = std::fs::write(&path, j.to_string());
        *GONE.lock().unwrap_or_else(|e| e.into_inner()) = Some((rev, keys));
    });
}

/// the voice from the servers into this PC's copy; false when neither has it
fn download(data: &Path, k: &str) -> bool {
    if !ok_key(k) {
        return false;
    }
    let _ = std::fs::create_dir_all(dir(data));
    let client = reqwest::blocking::Client::new();
    let again = match gone_rev(k) {
        0 => String::new(),
        r => format!("&r={r}"),
    };
    for base in audio_bases() {
        let Ok(r) = client.get(format!("{base}{k}.m4a?v={VOICE_REV}{again}")).timeout(Duration::from_secs(30)).send() else { continue };
        if r.status().as_u16() != 200 {
            continue;
        }
        let Ok(b) = r.bytes() else { continue };
        if b.len() < 500 {
            continue;
        }
        if keep(data, k, &b) {
            return true;
        }
    }
    false
}

/// A voice kept on this PC (one part file each: the same voice may come for the queue and ahead at once).
fn keep(data: &Path, k: &str, b: &[u8]) -> bool {
    let _ = std::fs::create_dir_all(dir(data));
    let part = dir(data).join(format!("{k}.{}.part", uuid::Uuid::new_v4().simple()));
    if std::fs::write(&part, b).is_ok() && std::fs::rename(&part, file(data, k)).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&part);
    false
}

/// gtr /dub: the voice made now (a few seconds); {ok, k}, and the voice itself (0.2.58: no second request for it)
fn make(token: &str, game: &str, en: &str, tr: &str, all: bool) -> Result<Option<Vec<u8>>, String> {
    let mut body = serde_json::json!({ "key": token, "en": en, "tr": tr, "game": game, "inline": 1 });
    // (0.2.53: the street's people and the lines without a name have a voice only when asked for: gtr 0.63.0)
    if all {
        body["all"] = 1.into();
    }
    let r = reqwest::blocking::Client::new()
        .post(format!("{}/dub", vi_translator_core::gamefa_net::base()))
        .timeout(Duration::from_secs(75))
        .json(&body)
        .send()
        .map_err(|_| "net".to_string())?;
    let code = r.status().as_u16();
    let j: serde_json::Value = r.json().unwrap_or_default();
    if code == 429 {
        return Err("day".into());
    }
    if code == 403 {
        return Err("key".into());
    }
    if j["ok"].as_bool() == Some(true) {
        return Ok(j["a"].as_str().and_then(|a| base64::engine::general_purpose::STANDARD.decode(a).ok()).filter(|b| b.len() > 500));
    }
    Err(j["why"].as_str().unwrap_or("no").to_string())
}

/// The voice of a named line as a data: address for the page's player, or why there is none
/// ({"k", "url"} or {"k", "why"}).
pub fn voice(data: &Path, token: &str, game: &str, en: &str, tr: &str, all: bool) -> serde_json::Value {
    let k = key(game, en);
    let f = file(data, &k);
    // (0.2.58, owner 2026-12-23: "the dub late in Evil": the other games' new lines are never among the kept voices' addresses yet, and
    // looking there first, at two addresses, only made them later: the server has it or makes it)
    if !f.exists() && (game != "gta6" || !download(data, &k)) {
        if token.trim().is_empty() {
            return serde_json::json!({ "k": k, "why": "login" });
        }
        match make(token.trim(), game, en, tr, all) {
            Ok(voice) => {
                if !voice.is_some_and(|b| keep(data, &k, &b)) && !download(data, &k) {
                    return serde_json::json!({ "k": k, "why": "fetch" });
                }
            }
            Err(why) => return serde_json::json!({ "k": k, "why": why }),
        }
    }
    let Ok(b) = std::fs::read(&f) else { return serde_json::json!({ "k": k, "why": "disk" }) };
    // (played now: the last to go when the copy is trimmed)
    let _ = std::fs::File::options().append(true).open(&f).and_then(|x| x.set_modified(std::time::SystemTime::now()));
    serde_json::json!({ "k": k, "url": format!("data:audio/mp4;base64,{}", base64::engine::general_purpose::STANDARD.encode(b)) })
}

/// The voices of the ~150 lines most likely to come after k (about ten minutes of play), fetched in the
/// background; a newer call stops an older one.
pub fn ahead(data: PathBuf, token: String, k: String, all: bool) {
    if !ok_key(&k) || token.trim().is_empty() {
        return;
    }
    let ahead_gen = AHEAD_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let Ok(r) = reqwest::blocking::Client::new()
            .get(format!("{}/next?n=150&k={k}&key={}{}", vi_translator_core::gamefa_net::base(), token.trim(), if all { "&all=1" } else { "" }))
            .timeout(Duration::from_secs(20))
            .send()
        else {
            return;
        };
        let j: serde_json::Value = r.json().unwrap_or_default();
        let mut got = 0;
        for n in j["next"].as_array().cloned().unwrap_or_default() {
            if AHEAD_GEN.load(Ordering::SeqCst) != ahead_gen {
                break;
            }
            let Some(n) = n.as_str() else { continue };
            if !file(&data, n).exists() && download(&data, n) {
                got += 1;
            }
        }
        if got > 0 {
            trim(&data);
        }
    });
}

/// at most KEEP_BYTES of voices on this PC: the ones played longest ago go
pub fn trim(data: &Path) {
    let Ok(rd) = std::fs::read_dir(dir(data)) else { return };
    let mut all: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = all.iter().map(|x| x.1).sum();
    if total <= KEEP_BYTES {
        return;
    }
    all.sort_by_key(|x| x.0);
    for (_, len, p) in all {
        if total <= KEEP_BYTES * 9 / 10 {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// what is kept on this PC: (files, bytes)
pub fn kept(data: &Path) -> (u64, u64) {
    std::fs::read_dir(dir(data))
        .map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |a, m| (a.0 + 1, a.1 + m.len())))
        .unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys_as_gtr() {
        // (the phone's test lines, keys as gtr made them)
        assert_eq!(super::key("gta6", "00000 Cal: Oh yeah, yeah."), "d088a0791b35824966d0b36fa8db705badfbbd7e");
        assert_eq!(super::norm("Hi  there’s…."), "hi there's…");
    }
}
