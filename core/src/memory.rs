//! Translation memory: remember every translated line, reuse it instantly next time.
//!
//! Keys are normalised English (lower-case, no punctuation, button icons as `{1}`, `{2}`), so the same
//! game line matches whatever icon images or punctuation OCR produced. The Arabic is stored as a
//! template: `{n}` for the n-th icon and `<cK>…</cK>` for the K-th highlighted (coloured) phrase, so
//! icons and colours from the current frame are put back on reuse.
//!
//! Everything lives in one folder ("translation DB"), encrypted (see `secure`):
//!  - `memory-<lang>.dat` — lines translated live by the chosen translator (appended, one sealed
//!                      record per line). Lines that come from a downloaded shared pack replace them;
//!  - `reviewed.jsonl` — only on the maintainer's PC: reviewed translations being prepared (plain
//!                      text, read if present; the app never writes it).
//! Files from before encryption (`memory.jsonl`, `memory-<lang>.jsonl`) are converted once, then removed.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::time::{Duration, Instant};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::secure;
use crate::translate::Segments;

/// A remembered line. As a pack line (JSON, one per line in the downloaded packs and their changes):
/// `{"en", "ar", "source"}`, and two optional fields (older apps ignore them):
///  - `"n"`: the line's place in the game's order (one conversation's lines have consecutive numbers):
///    the lines with the next numbers are the ones expected after it (`Memory::expected`);
///  - `"alt": [{"ar": "...", "after": ["<English line>", ...]}]`: another Arabic for the same English,
///    used instead of `"ar"` when one of its `"after"` lines (keyed with `key_of`) was shown in the
///    last minute, in any area (several: the most recently shown wins) — one English line, feminine in
///    Lucia's scenes and masculine in Jason's.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Entry {
    /// normalised English key
    pub en: String,
    /// Arabic template with `{n}` icons and `<cK>…</cK>` colours
    pub ar: String,
    /// which translator made it ("claude", "deepl", "local", "phrasebook", "reviewed" …)
    pub source: String,
    /// its place in the game's order (packs only)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<u64>,
    /// other Arabic for other scenes (packs only)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alt: Vec<Alt>,
}

/// Another Arabic for a line, used after one of the `after` lines (see `Entry`).
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Alt {
    pub ar: String,
    #[serde(default)]
    pub after: Vec<String>,
}

/// How long a line shown counts for the alternative translations (`Alt::after`).
const ALT_FOR: Duration = Duration::from_secs(60);
/// How long the lines after the last one matched in an area are expected.
const EXPECT_FOR: Duration = Duration::from_secs(20);
/// A line that comes this many times in the game's order or more predicts nothing ("Okay.").
const PREDICT_MAX_PLACES: usize = 20;

/// What an area expects next: its last two lines matched, and how many lines since weren't expected.
#[derive(Default)]
struct Expect {
    last: Vec<(String, Instant)>,
    misses: u32,
}

#[derive(Serialize, Clone, Default)]
pub struct Stats {
    pub entries: usize,
    /// how many of them are reviewed translations
    pub reviewed: usize,
    pub hits: u64,
    pub misses: u64,
    /// average time from the English line appearing to its Arabic being ready
    pub avg_hit_ms: f64,
    pub avg_miss_ms: f64,
}

pub struct Memory {
    dir: PathBuf,
    /// target language: each has its own memory file
    lang: String,
    path: PathBuf,
    map: HashMap<String, Entry>,
    /// word -> keys containing it, so near matches only compare lines that share most words
    index: HashMap<String, Vec<String>>,
    hits: u64,
    misses: u64,
    hit_ms: f64,
    miss_ms: f64,
    /// translations downloaded in the background, by language (the one in use is applied; the others
    /// wait for a switch back): kept through reload, clear and language switches
    packs: HashMap<String, Vec<Entry>>,
    /// the downloaded translations are used (VI Translator's ready translations, `Config::shared_translations`):
    /// off, they're kept in `packs` but not in the map, and only the player's own lines are found
    use_packs: bool,
    /// the near match found for recent texts (None: none close enough), until the memory changes
    near_cache: std::cell::RefCell<HashMap<String, Option<String>>>,
    /// the pack's lines in the game's order (`Entry::n`): place -> key
    order: BTreeMap<u64, String>,
    /// each key's places in that order
    places: HashMap<String, Vec<u64>>,
    /// when each line was last shown (any area): the alternative translations' context
    recent: HashMap<String, Instant>,
    /// by area: what's expected next
    expects: HashMap<String, Expect>,
}

/// How many texts' near matches are kept (then all are forgotten and found again).
const NEAR_CACHE: usize = 2048;
/// How many of a text's rarest words find the lines it's compared with (one may be a junk word read with it).
const RARE_WORDS: usize = 4;
/// How many of those lines (most words in common first) are compared letter by letter (many: a line
/// misread twice, "Get ih your vehiéle", shares only its common words with its own, among hundreds alike).
const NEAR_TRIES: usize = 600;

/// How much we trust each source: a better translation is never replaced by a worse one.
fn rank(source: &str) -> u8 {
    match source {
        "reviewed" => 6,
        "phrasebook" => 5,
        "claude" | "openai" => 4,
        "deepl" | "azure" | "google" => 3,
        "libre" => 2,
        _ => 1, // local model
    }
}

/// A line from a person (reviewed, or hand-written in the phrasebook), not from a machine translator.
fn trusted(source: &str) -> bool {
    rank(source) >= rank("phrasebook")
}

/// A word as the word index holds it: as the OCR misreads it the same ("figure5" and "figures", "i'rn"
/// and "i'm"), so a line read with a letter mixed up is still found by its words.
fn fold(w: &str) -> String {
    w.replace("rn", "m").chars().map(|c| match c {
        'i' | '1' => 'l',
        '0' => 'o',
        '5' => 's',
        c => c,
    }).collect()
}

/// The numbers in a text, in order: "16:24", "4", "1,500", "3.5" (Arabic-Indic digits too), each with
/// where it is (byte range).
fn numbers(t: &str) -> Vec<(usize, usize)> {
    let digit = |c: char| c.is_ascii_digit() || ('\u{660}'..='\u{669}').contains(&c) || ('\u{6f0}'..='\u{6f9}').contains(&c);
    let cs: Vec<(usize, char)> = t.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        if !digit(cs[i].1) {
            i += 1;
            continue;
        }
        let start = cs[i].0;
        let mut j = i;
        // (digits, and a ":" "." "," between two digits: one number)
        while j < cs.len() && (digit(cs[j].1) || (matches!(cs[j].1, ':' | '.' | ',') && j + 1 < cs.len() && digit(cs[j + 1].1) && j > i)) {
            j += 1;
        }
        let end = cs.get(j).map_or(t.len(), |c| c.0);
        // (a digit inside a word is a letter the OCR misread — "spl1nts", "Figure5" — not a number)
        let in_word = i > 0 && cs[i - 1].1.is_ascii_alphabetic();
        if !in_word {
            out.push((start, end));
        }
        i = j;
    }
    out
}

/// The game's own variable tokens left in a translation ("~1T~", a time; "~1~"), with where they are.
fn game_tokens(t: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(a) = t[from..].find('~').map(|i| from + i) {
        let Some(b) = t[a + 1..].find('~').map(|i| a + 1 + i) else { break };
        let inner = &t[a + 1..b];
        if !inner.is_empty() && inner.len() <= 4 && inner.chars().next().is_some_and(|c| c.is_ascii_digit()) && inner.chars().all(|c| c.is_ascii_alphanumeric()) {
            out.push((a, b + 1));
            from = b + 1;
        } else {
            from = a + 1;
        }
    }
    out
}

/// A near match's Arabic for this line: the line's own number in it. A near match is another line
/// ("…arrive at 4:07 pm.", or the game's "…arrive at ~1T~." with its time token), and its number isn't
/// this one's ("…arrive at 16:24."): the line's one number takes the place of the translation's one
/// number or token. With no numbers on either side, as it is. Otherwise (the same numbers in both, as
/// they are; different ones that can't be matched one to one): None — no translation with a wrong number.
fn renumbered(ar: &str, line: &str) -> Option<String> {
    // (a token's own digit, "1" of "~1T~", isn't a number of its own)
    let tokens = game_tokens(ar);
    let mut slots: Vec<(usize, usize)> = numbers(ar).into_iter().filter(|&(a, b)| !tokens.iter().any(|&(ta, tb)| a >= ta && b <= tb)).collect();
    slots.extend(tokens);
    slots.sort_unstable();
    let nums = numbers(line);
    if slots.is_empty() && nums.is_empty() {
        return Some(ar.to_string());
    }
    let ascii = |t: &str| -> String {
        t.chars()
            .map(|c| match c {
                '\u{660}'..='\u{669}' => char::from(b'0' + (c as u32 - 0x660) as u8),
                '\u{6f0}'..='\u{6f9}' => char::from(b'0' + (c as u32 - 0x6f0) as u8),
                _ => c,
            })
            .collect()
    };
    let theirs: Vec<String> = slots.iter().map(|&(a, b)| ascii(&ar[a..b])).collect();
    let ours: Vec<String> = nums.iter().map(|&(a, b)| ascii(&line[a..b])).collect();
    if theirs == ours {
        return Some(ar.to_string());
    }
    if slots.len() == 1 && nums.len() == 1 {
        let (a, b) = slots[0];
        return Some(format!("{}{}{}", &ar[..a], ours[0], &ar[b..]));
    }
    None
}

/// An icon "⟦n⟧" or "{n}" stuck to text ("⟦1⟧m", "(⟦1⟧/⟦2⟧)", "⟦1⟧⟦2⟧") as a word of its own: spaces
/// round each one.
fn icons_apart(line: &str) -> String {
    let cs: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len() + 8);
    let mut i = 0;
    while i < cs.len() {
        let close = match cs[i] {
            '⟦' => Some('⟧'),
            '{' => Some('}'),
            _ => None,
        };
        if let Some(close) = close {
            let mut j = i + 1;
            while j < cs.len() && cs[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < cs.len() && cs[j] == close {
                out.push(' ');
                out.extend(&cs[i..=j]);
                out.push(' ');
                i = j + 1;
                continue;
            }
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}

/// Lower-case words; icons "⟦n⟧" -> "{n}" (renumbered in order, each a word of its own even stuck to
/// text); punctuation dropped. The OCR's apostrophes made plain first ("don’t", "don`t" -> "don't"):
/// the reviewed lines have the straight one, and a curly one dropped made "dont", a line they don't have.
pub fn key_of(line: &str) -> String {
    let line = &icons_apart(&crate::ocr::plain_marks(line));
    let mut out = Vec::new();
    let mut icon = 0;
    for tok in line.split_whitespace() {
        let core = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '⟦' && c != '⟧'); // "⟦1⟧." is still an icon
        // "{n}" too, so a key that is already normalised (reviewed files) stays the same
        let braced = tok.len() > 2 && tok.starts_with('{') && tok.ends_with('}') && tok[1..tok.len() - 1].chars().all(|c| c.is_ascii_digit());
        if braced || (core.starts_with('⟦') && core.ends_with('⟧')) {
            icon += 1;
            out.push(format!("{{{icon}}}"));
            continue;
        }
        // (lower case first, then only letters, numbers and apostrophes: so a key is its own key)
        let w: String = tok.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect();
        if !w.is_empty() {
            out.push(w);
        }
    }
    out.join(" ")
}

fn similarity(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    1.0 - prev[b.len()] as f64 / a.len().max(b.len()) as f64
}

/// Characters the OCR takes for each other ("l", "I" and "1"; "0" and "O"; "5" and "S"): in a key
/// (lower case) a change from one to the other costs a quarter of another letter's.
fn confusable(a: char, b: char) -> bool {
    let group = |c: char| match c {
        'l' | 'i' | '1' => 1,
        '0' | 'o' => 2,
        '5' | 's' => 3,
        _ => 0,
    };
    let g = group(a);
    g != 0 && g == group(b)
}

/// The cost of a change between two characters the OCR mixes up.
const CONFUSED: f64 = 0.25;

/// `similarity` as the OCR misreads: "rn" read for "m" is no difference, and a confusable letter
/// (`confusable`) a small one. Short lines can then take a near match at 88 %.
pub(crate) fn ocr_similarity(a: &str, b: &str) -> f64 {
    ocr_similarity_from(a, b, 0.0).unwrap_or(0.0)
}

/// `ocr_similarity` when it is `need` at least (None below): lines that can't be that alike are
/// told quickly — by their letters counted (each letter more in one than in the other is a change at
/// least), and by the comparison stopped once every way through it has gone past what `need` allows.
fn ocr_similarity_from(a: &str, b: &str, need: f64) -> Option<f64> {
    let norm = |t: &str| t.replace("rn", "m");
    let (a, b): (Vec<char>, Vec<char>) = (norm(a).chars().collect(), norm(b).chars().collect());
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let longer = a.len().max(b.len()) as f64;
    let allowed = (1.0 - need) * longer + 1e-9;
    if need > 0.0 {
        // (letters counted, the ones the OCR mixes up as one)
        let slot = |c: char| match c {
            'a'..='z' => c as usize - 'a' as usize,
            '0' => 'o' as usize - 'a' as usize,
            '1' => 'l' as usize - 'a' as usize,
            '5' => 's' as usize - 'a' as usize,
            '2'..='9' => 26 + c as usize - '2' as usize,
            _ => 34,
        };
        let fold = |c: char| if c == 'i' { 'l' } else { c };
        let mut h = [0i32; 35];
        for &c in &a {
            h[slot(fold(c))] += 1;
        }
        for &c in &b {
            h[slot(fold(c))] -= 1;
        }
        let (more, less): (i32, i32) = h.iter().fold((0, 0), |(p, n), &d| if d > 0 { (p + d, n) } else { (p, n - d) });
        if more.max(less) as f64 > allowed {
            return None;
        }
    }
    let mut prev: Vec<f64> = (0..=b.len()).map(|j| j as f64).collect();
    let mut cur = vec![0.0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i as f64;
        let mut low = cur[0];
        for j in 1..=b.len() {
            let sub = if a[i - 1] == b[j - 1] {
                0.0
            } else if confusable(a[i - 1], b[j - 1]) {
                CONFUSED
            } else {
                1.0
            };
            cur[j] = (prev[j] + 1.0).min(cur[j - 1] + 1.0).min(prev[j - 1] + sub);
            low = low.min(cur[j]);
        }
        if low > allowed {
            return None;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let s = 1.0 - prev[b.len()] / longer;
    (s >= need).then_some(s)
}

/// A key without its lone "0" words (GTA VI's "?" as the OCR reads it at times), None when it has none or
/// is nothing else.
fn without_lone_zeros(key: &str) -> Option<String> {
    if !key.split(' ').any(|w| w == "0") {
        return None;
    }
    let k = key.split(' ').filter(|w| *w != "0" && !w.is_empty()).collect::<Vec<_>>().join(" ");
    (!k.is_empty()).then_some(k)
}

/// The fewest letters a line found by a near match (or a prefix, or as the line expected next) has.
pub(crate) const MIN_NEAR: usize = 4;

/// A word in more lines than this ("the", "you") finds too many to compare: a line's words this common
/// are left out of the search when it has rarer ones.
const COMMON_WORD: usize = 4000;

/// The word lists (rarest first, `known` sorted so) a line's near matches are looked for in: its
/// RARE_WORDS rarest, those in fewer than COMMON_WORD lines; the rarest alone when all are common.
fn rare_lists<'a>(known: &[&'a Vec<String>]) -> Vec<&'a Vec<String>> {
    let rare: Vec<&Vec<String>> = known.iter().take(RARE_WORDS).filter(|k| k.len() <= COMMON_WORD).copied().collect();
    if rare.is_empty() { known.iter().take(1).copied().collect() } else { rare }
}

/// How many letters of junk may be read at each end of a line (an icon or a HUD word read as letters).
const JUNK: usize = 10;

/// How much a reading (`key`, and its `variants` without junk at the ends) is the line `line`: 1 for a
/// start of it (two words and ten letters at least; the last word may be cut), else its likeness
/// (`ocr_similarity`, the best of the variants). None for a line too short to be found this way.
fn line_score(key: &str, line: &str, variants: &[String]) -> Option<f64> {
    let bare = |t: &str| t.replace(' ', "");
    let lb = bare(line);
    if lb.chars().count() < MIN_NEAR {
        return None;
    }
    let r: Vec<&str> = key.split(' ').collect();
    let c: Vec<&str> = line.split(' ').collect();
    let letters: usize = r.iter().map(|w| w.chars().count()).sum();
    if r.len() >= 2 && letters >= 10 && c.len() >= r.len() && c[..r.len() - 1] == r[..r.len() - 1] && c[r.len() - 1].starts_with(r[r.len() - 1]) {
        return Some(1.0);
    }
    Some(variants.iter().filter_map(|v| ocr_similarity_from(&bare(v), &lb, 0.7)).fold(0.0, f64::max))
}

/// Segments -> template (icons -> {n}, coloured runs -> <cK>…</cK>).
fn to_template(segs: &Segments) -> String {
    let (mut out, mut icon, mut col) = (String::new(), 0, 0);
    for (t, c) in segs {
        match c.as_deref() {
            Some(c) if c.starts_with("icon:") => {
                icon += 1;
                out.push_str(&format!("{{{icon}}}"));
            }
            Some(_) => {
                col += 1;
                out.push_str(&format!("<c{col}>{t}</c{col}>"));
            }
            None => out.push_str(t),
        }
    }
    out
}

/// The icons as their slots ("1", "2" …: see `slot_text`), for a translation shown with its own pictures.
pub fn slots(n: usize) -> Vec<String> {
    (1..=n.max(1)).map(|i| i.to_string()).collect()
}

/// Segments as text, each icon as its slot "{n}" (filled with `slots`): the drawing puts the pictures in.
pub fn slot_text(segs: &Segments) -> String {
    segs.iter()
        .map(|(t, c)| match c.as_deref().and_then(|c| c.strip_prefix("icon:")) {
            Some(n) => format!("{{{n}}}"),
            None => t.clone(),
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Template -> segments with this frame's icons and highlight colours.
pub(crate) fn fill(tpl: &str, icons: &[String], phrases: &[(String, String)]) -> Segments {
    let mut segs: Segments = Vec::new();
    let mut rest = tpl;
    loop {
        let next_icon = rest.find('{');
        let next_col = rest.find("<c");
        let at = match (next_icon, next_col) {
            (None, None) => break,
            (Some(a), None) | (None, Some(a)) => a,
            (Some(a), Some(b)) => a.min(b),
        };
        if at > 0 {
            segs.push((rest[..at].to_string(), None));
        }
        rest = &rest[at..];
        if rest.starts_with('{') {
            let Some(close) = rest.find('}') else { break };
            if let Some(png) = rest[1..close].parse::<usize>().ok().and_then(|n| icons.get(n.wrapping_sub(1))) {
                segs.push((String::new(), Some(format!("icon:{png}"))));
            }
            rest = &rest[close + 1..];
        } else {
            let Some(gt) = rest.find('>') else { break };
            let k = rest[2..gt].to_string();
            let close_tag = format!("</c{k}>");
            let Some(end) = rest.find(&close_tag) else { break };
            let text = rest[gt + 1..end].to_string();
            let color = k.parse::<usize>().ok().and_then(|k| phrases.get(k.wrapping_sub(1))).map(|p| p.1.clone());
            segs.push((text, color));
            rest = &rest[end + close_tag.len()..];
        }
    }
    if !rest.is_empty() {
        segs.push((rest.to_string(), None));
    }
    segs
}

impl Memory {
    /// Load the memory for a target language from the translation-DB folder (`memory-<lang>.dat`, plus
    /// `reviewed.jsonl` for Arabic when it's there). A memory file from before encryption is converted.
    pub fn load(dir: PathBuf, lang: &str) -> Self {
        convert_other_languages(&dir, lang);
        let path = dir.join(format!("memory-{lang}.dat"));
        let kind = format!("memory/{lang}");
        let mut map: HashMap<String, Entry> = HashMap::new();
        let add = |e: Entry, map: &mut HashMap<String, Entry>| {
            // (Gamefa, F166: an English line once kept as its own translation: not known, asked again)
            if !trusted(&e.source) && crate::engine::english_text(&e.ar) {
                return;
            }
            // later lines win unless a better source is already there
            let keep_old = map.get(&e.en).is_some_and(|old: &Entry| rank(&old.source) > rank(&e.source));
            if !keep_old {
                map.insert(e.en.clone(), e);
            }
        };
        if let Ok(text) = std::fs::read_to_string(&path) {
            for line in text.lines() {
                if let Some(mut e) = secure::open(&kind, line).and_then(|j| serde_json::from_str::<Entry>(&j).ok()) {
                    // (keyed again: a line saved before the keys changed — a curly apostrophe dropped — is
                    // found under the key it has now)
                    e.en = key_of(&e.en);
                    add(e, &mut map);
                }
            }
        }
        // before encryption: memory.jsonl (Arabic) or memory-<lang>.jsonl, in plain text
        let legacy = if lang == "ar" { dir.join("memory.jsonl") } else { dir.join(format!("memory-{lang}.jsonl")) };
        if let Ok(text) = std::fs::read_to_string(&legacy) {
            let moved: Vec<Entry> = text.lines().filter_map(|l| serde_json::from_str::<Entry>(l).ok()).collect();
            if append_sealed(&path, &kind, moved.iter().map(|e| serde_json::to_string(e).unwrap_or_default())) {
                let _ = std::fs::remove_file(&legacy);
            }
            for mut e in moved {
                e.en = key_of(&e.en);
                add(e, &mut map);
            }
        }
        if lang == "ar" {
            if let Ok(text) = std::fs::read_to_string(dir.join("reviewed.jsonl")) {
                for line in text.lines() {
                    if let Ok(mut e) = serde_json::from_str::<Entry>(line) {
                        e.source = "reviewed".into();
                        e.en = key_of(&e.en); // a hand-edited file may keep raw English
                        add(e, &mut map);
                    }
                }
            }
        }
        let mut m = Self { dir, lang: lang.to_string(), path, map: HashMap::new(), index: HashMap::new(), hits: 0, misses: 0, hit_ms: 0.0, miss_ms: 0.0, packs: HashMap::new(), use_packs: true, near_cache: Default::default(), order: BTreeMap::new(), places: HashMap::new(), recent: HashMap::new(), expects: HashMap::new() };
        for (k, e) in map {
            m.insert(k, e);
        }
        m
    }

    fn remove(&mut self, key: &str) {
        self.near_cache.get_mut().clear();
        if self.map.remove(key).is_some() {
            for w in key.split(' ') {
                if let Some(keys) = self.index.get_mut(&fold(w)) {
                    keys.retain(|k| k != key);
                }
            }
        }
    }

    fn insert(&mut self, key: String, e: Entry) {
        self.near_cache.get_mut().clear();
        if !self.map.contains_key(&key) {
            let mut words: Vec<String> = key.split(' ').map(fold).collect();
            words.sort_unstable();
            words.dedup();
            for w in words {
                self.index.entry(w).or_default().push(key.clone());
            }
        }
        self.map.insert(key, e);
    }

    /// Best entry for this English: exact key, else a close one (≥ 86–88 %, same number of icons).
    /// A reviewed line comes before a machine one: an exact key the translator made (a misreading
    /// translated once and remembered under it) gives way to a reviewed line near it, and of the near
    /// lines a reviewed one is taken first.
    /// A near match is looked for once per text: the answer is kept (`near_cache`) until the
    /// memory changes, as the same subtitle is read again on every pass while it's on screen.
    fn find(&self, key: &str) -> Option<&Entry> {
        // (a question mark read as "0" — "Am I shot?" as "am i shot 0", "You okay? Did you…" as "you okay 0 did
        // you…" — the key without it, as the mark would have been: 205 of the PC's translator's 5,296 lines)
        if !self.map.contains_key(key) {
            if let Some(e) = without_lone_zeros(key).and_then(|k| self.find(&k)) {
                return Some(e);
            }
        }
        if let Some(e) = self.map.get(key) {
            if trusted(&e.source) {
                return Some(e);
            }
            return self.near_cached(key, true).and_then(|k| self.map.get(&k)).or(Some(e));
        }
        self.near_cached(key, false).and_then(|k| self.map.get(&k))
    }

    /// `near`, its answer kept for the next readings of the same text.
    fn near_cached(&self, key: &str, trusted_only: bool) -> Option<String> {
        let ck = if trusted_only { format!("\u{1}{key}") } else { key.to_string() };
        if let Some(found) = self.near_cache.borrow().get(&ck) {
            return found.clone();
        }
        let found = self.near(key, trusted_only);
        let mut cache = self.near_cache.borrow_mut();
        if cache.len() >= NEAR_CACHE {
            cache.clear();
        }
        cache.insert(ck, found.clone());
        found
    }

    /// The key of the line closest to `key`, if one is close enough (a reviewed one first; only
    /// reviewed ones: `trusted_only`). Only lines that share one of `key`'s rarest words are compared
    /// (via the word index): a line that shares none of its few rarest words isn't that line. Counting
    /// every line with "the" or "you" in it, as before, took 24 ms for a near hit and 140 ms for a miss
    /// in a memory of 400,000 lines.
    /// A word or two of junk read at the line's start or end ("!IOOKER Get in the car", "… here. LOOT"),
    /// up to JUNK letters each side, is left out too: the line is also compared without them.
    fn near(&self, key: &str, trusted_only: bool) -> Option<String> {
        let variants = self.junk_trimmed(key);
        let mut words: Vec<String> = key.split(' ').map(fold).collect();
        words.sort_unstable();
        words.dedup();
        // (words the memory doesn't have at all are left out: OCR noise, "Yepr", "cometo")
        let mut known: Vec<&Vec<String>> = words.iter().filter_map(|w| self.index.get(w)).collect();
        known.sort_unstable_by_key(|keys| keys.len());
        let icons = key.matches('{').count();
        let len = key.chars().count() as f64;
        let shortest = variants.iter().map(|v| v.chars().count()).min().unwrap_or(0) as f64;
        // (lines of about the same length only: can't be that alike otherwise; as short as the line
        // without its junk)
        let fits = |k: &str| {
            let kl = k.chars().count() as f64;
            kl <= len + len * 0.15 + 2.0 && kl >= shortest - shortest * 0.15 - 2.0 && k.matches('{').count() == icons
        };
        let mut shared: HashMap<&str, usize> = HashMap::new();
        for keys in rare_lists(&known) {
            for k in keys.iter() {
                if let Some(n) = shared.get_mut(k.as_str()) {
                    *n += 1;
                } else if fits(k) && (!trusted_only || self.map.get(k).is_some_and(|e| trusted(&e.source))) {
                    shared.insert(k.as_str(), 1);
                }
            }
        }
        // (the line without its junk, word for word: one of the memory's)
        for v in variants.iter().skip(1) {
            if self.map.get(v).is_some_and(|e| !trusted_only || trusted(&e.source)) {
                shared.insert(v.as_str(), usize::MAX);
            }
        }
        let mut cands: Vec<(&str, usize)> = shared.into_iter().collect();
        cands.sort_unstable_by(|a, b| b.1.cmp(&a.1));
        // (best of all, and best reviewed)
        let mut best: Option<(f64, &str)> = None;
        let mut best_trusted: Option<(f64, &str)> = None;
        // compared without spaces (a lost or extra space is no difference); long lines may differ a
        // little more than short ones, where one letter can change the meaning
        let bare = |t: &str| t.replace(' ', "");
        let bare_variants: Vec<(String, f64)> = variants.iter().map(|v| (bare(v), v.chars().count() as f64)).collect();
        for (k, _) in cands.into_iter().take(NEAR_TRIES) {
            let kb = bare(k);
            // (a line of three letters or fewer — "her", "occ" — only as it is: junk read near one
            // came out as "هي!!")
            if kb.chars().count() < MIN_NEAR {
                continue;
            }
            let kl = k.chars().count() as f64;
            // (the whole line as read first: a line alike with the junk in beats one alike without it —
            // "hey jason get in the car" is not "get in the car")
            let mut s = 0.0f64;
            for (i, (vb, vl)) in bare_variants.iter().enumerate() {
                if (kl - vl).abs() > vl * 0.15 + 2.0 {
                    continue;
                }
                let need = if vb.chars().count() >= 12 { 0.86 } else { 0.88 };
                if let Some(v) = ocr_similarity_from(&kb, vb, need) {
                    s = s.max(if i == 0 { v + 1.0 } else { v });
                }
            }
            if s == 0.0 {
                continue;
            }
            if best.is_none_or(|(b, _)| s > b) {
                best = Some((s, k));
            }
            if self.map.get(k).is_some_and(|e| trusted(&e.source)) && best_trusted.is_none_or(|(b, _)| s > b) {
                best_trusted = Some((s, k));
            }
        }
        best_trusted.or(best).map(|(_, k)| k.to_string())
    }

    /// The key, then the key without a word or two at its start, its end or both (up to JUNK letters on
    /// each side), at least two words and eight letters left: a line read with junk around it is also
    /// compared without it. The words left out are junk: words no line has ("iooker", "nient"), or four
    /// letters at most ("LOOT", "Alen I"); "Hey Jason" in front stays.
    fn junk_trimmed(&self, key: &str) -> Vec<String> {
        let w: Vec<&str> = key.split(' ').filter(|w| !w.is_empty()).collect();
        let mut out = vec![key.to_string()];
        let letters = |ws: &[&str]| ws.iter().map(|x| x.chars().count()).sum::<usize>();
        let junk = |ws: &[&str]| letters(ws) <= JUNK && (letters(ws) <= 4 || ws.iter().all(|x| !self.index.contains_key(&fold(x))));
        for a in 0..=2usize {
            for b in 0..=2usize {
                if a + b == 0 || a + b + 2 > w.len() {
                    continue;
                }
                if !junk(&w[..a]) || !junk(&w[w.len() - b..]) || letters(&w[a..w.len() - b]) < 8 {
                    continue;
                }
                out.push(w[a..w.len() - b].join(" "));
            }
        }
        out
    }

    pub fn knows(&self, line: &str) -> bool {
        let key = key_of(line);
        !key.is_empty() && self.find(&key).is_some()
    }

    /// The remembered Arabic for this line (with this frame's icons and colours) and its source.
    /// A near match (another line, a little different) gets this line's number: see `renumbered`.
    pub fn get(&self, line: &str, icons: &[String], phrases: &[(String, String)]) -> Option<(Segments, String)> {
        self.lookup(line, icons, phrases).map(|(segs, src, _)| (segs, src))
    }

    /// `get`, with the key of the line found (to tell `seen` when it's shown).
    pub fn lookup(&self, line: &str, icons: &[String], phrases: &[(String, String)]) -> Option<(Segments, String, String)> {
        let key = key_of(line);
        if key.is_empty() {
            return None;
        }
        let e = self.find(&key)?;
        let ar = self.arabic_of(e);
        // (the "?" read as "0" isn't a number of the line's)
        let bare;
        let line = if without_lone_zeros(&key).is_some() {
            bare = line.split_whitespace().filter(|w| w.trim_matches(|c: char| !c.is_alphanumeric()) != "0").collect::<Vec<_>>().join(" ");
            bare.as_str()
        } else {
            line
        };
        let ar = if e.en == key { ar.to_string() } else { renumbered(ar, line)? };
        Some((fill(&ar, icons, phrases), e.source.clone(), e.en.clone()))
    }

    /// A line's Arabic for now: an alternative one when one of its `after` lines was shown in the last
    /// minute (the most recently shown first), else its own.
    fn arabic_of<'a>(&self, e: &'a Entry) -> &'a str {
        let mut best: Option<(Instant, &str)> = None;
        for a in &e.alt {
            for k in &a.after {
                if let Some(&t) = self.recent.get(k).filter(|t| t.elapsed() < ALT_FOR) {
                    if best.is_none_or(|(b, _)| t > b) {
                        best = Some((t, a.ar.as_str()));
                    }
                }
            }
        }
        best.map_or(e.ar.as_str(), |(_, ar)| ar)
    }

    /// A line was shown (its key, as `lookup` gave it) in this area: the context of the alternative
    /// translations, and what the area expects next. Whether it was one of the lines expected.
    pub fn seen(&mut self, area: &str, key: &str) -> bool {
        let now = Instant::now();
        if self.recent.len() > 4096 {
            self.recent.retain(|_, t| t.elapsed() < ALT_FOR);
        }
        self.recent.insert(key.to_string(), now);
        if area.is_empty() {
            return false;
        }
        // (told again — a block's parts first found here, then by the translator with the rest: as it was)
        if self.expects.get(area).is_some_and(|e| e.last.iter().any(|(k, _)| k == key)) {
            return true;
        }
        let expected = self.expected(area).iter().any(|(k, _)| k == key);
        let e = self.expects.entry(area.to_string()).or_default();
        if expected {
            e.misses = 0;
        } else if !e.last.is_empty() {
            e.misses += 1;
        }
        // (two lines not expected: the conversation went on elsewhere; this one starts the next)
        if e.misses >= 2 {
            e.last.clear();
            e.misses = 0;
        }
        e.last.retain(|(k, _)| k != key);
        e.last.push((key.to_string(), now));
        if e.last.len() > 2 {
            e.last.remove(0);
        }
        expected
    }

    /// A line was shown in this area that's none the memory has (the translator's): not expected.
    pub fn unexpected(&mut self, area: &str) {
        if let Some(e) = self.expects.get_mut(area).filter(|e| !e.last.is_empty()) {
            e.misses += 1;
            if e.misses >= 2 {
                e.last.clear();
                e.misses = 0;
            }
        }
    }

    /// The lines after this one in the game's order (the next three, weighted 1, ½ and ¼, divided by how
    /// many places it has). None for a line said all over the game (more than PREDICT_MAX_PLACES places),
    /// or a short one ("Okay.", "Yeah, sure."): what follows it here says nothing.
    fn successors(&self, key: &str) -> Vec<(String, f64)> {
        let Some(ns) = self.places.get(key) else { return Vec::new() };
        if ns.len() > PREDICT_MAX_PLACES || (key.split(' ').count() < 3 && key.chars().count() < 12) {
            return Vec::new();
        }
        let mut out: Vec<(String, f64)> = Vec::new();
        for &n in ns {
            for (i, (_, k)) in self.order.range(n + 1..).take(3).enumerate() {
                let w = [1.0, 0.5, 0.25][i] / ns.len() as f64;
                match out.iter_mut().find(|(o, _)| o == k) {
                    Some(o) => o.1 = o.1.max(w),
                    None => out.push((k.clone(), w)),
                }
            }
        }
        out
    }

    /// The lines expected next in an area: the ones after its last two lines matched (the older one's
    /// at half weight), for EXPECT_FOR after each.
    pub fn expected(&self, area: &str) -> Vec<(String, f64)> {
        let Some(e) = self.expects.get(area) else { return Vec::new() };
        let mut out: Vec<(String, f64)> = Vec::new();
        for (i, (k, at)) in e.last.iter().rev().enumerate() {
            if at.elapsed() >= EXPECT_FOR {
                continue;
            }
            let f = if i == 0 { 1.0 } else { 0.5 };
            for (s, w) in self.successors(k) {
                match out.iter_mut().find(|(o, _)| *o == s) {
                    Some(o) => o.1 = o.1.max(w * f),
                    None => out.push((s, w * f)),
                }
            }
        }
        out
    }

    /// The expected line (see `expected`) a reading is, when the memory doesn't know it as it reads: a
    /// start of it (two words and ten letters at least: the line read before it's all there, or its last
    /// word misread), or 75 % alike (junk at its ends left out), ahead of the next best by 8 points. Not
    /// when the reading is another line of the memory's, exactly. `sentence`: without a speaker's name.
    pub fn expect_match(&self, area: &str, sentence: &str) -> Option<String> {
        let cands = self.expected(area);
        if cands.is_empty() {
            return None;
        }
        let key = key_of(sentence);
        if key.is_empty() {
            return None;
        }
        if self.map.contains_key(&key) {
            return cands.iter().any(|(k, _)| *k == key).then_some(key);
        }
        let mut scored: Vec<(f64, &str)> = cands.iter().filter_map(|(k, _)| Some((line_score(&key, k, &self.junk_trimmed(&key))?, k.as_str()))).collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (best, k) = *scored.first()?;
        let second = scored.get(1).map_or(0.0, |s| s.0);
        (best >= 0.75 && best - second >= 0.08).then(|| k.to_string())
    }

    /// A reviewed line a reading of an instruction is (GTA VI fades its instructions in with a glow: the
    /// first readings are garbled or cut): as `expect_match`, among the reviewed lines with its rarest
    /// words. Its key.
    pub fn reviewed_like(&self, line: &str) -> Option<String> {
        let key = key_of(line);
        if key.split(' ').count() < 2 {
            return None;
        }
        let mut words: Vec<String> = key.split(' ').map(fold).collect();
        words.sort_unstable();
        words.dedup();
        let mut known: Vec<&Vec<String>> = words.iter().filter_map(|w| self.index.get(w)).collect();
        known.sort_unstable_by_key(|keys| keys.len());
        let mut shared: HashMap<&str, usize> = HashMap::new();
        for keys in rare_lists(&known) {
            for k in keys.iter() {
                *shared.entry(k.as_str()).or_default() += 1;
            }
        }
        let mut cands: Vec<(&str, usize)> = shared.into_iter().collect();
        cands.sort_unstable_by(|a, b| b.1.cmp(&a.1));
        let cands = cands.into_iter().map(|(k, _)| k);
        let variants = self.junk_trimmed(&key);
        let mut scored: Vec<(f64, &str)> = cands
            .into_iter()
            .take(NEAR_TRIES)
            .filter(|k| self.map.get(*k).is_some_and(|e| e.source == "reviewed"))
            .filter_map(|k| Some((line_score(&key, k, &variants)?, k)))
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (best, k) = *scored.first()?;
        let second = scored.iter().find(|s| s.1 != k).map_or(0.0, |s| s.0);
        (best >= 0.75 && best - second >= 0.08).then(|| k.to_string())
    }

    /// The remembered lines a reading the memory doesn't know is made of (their keys, in order), when it
    /// is one of them read with more around it or cut short — what sent such readings to the translator:
    ///  - a word or more read at its start or end, a third of its letters at most, the line three words at
    ///    least: a heading ("Unknown location steal an Ascot Paragon …"), a label ("… complete the job SELL
    ///    VALUE"), a word of the next panel; never a "not" or "don't" left out (the line would say the opposite);
    ///  - two lines read as one, a speaker's name between them or not ("with the APB they got out on us
    ///    ANDREA I hear sirens, I'm out of here"): both;
    ///  - the start of one line only, four words and half of its words at least ("Deliver the vehicle to
    ///    Randy to"): the line, as it fades in or is cut at a panel's edge.
    pub fn pieces(&self, line: &str) -> Option<Vec<String>> {
        let key = key_of(line);
        let key = without_lone_zeros(&key).unwrap_or(key);
        let w: Vec<&str> = key.split(' ').filter(|w| !w.is_empty()).collect();
        if w.len() < 3 {
            return None;
        }
        let letters = |ws: &[&str]| ws.iter().map(|x| x.chars().count()).sum::<usize>();
        let known = |ws: &[&str]| -> Option<String> {
            let k = ws.join(" ");
            (ws.len() >= 2 && letters(ws) >= 8 && self.map.contains_key(&k)).then_some(k)
        };
        // (words that turn a line around: never left out)
        const KEEP: [&str; 14] = ["not", "no", "never", "don't", "dont", "can't", "cant", "won't", "wont", "didn't", "isn't", "ain't", "nothing", "nobody"];
        let droppable = |ws: &[&str]| ws.iter().all(|x| !KEEP.contains(x));
        // (a line of its own: two words and eight letters, or one word of four — "Olaf?" — that is a line)
        let line_of = |ws: &[&str]| -> Option<String> {
            let k = ws.join(" ");
            ((ws.len() >= 2 && letters(ws) >= 8 || ws.len() == 1 && letters(ws) >= 4) && self.map.contains_key(&k)).then_some(k)
        };
        for i in 1..w.len() {
            let Some(first) = line_of(&w[..i]) else { continue };
            for gap in 0..=2usize {
                if i + gap >= w.len() {
                    break;
                }
                if gap > 0 && crate::speaker::known_name(&w[i..i + gap].join(" ")).is_none() {
                    continue;
                }
                if let Some(second) = line_of(&w[i + gap..]) {
                    return Some(vec![first, second]);
                }
            }
        }
        for drop in 1..=3usize {
            for a in 0..=drop {
                let b = drop - a;
                if a + b + 3 > w.len() {
                    continue;
                }
                let core = &w[a..w.len() - b];
                if letters(core) * 3 < letters(&w) * 2 || !droppable(&w[..a]) || !droppable(&w[w.len() - b..]) {
                    continue;
                }
                if let Some(k) = known(core) {
                    return Some(vec![k]);
                }
            }
        }
        self.only_start(&w).map(|k| vec![k])
    }

    /// The one remembered line `w` is the start of (the last word may be cut), four words and half of the
    /// line's words at the least; None when it starts more than one.
    fn only_start(&self, w: &[&str]) -> Option<String> {
        if w.len() < 4 {
            return None;
        }
        let (part, head) = w.split_last()?;
        let rarest = head.iter().filter_map(|x| self.index.get(&fold(x))).min_by_key(|keys| keys.len())?;
        let head = head.join(" ");
        let mut found: Option<&str> = None;
        for k in rarest {
            let Some(rest) = k.strip_prefix(head.as_str()).and_then(|r| r.strip_prefix(' ')) else { continue };
            if !rest.split(' ').next().is_some_and(|n| n.starts_with(part)) || k.split(' ').count() > w.len() * 2 {
                continue;
            }
            match found {
                Some(f) if f != k => return None,
                _ => found = Some(k),
            }
        }
        found.map(str::to_string)
    }

    /// A remembered line that starts with `start`, a line the game cut off ("Me again. Can't wait
    /// to ge..."): its whole English key, its Arabic (filled with no icons) and its source, the most trusted
    /// first, then the shortest. The last word may be cut too ("ge" of "get"). Lines with at least
    /// three whole words only: a shorter start fits too many lines.
    pub fn starting_with(&self, start: &str) -> Option<(String, String, String)> {
        let start = start.trim_end().trim_end_matches(['.', '…']).trim_end();
        let key = key_of(start);
        let mut words: Vec<&str> = key.split(' ').filter(|w| !w.is_empty()).collect();
        // (a cut word: "ge"; a whole one would match too, as its own start)
        let part = words.pop()?;
        if words.len() < 3 {
            return None;
        }
        let rarest = words.iter().filter_map(|w| self.index.get(&fold(w))).min_by_key(|keys| keys.len())?;
        let head = words.join(" ");
        let mut best: Option<&Entry> = None;
        for k in rarest {
            // (its icons' slots aside: a chat row's start is read without its emoji, "thnx hon my rum is be...",
            // the game's line has it between the words, "thnx hon {1} my rum is behind counter")
            let bare: String;
            let k_cmp: &str = if k.contains('{') {
                bare = k.split(' ').filter(|w| !(w.starts_with('{') && w.ends_with('}'))).collect::<Vec<_>>().join(" ");
                &bare
            } else {
                k
            };
            let Some(rest) = k_cmp.strip_prefix(head.as_str()) else { continue };
            let Some(next) = rest.strip_prefix(' ').and_then(|r| r.split(' ').next()) else { continue };
            if !next.starts_with(part) {
                continue;
            }
            let Some(e) = self.map.get(k) else { continue };
            let better = |b: &Entry| (rank(&e.source), std::cmp::Reverse(e.en.len())) > (rank(&b.source), std::cmp::Reverse(b.en.len()));
            if best.is_none_or(better) {
                best = Some(e);
            }
        }
        best.map(|e| (e.en.clone(), slot_text(&fill(&e.ar, &slots(9), &[])), e.source.clone()))
    }

    /// A remembered line that `part` is a piece of: GTA VI's phone after a scroll shows a message cut off at the
    /// screen's top or bottom — its end, its start, or its middle — and the memory has the whole message. Its
    /// whole English key, its Arabic (filled with no icons) and its source: the closest (its words alike, a
    /// misread letter or two allowed, as `near`), then the most trusted, then the shortest. Pieces of four
    /// words and 16 letters at the least: a shorter one is in too many lines.
    pub fn containing(&self, part: &str) -> Option<(String, String, String)> {
        let key = key_of(part);
        let words: Vec<&str> = key.split(' ').filter(|w| !w.is_empty() && !(w.starts_with('{') && w.ends_with('}'))).collect();
        let bare = |ws: &[&str]| ws.concat();
        let want = bare(&words);
        if words.len() < 4 || want.chars().count() < 16 {
            return None;
        }
        // (the lines with the piece's rarest words, most of them in common first: as `near`)
        let mut known: Vec<&Vec<String>> = {
            let mut ws = words.clone();
            ws.sort_unstable();
            ws.dedup();
            ws.iter().filter_map(|w| self.index.get(&fold(w))).collect()
        };
        known.sort_unstable_by_key(|keys| keys.len());
        let mut shared: HashMap<&str, usize> = HashMap::new();
        for keys in known.iter().take(RARE_WORDS) {
            for k in keys.iter() {
                *shared.entry(k.as_str()).or_default() += 1;
            }
        }
        let mut cands: Vec<(&str, usize)> = shared.into_iter().filter(|(k, _)| k.len() > key.len()).collect();
        cands.sort_unstable_by(|a, b| b.1.cmp(&a.1));
        let need = if want.chars().count() >= 30 { 0.86 } else { 0.9 };
        let mut best: Option<(f64, &Entry)> = None;
        // (every line the piece fits about as well as the best: when they're different messages the piece is in
        // more than one — "Visit the app for additional perks with our business partners." ends several of an
        // app's — and which one it's a piece of can't be told: none. Taken one reading and another the next,
        // the second phone went from one message to the other)
        let mut fits: Vec<(f64, &Entry)> = Vec::new();
        for (k, _) in cands.into_iter().take(NEAR_TRIES) {
            let kw: Vec<&str> = k.split(' ').filter(|w| !(w.starts_with('{') && w.ends_with('}'))).collect();
            if kw.len() <= words.len() {
                continue;
            }
            // (the piece against each run of as many of the line's words: a word misread or split stays in place)
            let s = (0..=kw.len() - words.len()).map(|i| similarity(&bare(&kw[i..i + words.len()]), &want)).fold(0.0, f64::max);
            if s < need {
                continue;
            }
            let Some(e) = self.map.get(k) else { continue };
            fits.push((s, e));
            let better = |b: &(f64, &Entry)| (s, rank(&e.source), std::cmp::Reverse(e.en.len())) > (b.0, rank(&b.1.source), std::cmp::Reverse(b.1.en.len()));
            if best.as_ref().is_none_or(better) {
                best = Some((s, e));
            }
        }
        let (top, e) = best?;
        // (as well: a letter's difference tells them apart — "$100,000" against "$500,000")
        if fits.iter().any(|(s, o)| *s >= top - 0.005 && o.en != e.en) {
            return None;
        }
        Some((e.en.clone(), slot_text(&fill(&e.ar, &slots(9), &[])), e.source.clone()))
    }

    /// The line the memory takes `line` for (its own text, as kept: a misreading finds the line it's
    /// a misreading of), or None.
    pub fn line_of(&self, line: &str) -> Option<String> {
        let key = key_of(line);
        if key.is_empty() {
            return None;
        }
        self.find(&key).map(|e| e.en.clone())
    }

    pub fn put(&mut self, line: &str, segs: &Segments, source: &str) {
        let key = key_of(line);
        if key.is_empty() || segs.iter().all(|(t, c)| t.trim().is_empty() && c.is_none()) {
            return;
        }
        if self.map.get(&key).is_some_and(|old| rank(&old.source) > rank(source)) {
            return;
        }
        if !trusted(source) && crate::engine::still_english(segs) {
            return;
        }
        // (a machine translation of a reading a reviewed line is near: not kept. Kept, it was found
        // as an exact hit the next time, ahead of the reviewed line — "shin splints", translated twice)
        if !trusted(source) && self.near_cached(&key, true).is_some() {
            return;
        }
        let e = Entry { en: key.clone(), ar: to_template(segs), source: source.into(), ..Default::default() };
        // (the same again adds nothing: the file only grows with what's new)
        if self.map.get(&key).is_some_and(|old| old.ar == e.ar && old.source == e.source) {
            return;
        }
        append_sealed(&self.path, &format!("memory/{}", self.lang), [serde_json::to_string(&e).unwrap_or_default()]);
        self.insert(key, e);
    }

    pub fn record(&mut self, hit: bool, ms: f64) {
        if hit {
            self.hits += 1;
            self.hit_ms += ms;
        } else {
            self.misses += 1;
            self.miss_ms += ms;
        }
    }

    pub fn stats(&self) -> Stats {
        let avg = |sum: f64, n: u64| if n == 0 { 0.0 } else { sum / n as f64 };
        Stats {
            entries: self.map.len(),
            reviewed: self.map.values().filter(|e| e.source == "reviewed").count(),
            hits: self.hits,
            misses: self.misses,
            avg_hit_ms: avg(self.hit_ms, self.hits),
            avg_miss_ms: avg(self.miss_ms, self.misses),
        }
    }

    /// Forget the live translations (the lines log stays).
    pub fn clear(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let (packs, use_packs) = (std::mem::take(&mut self.packs), self.use_packs);
        *self = Self::load(self.dir.clone(), &self.lang);
        self.use_packs = use_packs;
        self.take_packs(packs);
    }

    /// Forget the lines the machine translators made (their memory file keeps only the reviewed and
    /// hand-written ones): they're translated again, the reviewed lines first. The lines log stays.
    pub fn clear_machine(&mut self) {
        let kind = format!("memory/{}", self.lang);
        if let Ok(text) = std::fs::read_to_string(&self.path) {
            let kept: String = text
                .lines()
                .filter(|l| secure::open(&kind, l).and_then(|j| serde_json::from_str::<Entry>(&j).ok()).is_some_and(|e| trusted(&e.source)))
                .map(|l| format!("{l}
"))
                .collect();
            let tmp = self.path.with_extension("dat.tmp");
            if std::fs::write(&tmp, kept).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
        let (h, m, hm, mm) = (self.hits, self.misses, self.hit_ms, self.miss_ms);
        let (packs, use_packs) = (std::mem::take(&mut self.packs), self.use_packs);
        *self = Self::load(self.dir.clone(), &self.lang);
        (self.hits, self.misses, self.hit_ms, self.miss_ms) = (h, m, hm, mm);
        self.use_packs = use_packs;
        self.take_packs(packs);
    }

    /// Switch to another target language (its own memory, and what was downloaded for it).
    pub fn set_lang(&mut self, lang: &str) {
        if self.lang != lang {
            self.reload(lang);
        }
    }

    /// Use the downloaded translations (VI Translator's ready translations) or not. Off, only the
    /// player's own lines (translated for them by the translator, and the maintainer's reviewed file)
    /// are found, and every other line goes to the translator; the downloads are kept, and come back
    /// when it's on again (taking the place of the lines translated meanwhile, as when they arrive).
    pub fn use_shared(&mut self, on: bool) {
        if self.use_packs != on {
            self.use_packs = on;
            let lang = self.lang.clone();
            self.reload(&lang);
        }
    }

    /// Read the memory file for `lang` again, with the downloads kept (and used, when they are).
    fn reload(&mut self, lang: &str) {
        let (h, m, hm, mm) = (self.hits, self.misses, self.hit_ms, self.miss_ms);
        let (packs, use_packs) = (std::mem::take(&mut self.packs), self.use_packs);
        *self = Self::load(self.dir.clone(), lang);
        (self.hits, self.misses, self.hit_ms, self.miss_ms) = (h, m, hm, mm);
        self.use_packs = use_packs;
        self.take_packs(packs);
    }

    /// The target language this memory is for.
    pub fn lang(&self) -> &str {
        &self.lang
    }

    /// The downloads kept from before a reload: the language in use's applied again.
    fn take_packs(&mut self, mut packs: HashMap<String, Vec<Entry>>) {
        let mine = packs.remove(&self.lang);
        self.packs = packs;
        if let Some(entries) = mine {
            let lang = self.lang.clone();
            self.set_shared(&lang, entries);
        }
    }

    /// Add translations downloaded in the background: they replace the player's own lines for the
    /// same English, here and in the memory file (which then keeps only what the pack doesn't have).
    pub fn set_shared(&mut self, lang: &str, entries: Vec<Entry>) {
        // (downloaded for another language: the player switched meanwhile; kept for a switch back)
        // (or not used now: kept for when they are)
        let mut entries = entries;
        for e in entries.iter_mut() {
            for a in e.alt.iter_mut() {
                for k in a.after.iter_mut() {
                    *k = key_of(k);
                }
            }
        }
        if lang != self.lang || !self.use_packs {
            self.packs.insert(lang.to_string(), entries);
            return;
        }
        // (the game's order, for the lines expected next)
        self.order.clear();
        self.places.clear();
        for e in &entries {
            if let Some(n) = e.n {
                self.order.insert(n, e.en.clone());
                self.places.entry(e.en.clone()).or_default().push(n);
            }
        }
        // lines the last pack had and this one doesn't (taken out on the server): not used any more
        let gone: Vec<String> = {
            let now: std::collections::HashSet<&str> = entries.iter().map(|e| e.en.as_str()).collect();
            self.packs
                .get(lang)
                .into_iter()
                .flatten()
                .filter(|e| !now.contains(e.en.as_str()))
                .filter(|e| self.map.get(&e.en).is_some_and(|m| m.source == e.source && m.ar == e.ar))
                .map(|e| e.en.clone())
                .collect()
        };
        for k in gone {
            self.remove(&k);
        }
        for e in &entries {
            if self.map.get(&e.en).is_none_or(|old| rank(&old.source) <= rank(&e.source)) {
                self.insert(e.en.clone(), e.clone());
            }
        }
        let covered: std::collections::HashSet<&str> = entries.iter().map(|e| e.en.as_str()).collect();
        self.drop_from_file(&covered);
        self.packs.insert(lang.to_string(), entries);
    }

    /// Rewrite the memory file without the lines for these English keys (if it has any).
    fn drop_from_file(&self, keys: &std::collections::HashSet<&str>) {
        let kind = format!("memory/{}", self.lang);
        let Ok(text) = std::fs::read_to_string(&self.path) else { return };
        let mut removed = 0;
        let kept: Vec<&str> = text
            .lines()
            .filter(|l| {
                let gone = secure::open(&kind, l)
                    .and_then(|j| serde_json::from_str::<Entry>(&j).ok())
                    .is_some_and(|e| keys.contains(e.en.as_str()) || keys.contains(key_of(&e.en).as_str()));
                removed += gone as usize;
                !gone
            })
            .collect();
        if removed == 0 {
            return;
        }
        // written next to it, then swapped in: a crash can't leave half a file
        let tmp = self.path.with_extension("dat.tmp");
        let body: String = kept.iter().map(|l| format!("{l}\n")).collect();
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }
}

/// Memory files from before encryption for the other languages (memory-<lang>.jsonl): converted too,
/// so nothing stays readable on disk (the one for `lang` is converted by `load` itself).
fn convert_other_languages(dir: &std::path::Path, lang: &str) {
    let Ok(files) = std::fs::read_dir(dir) else { return };
    for f in files.flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        let Some(other) = name.strip_prefix("memory-").and_then(|n| n.strip_suffix(".jsonl")) else { continue };
        if other == lang || other.is_empty() || !other.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
        let lines = text.lines().filter(|l| serde_json::from_str::<Entry>(l).is_ok()).map(String::from);
        if append_sealed(&dir.join(format!("memory-{other}.dat")), &format!("memory/{other}"), lines) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Append records, each sealed on its own line. False if the file couldn't be written.
fn append_sealed(path: &std::path::Path, kind: &str, records: impl IntoIterator<Item = String>) -> bool {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) else { return false };
    let body: String = records.into_iter().map(|r| secure::seal(kind, &r) + "\n").collect();
    f.write_all(body.as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        std::env::temp_dir().join(format!("vi-translator-mem-{}", std::process::id()))
    }
    fn text(segs: &Segments) -> String {
        segs.iter().map(|(t, c)| match c.as_deref() {
            Some(c) if c.starts_with("icon:") => format!("[{}]", &c[5..]),
            Some(c) => format!("<{t}|{c}>"),
            None => t.clone(),
        }).collect()
    }

    #[test]
    fn files_are_encrypted_old_ones_converted_and_shared_lines_replace_local_ones() {
        let path = std::env::temp_dir().join(format!("vi-translator-enc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        // a memory file from before encryption
        std::fs::write(
            path.join("memory.jsonl"),
            "{\"en\":\"take cover\",\"ar\":\"احتمِ\",\"source\":\"local\"}\n{\"en\":\"follow me\",\"ar\":\"اتبعني\",\"source\":\"local\"}\n",
        )
        .unwrap();
        let mut m = Memory::load(path.clone(), "ar");
        assert!(!path.join("memory.jsonl").exists(), "the plain file is converted, then removed");
        let dat = std::fs::read_to_string(path.join("memory-ar.dat")).unwrap();
        assert!(!dat.contains("take cover") && !dat.contains("احتمِ"), "nothing readable on disk");
        assert!(m.get("Take cover!", &[], &[]).is_some(), "still remembered");
        m.put("Get in the car.", &vec![("اركب السيارة.".into(), None)], "local");
        // after a restart: the same lines, read back from the encrypted file
        let mut m = Memory::load(path.clone(), "ar");
        assert_eq!(m.get("get in the car", &[], &[]).unwrap().0[0].0, "اركب السيارة.");
        // a shared pack with "take cover": it wins, and the local line leaves the file
        m.set_shared("ar", vec![Entry { en: "take cover".into(), ar: "احتمِ بساتر!".into(), source: "reviewed".into(), ..Default::default() }]);
        assert_eq!(m.get("take cover", &[], &[]).unwrap().1, "reviewed");
        let m2 = Memory::load(path.clone(), "ar");
        assert!(m2.get("take cover", &[], &[]).is_none(), "the player's own line for it is gone");
        assert!(m2.get("follow me", &[], &[]).is_some(), "lines the pack doesn't have stay");
        // a pack for another language (the player switched languages meanwhile): not taken
        let mut m3 = Memory::load(path.clone(), "ar");
        m3.set_shared("ar", vec![Entry { en: "take cover".into(), ar: "احتمِ بساتر!".into(), source: "reviewed".into(), ..Default::default() }]);
        m3.set_shared("hi", vec![Entry { en: "follow me".into(), ar: "मेरे पीछे आओ".into(), source: "reviewed".into(), ..Default::default() }]);
        assert_ne!(m3.get("follow me", &[], &[]).unwrap().1, "reviewed");
        // a line taken out of the pack on the server: not used any more
        m3.set_shared("ar", vec![]);
        assert!(m3.get("take cover", &[], &[]).is_none());
        // switching languages and back (before the next download): the download is used again
        m3.set_shared("ar", vec![Entry { en: "take cover".into(), ar: "احتمِ بساتر!".into(), source: "reviewed".into(), ..Default::default() }]);
        m3.set_lang("hi");
        assert_eq!(m3.lang(), "hi");
        assert_eq!(m3.get("follow me", &[], &[]).unwrap().1, "reviewed", "hi's own download, kept from before");
        assert!(m3.get("take cover", &[], &[]).is_none());
        m3.set_lang("ar");
        assert_eq!(m3.get("take cover", &[], &[]).unwrap().1, "reviewed");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn ready_translations_off_leaves_the_pack_out_and_keeps_the_players_own_lines() {
        let path = std::env::temp_dir().join(format!("vi-translator-noshared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let reviewed = |en: &str, ar: &str| Entry { en: key_of(en), ar: ar.into(), source: "reviewed".into(), ..Default::default() };
        let mut m = Memory::load(path.clone(), "ar");
        m.put("Follow me.", &vec![("اتبعني.".into(), None)], "claude");
        m.set_shared("ar", vec![reviewed("Take cover!", "احتمِ بساتر!")]);
        assert_eq!(m.get("take cover", &[], &[]).unwrap().1, "reviewed");
        // off: the pack's line isn't found (it goes to the translator), the player's own line still is
        m.use_shared(false);
        assert!(m.get("take cover", &[], &[]).is_none() && !m.knows("Take cover!"));
        assert_eq!(m.get("follow me", &[], &[]).unwrap().1, "claude", "the player's own memory is kept");
        // the translator's line is remembered, and stays through a language switch and back, and a clear's reload
        m.put("Take cover!", &vec![("اختبئ!".into(), None)], "claude");
        assert_eq!(m.get("take cover", &[], &[]).unwrap().1, "claude");
        m.set_lang("hi");
        m.set_lang("ar");
        assert_eq!(m.get("take cover", &[], &[]).unwrap().1, "claude", "still off after a language switch");
        // a pack downloaded while off is kept, not used
        m.set_shared("ar", vec![reviewed("Take cover!", "احتمِ بساتر!"), reviewed("Get in.", "اركب.")]);
        assert!(m.get("get in", &[], &[]).is_none());
        // on again: the newest pack is back, and takes the place of the translator's line for the same English
        m.use_shared(true);
        assert_eq!(m.get("take cover", &[], &[]).unwrap().1, "reviewed");
        assert_eq!(m.get("get in", &[], &[]).unwrap().1, "reviewed");
        assert_eq!(m.get("follow me", &[], &[]).unwrap().1, "claude");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn remembers_with_new_icons_and_colours_and_survives_restart() {
        let path = tmp();
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        let segs: Segments = vec![
            ("اذهب إلى ".into(), None),
            ("البنك".into(), Some("#67caff".into())),
            (" واضغط ".into(), None),
            (String::new(), Some("icon:0.8|OLD".into())),
        ];
        m.put("Go to the bank and press ⟦1⟧.", &segs, "local");
        // same line later: different punctuation/case, a new icon image, a new highlight colour
        let got = m.get("go to the bank and press ⟦1⟧", &["0.9|NEW".into()], &[("bank".into(), "#ffd455".into())]).unwrap().0;
        assert_eq!(text(&got), "اذهب إلى <البنك|#ffd455> واضغط [0.9|NEW]");
        // reloaded from disk
        let m2 = Memory::load(path.clone(), "ar");
        assert!(m2.knows("Go to the bank and press ⟦1⟧!"));
        assert_eq!(key_of(&key_of("Press ⟦1⟧ ⟦2⟧ to zoom.")), "press {1} {2} to zoom");
        // (the server's KeyNormalizerTest has the same cases)
        assert_eq!(key_of("Go\u{a0}to the car."), "go to the car");
        assert_eq!(key_of("Press\u{a0}\u{27e6}1\u{27e7} to jump"), "press {1} to jump");
        assert_eq!(key_of("1\u{bd} miles"), "1\u{bd} miles");
        assert_eq!(key_of("E=mc\u{b2}"), "emc\u{b2}");
        assert_eq!(key_of("Chapter \u{2165}"), "chapter \u{2175}");
        assert_eq!(key_of("\u{2003}Lucia\u{2003}"), "lucia");
        assert_eq!(key_of("\u{130}stanbul"), "istanbul");
        assert_eq!(key_of(&key_of("\u{130}stanbul")), key_of("\u{130}stanbul"));
        // icons stuck to text are words of their own
        assert_eq!(key_of("Distance: \u{27e6}1\u{27e7}m"), "distance {1} m");
        assert_eq!(key_of("Trackers (\u{27e6}1\u{27e7}/\u{27e6}2\u{27e7}) installed."), "trackers {1} {2} installed");
        assert_eq!(key_of("Love ya. {1}{2}{3}"), "love ya {1} {2} {3}");
        assert_eq!(key_of("{1}% done"), "{1} done");
        assert_eq!(key_of(&key_of("Love ya. {1}{2}{3}")), key_of("Love ya. {1}{2}{3}"));
        assert_eq!(key_of("a {b} {12x} c"), "a b 12x c");
        // the OCR's apostrophes as the plain one: the reviewed lines have it
        assert_eq!(key_of("Don\u{2019}t you dare."), "don't you dare");
        assert_eq!(key_of("I\u{2018}m fine, y`all"), "i'm fine y'all");
        assert_eq!(key_of(&key_of("Don\u{2019}t")), key_of("Don't"));
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_piece_of_a_line_finds_the_whole_line() {
        let path = tmp().with_extension("piece");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        let whole = "Hey Mo, it's Lucia and Jason here, had to get out of PG. Do you know anyone who can handle cars in Vice?";
        m.put(whole, &vec![("مرحبًا مو، معك لوسيا وجيسون.".into(), None)], "reviewed");
        m.put("Aside from that, there's a group that races down at Buckskin Swamp.", &vec![("غير ذلك".into(), None)], "reviewed");
        let found = |m: &Memory, part: &str| m.containing(part).map(|(en, ar, _)| (en, ar));
        // (its end, cut at the screen's top; its start, cut at the bottom; its middle, both)
        for part in ["who can handle cars in Vice?", "Hey Mo, it's Lucia and Jason here,", "had to get out of PG. Do you know"] {
            assert_eq!(found(&m, part).map(|f| f.1), Some("مرحبًا مو، معك لوسيا وجيسون.".to_string()), "{part}");
        }
        assert_eq!(found(&m, "who can handel cars in Vice?").map(|f| f.0), Some(key_of(whole)), "a misread letter");
        // (too short to be sure of; words the line doesn't have; the whole line itself is `get`'s)
        assert!(found(&m, "cars in Vice?").is_none());
        assert!(found(&m, "who can fix bikes in Vice?").is_none());
        assert!(found(&m, whole).is_none());
        // (a piece two messages end with: which one it's a piece of can't be told)
        m.put("Your account limit is $100,000. Visit the app for additional perks with our business partners.", &vec![("حدّك 100,000".into(), None)], "reviewed");
        m.put("You're gold now: your limit is $500,000. Visit the app for additional perks with our business partners.", &vec![("حدّك 500,000".into(), None)], "reviewed");
        assert!(found(&m, "Visit the app for additional perks with our business partners.").is_none());
        assert_eq!(found(&m, "limit is $100,000. Visit the app for additional perks").map(|f| f.1), Some("حدّك 100,000".to_string()), "told apart by what's read of it");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn small_ocr_slips_hit_but_different_lines_dont() {
        let path = tmp().with_extension("2");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        m.put("Blame the pricks who called you out here!", &vec![("ألقِ باللوم على الأوغاد الذين استدعوك إلى هنا!".into(), None)], "local");
        assert!(m.knows("Blame the pricks who caled you out here"));
        assert!(!m.knows("Blame the cops who called you out here"));
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn ocr_slips_cost_little_and_junk_at_the_ends_is_left_out() {
        let path = tmp().with_extension("ocr");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        let rev = |m: &mut Memory, en: &str, ar: &str| m.insert(key_of(en), Entry { en: key_of(en), ar: ar.into(), source: "reviewed".into(), ..Default::default() });
        rev(&mut m, "Figures.", "طبيعي.");
        rev(&mut m, "I'm coming.", "أنا قادم.");
        rev(&mut m, "Same thing that happened to everyone else in here.", "مثلما حدث للجميع هنا.");
        rev(&mut m, "Right, baby? She's fine.", "صح يا حبيبي؟ إنها بخير.");
        // l/I/1, 0/O, rn/m: a short line hits with one of them misread
        assert!(m.knows("Figure5."));
        assert!(m.knows("l'rn coming."));
        assert!(m.knows("I'm c0ming."));
        assert!(!m.knows("I'm going."));
        rev(&mut m, "Her!", "هي!!");
        assert!(m.knows("Her.") && !m.knows("Hcr") && !m.knows("oo cc"), "a short line only as it is");
        // junk read at the start or the end
        assert_eq!(m.line_of("!IOOKER Same thing that happened to everyone else in here.").as_deref(), Some("same thing that happened to everyone else in here"));
        assert_eq!(m.line_of("Right, baby? She's fine. LOOT").as_deref(), Some("right baby she's fine"));
        assert_eq!(m.line_of("Right, baby? She's fine. Nient").as_deref(), Some("right baby she's fine"));
        // (not a whole sentence before it)
        assert!(m.line_of("Okay so tell me, right, baby? She's fine.").is_none());
        rev(&mut m, "Come on in.", "تفضّل بالدخول.");
        rev(&mut m, "Jason, wait.", "جيسون، انتظر.");
        assert!(m.line_of("Hey Jason, come on in.").is_none(), "words a line has, in front: not junk");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_machine_line_near_a_reviewed_one_is_not_kept_and_the_reviewed_one_wins() {
        let path = tmp().with_extension("machine");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        m.set_shared("ar", vec![Entry { en: key_of("You got shin splints or something?"), ar: "هل عندك التهاب في الساق؟".into(), source: "reviewed".into(), ..Default::default() }]);
        // a misreading the translator translated: not remembered, the reviewed line found
        m.put("You got shin spl1nts or somethingg?", &vec![("شظايا الساق".into(), None)], "local");
        assert_eq!(m.get("You got shin spl1nts or somethingg?", &[], &[]).unwrap().1, "reviewed");
        // one kept from before (under its key, exact): the reviewed line near it comes first
        let e = Entry { en: key_of("You got shin splnts or something?"), ar: "شظايا الساق".into(), source: "local".into(), ..Default::default() };
        m.insert(e.en.clone(), e);
        assert_eq!(m.get("You got shin splnts or something?", &[], &[]).unwrap().1, "reviewed");
        // a line no reviewed one is near: kept
        m.put("Totally different words here.", &vec![("كلمات".into(), None)], "local");
        assert_eq!(m.get("Totally different words here.", &[], &[]).unwrap().1, "local");
        // clearing the machine lines: the translator's gone, the reviewed and hand-written ones stay
        m.put("Hand written line.", &vec![("سطر".into(), None)], "phrasebook");
        m.clear_machine();
        assert!(!m.knows("Totally different words here."));
        assert!(m.knows("Hand written line."));
        assert_eq!(m.get("You got shin splints or something?", &[], &[]).unwrap().1, "reviewed");
        let m2 = Memory::load(path.clone(), "ar");
        assert!(!m2.knows("Totally different words here.") && m2.knows("Hand written line."));
        let _ = std::fs::remove_dir_all(&path);
    }

    fn pack_line(json: &str) -> Entry {
        let mut e: Entry = serde_json::from_str(json).unwrap();
        e.en = key_of(&e.en);
        e
    }

    #[test]
    fn an_alternative_arabic_follows_the_line_shown_before_it() {
        let path = tmp().with_extension("alt");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        m.set_shared(
            "ar",
            vec![
                pack_line(r#"{"en":"Are you ready?","ar":"هل أنت جاهز؟","source":"reviewed","alt":[{"ar":"هل أنتِ جاهزة؟","after":["Lucia, it's me."]}]}"#),
                pack_line(r#"{"en":"Lucia, it's me.","ar":"لوسيا، هذا أنا.","source":"reviewed"}"#),
                pack_line(r#"{"en":"Jason, it's me.","ar":"جيسون، هذا أنا.","source":"reviewed"}"#),
            ],
        );
        let ar = |m: &Memory| slot_text(&m.get("Are you ready?", &[], &[]).unwrap().0);
        assert_eq!(ar(&m), "هل أنت جاهز؟");
        let (_, _, key) = m.lookup("Lucia, it’s me.", &[], &[]).unwrap();
        m.seen("subtitles", &key);
        assert_eq!(ar(&m), "هل أنتِ جاهزة؟", "after Lucia's line, in any area");
        // (an old app reads the pack line as before; the memory file never gets the fields)
        let plain: serde_json::Value = serde_json::to_value(Entry { en: "x".into(), ar: "y".into(), source: "local".into(), ..Default::default() }).unwrap();
        assert_eq!(plain, serde_json::json!({"en": "x", "ar": "y", "source": "local"}));
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn the_line_after_the_last_one_is_expected_and_found_from_a_poor_reading() {
        let path = tmp().with_extension("next");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        let line = |n: u64, en: &str, ar: &str| pack_line(&serde_json::json!({"en": en, "ar": ar, "source": "reviewed", "n": n}).to_string());
        m.set_shared(
            "ar",
            vec![
                line(99, "Anything good in there?", "أي شيء جيد هناك؟"),
                line(100, "Yeah, like seven things my dumbass lawyer missed out.", "نعم، مثل سبعة أشياء فوّتها محاميّ الغبي."),
                line(101, "Figures.", "طبيعي."),
                line(102, "Same thing that happened to everyone else in here.", "مثلما حدث للجميع هنا."),
                line(500, "Okay.", "حسنًا."),
                line(501, "Figure it out.", "تدبّر أمرك."),
            ],
        );
        let a = "subtitles";
        // nothing matched yet: nothing expected
        assert!(m.expect_match(a, "Yeah, like seven things my").is_none());
        let (_, _, k) = m.lookup("Anything good in there?", &[], &[]).unwrap();
        assert!(!m.seen(a, &k));
        // a start of the next line, read before it's all there
        assert_eq!(m.expect_match(a, "Yeah, like seven things my").as_deref(), Some("yeah like seven things my dumbass lawyer missed out"));
        // a garbled reading of it
        assert_eq!(m.expect_match(a, "Yeah, Iike seven thinqs my dumbas lawer mised out.").as_deref(), Some("yeah like seven things my dumbass lawyer missed out"));
        let (_, _, k) = m.lookup("Yeah, like seven things my dumbass lawyer missed out.", &[], &[]).unwrap();
        assert!(m.seen(a, &k), "it was expected");
        // "Figures." misread: the expected one, not "Figure it out." far in the game
        assert_eq!(m.expect_match(a, "Figurcs.").as_deref(), Some("figures"));
        // an exact line of the memory's that isn't expected: not taken for the expected one
        assert!(m.expect_match(a, "Figure it out.").is_none());
        // a short line predicts nothing
        let (_, _, k) = m.lookup("Okay.", &[], &[]).unwrap();
        m.seen("other", &k);
        assert!(m.expected("other").is_empty());
        // two lines not expected: the expectation is gone
        m.unexpected(a);
        m.unexpected(a);
        assert!(m.expected(a).is_empty());
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_glowing_instruction_finds_its_reviewed_line() {
        let path = tmp().with_extension("instr");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        let rev = |en: &str, ar: &str| Entry { en: key_of(en), ar: ar.into(), source: "reviewed".into(), ..Default::default() };
        m.set_shared("ar", vec![rev("Drive to the prison.", "قُد إلى السجن."), rev("Drive to the motel.", "قُد إلى الموتيل."), rev("Get in a vehicle.", "اركب مركبة.")]);
        assert_eq!(m.reviewed_like("Drive tofthe pr.iSoi7").as_deref(), Some("drive to the prison"));
        assert_eq!(m.reviewed_like("Get in a vehic").as_deref(), Some("get in a vehicle"));
        // as near one as the other: none
        assert!(m.reviewed_like("Drive to the").is_none());
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn better_sources_are_not_overwritten() {
        let path = tmp().with_extension("3");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        m.put("Take cover.", &vec![("احتمِ.".into(), None)], "claude");
        m.put("Take cover.", &vec![("خذ الغطاء".into(), None)], "local");
        assert_eq!(text(&m.get("Take cover.", &[], &[]).unwrap().0), "احتمِ.");
        // a reviewed line wins over everything and survives clearing the memory
        std::fs::write(path.join("reviewed.jsonl"), "{\"en\":\"Take cover!\",\"ar\":\"احتمِ بساتر!\",\"source\":\"x\"}\n").unwrap();
        let mut m = Memory::load(path.clone(), "ar");
        let (segs, src) = m.get("take cover", &[], &[]).unwrap();
        assert_eq!((text(&segs).as_str(), src.as_str()), ("احتمِ بساتر!", "reviewed"));
        m.clear();
        assert!(m.knows("Take cover."));
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_cut_off_line_finds_the_whole_one() {
        let path = tmp().with_extension("4");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        m.put("Me again. Can't wait to get out of here.", &vec![("أنا مجددًا. لا أطيق صبرًا للخروج من هنا.".into(), None)], "claude");
        m.put("Me again. Can't wait to see you.", &vec![("أنا مجددًا. لا أطيق صبرًا لرؤيتك.".into(), None)], "local");
        let (en, ar, _) = m.starting_with("Me again. Can't wait to ge...").unwrap();
        assert_eq!((en.as_str(), ar.as_str()), ("me again can't wait to get out of here", "أنا مجددًا. لا أطيق صبرًا للخروج من هنا."));
        // (too short a start to tell)
        assert!(m.starting_with("Me ag...").is_none());
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_reading_with_more_around_its_line_or_cut_short_finds_it() {
        let path = tmp().with_extension("pieces");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        let put = |m: &mut Memory, en: &str| m.put(en, &vec![(format!("[{en}]"), None)], "reviewed");
        for l in [
            "Steal an Ascot Paragon and sell it to Randy at Leonida Auto World.",
            "Deliver the vehicle to Randy to complete the job.",
            "Deliver the vehicle to Randy to collect.",
            "With the APB they got out on us...",
            "I hear sirens, I'm out of here.",
            "Kill him.",
            "Get in the car now",
        ] {
            put(&mut m, l);
        }
        let p = |l: &str| m.pieces(l).map(|v| v.join(" | "));
        // a heading in front, a label after
        assert_eq!(p("UNKNOWN LOCATION Steal an Ascot Paragon and sell it to Randy at Leonida Auto World").unwrap(), "steal an ascot paragon and sell it to randy at leonida auto world");
        assert_eq!(p("Deliver the vehicle to Randy to complete the job. SELL VALUE").unwrap(), "deliver the vehicle to randy to complete the job");
        // two lines read as one, the second speaker's name between them
        assert_eq!(p("With the APB they got out on us... ANDREA: I hear sirens, I'm out of here.").unwrap(), "with the apb they got out on us | i hear sirens i'm out of here");
        // cut short: the one line it starts; none when it starts two
        assert_eq!(p("Deliver the vehicle to Randy to comp").unwrap(), "deliver the vehicle to randy to complete the job");
        assert!(p("Deliver the vehicle to Randy to").is_none());
        // never a "not" or a "don't" left out
        assert!(p("Don't get in the car now").is_none());
        // too little of the reading left
        assert!(p("Kill him with your bare hands").is_none());
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_question_mark_read_as_0_finds_its_line() {
        let path = tmp().with_extension("zeros");
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        m.put("Aww shit, really? You okay? Did you get the stuff?", &vec![("[a]".into(), None)], "reviewed");
        m.put("Am I shot?", &vec![("[b]".into(), None)], "reviewed");
        m.put("Olaf?", &vec![("[c]".into(), None)], "reviewed");
        m.put("I went to school with Olaf.", &vec![("[d]".into(), None)], "reviewed");
        m.put("Take 20 shots", &vec![("خذ 20 لقطة".into(), None)], "reviewed");
        let t = |m: &Memory, l: &str| m.get(l, &[], &[]).map(|(s, _)| text(&s));
        assert_eq!(t(&m, "Aww shit, really 0 You okay 0 Did you get the stuff 0").as_deref(), Some("[a]"));
        assert_eq!(t(&m, "Am I shot 0").as_deref(), Some("[b]"));
        // two lines read as one, the first's "?" as 0
        assert_eq!(m.pieces("Olaf 0 I went to school With Olaf").unwrap(), vec!["olaf".to_string(), "i went to school with olaf".to_string()]);
        // a real number stays one
        assert_eq!(t(&m, "Take 20 shots").as_deref(), Some("خذ 20 لقطة"));
        let _ = std::fs::remove_dir_all(&path);
    }
}

#[cfg(test)]
mod perf {
    use super::*;

    #[test]
    fn a_near_match_gets_the_lines_own_number() {
        let fresh = |n: &str| {
            let path = std::env::temp_dir().join(format!("vi-translator-mem-num-{n}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Memory::load(path, "ar")
        };
        let add = |m: &mut Memory, en: &str, ar: &str| m.insert(key_of(en), Entry { en: key_of(en), ar: ar.into(), source: "reviewed".into(), ..Default::default() });
        // the game's time token in a reviewed line, and another time: "16:24" read
        let mut m = fresh("a");
        add(&mut m, "The next bus is estimated to arrive at ~1T~.", "من المتوقع أن تصل الحافلة التالية في ~1T~.");
        let (segs, _) = m.get("The next bus is estimated to arrive at 16:24.", &[], &[]).expect("near");
        assert_eq!(slot_text(&segs), "من المتوقع أن تصل الحافلة التالية في 16:24.");
        let mut m = fresh("b");
        add(&mut m, "The next bus is estimated to arrive at 4:07 pm.", "من المتوقع أن تصل الحافلة التالية الساعة 4:07 مساءً.");
        let (segs, _) = m.get("The next bus is estimated to arrive at 4:09 pm.", &[], &[]).expect("near");
        assert_eq!(slot_text(&segs), "من المتوقع أن تصل الحافلة التالية الساعة 4:09 مساءً.");
        // an exact line keeps its own; numbers that can't be matched one to one: none
        let (segs, _) = m.get("The next bus is estimated to arrive at 4:07 pm.", &[], &[]).expect("exact");
        assert_eq!(slot_text(&segs), "من المتوقع أن تصل الحافلة التالية الساعة 4:07 مساءً.");
        assert_eq!(renumbered("بين 3 و 5 دقائق", "between 4 and 6 minutes"), None);
        assert_eq!(renumbered("بين 3 و 5 دقائق", "between 3 and 5 minutes").as_deref(), Some("بين 3 و 5 دقائق"));
        assert_eq!(renumbered("اذهب إلى المتجر", "Go to the store").as_deref(), Some("اذهب إلى المتجر"));
        assert_eq!(renumbered("الحافلة في ١٦:٢٤", "bus at 16:24").as_deref(), Some("الحافلة في ١٦:٢٤"));
    }

    #[test]
    fn lookup_stays_fast_with_thousands_of_lines() {
        let path = std::env::temp_dir().join(format!("vi-translator-mem-perf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let mut m = Memory::load(path.clone(), "ar");
        for i in 0..5000 {
            let en = format!("This is game line number {i} about the heist and the cops near the bank");
            m.insert(key_of(&en), Entry { en: key_of(&en), ar: "نص".into(), source: "local".into(), ..Default::default() });
        }
        let t = std::time::Instant::now();
        let hit = m.knows("This is game line number 4321 about the heist and the cops near the bank");
        let exact_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let miss = m.knows("A completely different sentence that is not stored anywhere at all here");
        let miss_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let near = m.knows("This is game line number 4321 about the heist and the cops near the bnk");
        let near_ms = t.elapsed().as_secs_f64() * 1000.0;
        println!("5000 entries: exact hit {exact_ms:.2} ms, miss {miss_ms:.2} ms, near hit {near_ms:.2} ms");
        assert!(hit && !miss && near);
        let _ = std::fs::remove_dir_all(&path);
    }
}
