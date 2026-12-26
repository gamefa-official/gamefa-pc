//! The reading and translating, as the desktop app has always done it, for any host: the host
//! hands in the game picture (or each area's crop with the words its OCR read), and gets back,
//! through its `Sink`, the lines read and translated ("translation"), the game pages ("screen") and
//! status messages ("status-msg"), with the same timing as the desktop's overlays.
//!
//! - `Reader::step`: one pass over the areas of a frame (and the game's pages), as the desktop's
//!   reading thread does a few times a second;
//! - a translator thread: translation memory first, then the chosen translator (translate.rs);
//! - a presenter thread: decides when each area's translation is shown and hidden (`Presenter`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::frame::FrameData;
use crate::live::Live;
use crate::memory;
use crate::ocr::{self, Crop, Ocr, Word};
use crate::perf::{PerfKind, perf_note};
use crate::translate::{self, Segments, Translator};
use crate::{Paths, Sink, langs, pagescript, phrasebook, screens, speaker};

/// Translation-job id for the reason line of a profile screen.
pub const SCREEN_REASON: &str = "__screen_reason";
/// Translation jobs for pause-menu text (results go to Live::menu_cache).
pub const MENU_TEXT: &str = "__menu";

/// What the reading shares with the host and the other threads.
#[derive(Clone)]
pub struct Context {
    pub cfg: Arc<Mutex<Config>>,
    pub live: Arc<Live>,
    pub memory: Arc<Mutex<memory::Memory>>,
    pub sink: Arc<dyn Sink>,
    pub paths: Paths,
}


#[derive(Serialize, Clone)]
pub struct TranslationEvent {
    pub area: String,
    pub en: String,
    /// The English with the game's button icons in place of its "⟦n⟧" marks, drawn like the
    /// translation (`en` has 🎮 there instead)
    pub en_segments: Segments,
    pub segments: Segments,
    pub stats: String,
    pub error: Option<String>,
    /// Height of the English text line, as a fraction of the frame height (0 = unknown). The
    /// overlay sizes the Arabic from it so both look the same size.
    pub line_h: f64,
    /// The English text block (words + icons) as [x, y, w, h] fractions of the frame, so the Arabic
    /// can line up with the game's own box ("below the game's text box" placement).
    pub text_box: Option<[f64; 4]>,
    /// The game's own box around that text (GTA's help box) as [x, y, w, h] fractions, when its edges
    /// were found: the Arabic box below it takes exactly its left and right edges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_box: Option<[f64; 4]>,
    /// came from the translation memory (shown tinted while testing)
    pub cached: bool,
    /// when the English line appeared on screen (Unix ms; 0 = unknown)
    pub at: u64,
    /// Lines that keep their place (`LineSlots`): the slot of each of the block's parts, in the order
    /// of its lines ("\n" between them in `segments`; one slot: the whole translation). Slot 0 is the
    /// bottom of the translations above the game's lines, the next ones above it. Empty: drawn as one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<u32>,
    /// Which run of slots these are: a new one starts at slot 0 again (the lines before all gone).
    #[serde(skip_serializing_if = "is_zero")]
    pub slot_run: u64,
    /// Gamefa, F231: a translation at a fixed place: the number of each of its lines (`Column`), top to bottom. A line keeps its
    /// number, and the page keeps its place, for as long as it's up; a new one goes where there's room, above it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<u64>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

// ------------------------------------------------------------------------------------- line slots
//
// "Above the game's text", the translation following the game's lines (GTA VI's subtitles, stacking up
// from line 1): each line's translation keeps the place it first came in while its English is up. A line
// added to the block goes on top of the translations up; one gone leaves its place empty, the others
// staying where they are. Lines are known by their English (OCR's reading differences aside), never by
// their row: the block's rows all move when a line comes or goes.

/// How long a line gone from the block keeps its place for it to come back to (a reading that missed it
/// for a moment).
const SLOT_GRACE: Duration = Duration::from_millis(1500);

struct SlotLine {
    en: String,
    gone: Option<Instant>,
}

/// Which slot each line of a block of stacked lines is drawn in (see above).
#[derive(Default)]
pub struct LineSlots {
    /// by slot, bottom first: the line there (None: an empty place)
    slots: Vec<Option<SlotLine>>,
    /// goes up each time the slots start again from 0
    run: u64,
}

/// The same line of the game's, read twice: alike, or one going on from the other (a speaker's line
/// joined by the next, as one part). Compared in lower-case letters and digits.
fn same_line(a: &str, b: &str) -> bool {
    let norm = |t: &str| t.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let (a, b) = (norm(a), norm(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b || ocr::similar(&a, &b) {
        return true;
    }
    let (short, long) = if a.chars().count() <= b.chars().count() { (&a, &b) } else { (&b, &a) };
    let n = short.chars().count();
    n >= 8 && ocr::similar(short, &long.chars().take(n).collect::<String>())
}

impl LineSlots {
    /// The block's lines (`parts`, its English, top to bottom) as read now -> each one's slot, and the run.
    pub fn assign(&mut self, parts: &[String], now: Instant) -> (Vec<u32>, u64) {
        let held = |l: &SlotLine| l.gone.is_none_or(|g| now.saturating_duration_since(g) < SLOT_GRACE);
        let mut taken = vec![false; self.slots.len()];
        let mut out: Vec<Option<u32>> = vec![None; parts.len()];
        // (the lines up first; a line gone a moment ago only for a part none of them is)
        for pass in 0..2 {
            for (i, p) in parts.iter().enumerate() {
                if out[i].is_some() {
                    continue;
                }
                let found = self.slots.iter().enumerate().position(|(k, l)| {
                    !taken[k] && l.as_ref().is_some_and(|l| (if pass == 0 { l.gone.is_none() } else { held(l) }) && same_line(&l.en, p))
                });
                if let Some(k) = found {
                    taken[k] = true;
                    out[i] = Some(k as u32);
                }
            }
        }
        if self.run == 0 || out.iter().all(Option::is_none) {
            // (none of the lines before is in this block: it starts again at the bottom)
            self.slots.clear();
            taken.clear();
            self.run += 1;
        }
        // the lines before not in this block: gone (their place kept for a moment, then empty)
        for (k, l) in self.slots.iter_mut().enumerate() {
            if !taken[k] {
                match l {
                    Some(line) if line.gone.is_none() => line.gone = Some(now),
                    Some(line) if !held(line) => *l = None,
                    _ => {}
                }
            }
        }
        // (empty places at the top go: nothing above them to keep where it is)
        while matches!(self.slots.last(), Some(None)) {
            self.slots.pop();
        }
        for (i, p) in parts.iter().enumerate() {
            match out[i] {
                // (its latest reading: a line joined by the next is compared as it reads now)
                Some(k) => self.slots[k as usize] = Some(SlotLine { en: p.clone(), gone: None }),
                None => {
                    // a new line: on top of the ones up
                    self.slots.push(Some(SlotLine { en: p.clone(), gone: None }));
                    out[i] = Some(self.slots.len() as u32 - 1);
                }
            }
        }
        (out.into_iter().map(|k| k.unwrap_or(0)).collect(), self.run)
    }
    /// Nothing up any more: the next lines start at the bottom.
    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

/// A translation's parts, split where a "\n" segment stands alone between them (as the translating
/// joins a block's parts).
fn split_parts(segs: &Segments) -> Vec<String> {
    let mut out = vec![String::new()];
    for (t, c) in segs {
        if t == "\n" && c.is_none() {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push_str(t);
        }
    }
    out
}

/// The slots of a block's translation (see LineSlots): one for each of its parts when its English and
/// its translation have as many parts, else one for all of it.
fn slots_for(keeper: &mut LineSlots, ev: &TranslationEvent, now: Instant) -> (Vec<u32>, u64) {
    let en = split_parts(&ev.en_segments);
    let ar = split_parts(&ev.segments);
    if en.len() > 1 && en.len() == ar.len() {
        keeper.assign(&en, now)
    } else {
        keeper.assign(std::slice::from_ref(&ev.en), now)
    }
}

// ------------------------------------------------------------------------------------- the column
//
// Gamefa, F231 (owner 2026-12-24, films F214-F217: "a subtitle isn't over, a new one comes and the one before jumps up; better the
// new one sits above it"; "the talk in Spanish changes colour and jumps"): the translation at its own fixed place (GTA VI's, and
// any game's whose place the player chose). It was one block: a line joining it pushed the one up a line higher, and the block
// was written anew with every other reading of the same words. Now each line has a number for as long as it's up; the pages keep
// each number where it first was (`drawColumn` in common.js). What a line says, its name and its grey stay as they went up.

/// A line gone from the block stays up this long when nothing new came: a reading that missed it.
const LINGER: Duration = Duration::from_millis(500);

struct ColumnLine {
    id: u64,
    en: String,
    fa: Segments,
    /// its translation came from what's known (its words read right), not of a reading with a letter wrong
    sure: bool,
    gone: Option<Instant>,
}

/// The lines up at a fixed place, top to bottom as the game has them (see above).
#[derive(Default)]
pub struct Column {
    up: Vec<ColumnLine>,
    last: u64,
}

/// What's said, in lower-case words: no name, no "In Spanish:".
fn said(t: &str) -> Vec<String> {
    let t = speaker::without_name(t).unwrap_or(t);
    t.split_whitespace().map(|w| w.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>()).filter(|w| !w.is_empty()).collect()
}

/// The speaker's name a line begins with, in lower-case letters ("" when it has none).
fn name_of(t: &str) -> String {
    match speaker::without_name(t) {
        Some(rest) if speaker::any_language_tag(t).is_none() => t[..t.len() - rest.len()].split(':').next().unwrap_or("").to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect(),
        _ => String::new(),
    }
}

/// The same words, a few letters read another way.
fn alike(a: &[String], b: &[String]) -> bool {
    !a.is_empty() && (a == b || ocr::similar(&a.join(" "), &b.join(" ")))
}

/// Is `part` a piece of `whole`: its words one after another there (a letter read wrong aside)?
fn piece(part: &[String], whole: &[String]) -> bool {
    let n = part.len();
    n > 0 && n <= whole.len() && whole.windows(n).any(|w| if n < 3 { w == part } else { alike(w, part) })
}

/// The grey of a part (the game's for the speaker before): put on it, or taken off.
fn greyed(segs: &mut Segments, grey: bool) {
    for (t, c) in segs.iter_mut().filter(|(t, _)| t != "\n") {
        match c.as_deref() {
            Some("dim") if !grey => *c = None,
            None if grey && !t.is_empty() => *c = Some("dim".into()),
            _ => {}
        }
    }
}

fn is_grey(segs: &Segments) -> bool {
    segs.iter().any(|(_, c)| c.as_deref() == Some("dim"))
}

impl Column {
    /// The block as translated now (`en`, `fa`: its parts, top to bottom) -> the lines to show, each with its number.
    fn put(&mut self, en: Vec<String>, fa: Vec<Segments>, sure: bool, now: Instant) {
        // (the same words read as other rows or parts — two lines for one, or the name missed: what's up stays as it is)
        let live: Vec<usize> = (0..self.up.len()).filter(|&k| self.up[k].gone.is_none()).collect();
        let all = |v: &mut dyn Iterator<Item = &String>| v.flat_map(|t| said(t)).collect::<Vec<_>>();
        let name_now = en.iter().any(|t| !name_of(t).is_empty()) && live.iter().all(|&k| name_of(&self.up[k].en).is_empty());
        if live.len() != en.len() && !live.is_empty() && !name_now && alike(&all(&mut live.iter().map(|&k| &self.up[k].en)), &all(&mut en.iter())) {
            return;
        }
        let mut taken = vec![false; self.up.len()];
        let mut next: Vec<ColumnLine> = Vec::new();
        let mut fresh = false;
        for (en, mut fa) in en.into_iter().zip(fa) {
            let (words, name) = (said(&en), name_of(&en));
            let same = |l: &ColumnLine| {
                let (w, n) = (said(&l.en), name_of(&l.en));
                // (another speaker's same words are another line; a name not read this time, or a letter of it wrong, is not)
                (name.is_empty() || n.is_empty() || name == n || edit_distance(&name, &n) * 3 <= name.chars().count().max(n.chars().count()))
                    && (alike(&w, &words)
                        // (a piece of a named line read without its name, or the whole of what was up as one)
                        || piece(&words, &w) && name.is_empty() && !n.is_empty()
                        || piece(&w, &words) && n.is_empty() && !name.is_empty()
                        // (the line going on: read as it came in, or joined by the same speaker's next)
                        || w.len() >= 2 && words.len() > w.len() && alike(&w, &words[..w.len()]))
            };
            let k = (0..self.up.len()).find(|&k| !taken[k] && self.up[k].gone.is_none() && same(&self.up[k])).or_else(|| (0..self.up.len()).find(|&k| !taken[k] && same(&self.up[k])));
            match k {
                Some(k) => {
                    taken[k] = true;
                    // (its rows up as lines of their own, read before its name was: all of them this one)
                    if !name.is_empty() {
                        for j in 0..self.up.len() {
                            taken[j] = taken[j] || name_of(&self.up[j].en).is_empty() && piece(&said(&self.up[j].en), &words);
                        }
                    }
                    let was = &self.up[k];
                    let blank = !was.fa.iter().any(|(t, _)| !t.trim().is_empty());
                    // (more of it read since, its name read now, or its translation come: as it is now, in the grey it had)
                    let more = words.len() > said(&was.en).len() + 1 || name_of(&was.en).is_empty() && !name.is_empty();
                    // (or read right now, where the one up came of a letter read wrong: once)
                    let (en, fa) = if blank || (more || sure && !was.sure) && fa.iter().any(|(t, _)| !t.trim().is_empty()) {
                        if !blank {
                            greyed(&mut fa, is_grey(&was.fa));
                        }
                        (en, fa)
                    } else {
                        (was.en.clone(), was.fa.clone())
                    };
                    next.push(ColumnLine { id: was.id, en, fa, sure: sure || was.sure, gone: None });
                }
                None => {
                    fresh = true;
                    self.last += 1;
                    next.push(ColumnLine { id: self.last, en, fa, sure, gone: None });
                }
            }
        }
        // (the lines not in it any more: a moment longer, unless something new was said)
        for (k, l) in std::mem::take(&mut self.up).into_iter().enumerate() {
            if !taken[k] && !fresh {
                let gone = l.gone.unwrap_or(now);
                if now.saturating_duration_since(gone) < LINGER {
                    next.insert(k.min(next.len()), ColumnLine { gone: Some(gone), ..l });
                }
            }
        }
        self.up = next;
    }
    /// The lines whose moment is over: taken out. True when there were any.
    fn drop_gone(&mut self, now: Instant) -> bool {
        let n = self.up.len();
        self.up.retain(|l| l.gone.is_none_or(|g| now.saturating_duration_since(g) < LINGER));
        self.up.len() != n
    }
    /// The block's own lines coloured since (its highlighted words found): theirs, in the grey each had.
    fn recolour(&mut self, fa: Vec<Segments>) {
        let live: Vec<&mut ColumnLine> = self.up.iter_mut().filter(|l| l.gone.is_none()).collect();
        if live.len() == fa.len() {
            for (l, mut fa) in live.into_iter().zip(fa) {
                greyed(&mut fa, is_grey(&l.fa));
                l.fa = fa;
            }
        }
    }
    /// The lines as an event has them.
    fn show(&self, ev: &mut TranslationEvent) {
        let join = |v: Vec<Segments>| v.join(&("\n".to_string(), None));
        ev.lines = self.up.iter().map(|l| l.id).collect();
        ev.segments = join(self.up.iter().map(|l| l.fa.clone()).collect());
        if self.up.len() > 1 || ev.en_segments.iter().any(|(t, c)| t == "\n" && c.is_none()) {
            ev.en_segments = join(self.up.iter().map(|l| vec![(l.en.clone(), None)]).collect());
        }
        ev.en = self.up.iter().map(|l| l.en.as_str()).collect::<Vec<_>>().join(" ");
    }
}

/// A block's parts, split where a "\n" stands alone between them.
fn parts_of(segs: &Segments) -> Vec<Segments> {
    segs.split(|(t, c)| t == "\n" && c.is_none()).map(<[_]>::to_vec).collect()
}

/// The block put into the column (one line when its English and its translation don't pair up).
fn put_in_column(col: &mut Column, ev: &mut TranslationEvent, now: Instant) {
    let (en, fa) = (split_parts(&ev.en_segments), parts_of(&ev.segments));
    if en.len() > 1 && en.len() == fa.len() {
        col.put(en, fa, ev.cached, now);
    } else {
        col.put(vec![ev.en.clone()], vec![ev.segments.clone()], ev.cached, now);
    }
    col.show(ev);
}

/// ------------------------------------------------------------------------------------- size lock
//
// The game draws each kind of text (subtitles, instructions, the Mission Failed reason) in one fixed
// font size, but the measured height of a line changes with its letters ("we are" vs "Back off!").
// So the size is measured on the first few lines (robustly: see `text_height`), then locked for the
// session: every Arabic line of that kind has the same size. Locked sizes are kept in text-sizes.json
// for the next sessions, with the picture's resolution: a picture of another resolution (another
// capture card or source, the card set to another mode) has its text at other sizes, so they're
// measured again. A size kept from before is used only while this session's lines agree with it (it
// may come from another source at the same resolution). The player picking another subtitle size in
// the game (Small, Medium, Large) shows GTA VI's settings sample line, which sets it at once (`set`);
// otherwise only most of the last lines clearly bigger, or clearly smaller, lock another size (five
// short, all-caps or misread lines in a row moved it, and back: the Arabic grew and shrank).

const SIZE_SAMPLES: usize = 5;
/// The settings sample line read again this much off its size: sent again at the new size.
const SIZE_DRIFT: f64 = 0.15;
/// After the lock: the last SIZE_WINDOW lines' median this much off the locked size, and SIZE_DRIFT_LINES
/// of them off on that side, lock a new size (GTA's subtitle sizes are ~20% apart).
const SIZE_RELOCK: f64 = 0.20;
const SIZE_DRIFT_LINES: usize = 8;
const SIZE_WINDOW: usize = 15;
/// The size the first lines had (one kept from before, or the first line's), within this of the median
/// of the session's first lines: kept when it locks (nothing changes on screen).
const SIZE_KEEP: f64 = 0.12;
/// Pictures this many pixels apart (a phone's capture cropped a line or two) are the same resolution.
const RES_SLACK: u32 = 4;

/// A kind of text's size this session.
#[derive(Default)]
struct SizeNow {
    /// lines measured before the lock
    samples: Vec<f64>,
    /// the size given so far (every line before the lock has it too)
    given: Option<f64>,
    /// locked for the session
    locked: bool,
    /// the last SIZE_WINDOW lines measured since the lock
    recent: std::collections::VecDeque<f64>,
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[s.len() / 2]
}

/// A text's letter height as a fraction of the frame, measured so its own letters don't change it: the
/// median height of its words of three letters or more (the median, as the words of any reading were
/// measured before: the sizes the pages draw at are matched to it), from the lines that have
/// `min_words` such words or more (a short reply, "OK.", "we are", measured a size smaller). None
/// when no line has.
fn text_height(words: &[Word], fh: u32, min_words: usize) -> Option<f64> {
    if fh == 0 {
        return None;
    }
    let long = |w: &&Word| w.text.chars().filter(|c| c.is_alphabetic()).count() >= 3;
    let mut lines: Vec<u32> = words.iter().map(|w| w.line).collect();
    lines.sort_unstable();
    lines.dedup();
    let mut hs: Vec<u32> = Vec::new();
    for l in lines {
        let ws: Vec<&Word> = words.iter().filter(|w| w.line == l).filter(long).collect();
        if ws.len() >= min_words.max(1) {
            hs.extend(ws.iter().map(|w| w.rect.3));
        }
    }
    if hs.is_empty() {
        return None;
    }
    hs.sort_unstable();
    Some(hs[hs.len() / 2] as f64 / fh as f64)
}

/// The words' median height as a fraction of the frame (0 when none): a reading's size when nothing
/// better is known.
fn median_height(words: &[Word], fh: u32) -> f64 {
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    match hs.get(hs.len() / 2) {
        Some(&h) if fh > 0 => h as f64 / fh as f64,
        _ => 0.0,
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct SizeLock {
    locked: HashMap<String, f64>,
    /// The picture's width and height the sizes were measured on (None: not known yet)
    #[serde(default)]
    res: Option<(u32, u32)>,
    #[serde(skip)]
    now: HashMap<String, SizeNow>,
    /// where they are kept (None: nowhere)
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl SizeLock {
    /// The sizes kept in `path` (text-sizes.json in the data folder), kept there from now on.
    pub fn load(path: PathBuf) -> Self {
        let mut s: Self = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.locked.retain(|_, v| Self::plausible(*v));
        s.path = Some(path);
        s
    }

    /// A line's height as a share of the frame that text can have (a script's mistake, or NaN, isn't).
    fn plausible(v: f64) -> bool {
        v > 0.0 && v <= 0.5
    }

    /// The size to use for this kind of text, given this line's measured height (fractions of the frame):
    /// a page's text, measured by its script.
    fn size(&mut self, kind: &str, measured: f64) -> f64 {
        self.size_read(kind, Some(measured), measured)
    }

    /// The size to use for this kind of text, given this reading's height measured robustly (`text_height`;
    /// None: not measured well — a short line, two speakers' lines, a reading not sure) and its words' median
    /// height (`raw`: only while nothing better is known). Never 0 once a size is known.
    fn size_read(&mut self, kind: &str, measured: Option<f64>, raw: f64) -> f64 {
        let stored = self.locked.get(kind).copied();
        let s = self.now.entry(kind.into()).or_default();
        let m = measured.filter(|v| Self::plausible(*v));
        if s.locked {
            let v = s.given.unwrap_or_default();
            let Some(m) = m else { return v };
            s.recent.push_back(m);
            if s.recent.len() > SIZE_WINDOW {
                s.recent.pop_front();
            }
            // the game's subtitle size changed: most of the last lines clearly off, on one side
            let recent: Vec<f64> = s.recent.iter().copied().collect();
            let off = median(&recent) / v - 1.0;
            let far = |x: f64, sign: f64| (x / v - 1.0).abs() >= SIZE_RELOCK && (x / v - 1.0).signum() == sign;
            let side: Vec<f64> = recent.iter().copied().filter(|&x| far(x, off.signum())).collect();
            // (and hardly any off on the other side: misreadings both ways aren't a new size)
            let other = recent.iter().filter(|&&x| far(x, -off.signum())).count();
            if off.abs() < SIZE_RELOCK || side.len() < SIZE_DRIFT_LINES || other * 4 > side.len() {
                return v;
            }
            let new = median(&side);
            s.given = Some(new);
            s.recent.clear();
            self.locked.insert(kind.into(), new);
            self.store();
            return new;
        }
        if let Some(m) = m {
            s.samples.push(m);
            if s.given.is_none() {
                // (a size kept from before: only when this line agrees with it — it may be another source's)
                s.given = Some(match stored {
                    Some(v) if (m / v - 1.0).abs() < SIZE_RELOCK => v,
                    _ => m,
                });
            }
            if s.samples.len() >= SIZE_SAMPLES {
                let med = median(&s.samples);
                let g = s.given.unwrap_or(med);
                // (the size the first lines had, when the median agrees with it: nothing changes on screen)
                let v = if (med / g - 1.0).abs() < SIZE_KEEP { g } else { med };
                s.given = Some(v);
                s.locked = true;
                s.samples.clear();
                self.locked.insert(kind.into(), v);
                self.store();
                return v;
            }
            return s.given.unwrap_or(m);
        }
        // (not measured well: the size given so far, the one kept from before, else this reading's own — once)
        if s.given.is_none() && stored.is_none() && Self::plausible(raw) {
            s.given = Some(raw);
        }
        s.given.or(stored).unwrap_or(0.0)
    }

    /// The size this kind of text has now, the reading `measured` (as for `size_read`) not counted: the one given
    /// so far this session, else as its first line would have it (a black box drawn before its line is sent: the
    /// size its translation gets).
    fn current(&self, kind: &str, measured: Option<f64>) -> Option<f64> {
        if let Some(v) = self.now.get(kind).and_then(|s| s.given) {
            return Some(v);
        }
        let stored = self.locked.get(kind).copied();
        match (stored, measured.filter(|v| Self::plausible(*v))) {
            (Some(v), Some(m)) if (m / v - 1.0).abs() >= SIZE_RELOCK => Some(m),
            (Some(v), _) => Some(v),
            (None, m) => m,
        }
    }

    /// This kind of text is `measured` tall now, locked at once: GTA VI's settings show "This is a subtitle." at
    /// the size just picked (many lines, the usual way, took minutes of a slow conversation).
    fn set(&mut self, kind: &str, measured: f64) -> f64 {
        if !Self::plausible(measured) {
            return self.size_read(kind, None, 0.0);
        }
        self.now.insert(kind.into(), SizeNow { given: Some(measured), locked: true, ..SizeNow::default() });
        self.locked.insert(kind.into(), measured);
        self.store();
        measured
    }

    /// The picture now being read is `w`×`h`: sizes measured on a picture of another resolution are
    /// forgotten, and measured again on the next lines. True when they were. (A picture a few pixels
    /// smaller or bigger — a phone's capture cropped — is the same.)
    fn at_resolution(&mut self, w: u32, h: u32) -> bool {
        if w == 0 || h == 0 || self.res.is_some_and(|(rw, rh)| rw.abs_diff(w) <= RES_SLACK && rh.abs_diff(h) <= RES_SLACK) {
            return false;
        }
        // (sizes saved before the resolution was kept: taken as measured on this picture)
        let other = self.res.is_some();
        if other {
            self.locked.clear();
            self.now.clear();
        }
        self.res = Some((w, h));
        self.store();
        other
    }

    fn store(&self) {
        // (tests never touch the player's own file)
        if cfg!(test) {
            return;
        }
        let Some(path) = &self.path else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

#[derive(Clone)]
struct Job {
    area: String,
    seq: u64,
    /// English text; may contain button-icon placeholders "⟦n⟧"
    en: String,
    phrases: Vec<(String, String)>,
    /// Button icons cut from the frame (PNG data URLs), in placeholder order
    icons: Vec<String>,
    /// English line height as a fraction of the frame height (0 = unknown)
    line_h: f64,
    /// When this English line first appeared on screen
    en_start: Instant,
    /// The English text block as [x, y, w, h] fractions of the frame
    text_box: Option<[f64; 4]>,
    /// The game's box around it (see TranslationEvent::game_box)
    game_box: Option<[f64; 4]>,
    /// Two speakers' lines (see ocr::speaker_lines): each part with its brightness; empty = one line
    parts: Vec<(String, f64)>,
    /// What's looked up in the memory for the line (or each part), when not the text read: the line
    /// expected next that a poor reading was taken for (empty: as read)
    look: Vec<String>,
    /// Shown already from the memory without the game's coloured words: the translator only finds the
    /// Arabic of the highlighted words and the line is sent again coloured (`PMsg::Recolored`), if it
    /// is still up. A remembered line is shown at once, not after the translator.
    recolor: bool,
}

#[derive(Default)]
struct AreaState {
    candidate: String,
    /// An area whose lines stack up: the candidate's and the current text's lines, top to bottom (a
    /// block is the same block when its lines are, one by one: as one text, a line added to or gone
    /// from three or more still read as "the same")
    candidate_lines: Vec<String>,
    current_lines: Vec<String>,
    candidate_since: Option<Instant>,
    current: String,
    last_seen: Option<Instant>,
    /// translation-job seq of the English line now on screen (0 = none)
    current_seq: u64,
    /// when that line appeared
    current_start: Option<Instant>,
    /// The line on screen was sent without the game's coloured words: read on its first frame, while
    /// GTA VI's instructions still fade in with a white glow. Its colours are looked for again until then.
    colors_until: Option<Instant>,
    /// Where the game's own box was last found in this area (crop pixels), and when: its edges get
    /// lost over a dark scene, its place doesn't change (see ocr::in_game_box).
    game_box: Option<((u32, u32, u32, u32), Instant)>,
    /// The text read in it then.
    game_box_text: String,
    /// The line on screen's English box and game box, as first sent: the same line sent again (its
    /// colours seen) keeps them (a reading with a stray mark made its black box wider, then narrower)
    line_boxes: Option<(Option<[f64; 4]>, Option<[f64; 4]>)>,
    /// When the line on screen was last read (other text read since: it's gone, see the reading), and
    /// whether its end was told already.
    current_seen: Option<Instant>,
    current_ended: bool,
    /// The anchored box's text last read (its first line's left and top, crop pixels): the box's text
    /// stays still from one read to the next, a sign's moves with the camera.
    anchored_at: Option<(u32, u32)>,
    /// (Gamefa) The subtitles read well once and held while their letters are on the picture.
    steady: crate::steady::Steady,
}

/// Stacked lines in parts to translate (ocr::speaker_lines), one speaker's lines together: with the
/// speakers' names on, a line with no name of its own is the named one's above it going on (a sentence
/// ending a line split "I don't wanna go out like this, man, come on!" from "Just chill for a second,
/// please! Let me go!", translated alone and wrong, the whole line reviewed). Fewer than two: none.
fn stack_parts(cr: &Crop, words: &[ocr::Word]) -> Vec<(String, f64)> {
    let parts = ocr::speaker_lines(cr, words);
    // (a name of its own: "Name:", or one of the game's speakers with its colon misread — "Tourist.")
    let named = |t: &str| {
        ocr::split_name(t).is_some()
            // (or misread, "|ason:", "lucia:": one of the game's people, or a language tag)
            || speaker::loose_known(t).is_some()
            || t.split_whitespace().next().is_some_and(|w| {
                let n = w.trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | '•' | '\'' | '?'));
                n.len() < w.len() && n.chars().next().is_some_and(|c| c.is_uppercase()) && speaker::is_known(n)
            })
    };
    if !parts.iter().any(|(t, _)| named(t)) {
        return parts;
    }
    let mut out: Vec<(String, f64)> = Vec::new();
    for (t, b) in parts {
        match out.last_mut() {
            Some((pt, pb)) if !named(&t) && (b - *pb).abs() < 0.1 => {
                pt.push(' ');
                pt.push_str(&t);
            }
            _ => out.push((t, b)),
        }
    }
    if out.len() < 2 { Vec::new() } else { out }
}

/// A HUD notice the game shows where its subtitles are ("COLLECTION GONE FISHIN'", "MISSION PASSED"),
/// or junk read in capitals ("!IOOKER"): five letters or more, none of them lower case.
fn hud_notice(line: &str) -> bool {
    let letters = line.chars().filter(|c| c.is_alphabetic()).count();
    letters >= 5 && !line.chars().any(|c| c.is_lowercase())
}

/// Levenshtein distance between two texts (characters).
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Each area's highlight colours as last seen this session (for a line never seen in colour yet).
static AREA_COLORS: std::sync::LazyLock<Mutex<HashMap<String, Vec<String>>>> = std::sync::LazyLock::new(Default::default);

/// GTA VI's highlight pink (its instructions' "prison", measured on captured frames).
const GTA6_HIGHLIGHT: &str = "#ff7da7";

/// Each line's highlighted words and colours as last seen this session (its text in lower-case letters
/// and digits -> its phrases): a line that comes back is coloured from its first frame.
static LINE_COLORS: std::sync::LazyLock<Mutex<HashMap<String, Vec<(String, String)>>>> = std::sync::LazyLock::new(Default::default);

/// The same text (OCR's reading differences aside): for stacked lines (`la`, `lb`: their lines), the
/// same lines one by one; else the whole text alike.
/// GTA VI's settings' sample subtitle, "This is a subtitle.", shown at the size just picked (read at times
/// without its "a").
fn settings_sample(en: &str) -> bool {
    let n: String = en.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    n == "thisisasubtitle" || n == "thisissubtitle"
}

fn same_text(a: &str, la: &[String], b: &str, lb: &[String]) -> bool {
    if !la.is_empty() && !lb.is_empty() {
        la.len() == lb.len() && la.iter().zip(lb).all(|(x, y)| ocr::similar(x, y))
    } else {
        ocr::similar(a, b)
    }
}

/// `reading` is `line` with a word or two missing (the OCR missing a faint word): the same speaker,
/// its other words all there, in order, and at least half of the line's. Words compared in lower-case
/// letters and digits.
fn words_dropped(reading: &str, line: &str) -> bool {
    let (Some(r_rest), Some(l_rest)) = (speaker::without_name(reading), speaker::without_name(line)) else { return false };
    let norm = |t: &str| t.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let (r_name, l_name) = (norm(&reading[..reading.len() - r_rest.len()]), norm(&line[..line.len() - l_rest.len()]));
    if r_name.is_empty() || r_name != l_name {
        return false;
    }
    let words = |t: &str| t.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    let (rw, lw) = (words(r_rest), words(l_rest));
    if rw.is_empty() || rw.len() >= lw.len() || rw.len() * 2 < lw.len() {
        return false;
    }
    // (in order: each of the reading's words found after the one before it)
    let mut it = lw.iter();
    rw.iter().all(|w| it.any(|l| l == w))
}

/// Gamefa, F232 (owner 2026-12-24, film F215: "Guard: In Spanish: I don't think I'm gonna put my money on him / tonight.", grey over a
/// sunlit floor: its first row went unread and «امشب؟» took its place for three seconds; its name went unread and came back, the
/// translation written anew each time): the reading `rows` is what's up (`up`) with its name or some of its rows not read. With
/// names on, every line the game puts up begins with one: rows without any, all of them words of the line up, are that line.
fn still_that_line(rows: &[String], up: &[String]) -> bool {
    if rows.is_empty() || !up.first().is_some_and(|l| !name_of(l).is_empty()) || rows.iter().any(|r| !name_of(r).is_empty()) {
        return false;
    }
    let words = |v: &[String]| v.iter().flat_map(|r| said(r)).collect::<Vec<_>>();
    let (part, whole) = (words(rows), words(up));
    // (a word or two: a row of it, not "No." in the middle of one)
    if part.len() < 3 { up.iter().any(|l| said(l) == part) } else { piece(&part, &whole) }
}

/// How long the game's box is remembered where it was found last.
const GAME_BOX_KEEP: Duration = Duration::from_secs(15);

/// Instant -> Unix milliseconds.
fn unix_ms(t: Instant) -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    now.saturating_sub(t.elapsed()).as_millis() as u64
}

// ------------------------------------------------------------------------------------- presenter
//
// Decides WHEN each area's Arabic is shown and hidden:
//  - an Arabic line stays up as long as its English line was on screen (so it ends as much after the
//    English as it started after it — the translation delay);
//  - when the next line's translation is ready and the current one has had its full time, it
//    switches straight away; if not, the next line waits only until it has;
//  - but a line never outstays its English by more than MAX_LAG: a translation that came very late
//    (e.g. menu text read minutes before it was translated) mustn't hold up the lines after it.

/// The most an Arabic line may stay up after its English left the screen.
const MAX_LAG: Duration = Duration::from_secs(3);

/// How a translation's lines keep their places.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Keep {
    No,
    /// above the game's stacked lines, going up and down with them (LineSlots)
    Ride,
    /// at the area's own fixed place (Column)
    Fixed,
}

/// `Keep` of an area now.
fn keep_of(c: &Config, area: &str) -> Keep {
    if !c.fx(area).stacks(area) || c.cover_look() {
        Keep::No
    } else if c.rides(area) {
        Keep::Ride
    } else {
        Keep::Fixed
    }
}

enum PMsg {
    /// A translation is ready to show.
    /// `now`: it replaces the area's translation at once (stacked lines: see Presenter::ready_now).
    /// `keep`: its lines keep their places (LineSlots: the translation follows the game's lines; Column: at a fixed place).
    /// `late`: its English was replaced on screen meanwhile (F213): shown only if no newer line is ready, and not for long after.
    Ready { seq: u64, en_start: Instant, ev: TranslationEvent, now: bool, keep: Keep, late: bool },
    /// The line with this seq again, its highlighted words now coloured (see `Job::recolor`): it
    /// takes the place of the one waiting or up, nothing else changing (its time, its lines' places).
    Recolored { seq: u64, ev: TranslationEvent },
    /// The English line with this seq left the screen at `at` (gone, or replaced by the next line).
    Ended { area: String, seq: u64, at: Instant },
    /// A full-screen page took over (or the language changed): hide every area now, and drop the
    /// translations of every line read so far (seq up to `upto`) that are still on their way.
    ClearAll { upto: u64 },
}

struct Shown {
    seq: u64,
    shown_at: Instant,
    en_start: Instant,
}

/// What the presenter wants on screen.
#[derive(Debug, PartialEq)]
enum Act {
    Show { area: String, seq: u64 },
    Hide { area: String },
}

/// The timing rules, kept free of the app so they can be tested.
#[derive(Default)]
pub struct Presenter {
    showing: HashMap<String, Shown>,
    pending: HashMap<String, (u64, Instant)>,
    ended: HashMap<(String, u64), Instant>,
    /// translations of lines up to this seq come too late (a page took over since): dropped
    cleared_upto: u64,
    /// areas whose waiting translation goes up at once (see ready_now)
    now: std::collections::HashSet<String>,
    /// A translation leaves with its English (the app's): not held up for as long as it took to come
    /// (a line the translator took 600 ms for stayed 600 ms after its English left)
    follow: bool,
    /// Gamefa: the dialogue's lines stay this much longer when no next one is ready (the player's: Config::gamefa_stay_s)
    stay: Duration,
}

/// How long the end of an English line is remembered (a translation can come minutes late: the
/// first one, while the offline model downloads).
const ENDED_KEEP: Duration = Duration::from_secs(3600);
/// Gamefa (owner 2026-11-30, Windows 0.1.60; lost in the move to VI's core, back 2026-12-06): no flicker, every line
/// stays up this long at the least (a walk past clouds or trees: the OCR loses the line for a moment)
const MIN_SHOW: Duration = Duration::from_millis(600);
/// Gamefa (owner 2026-12-06: "no flicker, no blinking"; fast talk): a line whose English has gone stays this much longer
/// when no next line is ready yet, so one line follows the next with no empty moment between them (a blink)
// (2026-12-07, owner: "it still blinks": 1 s, with the drop-out floor at 500 ms)
const GAP_HOLD: Duration = Duration::from_millis(1000);

impl Presenter {
    /// A translation is ready; false (dropped) when its line was cleared by a page meanwhile.
    fn ready(&mut self, area: &str, seq: u64, en_start: Instant) -> bool {
        if seq <= self.cleared_upto {
            return false;
        }
        // (F213: translated side by side, an older line can come back after a newer one: it never takes its place)
        if self.showing.get(area).is_some_and(|s| s.seq > seq) || self.pending.get(area).is_some_and(|p| p.0 > seq) {
            return false;
        }
        self.pending.insert(area.into(), (seq, en_start)); // only the newest ready line waits
        true
    }
    /// A translation that replaces the area's at once, not after the one up has had its time: lines
    /// that stack up (GTA VI's subtitles) come and go as one block, the lines up already being part
    /// of the new block (a line added under them, or the top one gone): holding the old block up meant
    /// English on screen without its translation for a moment each time.
    fn ready_now(&mut self, area: &str, seq: u64, en_start: Instant) -> bool {
        let ok = self.ready(area, seq, en_start);
        if ok {
            self.now.insert(area.into());
        }
        ok
    }
    /// F213: the line's English left the screen too long ago for its translation to go up now.
    fn too_late(&self, area: &str, seq: u64, now: Instant) -> bool {
        self.ended.get(&(area.into(), seq)).is_some_and(|end| now > *end + LATE)
    }
    fn ended(&mut self, area: &str, seq: u64, at: Instant) {
        self.ended.insert((area.into(), seq), at);
        // (a line after the one up ended, the one up's end never told — stacked lines don't end the
        // block up when a line joins it: see the reading): it ended then too
        if let Some(s) = self.showing.get(area).filter(|s| s.seq < seq) {
            self.ended.entry((area.into(), s.seq)).or_insert(at);
        }
    }
    fn clear_all(&mut self, upto: u64) -> Vec<Act> {
        self.cleared_upto = self.cleared_upto.max(upto);
        self.pending.clear();
        self.showing.drain().map(|(area, _)| Act::Hide { area }).collect()
    }
    fn tick(&mut self, now: Instant) -> Vec<Act> {
        let mut acts = Vec::new();
        let areas: Vec<String> = self.showing.keys().chain(self.pending.keys()).cloned().collect();
        for area in areas {
            // Has the line on screen been up as long as its English was? Its time ends as long after the
            // English ended as the Arabic came after the English started (at most MAX_LAG).
            let done = match self.showing.get(&area) {
                None => true,
                Some(_) if self.now.contains(&area) && self.pending.contains_key(&area) => true,
                Some(s) => {
                    // (its end was never told — the record lost, or a path that forgot it: a newer line
                    // of this area waiting means its English had gone by the time that one started)
                    let end = self.ended.get(&(area.clone(), s.seq)).copied().or_else(|| self.pending.get(&area).filter(|p| p.0 > s.seq).map(|p| p.1));
                    end.is_some_and(|end| {
                        let lag = if self.follow { Duration::ZERO } else { s.shown_at.saturating_duration_since(s.en_start).min(MAX_LAG) };
                        now >= (end.max(s.shown_at) + lag.min(end.saturating_duration_since(s.en_start))).max(s.shown_at + MIN_SHOW)
                    })
                }
            };
            if !done {
                continue;
            }
            // (Gamefa: nothing to take its place yet: the line up stays GAP_HOLD after its English went, then goes)
            if !self.pending.contains_key(&area) {
                if let Some(s) = self.showing.get(&area) {
                    if self.ended.get(&(area.clone(), s.seq)).is_some_and(|end| {
                        let hold = *end + GAP_HOLD + if area == "subtitles" { self.stay } else { Duration::ZERO };
                        // (F213: one that went up after its English had gone: time to read it, as long as its English was up)
                        let read = s.shown_at + end.saturating_duration_since(s.en_start).clamp(MIN_SHOW, LATE);
                        now < if area == "subtitles" && s.shown_at >= *end { hold.max(read) } else { hold }
                    }) {
                        continue;
                    }
                }
            }
            if let Some((seq, en_start)) = self.pending.remove(&area) {
                self.now.remove(&area);
                self.showing.insert(area.clone(), Shown { seq, shown_at: now, en_start });
                acts.push(Act::Show { area, seq });
            } else if self.showing.remove(&area).is_some() {
                acts.push(Act::Hide { area });
            }
        }
        self.ended.retain(|_, at| now.saturating_duration_since(*at) < ENDED_KEEP);
        acts
    }
}

/// The shortest time between two readings (ms): about a frame of a 60 fps capture.
pub const MIN_INTERVAL_MS: u64 = 16;

/// Gamefa: the areas other than the subtitles are read once every this many rounds (see the read loop)
const AREA_EVERY: u64 = 3;
/// On a PC: at least this long between two readings of the other areas.
const AREA_PAUSE: Duration = Duration::from_millis(500);
static AREA_AT: Mutex<Option<Instant>> = Mutex::new(None);
static AREA_ROUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// An area whose lines stack up, read in parts from the bottom (`grown`: its whole height,
/// `stack_grown`): the area itself first, where line 1 and the next two are, then a band of about
/// three lines above it only when the lines read go up to the top of what's been read (another line
/// could be there), and so on up. Most of the time there's no text, or one or two lines: one small
/// picture for the OCR (about 10 ms at 1080p, against 55 for the whole height); each band above
/// costs about as much again, and only while the lines go on.
/// Parts overlap by OV (more than a line's height): a line across a border is taken from the part its
/// middle is in, where it's whole. Words come back in the whole height's pixels, with its crop (the
/// colours, icons and boxes are looked for there).
///
/// Gamefa F244 (God of War's walls of runes, the owner's film F222): the band above is scenery far more often than text, and
/// what is read in it by mistake made the whole reading "not sure" — a line read well the first time waited three times as
/// long, and a short one was gone before its translation. The band's reading counts only when words of it are part of the
/// lines; and in the games whose area holds every line (`quick_above`, all but GTA VI) one look tells whether text is there.
pub fn read_stacked(ocr: &ocr::Ocr, rgba: &[u8], fw: u32, fh: u32, base: &crate::config::Area, grown: &crate::config::Area, quick_above: bool) -> (Option<Crop>, Vec<ocr::Word>, bool) {
    const OV: f64 = 0.04;
    const BAND: f64 = 0.125; // (three of GTA VI's lines: 44 px apart at 1080p)
    let crop = Crop::from_frame(rgba, fw, fh, grown.x, grown.y, grown.w, grown.h);
    let Some(gh) = crop.as_ref().map(|c| c.h as f64) else { return (crop, Vec::new(), true) };
    let row = |f: f64| (f.clamp(0.0, 1.0) * fh as f64) as u32;
    let ov = row(OV).max(8);
    let mid = |w: &ocr::Word| w.rect.1 + w.rect.3 / 2;
    let shift = |w: ocr::Word, dy: u32, line: u32| ocr::Word { rect: (w.rect.0, w.rect.1 + dy, w.rect.2, w.rect.3), line: w.line + line, ..w };
    let (mut words, mut sure) = (Vec::new(), true);
    let mut unsure_above: Vec<u32> = Vec::new();
    // (the part read last: its top, as a fraction of the picture and in the whole height's pixels)
    let mut top = base.y.max(grown.y);
    for n in 0u32.. {
        let (y, h) = if n == 0 { (top, grown.y + grown.h - top) } else { ((top - BAND).max(grown.y), (top - (top - BAND).max(grown.y)) + OV) };
        let Some(part) = Crop::from_frame(rgba, fw, fh, grown.x, y, grown.w, h) else { break };
        let (got, ok) = match (quick_above, n) {
            (true, 0) => ocr.recognize_named(&part),
            (true, _) => ocr.recognize_above(&part),
            _ => ocr.recognize_checked(&part),
        }.unwrap_or((Vec::new(), true));
        if n == 0 {
            sure = ok;
        } else if !ok {
            unsure_above.push(n);
        }
        let dy = row(y).saturating_sub(row(grown.y));
        let border = row(top).saturating_sub(row(grown.y)); // (the top of the part below, in the whole height)
        if n > 0 {
            // A line across the border: from this part when its middle is above the border's middle.
            // A word the border cut in the part below (its middle there is lower than the whole word's)
            // goes too when this part has it whole: read twice, "Tourists: Tourists: Okay now…".
            let above: Vec<ocr::Word> = got.into_iter().map(|w| shift(w, dy, 10_000 * n)).filter(|w| mid(w) < border + ov / 2).collect();
            let same = |a: &ocr::Word, b: &ocr::Word| {
                let x = (a.rect.0 + a.rect.2).min(b.rect.0 + b.rect.2).saturating_sub(a.rect.0.max(b.rect.0));
                let ys = a.rect.1 < b.rect.1 + b.rect.3 && b.rect.1 < a.rect.1 + a.rect.3;
                ys && x * 2 >= a.rect.2.min(b.rect.2)
            };
            words.retain(|w: &ocr::Word| mid(w) >= border + ov / 2 && !above.iter().any(|u| same(u, w)));
            words.extend(above);
        } else {
            words.extend(got.into_iter().map(|w| shift(w, dy, 0)));
        }
        top = y;
        if top <= grown.y + 1e-9 {
            break;
        }
        // Up again only when the lines read so far go up to near this part's top: a line above
        // joins one at most 2.4 line heights over it, and one lower than that was read whole here.
        let stack = ocr::bottom_stack(&words, gh);
        let mut hs: Vec<u32> = stack.iter().map(|w| w.rect.3).collect();
        hs.sort_unstable();
        let lh = hs.get(hs.len() * 9 / 10).or(hs.last()).copied().unwrap_or(0) as f64;
        let highest = stack.iter().map(|w| mid(w) as f64).fold(f64::MAX, f64::min);
        let part_top = row(top).saturating_sub(row(grown.y)) as f64;
        if stack.is_empty() || highest - part_top >= 3.0 * lh {
            break;
        }
    }
    if !unsure_above.is_empty() {
        sure &= !ocr::bottom_stack(&words, gh).iter().any(|w| unsure_above.contains(&(w.line / 10_000)));
    }
    (crop, words, sure)
}

/// The game's text seen in an area, not translated on screen yet (`Live::covers`): set (Some) or gone
/// (None), told to the overlays ("cover") when it changes.
fn set_cover(sink: &dyn Sink, live: &Live, area: &str, cover: Option<serde_json::Value>) {
    let changed = {
        let mut m = live.covers.lock().unwrap_or_else(|e| e.into_inner());
        match cover {
            Some(v) => m.insert(area.to_string(), v.clone()).as_ref() != Some(&v),
            None => m.remove(area).is_some(),
        }
    };
    if changed {
        let v = live.covers.lock().unwrap_or_else(|e| e.into_inner()).get(area).cloned();
        sink.emit("cover", serde_json::json!({ "area": area, "cover": v }));
    }
}

/// The box around words (crop pixels: x, y, w, h), None for none.
fn words_box(words: &[Word]) -> Option<(u32, u32, u32, u32)> {
    let x0 = words.iter().map(|w| w.rect.0).min()?;
    let y0 = words.iter().map(|w| w.rect.1).min()?;
    let x1 = words.iter().map(|w| w.rect.0 + w.rect.2).max()?;
    let y1 = words.iter().map(|w| w.rect.1 + w.rect.3).max()?;
    Some((x0, y0, x1 - x0, y1 - y0))
}

/// Two boxes ([x, y, w, h]) as one around both.
fn union_box(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    [x0, y0, (a[0] + a[2]).max(b[0] + b[2]) - x0, (a[1] + a[3]).max(b[1] + b[3]) - y0]
}

/// A cover (see `Live::covers`) over `block` too, when the English block reaches out of its text box (by more
/// than a pixel or two): its text box grown to hold both. None when it holds it already.
fn cover_grown(cover: &serde_json::Value, block: [f64; 4]) -> Option<serde_json::Value> {
    let tb: [f64; 4] = serde_json::from_value(cover.get("text_box")?.clone()).ok()?;
    const SLACK: f64 = 0.002;
    let out = block[0] < tb[0] - SLACK || block[1] < tb[1] - SLACK || block[0] + block[2] > tb[0] + tb[2] + SLACK || block[1] + block[3] > tb[1] + tb[3] + SLACK;
    if !out {
        return None;
    }
    let mut v = cover.clone();
    v["text_box"] = serde_json::json!(union_box(tb, block));
    Some(v)
}

/// A line's translation `ev` (seq `seq`) up in `area`: stored for the pages, and the black box over the text
/// seen there taken down when that text is this line or one before it, in one step — a page reading the
/// state between the two (the TV page asks every 20 ms) drew neither, the English bare (`overlay_state`
/// reads them under the same lock). True when the box was taken down.
fn hand_over(live: &Live, area: &str, seq: u64, ev: serde_json::Value) -> bool {
    let mut shown = live.shown.lock().unwrap_or_else(|e| e.into_inner());
    shown.insert(area.to_string(), ev);
    let mut covers = live.covers.lock().unwrap_or_else(|e| e.into_inner());
    let cover_seq = covers.get(area).map(|c| c["seq"].as_u64().unwrap_or(0));
    cover_seq.is_some_and(|s| s != 0 && s <= seq) && covers.remove(area).is_some()
}

fn present_loop(sink: Arc<dyn Sink>, rx: mpsc::Receiver<PMsg>, live: Arc<Live>) {
    let mut p = Presenter { follow: true, ..Presenter::default() };
    let mut events: HashMap<(String, u64), (TranslationEvent, Keep)> = HashMap::new();
    let mut keepers: HashMap<String, LineSlots> = HashMap::new();
    let mut columns: HashMap<String, Column> = HashMap::new();
    // each area's line up now (its seq and what was sent for it): a recoloured line takes its place
    let mut up: HashMap<String, (u64, TranslationEvent)> = HashMap::new();
    loop {
        let mut msgs = Vec::new();
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(m) => msgs.push(m),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        msgs.extend(rx.try_iter());
        let mut acts = Vec::new();
        for m in msgs {
            match m {
                PMsg::Ready { seq, en_start, ev, now, keep, late } => {
                    if late && p.too_late(&ev.area, seq, Instant::now()) {
                        continue;
                    }
                    if if now { p.ready_now(&ev.area, seq, en_start) } else { p.ready(&ev.area, seq, en_start) } {
                        events.retain(|(a, _), _| *a != ev.area); // keep only the newest waiting line
                        events.insert((ev.area.clone(), seq), (ev, keep));
                    }
                }
                PMsg::Recolored { seq, mut ev } => {
                    let area = ev.area.clone();
                    if let Some(waiting) = events.get_mut(&(area.clone(), seq)) {
                        // (not up yet: it goes up coloured)
                        waiting.0.segments = ev.segments;
                    } else if let Some((_, shown)) = up.get_mut(&area).filter(|(s, _)| *s == seq) {
                        // (up: drawn again coloured, its lines where they are)
                        (ev.slots, ev.slot_run) = (shown.slots.clone(), shown.slot_run);
                        if let Some(col) = columns.get_mut(&area).filter(|_| !shown.lines.is_empty()) {
                            col.recolour(parts_of(&ev.segments));
                            col.show(&mut ev);
                        }
                        let v = serde_json::to_value(&ev).unwrap_or_default();
                        live.shown.lock().unwrap_or_else(|e| e.into_inner()).insert(area.clone(), v.clone());
                        crate::live::push(&live, &area, &ev.en, &ev.en_segments, &ev.segments, ev.at);
                        sink.emit("translation", v);
                        *shown = ev;
                    }
                }
                PMsg::Ended { area, seq, at } => p.ended(&area, seq, at),
                PMsg::ClearAll { upto } => {
                    events.clear();
                    up.clear(); // (a colouring right behind it draws nothing)
                    let areas: Vec<String> = live.covers.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
                    for a in areas {
                        set_cover(&*sink, &live, &a, None);
                    }
                    acts.extend(p.clear_all(upto));
                }
            }
        }
        p.stay = Duration::from_millis(live.stay_ms.load(std::sync::atomic::Ordering::Relaxed));
        acts.extend(p.tick(Instant::now()));
        for act in acts {
            match act {
                Act::Show { area, seq } => {
                    if let Some((mut ev, keep)) = events.remove(&(area.clone(), seq)) {
                        // (its lines in the places they came in: see LineSlots)
                        if keep == Keep::Ride {
                            (ev.slots, ev.slot_run) = slots_for(keepers.entry(area.clone()).or_default(), &ev, Instant::now());
                        } else {
                            keepers.remove(&area);
                        }
                        gamefa_tidy(&mut ev.segments);
                        one_of_each(&mut ev.segments, &mut ev.en_segments);
                        // (Gamefa, F161: a line the translator gave back in English: the same English over the game's: not shown)
                        if ev.error.is_none() && (still_english(&ev.segments) || matches!(area.as_str(), "instructions" | "subtitles") && short_english(&ev.segments)) {
                            ev.segments.clear();
                        }
                        // (each line where it is, and as it is: see Column)
                        if keep == Keep::Fixed {
                            put_in_column(columns.entry(area.clone()).or_default(), &mut ev, Instant::now());
                        } else if let Some(c) = columns.get_mut(&area) {
                            c.up.clear(); // (its numbers go on: a page still knows the last ones' places)
                        }
                        let ar: String = ev
                            .segments
                            .iter()
                            .map(|(t, c)| if c.as_deref().is_some_and(|c| c.starts_with("icon:")) { "🎮" } else { t.as_str() })
                            .collect();
                        live.on_screen.lock().unwrap_or_else(|e| e.into_inner()).insert(area.clone(), serde_json::json!({ "en": ev.en, "ar": ar.trim() }));
                        let took_down = hand_over(&live, &area, seq, serde_json::to_value(&ev).unwrap_or_default());
                        crate::live::push(&live, &area, &ev.en, &ev.en_segments, &ev.segments, ev.at);
                        // (the translation first, then its black box down: an overlay drawing between the two draws
                        // the translation over the box, never the English bare)
                        sink.emit("translation", serde_json::to_value(&ev).unwrap_or_default());
                        up.insert(area.clone(), (seq, ev));
                        if took_down {
                            sink.emit("cover", serde_json::json!({ "area": area, "cover": null }));
                        }
                    }
                }
                Act::Hide { area } => {
                    if let Some(k) = keepers.get_mut(&area) {
                        k.clear();
                    }
                    if let Some(c) = columns.get_mut(&area) {
                        c.up.clear();
                    }
                    live.on_screen.lock().unwrap_or_else(|e| e.into_inner()).remove(&area);
                    live.shown.lock().unwrap_or_else(|e| e.into_inner()).remove(&area);
                    up.remove(&area);
                    let ev = TranslationEvent { area, en: String::new(), en_segments: Vec::new(), segments: Vec::new(), stats: String::new(), error: None, line_h: 0.0, text_box: None, game_box: None, cached: false, at: 0, slots: Vec::new(), slot_run: 0, lines: Vec::new() };
                    sink.emit("translation", serde_json::to_value(&ev).unwrap_or_default());
                }
            }
        }
        // (a line gone from the block a moment ago: off now, the others staying where they are)
        for (area, col) in columns.iter_mut() {
            if col.drop_gone(Instant::now()) {
                if let Some((_, shown)) = up.get_mut(area) {
                    col.show(shown);
                    let v = serde_json::to_value(&*shown).unwrap_or_default();
                    live.shown.lock().unwrap_or_else(|e| e.into_inner()).insert(area.clone(), v.clone());
                    sink.emit("translation", v);
                }
            }
        }
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    struct Record(Mutex<Vec<(String, serde_json::Value)>>);
    impl crate::Sink for Record {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).push((event.to_string(), payload));
        }
    }

    fn line(area: &str, text: &str) -> TranslationEvent {
        TranslationEvent {
            area: area.into(),
            en: text.into(),
            en_segments: vec![(text.into(), None)],
            segments: vec![(text.into(), None)],
            stats: String::new(),
            error: None,
            line_h: 0.03,
            text_box: Some([0.3, 0.88, 0.4, 0.03]),
            game_box: None,
            cached: true,
            at: 0,
            slots: Vec::new(),
            slot_run: 0,
            lines: Vec::new(),
        }
    }

    #[test]
    fn the_box_grows_with_the_english_never_smaller() {
        let cover = serde_json::json!({ "seq": 7, "text_box": [0.3, 0.88, 0.4, 0.03], "game_box": null, "line_h": 0.03, "at": 5 });
        // inside it, or a pixel out: as it is
        assert_eq!(cover_grown(&cover, [0.32, 0.881, 0.3, 0.028]), None);
        assert_eq!(cover_grown(&cover, [0.299, 0.88, 0.401, 0.03]), None);
        // a word more at the right, and a line under it: both, the rest kept
        let v = cover_grown(&cover, [0.25, 0.88, 0.3, 0.06]).unwrap();
        let tb: Vec<f64> = serde_json::from_value(v["text_box"].clone()).unwrap();
        let want = [0.25, 0.88, 0.45, 0.06];
        assert!(tb.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9), "{tb:?}");
        assert_eq!((v["seq"].as_u64(), v["at"].as_u64(), v["line_h"].as_f64()), (Some(7), Some(5), Some(0.03)));
        assert_eq!(union_box([0.1, 0.1, 0.1, 0.1], [0.15, 0.05, 0.1, 0.1]).map(|v| (v * 100.0).round()), [10.0, 5.0, 15.0, 15.0]);
        assert_eq!(words_box(&[Word { text: "Hey".into(), rect: (10, 20, 30, 12), line: 0 }, Word { text: "you".into(), rect: (50, 18, 30, 12), line: 0 }]), Some((10, 18, 70, 14)));
        assert_eq!(words_box(&[]), None);
    }

    #[test]
    fn the_translation_is_stored_before_its_box_goes() {
        let live = Live::default();
        // (a box over text not sent yet stays; one over this line or one before goes)
        live.covers.lock().unwrap_or_else(|e| e.into_inner()).insert("subtitles".into(), serde_json::json!({ "seq": 0 }));
        assert!(!hand_over(&live, "subtitles", 3, serde_json::json!({ "en": "a" })));
        assert!(live.covers.lock().unwrap_or_else(|e| e.into_inner()).contains_key("subtitles"));
        live.covers.lock().unwrap_or_else(|e| e.into_inner()).insert("subtitles".into(), serde_json::json!({ "seq": 4 }));
        assert!(!hand_over(&live, "subtitles", 3, serde_json::json!({ "en": "a" })), "a later line's box");
        assert!(hand_over(&live, "subtitles", 4, serde_json::json!({ "en": "b" })));
        assert!(live.covers.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
        assert_eq!(live.shown.lock().unwrap_or_else(|e| e.into_inner())["subtitles"]["en"], "b");
    }

    #[test]
    fn a_page_never_sees_neither_the_box_nor_the_translation() {
        // the presenter showing lines one after another, each with its black box up first; a page reading the
        // state all the while (as overlay_state does): the box or the translation, every time
        let live = Arc::new(Live::default());
        let sink = Arc::new(Record(Mutex::new(Vec::new())));
        let (tx, rx) = mpsc::channel();
        {
            let (sink, live): (Arc<dyn crate::Sink>, _) = (sink.clone(), live.clone());
            std::thread::spawn(move || present_loop(sink, rx, live));
        }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = {
            let (live, stop) = (live.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut neither = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let (shown, covers) = {
                        let shown = live.shown.lock().unwrap_or_else(|e| e.into_inner());
                        (shown.clone(), live.covers.lock().unwrap_or_else(|e| e.into_inner()).clone())
                    };
                    if !shown.contains_key("subtitles") && !covers.contains_key("subtitles") {
                        neither += 1;
                    }
                }
                neither
            })
        };
        let t0 = Instant::now();
        for seq in 1..=30u64 {
            live.covers.lock().unwrap_or_else(|e| e.into_inner()).insert("subtitles".into(), serde_json::json!({ "seq": seq }));
            tx.send(PMsg::Ready { seq, en_start: t0, ev: line("subtitles", &format!("line {seq}")), now: true, keep: Keep::No, late: false }).unwrap();
            let until = Instant::now() + Duration::from_secs(2);
            while live.covers.lock().unwrap_or_else(|e| e.into_inner()).contains_key("subtitles") && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(reader.join().unwrap(), 0);
        assert_eq!(live.shown.lock().unwrap_or_else(|e| e.into_inner())["subtitles"]["en"], "line 30");
        // and the overlays told in that order: each translation, then its box down
        let evs = sink.0.lock().unwrap_or_else(|e| e.into_inner());
        let order: Vec<&str> = evs.iter().filter(|(_, p)| p["area"] == "subtitles").map(|(e, _)| e.as_str()).collect();
        assert!(order.len() >= 2 && order.chunks(2).all(|c| c == ["translation", "cover"]), "{order:?}");
    }

    #[test]
    fn a_line_up_plain_is_drawn_again_coloured() {
        // a reviewed instruction up at once without its highlighted word's colour; the translator's colours
        // come after: the same line drawn again, coloured — not one of another line, nor after it went
        let live = Arc::new(Live::default());
        let sink = Arc::new(Record(Mutex::new(Vec::new())));
        let (tx, rx) = mpsc::channel();
        {
            let (sink, live): (Arc<dyn crate::Sink>, _) = (sink.clone(), live.clone());
            std::thread::spawn(move || present_loop(sink, rx, live));
        }
        let coloured = |seq: u64| {
            let mut ev = line("instructions", "اذهب إلى المركب السكني");
            ev.segments = vec![("اذهب إلى ".into(), None), ("المركب السكني".into(), Some("#ff7da7".into()))];
            PMsg::Recolored { seq, ev }
        };
        let drawn = |sink: &Record| -> Vec<serde_json::Value> {
            sink.0.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(e, p)| e == "translation" && p["area"] == "instructions").map(|(_, p)| p["segments"].clone()).collect()
        };
        let wait = |n: usize| {
            let until = Instant::now() + Duration::from_secs(2);
            while drawn(&sink).len() < n && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        tx.send(PMsg::Ready { seq: 5, en_start: Instant::now(), ev: line("instructions", "اذهب إلى المركب السكني"), now: true, keep: Keep::No, late: false }).unwrap();
        wait(1);
        tx.send(coloured(4)).unwrap(); // (another line's: nothing)
        tx.send(coloured(5)).unwrap();
        wait(2);
        std::thread::sleep(Duration::from_millis(100));
        let d = drawn(&sink);
        assert_eq!(d.len(), 2, "{d:?}");
        assert!(d[0][0][1].is_null() && d[1][1][1] == "#ff7da7", "{d:?}");
        assert_eq!(live.shown.lock().unwrap_or_else(|e| e.into_inner())["instructions"]["segments"][1][1], "#ff7da7");
        // gone: a late colouring draws nothing
        tx.send(PMsg::ClearAll { upto: 5 }).unwrap();
        tx.send(coloured(5)).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert!(drawn(&sink).iter().skip(2).all(|s| s.as_array().is_none_or(|a| a.is_empty())));
    }
}

#[cfg(test)]
mod presenter_tests {
    use super::*;
    const A: &str = "subtitles";
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn arabic_stays_as_long_as_the_english_did() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ready(A, 1, t); // English appeared at 0
        assert_eq!(p.tick(t + ms(600)), vec![Act::Show { area: A.into(), seq: 1 }]); // translated after 0.6 s
        p.ended(A, 1, t + ms(3000)); // English was up 3 s
        assert_eq!(p.tick(t + ms(3100)), vec![]); // Arabic only up 2.5 s: stays
        assert_eq!(p.tick(t + ms(3590)), vec![]);
        assert_eq!(p.tick(t + ms(3600)), vec![]); // (Gamefa: GAP_HOLD after its English, 1 s)
        assert_eq!(p.tick(t + ms(4000)), vec![Act::Hide { area: A.into() }]);
    }

    #[test]
    fn next_line_waits_until_the_current_one_had_its_time() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ready(A, 1, t);
        p.tick(t + ms(800)); // line 1 shown at 0.8 s
        p.ended(A, 1, t + ms(2000)); // replaced by line 2 at 2 s (line 1 was up 2 s)
        p.ready(A, 2, t + ms(2000));
        assert_eq!(p.tick(t + ms(2500)), vec![]); // line 2 ready, but line 1 only shown 1.7 s
        assert_eq!(p.tick(t + ms(2800)), vec![Act::Show { area: A.into(), seq: 2 }]); // switches, no gap
    }

    #[test]
    fn next_line_switches_immediately_when_the_current_one_had_its_time() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ready(A, 1, t);
        p.tick(t + ms(500)); // shown at 0.5 s
        p.ended(A, 1, t + ms(1000)); // English up 1 s
        // translation of the next line arrives late (at 3 s): line 1 has had its 1 s long ago
        p.ready(A, 2, t + ms(1000));
        assert_eq!(p.tick(t + ms(3000)), vec![Act::Show { area: A.into(), seq: 2 }]);
    }

    #[test]
    fn a_very_late_translation_does_not_block_the_next_lines() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ready(A, 1, t); // menu text seen at 0 ...
        p.tick(t + ms(320_000)); // ... but only translated and shown 320 s later
        p.ended(A, 1, t + ms(321_000)); // its English goes 1 s after that
        p.ready(A, 2, t + ms(321_000));
        assert_eq!(p.tick(t + ms(323_900)), vec![]); // line 1 stays at most MAX_LAG after its English left
        assert_eq!(p.tick(t + ms(324_000)), vec![Act::Show { area: A.into(), seq: 2 }]); // not 320 s later
    }

    #[test]
    fn page_takeover_hides_at_once() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ready(A, 1, t);
        p.tick(t + ms(500));
        p.ready(A, 2, t + ms(900));
        assert_eq!(p.clear_all(2), vec![Act::Hide { area: A.into() }]);
        assert_eq!(p.tick(t + ms(5000)), vec![]); // nothing left waiting
    }

    #[test]
    fn a_translation_of_a_line_cleared_by_a_page_is_dropped() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.clear_all(2); // a page took over while line 2 was being translated
        assert!(!p.ready(A, 2, t));
        assert_eq!(p.tick(t + ms(100)), vec![]);
        // a line read after the page
        assert!(p.ready(A, 3, t + ms(200)));
        assert_eq!(p.tick(t + ms(300)), vec![Act::Show { area: A.into(), seq: 3 }]);
    }

    #[test]
    fn a_line_whose_end_was_never_told_gives_way_to_the_next() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ready(A, 1, t);
        assert_eq!(p.tick(t + ms(500)), vec![Act::Show { area: A.into(), seq: 1 }]);
        // no Ended for 1; line 2's English started at 60 s
        p.ready(A, 2, t + ms(60_000));
        assert_eq!(p.tick(t + ms(60_000)), vec![]); // 1 still has its own time (its lag)
        assert_eq!(p.tick(t + ms(60_600)), vec![Act::Show { area: A.into(), seq: 2 }]);
    }

    #[test]
    fn a_very_late_translation_still_knows_when_its_english_ended() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ended(A, 1, t + ms(4_000));
        p.ready(A, 1, t);
        assert_eq!(p.tick(t + ms(200_000)), vec![Act::Show { area: A.into(), seq: 1 }]); // 200 s late: the end is still known
        assert_eq!(p.tick(t + ms(203_100)), vec![Act::Hide { area: A.into() }]); // gone at most MAX_LAG later
    }

    #[test]
    fn a_misreading_is_nearer_the_line_up_than_another_line() {
        assert_eq!(edit_distance("getinvehicle", "getinavehicle"), 1);
        assert_eq!(edit_distance("getinvehicle", "getinthevehicle"), 3);
        assert_eq!(edit_distance("getifvehicle", "getinavehicle"), 2);
        assert_eq!(edit_distance("", "abc"), 3);
    }

    #[test]
    fn a_block_of_stacked_lines_is_the_same_when_its_lines_are() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let three = l(&["Tourist: Eyes on the road, you're gonna get someone killed!", "Tourist: Oh! God... c'mon, now, sweetie... think of your momma...", "Tourist: Hey trust me, you don't wanna do this..."]);
        let moved = l(&["Tourist: Oh! God... c'mon, now, sweetie... think of your momma...", "Tourist: Hey trust me, you don't wanna do this...", "Cops: Stop right fucking now!"]);
        let noisy = l(&["Tourist: Eyes on the road, you're gonna get someone killed!", "Tourist. Ohl God... c'mon, now, sweetie... think of your momma...", "Tourist: Hey trust me, you don't wanna do this..."]);
        assert!(same_text(&three.join(" "), &three, &noisy.join(" "), &noisy)); // (a misread letter or two)
        assert!(!same_text(&three.join(" "), &three, &moved.join(" "), &moved)); // a line gone, one added
        assert!(!same_text(&three.join(" "), &three, &three[1..].join(" "), &three[1..])); // the top one gone
    }

    #[test]
    fn a_translation_that_follows_leaves_with_its_english() {
        let t = Instant::now();
        let mut p = Presenter { follow: true, ..Presenter::default() };
        p.ready(A, 1, t);
        assert_eq!(p.tick(t + ms(600)), vec![Act::Show { area: A.into(), seq: 1 }]); // 600 ms to translate
        p.ended(A, 1, t + ms(3000));
        // (Gamefa: GAP_HOLD after its English, no blink before a next line; not the 600 ms it took on top)
        assert!(p.tick(t + ms(3001)).is_empty());
        assert_eq!(p.tick(t + ms(4001)), vec![Act::Hide { area: A.into() }]);
        // stacked: a line joined at 5 s (no end told for the block up), the new block's translation
        // replaces it when ready; the new block's English gone ends the old one too if it never came
        p.ready(A, 2, t + ms(4000));
        assert_eq!(p.tick(t + ms(4100)), vec![Act::Show { area: A.into(), seq: 2 }]);
        assert!(p.tick(t + ms(5050)).is_empty()); // (seq 3 seen at 5 s: no end for 2)
        p.ended(A, 3, t + ms(5500)); // seq 3's English gone before its translation came
        assert!(p.tick(t + ms(5501)).is_empty());
        assert_eq!(p.tick(t + ms(6501)), vec![Act::Hide { area: A.into() }]);
    }

    /// (owner 2026-12-23: "who wants the subtitles longer on the screen, can") never in the next line's way
    #[test]
    fn a_line_stays_longer_when_the_player_asks() {
        let t = Instant::now();
        let mut p = Presenter { follow: true, stay: ms(3000), ..Presenter::default() };
        p.ready(A, 1, t);
        p.ready("help", 2, t);
        assert_eq!(p.tick(t).len(), 2);
        p.ended(A, 1, t + ms(2000));
        p.ended("help", 2, t + ms(2000));
        assert_eq!(p.tick(t + ms(3001)), vec![Act::Hide { area: "help".into() }], "the dialogue only");
        assert!(p.tick(t + ms(5990)).is_empty());
        assert_eq!(p.tick(t + ms(6001)), vec![Act::Hide { area: A.into() }]);
        // the next line takes its place at once, however long was asked for
        p.ready(A, 3, t + ms(7000));
        assert_eq!(p.tick(t + ms(7000)).len(), 1);
        p.ended(A, 3, t + ms(9000));
        p.ready(A, 4, t + ms(9500));
        assert_eq!(p.tick(t + ms(9500)), vec![Act::Show { area: A.into(), seq: 4 }]);
        // a page of the game: gone at once
        assert_eq!(p.clear_all(4), vec![Act::Hide { area: A.into() }]);
    }

    #[test]
    fn stacked_lines_replace_the_block_at_once() {
        let t = Instant::now();
        let mut p = Presenter::default();
        p.ready(A, 1, t);
        assert_eq!(p.tick(t + ms(300)), vec![Act::Show { area: A.into(), seq: 1 }]); // 300 ms after its English
        // a line added under it at 2 s: the new block's translation goes up as soon as it's ready, not
        // 300 ms later (the time the first block took)
        p.ended(A, 1, t + ms(2000));
        p.ready_now(A, 2, t + ms(2000));
        assert_eq!(p.tick(t + ms(2050)), vec![Act::Show { area: A.into(), seq: 2 }]);
        // (and a plain one waits as before)
        p.ended(A, 2, t + ms(4000));
        p.ready(A, 3, t + ms(4000));
        assert!(p.tick(t + ms(4010)).is_empty());
    }
}

// ------------------------------------------------------------------------------------- reading

/// What one pass of the reading looks at.
pub enum Input<'a> {
    /// No picture now (nothing captured yet, the source closed): what was up goes after a while.
    Nothing,
    /// The whole frame, read with the host's OCR: the areas, and the game's pages.
    Frame(&'a Arc<FrameData>, &'a Ocr),
    /// The frame's size, and each area's crop (by area id) with the words the host's own OCR read in
    /// it. No game pages (they need the whole frame and OCR of their own regions). An area missing
    /// here reads as empty.
    Areas { w: u32, h: u32, reads: HashMap<String, AreaRead> },
}

/// One area read by the host: its crop (as `Crop::from_frame` cuts it) and the words in it, in crop
/// pixels. `sure`: the reading is settled (false: text still animating in; it waits longer).
pub struct AreaRead {
    pub crop: Crop,
    pub words: Vec<Word>,
    pub sure: bool,
}

/// The reading's state from one pass to the next.
struct ReadState {
    sizes: SizeLock,
    states: HashMap<String, AreaState>,
    seq_counter: u64,
    screen: Option<screens::ScreenLayout>,
    screen_checked: Instant,
    // when the red title was last seen missing (None = it is on screen)
    title_missing_since: Option<Instant>,
    // pause-menu text already sent to the translator (once per session)
    menu_asked: std::collections::HashSet<String>,
    // Every state of a pause-menu tab seen so far (tab, picture of the menu area, its lines with
    // Arabic). Some pages alternate by themselves — the Settings controller diagram switches
    // between its "press" and "hold" labels every ~3 s — and a state seen before comes back at
    // once, complete, without reading it again.
    menu_states: Vec<(String, Vec<u8>, Vec<screens::MenuText>)>,
    // target language of what is on screen and in the caches
    last_lang: String,
    // a profile page still has pieces waiting for the translator (other languages than Arabic)
    screen_missing: bool,
    // the game's pages script (pagescript.rs), loaded again when the game or the script changes
    pages: Option<pagescript::Pages>,
    pages_for: (String, u64),
    // a load that left the game without pages (a script that failed to load) is tried again a few
    // times, spaced out: how many so far, and when the last was
    pages_tries: (u32, Instant),
    // when a page followed like a menu was last read with OCR (see `settling` below)
    menu_read_at: Instant,
    // no picture since (the window closed, the card unplugged, OBS failing)
    no_frame_since: Option<Instant>,
    // pause-menu text the translator couldn't translate is asked again now and then
    menu_retry_at: Instant,
    // the page on screen last time round (to tell its script when it goes)
    ended_check: Option<String>,
    // (Gamefa, F043) a phone call's card: the caller's name (lowercase) and until when it counts
    call: Option<(String, Instant)>,
}

impl ReadState {
    fn new(paths: &Paths) -> Self {
        ReadState {
            sizes: SizeLock::load(paths.data.join("text-sizes.json")),
            states: HashMap::new(),
            seq_counter: 0,
            screen: None,
            screen_checked: Instant::now() - Duration::from_secs(10),
            title_missing_since: None,
            menu_asked: std::collections::HashSet::new(),
            menu_states: Vec::new(),
            last_lang: String::new(),
            screen_missing: false,
            pages: None,
            pages_for: (String::new(), u64::MAX),
            pages_tries: (0, Instant::now()),
            menu_read_at: Instant::now() - Duration::from_secs(10),
            no_frame_since: None,
            menu_retry_at: Instant::now(),
            ended_check: None,
            call: None,
        }
    }
}

/// The reading, driven by the host: `step` a few times a second (it says how long to wait before
/// the next). Its translator and presenter threads end when it's dropped. Not `Send` (a game's pages
/// script lives in it): make it on the thread that steps it.
pub struct Reader {
    ctx: Context,
    latest: Arc<Mutex<HashMap<String, u64>>>,
    jobs: mpsc::Sender<Job>,
    present: mpsc::Sender<PMsg>,
    state: Option<ReadState>,
    // the highest line number handed out by a reading that finished: a reading that panicked
    // starts the next one afresh, and its numbers must still go up (the presenter and translator
    // drop anything numbered at or below what they've already cleared or moved past)
    seq_seen: u64,
}

/// Start the translator and presenter threads, and the reading that feeds them.
pub fn start(ctx: Context) -> Reader {
    let latest = Arc::new(Mutex::new(HashMap::new()));
    let (tx, rx) = mpsc::channel::<Job>();
    let (ptx, prx) = mpsc::channel::<PMsg>();
    {
        let (s, l) = (ctx.sink.clone(), ctx.live.clone());
        std::thread::spawn(move || present_loop(s, prx, l));
    }
    {
        let (c, l, p) = (ctx.clone(), latest.clone(), ptx.clone());
        std::thread::spawn(move || translate_loop(c, l, rx, p));
    }
    Reader { state: Some(ReadState::new(&ctx.paths)), ctx, latest, jobs: tx, present: ptx, seq_seen: 0 }
}

impl Reader {
    /// Everything put up by a reading that broke, taken down: the page, its buttons, the phone, the help box and the lines.
    fn take_all_down(&mut self) {
        let (ctx, latest) = (&self.ctx, &self.latest);
        hide_screen(&*ctx.sink, &ctx.live, latest, &mut None);
        if ALONGSIDE.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() || ctx.live.buttons_active.load(std::sync::atomic::Ordering::Relaxed) {
            *ctx.live.buttons.lock().unwrap_or_else(|e| e.into_inner()) = None;
            ctx.live.buttons_active.store(false, std::sync::atomic::Ordering::Relaxed);
            ctx.sink.emit("buttons", serde_json::Value::Null);
        }
        put_help_away(ctx);
        put_phone_away(ctx);
        let _ = self.present.send(PMsg::ClearAll { upto: self.seq_seen + (1 << 20) - 1 });
    }

    pub fn context(&self) -> &Context {
        &self.ctx
    }

    /// One pass: every enabled area of the input read; text that stays the same long enough goes
    /// to the translator; a game page found takes over. How long to wait before the next pass.
    pub fn step(&mut self, input: Input) -> Duration {
        // (Gamefa, owner 2026-12-16, F157: the map's tabs and buttons stayed over the game after it was closed: a reading
        // that panicked took its state with it, the next one knew of no page up and never took it down)
        if self.state.is_none() {
            self.take_all_down();
        }
        let ReadState {
            mut sizes,
            mut states,
            mut seq_counter,
            mut screen,
            mut screen_checked,
            mut title_missing_since,
            mut menu_asked,
            mut menu_states,
            mut last_lang,
            mut screen_missing,
            mut pages,
            mut pages_for,
            mut pages_tries,
            mut menu_read_at,
            mut no_frame_since,
            mut menu_retry_at,
            mut ended_check,
            mut call,
        } = self
            .state
            .take()
            // (a reading that panicked never put it back: the next one starts afresh, not a panic of its own every time)
            .unwrap_or_else(|| ReadState {
                // past every number the panicked reading could have handed out after it last finished
                seq_counter: self.seq_seen + (1 << 20),
                ..ReadState::new(&self.ctx.paths)
            });
        let (ctx, latest, jobs, present) = (&self.ctx, &self.latest, &self.jobs, &self.present);
        macro_rules! done {
            ($wait:expr) => {{
                let wait = $wait;
                self.seq_seen = seq_counter;
                self.state = Some(ReadState {
                    sizes,
                    states,
                    seq_counter,
                    screen,
                    screen_checked,
                    title_missing_since,
                    menu_asked,
                    menu_states,
                    last_lang,
                    screen_missing,
                    pages,
                    pages_for,
                    pages_tries,
                    menu_read_at,
                    no_frame_since,
                    menu_retry_at,
                    ended_check,
                    call,
                });
                return wait;
            }};
        }
        let c = ctx.cfg.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let t0 = Instant::now();
        // (the player's, or the game's own: see Config::timing)
        let (interval_ms, stable_ms, clear_after_ms) = c.timing();
        ctx.live.stay_ms.store(c.gamefa_stay_s.min(12) * 1000, std::sync::atomic::Ordering::Relaxed);
        // (VI Translator's ready translations used or not: the memory takes them in or leaves them out)
        ctx.memory.lock().unwrap_or_else(|e| e.into_inner()).use_shared(c.shared_translations);
        if c.target_lang != last_lang {
            // another language: everything shown and cached is in the old one
            last_lang = c.target_lang.clone();
            let l = langs::get(&c.target_lang);
            *ctx.live.live_lang.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::json!({ "code": l.code, "rtl": l.rtl });
            ctx.memory.lock().unwrap_or_else(|e| e.into_inner()).set_lang(&c.target_lang);
            menu_asked.clear();
            menu_states.clear();
            {
                let mut mc = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
                mc.lang = c.target_lang.clone();
                mc.map.clear();
            }
            ctx.live.menu_failed.lock().unwrap_or_else(|e| e.into_inner()).clear();
            ctx.live.menu_rough.lock().unwrap_or_else(|e| e.into_inner()).clear();
            if screen.is_some() {
                hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen);
            }
            for st in states.values_mut() {
                st.current.clear();
                st.current_lines.clear();
                st.candidate.clear();
                st.candidate_lines.clear();
            }
            let _ = present.send(PMsg::ClearAll { upto: seq_counter });
        }
        // pause-menu text the translator failed on: asked again when it's read again (every 30 s at most)
        if menu_retry_at.elapsed() >= Duration::from_secs(30) {
            menu_retry_at = Instant::now();
            for en in std::mem::take(&mut *ctx.live.menu_failed.lock().unwrap_or_else(|e| e.into_inner())) {
                menu_asked.remove(&en);
            }
        }
        // (F263, #1759: the phone's own rough words for a talk's answers stayed up although the server's were there a moment later)
        for en in rough_again(&mut ctx.live.menu_rough.lock().unwrap_or_else(|e| e.into_inner()), Instant::now()) {
            seq_counter += 1;
            let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: seq_counter, en, phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
        }
        screens::use_words_for(&c.game(), &c.target_lang);
        let (frame, ocr_now, mut reads, size) = match input {
            Input::Nothing => (None, None, HashMap::new(), None),
            Input::Frame(f, o) => (Some(f), Some(o), HashMap::new(), Some((f.w, f.h))),
            Input::Areas { w, h, reads } => (None, None, reads, Some((w, h))),
        };
        if size.is_none() {
            // No picture: once that has lasted as long as an English line may blink out, what was up
            // goes, as if the game took it away (else a page and the last line stay on the OBS page).
            let since = *no_frame_since.get_or_insert_with(Instant::now);
            // (a stream from a console drops frames now and then: a gap shorter than the floor isn't the
            // game taking its text away)
            if since.elapsed() >= Duration::from_millis(clear_after_ms.max(DROPOUT_FLOOR_MS)) {
                if screen.is_some() {
                    hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen);
                }
                for (id, st) in states.iter_mut() {
                    if st.current_seq != 0 {
                        let at = st.last_seen.unwrap_or(since);
                        let _ = present.send(PMsg::Ended { area: id.clone(), seq: st.current_seq, at });
                    }
                    *st = AreaState::default();
                }
            }
        } else {
            no_frame_since = None;
        }
        if let Some((fw, fh)) = size {
            // another resolution: the text sizes are measured again
            sizes.at_resolution(fw, fh);
            if let (Some(frame), Some(ocr)) = (frame, ocr_now) {
                // ---- game pages (the game's pages script finds and reads them; pagescript.rs) ----
                // Appear: each page's `present` (cheap) every frame, then its `read`.
                // Stay: `same` every frame — the translation stays exactly as long as the page does — with
                //       the page's hold rules, or followed like a menu (`hold.follow`).
                let now_for = (c.game(), pagescript::GENERATION.load(std::sync::atomic::Ordering::Relaxed));
                let changed = now_for != pages_for;
                let retry = pages.is_none()
                    && pages_tries.0 < 3
                    && pages_tries.1.elapsed() >= Duration::from_secs(30)
                    && pagescript::files(&ctx.paths.data, &now_for.0).0.exists();
                if changed || retry {
                    pages_tries = (if changed { 0 } else { pages_tries.0 + 1 }, Instant::now());
                    // (the states a menu's tabs were seen in belong to the script that read them)
                    menu_states.clear();
                    pages = pagescript::Pages::for_game(&now_for.0, &ctx.paths.data);
                    if let (Some(p), true) = (&pages, std::env::var_os("VI_TRANSLATOR_DEBUG").is_some()) {
                        eprintln!("[pages] {} script ({}): {:?}", now_for.0, p.origin, p.list.iter().map(|i| &i.id).collect::<Vec<_>>());
                    }
                    pages_for = now_for;
                }
                // the script's pages whose switch is on in the profile
                // (each game page read with the reader the player chose on its switch)
                crate::ocr::set_page_readers(c.page_readers());
                let script_pages: Vec<String> = pages
                    .as_ref()
                    .map(|p| p.list.iter().filter(|i| !i.alongside && p.page_on(&c.profile_opts, i)).map(|i| i.id.clone()).collect())
                    .unwrap_or_default();
                let screens_on = !script_pages.is_empty();
                // (the parts of a page the player switches one by one: what its script reads, `vi.on`)
                if let Some(p) = &pages {
                    p.set_switches(&c.profile_opts);
                }
                let mut found: Option<screens::ScreenLayout> = None;
                // A page on screen whose switch was just turned off (Game pages) goes now, not when the game
                // closes it.
                if let Some(old) = &screen {
                    let on = pages.as_ref().and_then(|p| p.info(&old.id).map(|i| p.page_on(&c.profile_opts, i)));
                    // (a page its script no longer has goes too)
                    if on != Some(true) {
                        hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen);
                    }
                }
                if screens_on {
                    match &screen {
                        None => {
                            if let Some(p) = &pages {
                                for id in &script_pages {
                                    if let Some(k) = p.present(id, &frame, &ocr) {
                                        found = p.read(id, &frame, &ocr, &k);
                                        if found.is_some() {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        // A script's page is up. Without hold rules (captions): still the same? Else read it
                        // again, or it's gone. With them (Mission Failed): kept while its title blinks out
                        // (up to hold_ms), ended once the screen is dark, read again every reread_ms.
                        Some(old) if screens::menu_rects(old).is_none() && pages.as_ref().is_some_and(|p| p.has(&old.id)) => {
                            let p = pages.as_ref().expect("checked");
                            let id = old.id.clone();
                            let info = p.info(&id).cloned().unwrap_or_default();
                            let still = p.same(&id, &frame, &ocr, old) == Some(true);
                            if info.hold_ms == 0 && info.reread_ms == 0 {
                                if !still {
                                    match p.present(&id, &frame, &ocr).and_then(|k| p.read(&id, &frame, &ocr, &k)) {
                                        Some(l) => found = Some(l),
                                        None => hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen),
                                    }
                                }
                            } else {
                                if still {
                                    title_missing_since = None;
                                }
                                let missing = title_missing_since.get_or_insert_with(Instant::now).elapsed();
                                if !still && ((info.end_when_dark && screens::is_dark(&frame)) || missing > Duration::from_millis(info.hold_ms)) {
                                    hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen);
                                    title_missing_since = None;
                                } else if !still {
                                    // still fading: keep showing, no re-read
                                } else if info.reread_ms > 0 && screen_checked.elapsed() >= Duration::from_millis(info.reread_ms) {
                                    screen_checked = Instant::now();
                                    if let Some(mut l) = p.present(&id, &frame, &ocr).and_then(|k| p.read(&id, &frame, &ocr, &k)) {
                                        screens::keep_measured(&mut l, old);
                                        found = Some(l);
                                    }
                                }
                            }
                        }
                        // A page followed like a menu (`hold.follow`): gone the moment the script's `same`
                        // says so; its boxes watched every frame, read again when they change.
                        Some(old) if screens::menu_rects(old).is_some() && pages.as_ref().is_some_and(|p| p.has(&old.id)) => {
                            let id = old.id.clone();
                            let (content_rect, buttons_rect) = screens::menu_rects(old).expect("checked");
                            let p = pages.as_ref().expect("checked");
                            let pause_present = |f: &FrameData| p.same(&id, f, &ocr, old) == Some(true);
                            // Gamefa PC 0.1.43 (owner 2026-11-24, video F014: the weapon wheel's Persian blinking
                            // with the English every fraction of a second): a page with `hold.ms` stays up while
                            // its sign blinks out for a moment (the picture behind moving), and a re-read that
                            // misses a line it showed, its English still there under it, keeps that line.
                            let hold_ms = p.info(&id).map_or(0, |i| i.hold_ms);
                            let reread = |f: &FrameData| {
                                let read = match p.can(&id, "reread") {
                                    true => p.reread(&id, f, &ocr, old),
                                    false => p.present(&id, f, &ocr).and_then(|k| p.read(&id, f, &ocr, &k)),
                                };
                                read.map(|mut l| {
                                    if hold_ms > 0 {
                                        screens::keep_unread(f, &mut l, old);
                                    }
                                    l
                                })
                            };
                            let full_read = |f: &FrameData| p.present(&id, f, &ocr).and_then(|k| p.read(&id, f, &ocr, &k));
                            // Every frame: a menu line whose English changed or went away loses its Arabic
                            // at once, and the menu is read again straight away.
                            let gone = old.menu.iter().any(|m| !screens::region_same(&frame, &m.rect, &m.sig))
                                || old.labels.iter().any(|l| !screens::region_same(&frame, &l.rect, &l.sig))
                                || !screens::region_same(&frame, &buttons_rect, &old.buttons_sig);
                            // Read again only when something changed (or every 3 s, to be safe): re-reading a
                            // still menu only makes OCR's boxes shift a few pixels.
                            let changed = screens::content_changed_in(&frame, &content_rect, &old.content_sig);
                            let due = screen_checked.elapsed() >= Duration::from_secs(3);
                            // Only the content area's picture moved, not a translated box, tab or button row (an
                            // animated picture, a live map, the game behind the menu): read again at most once
                            // a second, not every frame.
                            let settling = changed && !gone && !due && menu_read_at.elapsed() < Duration::from_secs(1);
                            // a state of this tab seen before, matching what's on screen now
                            let tab = format!("{id}/{}", screens::selected_tab_name(old).unwrap_or(""));
                            let known = (gone || changed)
                                .then(|| menu_states.iter().find(|(t, sig, _)| *t == tab && !screens::content_changed_in(&frame, &content_rect, sig)))
                                .flatten()
                                .filter(|(_, sig, _)| *sig != old.content_sig);
                            let up = pause_present(&frame);
                            if up {
                                title_missing_since = None;
                            }
                            let blinked = !up && hold_ms > 0 && title_missing_since.get_or_insert_with(Instant::now).elapsed() <= Duration::from_millis(hold_ms);
                            if blinked {
                                // (only for a moment: kept as it is)
                            } else if !up {
                                hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen);
                                title_missing_since = None;
                            } else if let Some((_, sig, menu)) = known {
                                let mut l = old.clone();
                                (l.menu, l.content_sig) = (menu.clone(), sig.clone());
                                screen_checked = Instant::now();
                                found = Some(l);
                            } else if gone && !due && old.labels.iter().all(|l| screens::region_same(&frame, &l.rect, &l.sig)) {
                                // Same tab, its content changed (the controller diagram swapped labels): read
                                // the menu again right now (~150 ms), so the old lines go and the new ones come
                                // together, with no half-empty moment in between.
                                screen_checked = Instant::now();
                                menu_read_at = Instant::now();
                                match reread(&frame) {
                                    Some(l) => found = Some(l),
                                    None => {
                                        // The page wasn't ready (a list's selection still sliding): keep its list rows
                                        // (the same words, a highlight moving past them: not dropped to English for a
                                        // moment), but not other text that changed (a panel showing the next topic);
                                        // and try again shortly, not in 3 s.
                                        let mut l = old.clone();
                                        l.menu.retain(|m| m.item || screens::region_same(&frame, &m.rect, &m.sig));
                                        found = Some(l);
                                        screen_checked = Instant::now() - Duration::from_millis(2800);
                                    }
                                }
                            } else if gone && !due {
                                // drop what changed now; read the menu again on the next pass (`due`)
                                let mut l = old.clone();
                                l.menu.retain(|m| screens::region_same(&frame, &m.rect, &m.sig));
                                screen_checked = Instant::now() - Duration::from_secs(10);
                                found = Some(l);
                            } else if settling || (!changed && !due && !gone) {
                                // nothing new on screen (or only the picture behind it moving): just add
                                // translations that arrived meanwhile
                                if old.menu.iter().any(|m| m.ar.is_empty()) || screen_missing {
                                    found = Some(old.clone());
                                }
                            } else {
                                screen_checked = Instant::now();
                                menu_read_at = Instant::now();
                                // same tabs as before: a quick re-read of just the menu; else a full read
                                let tabs_same = old.labels.iter().all(|l| screens::region_same(&frame, &l.rect, &l.sig));
                                let read = if tabs_same { reread(&frame) } else { full_read(&frame) };
                                match read {
                                    Some(l) => found = Some(l),
                                    // mid-transition (tabs sliding): try again in half a second
                                    None => screen_checked = Instant::now() - Duration::from_millis(2500),
                                }
                            }
                        }
                        // a page no script has any more (the script changed)
                        Some(_) => hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen),
                    }
                } else if screen.is_some() {
                    hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen);
                }
                // A script's page went: tell it (`ended`), so it can forget what it kept about it.
                {
                    let now_id = screen.as_ref().map(|s| s.id.clone()).or_else(|| found.as_ref().map(|l| l.id.clone()));
                    if ended_check != now_id {
                        if let (Some(p), Some(gone)) = (&pages, &ended_check) {
                            p.ended(gone, &frame);
                        }
                        ended_check = now_id;
                    }
                }
                if let Some(layout) = found.as_mut().filter(|l| !l.menu.is_empty()) {
                    // The page's text boxes: the layout's words, then this session's translations, then the
                    // translation memory; anything else is sent to the translator and shows on a later read.
                    // Other players' names (a friends list): the script marks them private — never
                    // translated, sent or kept.
                    *ctx.live.screen_private.lock().unwrap_or_else(|e| e.into_inner()) = layout.menu.iter().filter(|m| m.private).map(|m| [m.rect.x, m.rect.y, m.rect.w, m.rect.h]).collect();
                    layout.menu.retain(|m| !m.private);
                    for m in layout.menu.iter_mut() {
                        // (a line of dialogue: its speaker's name as the language writes it, as a subtitle's is)
                        let said = !m.name.is_empty();
                        if said {
                            m.name = speaker::name_in(&c.target_lang, &m.name, None);
                        }
                        if m.fixed {
                            if m.ar.is_empty() {
                                m.ar = m.en.clone();
                            }
                            continue;
                        }
                        // (OCR may spell a line slightly differently from one read to the next; looked at only
                        // when the layout's words don't have it)
                        let cached = || {
                            let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
                            cache.map.get(&m.en).cloned().or_else(|| cache.map.iter().find(|(k, _)| ocr::similar(k, &m.en)).map(|(_, v)| v.clone()))
                        };
                        let remembered = || {
                            ctx.memory
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get(&m.en, &[], &[])
                                .map(|(segs, _)| segs.iter().map(|s| s.0.as_str()).collect::<String>())
                                .filter(|ar| translate::keeps_terms(&m.en, ar))
                        };
                        // a list item is one of the menu's known words, even when OCR garbled it (faint, greyed-out items)
                        // (also headings and short panel lines: the faint "Join Friends" title)
                        // (not what someone says: "Kirk here." is no row of a menu, however alike)
                        if !said && (m.item || m.heading || m.en.split_whitespace().count() <= 3) && !m.en.trim().starts_with('<') {
                            if let Some((en, ar)) = screens::menu_item_word(&m.en) {
                                m.en = en.to_string();
                                m.ar = ar.to_string();
                                continue;
                            }
                        }
                        let built_in = screens::menu_word(&m.en).map(String::from);
                        match built_in.or_else(cached).or_else(remembered) {
                            // a switcher "< Michael >" keeps its arrows
                            Some(ar) if m.en.trim().starts_with('<') && m.en.trim().ends_with('>') => m.ar = format!("< {ar} >"),
                            // (Gamefa, F206: a sentence that came back as its own English: nothing drawn over the game's)
                            Some(ar) if translate::echoed(&m.en, &ar, crate::langs::get(&c.target_lang).native) => m.ar = String::new(),
                            Some(ar) => m.ar = ar,
                            None => {
                                if !menu_asked.contains(&m.en) && !menu_asked.iter().any(|a| ocr::similar(a, &m.en)) && menu_asked.insert(m.en.clone()) {
                                    seq_counter += 1;
                                    let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: seq_counter, en: m.en.clone(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                                }
                            }
                        }
                    }
                    // Stability from one read to the next, on the same tab: a line read a bit differently
                    // keeps its Arabic.
                    if let Some(old) = screen.as_ref().filter(|o| o.id == layout.id && screens::menu_rects(o).is_some() && screens::selected_tab_name(o) == screens::selected_tab_name(layout)) {
                        // (only OCR's jitter of a few pixels: a line that moved — a list scrolled, read once
                        // mid-scroll — takes its new place, or its Arabic would stay off by part of a row)
                        let near = |a: &screens::Rect, b: &screens::Rect| (a.y - b.y).abs() < a.h.min(b.h).max(0.001) * 0.25 && (a.x - b.x).abs() < 0.01;
                        // The same line found again (same place, similar words): keep its box, colours and
                        // Arabic exactly, so nothing shifts or changes wording between reads.
                        for m in layout.menu.iter_mut() {
                            // (the selected row's box is the game's white bar, measured exactly: it takes this read's
                            // place, or a bar that moved a few pixels — the selection arriving, a list settling after a
                            // scroll — would show the old box's edge beside it)
                            let selected = m.item && m.bg.eq_ignore_ascii_case("#ffffff");
                            // the picture there hasn't changed: it's the same text, whatever OCR made of it this time
                            // (unless this read found more of the game's icons for it: a first read while the page was
                            // still appearing can miss them, and would keep the line without them)
                            // (and the words largely the same: two paragraphs in the same place on the same background
                            // can look alike to that small picture, and the last topic's would stay)
                            if let Some(o) = old.menu.iter().find(|o| near(&o.rect, &m.rect) && !o.ar.is_empty() && o.icons.len() >= m.icons.len() && screens::same_words(&o.en, &m.en) && screens::region_same(&frame, &o.rect, &o.sig)) {
                                let rect = m.rect.clone();
                                *m = o.clone();
                                if selected {
                                    m.rect = rect;
                                }
                                continue;
                            }
                            if let Some(o) = old.menu.iter().find(|o| near(&o.rect, &m.rect) && ocr::similar(&o.en, &m.en)) {
                                // same place and words as before; colours and picture from this read (the
                                // selection's white highlight may have moved onto it or off it)
                                // (its Arabic and the icons it places go together; a read with more icons wins)
                                let (ar, icons) = if o.ar.is_empty() || m.icons.len() > o.icons.len() { (m.ar.clone(), m.icons.clone()) } else { (o.ar.clone(), o.icons.clone()) };
                                let rect = if selected || o.bg != m.bg { m.rect.clone() } else { o.rect.clone() };
                                *m = screens::MenuText { ar, icons, rect, right: o.right, ..m.clone() };
                            }
                        }
                    }
                    // Remember this state of the tab (and add lines an earlier read of it found but
                    // this one missed, if they're still on screen). Only a layout that matches the
                    // picture on screen — not one just trimmed while the page changes under it.
                    if let Some((content_rect, _)) = screens::menu_rects(layout).filter(|(r, _)| !screens::content_changed_in(&frame, r, &layout.content_sig)) {
                        let tab = format!("{}/{}", layout.id, screens::selected_tab_name(layout).unwrap_or(""));
                        // (the same row: on its line, and at its place or overlapping it — a script that lines a list's rows
                        // up moves their boxes, and the earlier, unaligned ones came back as rows this read "missed")
                        let near = |a: &screens::Rect, b: &screens::Rect| {
                            let overlap = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                            (a.y - b.y).abs() < a.h.min(b.h).max(0.001) * 0.6 && ((a.x - b.x).abs() < 0.03 || overlap > a.w.min(b.w) * 0.5)
                        };
                        if let Some(e) = menu_states.iter_mut().find(|(t, sig, _)| *t == tab && !screens::content_changed_in(&frame, &content_rect, sig)) {
                            for o in e.2.iter() {
                                if !o.ar.is_empty() && !layout.menu.iter().any(|m| near(&o.rect, &m.rect)) && screens::region_same(&frame, &o.rect, &o.sig) {
                                    layout.menu.push(o.clone());
                                }
                            }
                            (e.1, e.2) = (layout.content_sig.clone(), layout.menu.clone());
                        } else {
                            menu_states.push((tab, layout.content_sig.clone(), layout.menu.clone()));
                            if menu_states.len() > 16 {
                                menu_states.remove(0);
                            }
                        }
                    }
                }
                // The page's fixed words (title, tabs, buttons, the name block): the ones the script or the
                // layout's words didn't translate come from the translator, like the text boxes, and show
                // once translated.
                if let Some(layout) = found.as_mut() {
                    // (the lock, not a copy of the cache: the translator only waits a moment to add to it)
                    let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
                    let mut ask = |en: &str| {
                        if menu_asked.insert(en.to_string()) {
                            seq_counter += 1;
                            let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: seq_counter, en: en.to_string(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                        }
                    };
                    // (the translation memory, with VI Translator's ready translations, before the translator: a
                    // line known there shows on this read)
                    let memory = ctx.memory.clone();
                    let known = move |en: &str| -> Option<String> {
                        memory
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(en, &[], &[])
                            .map(|(segs, _)| segs.iter().map(|s| s.0.as_str()).collect::<String>())
                            .filter(|ar| !ar.trim().is_empty() && translate::keeps_terms(en, ar))
                    };
                    screen_missing = localize_screen(layout, &cache.map, &known, &mut ask);
                    drop(cache);
                } else if found.is_some() {
                    screen_missing = false;
                }
                if let Some(mut layout) = found {
                    // the reason is always drawn in the same size
                    // (measured only on a new page / new reason: refreshes reuse the frozen geometry)
                    let new_reason = screen.as_ref().is_none_or(|s| s.reason_en != layout.reason_en);
                    if new_reason && screens::menu_rects(&layout).is_none() {
                        layout.reason_line_h = sizes.size(&format!("__reason_{}@{}", layout.id, pages.as_ref().map_or(0, |p| p.version)), layout.reason_line_h);
                    }
                    // ...and so is the title (kept centred where the game's title is)
                    let th = if screen.is_none() && screens::menu_rects(&layout).is_none() && layout.title.h > 0.0 {
                        sizes.size(&format!("__title_{}@{}", layout.id, pages.as_ref().map_or(0, |p| p.version)), layout.title.h)
                    } else {
                        0.0
                    };
                    if th > 0.0 {
                        layout.title.y += (layout.title.h - th) / 2.0;
                        layout.title.h = th;
                    }
                    if screen.is_none() {
                        screen_checked = Instant::now();
                        title_missing_since = None;
                        // The page replaces normal subtitles: clear what the areas were showing, right away
                        // (each line on screen ends now: logged, and its translation dropped if it's still
                        // on its way — see PMsg::ClearAll).
                        let now = Instant::now();
                        for (id, st) in states.iter_mut() {
                            if st.current_seq != 0 {
                                let _ = present.send(PMsg::Ended { area: id.clone(), seq: st.current_seq, at: now });
                            }
                            st.current_start = None;
                            st.current.clear();
                            st.current_lines.clear();
                            st.candidate.clear();
                            st.candidate_lines.clear();
                            st.current_seq = 0;
                            seq_counter += 1;
                            latest.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), seq_counter);
                        }
                        let _ = present.send(PMsg::ClearAll { upto: seq_counter });
                    }
                    if screen.as_ref() != Some(&layout) {
                        let reason_changed = screen.as_ref().map(|s| s.reason_en != layout.reason_en).unwrap_or(true);
                        if reason_changed {
                            *ctx.live.screen_reason.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::json!([]);
                            if !layout.reason_en.is_empty() {
                                seq_counter += 1;
                                latest.lock().unwrap_or_else(|e| e.into_inner()).insert(SCREEN_REASON.into(), seq_counter);
                                let _ = jobs.send(Job { area: SCREEN_REASON.into(), seq: seq_counter, en: layout.reason_en.clone(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                            }
                        }
                        // (dev builds: which page, read off what — a page taken for one wrongly is found by this)
                        #[cfg(debug_assertions)]
                        {
                            let v = serde_json::to_value(&layout).unwrap_or_default();
                            let was = screen.as_ref().and_then(|s| serde_json::to_value(s).ok()).and_then(|s| s.get("id").cloned());
                            if was.as_ref() != v.get("id") {
                                let ens = |k: &str| v.get(k).and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.get("en").and_then(|e| e.as_str())).take(6).collect::<Vec<_>>().join(" | ")).unwrap_or_default();
                                eprintln!(
                                    "[page] detected {} | title {:?} | labels {} | menu {} | buttons {}",
                                    v.get("id").and_then(|x| x.as_str()).unwrap_or("?"),
                                    v.get("title_en").and_then(|x| x.as_str()).unwrap_or(""),
                                    ens("labels"),
                                    ens("menu"),
                                    ens("buttons")
                                );
                            }
                        }
                        *ctx.live.screen.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::to_value(&layout).ok();
                        ctx.sink.emit("screen", serde_json::to_value(Some(&layout)).unwrap_or_default());
                        ctx.live.screen_active.store(true, std::sync::atomic::Ordering::Relaxed);
                        screen = Some(layout);
                    }
                }
                // The pages up alongside the others (the game's buttons bottom right): looked for on every frame,
                // whatever else is up. (A page with buttons of its own — the map's column, a failed mission's —
                // keeps them: none drawn twice.)
                {
                    let own = screen.as_ref().is_some_and(|s| !s.buttons.is_empty());
                    let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner()).map.clone();
                    let mut ask = |en: &str| {
                        if menu_asked.insert(en.to_string()) {
                            seq_counter += 1;
                            let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: seq_counter, en: en.to_string(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                        }
                    };
                    alongside_pages(ctx, &c, pages.as_ref(), frame, ocr, own, &cache, &mut ask);
                }
                if screen.is_some() {
                    // (a page up and the phone in the hand too — a chat with a map pin picked shows the game's button
                    // bar, "SET DESTINATION", a page of its own: the phone is read all the same; its chat went untranslated)
                    // (not the pause menu: the phone behind it is a blur, and the menu's own BACK button made it a
                    // phone in the hand — its chat stayed up over the menu. The pause menu puts the phone's away)
                    let pause_menu = screen.as_ref().is_some_and(|s| s.id == "gta6_pause");
                    if screen.is_some() {
                        put_help_away(ctx);
                    }
                    if pause_menu {
                        put_phone_away(ctx);
                    } else if c.phone_text() && std::env::var_os("VI_TRANSLATOR_PHONE_PIECES").is_none() {
                        if let Some(ocr) = ocr_now {
                            let _ = phone_whole(ctx, &c, frame, ocr);
                        }
                    }
                    // The pause menu is checked on every new frame (its checks are tiny), so its Arabic
                    // goes the moment the English does: pace by the capture rate, not the read interval.
                    let pause = screen.is_some();
                    let pace = if pause { (1000 / c.capture_fps.clamp(1, 60) as u64).min(interval_ms) } else { interval_ms };
                    let spent = t0.elapsed();
                    // (normal areas pause while the page is up — but those the page keeps: read on below)
                    if screen.as_ref().is_none_or(|s| s.keep_areas.is_empty()) {
                        done!(Duration::from_millis(pace.max(30)).saturating_sub(spent));
                    }
                }
            } else if screen.is_some() {
                // (no whole frame to look for pages in)
                hide_screen(&*ctx.sink, &ctx.live, &latest, &mut screen);
            }

            // GTA VI's phone in the hand (WhatUp, Snapmatic): its text beside it (see phone.rs). Each piece
            // from the memory, or the translator (like a page's menu text: asked once, in the background,
            // shown when it comes); the contacts' names written as the speakers' are.
            if let (Some(f), Some(ocr)) = (frame, ocr_now) {
                // (the phone's screen is read whole, once it's still, not piece by piece here: see `phone_whole`.
                // VI_TRANSLATOR_PHONE_PIECES=1 reads it the old way, to compare the two on the same phone)
                let whole = c.phone_text() && std::env::var_os("VI_TRANSLATOR_PHONE_PIECES").is_none();
                let phone_read = whole && phone_whole(ctx, &c, f, ocr);
                let found = if c.phone_text() && !whole {
                    crate::phone::find_screen(&f.rgba, f.w, f.h)
                        // (a short light part, a Snapmatic post's caption: a phone only with its buttons up)
                        .or_else(|| crate::phone::find_screen_unsure(&f.rgba, f.w, f.h).filter(|_| crate::phone::phone_buttons(&crate::phone::read_buttons(ocr, &f.rgba, f.w, f.h))))
                        // (where the screen is, steady: a frame finding less of it is the last place — the reading
                        // turned upright round the same middle, the rows in the same places)
                        .map(|scr| {
                            let mut last = PHONE_SCREEN.lock().unwrap_or_else(|e| e.into_inner());
                            let prev = last.map(|(r, _)| r);
                            let scr = crate::phone::steady_screen(&mut last, scr, Instant::now());
                            // (the phone somewhere else now — turned to, walked with: its rows as read there, not
                            // the ones remembered from the last place, which came back as doubles)
                            if prev.is_some_and(|p| p.0.abs_diff(scr.0) > scr.2 / 5 || p.1.abs_diff(scr.1) > scr.3 / 5) {
                                ctx.live.phone_pieces.lock().unwrap_or_else(|e| e.into_inner()).clear();
                            }
                            scr
                        })
                        .map(|scr| (scr, crate::phone::read_screen_any(ocr, &f.rgba, f.w, f.h, scr)))
                        .filter(|(_, r)| !r.pieces.is_empty())
                        // (a chat only — its header, the contact's name at the screen's top, read now or a moment ago
                        // with no list's rows since: the chat list, the phone's other apps and a light doorway taken
                        // for a screen get no second phone)
                        .filter(|(_, r)| {
                            let mut at = PHONE_CHAT_AT.lock().unwrap_or_else(|e| e.into_inner());
                            let now = Instant::now();
                            if r.pieces.iter().any(|p| p.avatar.is_some() && !p.title) {
                                *at = None;
                                return false;
                            }
                            if r.pieces.iter().any(|p| p.title) {
                                *at = Some(now);
                                return true;
                            }
                            at.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(3000))
                        })
                } else {
                    None
                };
                let now = Instant::now();
                match found {
                    Some((scr, read)) => {
                        *ctx.live.phone_seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
                        // (a phone held tilted: read upright — its pieces' places and pictures are in that frame,
                        // `fr`; its turn, and the pictures' column's slant in it, go to the overlay, drawn as turned)
                        let fr: &[u8] = read.upright.as_deref().unwrap_or(&f.rgba[..]);
                        let (turn, slant) = (read.angle, crate::phone::tilt_of(&read.pieces).unwrap_or(0.0));
                        let screen_own = read.screen;
                        // (the screen's corners as it is in the frame, and where each piece is on it: the overlay's
                        // second phone drawn through the same corners, each piece where it is on the screen)
                        // (the screen's corners not found this frame — the picture moving, a scroll's blur: the last ones
                        // found, a moment old at most; without them the overlay fell back to another layout and jumped)
                        let (quad, quad_in) = {
                            let mut last = PHONE_QUAD.lock().unwrap_or_else(|e| e.into_inner());
                            match (read.quad, read.quad_in_pieces) {
                                (Some(q), Some(qi)) => {
                                    *last = Some((q, qi, now));
                                    (Some(q), Some(qi))
                                }
                                _ => match *last {
                                    Some((q, qi, at)) if now.saturating_duration_since(at) < Duration::from_millis(1500) => (Some(q), Some(qi)),
                                    _ => (read.quad, read.quad_in_pieces),
                                },
                            }
                        };
                        let photos: Vec<[f64; 4]> = read.photos.iter().filter_map(|r| quad_in.and_then(|q| crate::phone::on_screen(q, *r))).collect();
                        // (an emoji sent on its own: where it is on the screen, and its picture as it is)
                        let stickers: Vec<serde_json::Value> = read
                            .stickers
                            .iter()
                            .filter_map(|r| {
                                let uv = quad_in.and_then(|q| crate::phone::on_screen(q, *r))?;
                                let png = crate::phone::part_png(read.upright.as_deref().unwrap_or(&f.rgba[..]), f.w, f.h, *r, (0, 0, r.2, r.3), 48)?;
                                use base64::Engine as _;
                                Some(serde_json::json!({ "uv": uv, "png": format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)) }))
                            })
                            .collect();
                        let uv = |r: (u32, u32, u32, u32)| quad_in.and_then(|q| crate::phone::on_screen(q, r));
                        // (steady from one read to the next: a misreading keeps the first reading, a missed piece stays a moment)
                        let pieces = crate::phone::steady(&mut ctx.live.phone_pieces.lock().unwrap_or_else(|e| e.into_inner()), read.pieces, scr, now);
                        let (w, h) = (f.w as f64, f.h as f64);
                        let frac = |r: (u32, u32, u32, u32)| [r.0 as f64 / w, r.1 as f64 / h, r.2 as f64 / w, r.3 as f64 / h];
                        let lang = c.target_lang.clone();
                        let mut out = Vec::new();
                        let read_btns = crate::phone::read_buttons(ocr, &f.rgba, f.w, f.h);
                        let btns = phone_button_words(ctx, f, &read_btns, &mut menu_asked, &mut seq_counter, jobs, now);
                        {
                            let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                            let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
                            for p in &pieces {
                                if p.title {
                                    let fg = p.look.fg;
                                    let bg = p.look.bg;
                                    // (the chat's header: its contact's picture at its end)
                                    let pic = p.avatar.and_then(|a| crate::phone::part_png(fr, f.w, f.h, p.rect, (a.0, a.1, a.2, a.2), 56)).map(|png| {
                                        use base64::Engine as _;
                                        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                                    });
                                    out.push(serde_json::json!({ "rect": frac(p.rect), "uv": uv(p.rect), "box_uv": p.bubble.and_then(uv), "title": true, "ar": speaker::name_in(&lang, &p.en, None), "fg": format!("#{:02x}{:02x}{:02x}", fg[0], fg[1], fg[2]), "bg": format!("#{:02x}{:02x}{:02x}", bg[0], bg[1], bg[2]), "avatar": pic }));
                                    continue;
                                }
                                // (its emojis as slots after its words, as the game's lines have them: "… babe ⟦1⟧")
                                let with_emoji = if p.emoji.is_empty() { p.en.clone() } else { format!("{} {}", p.en, (1..=p.emoji.len()).map(ocr::icon_token).collect::<Vec<_>>().join(" ")) };
                                let exact = m.get(&with_emoji, &crate::memory::slots(p.emoji.len()), &[]).map(|(segs, src)| (crate::memory::slot_text(&segs), src));
                                // (a chat list's row shows only its message's start, cut to fit: "Hey Jason. You
                                // good? I saw": the whole line it starts, the row cutting it to one line again; a
                                // reviewed whole line before a machine translation of the cut start)
                                let whole = if p.avatar.is_some() && exact.as_ref().is_none_or(|(_, src)| src != "reviewed") { m.starting_with(&p.en) } else { None };
                                let reviewed_now = matches!(&whole, Some((_, _, src)) if src == "reviewed") || matches!(&exact, Some((_, src)) if src == "reviewed");
                                let ar = match (exact, whole) {
                                    (_, Some((_, ar, src))) if src == "reviewed" => Some(ar),
                                    (Some((ar, _)), _) => Some(ar),
                                    (None, Some((_, ar, _))) => Some(ar),
                                    (None, None) => None,
                                };
                                // (a contact's row keeps the reviewed translation it was given while its message reads much
                                // the same: a reading a letter off missed the reviewed line, and the row flipped to the
                                // translator's own words and back several times a second)
                                let row_key = p.name.clone().filter(|_| p.avatar.is_some());
                                let ar = {
                                    let mut guard = PHONE_ROW_AR.lock().unwrap_or_else(|e| e.into_inner());
                                    let rows = guard.get_or_insert_with(HashMap::new);
                                    match (&row_key, &ar) {
                                        (Some(k), Some(a)) if reviewed_now => {
                                            rows.insert(k.clone(), (p.en.clone(), a.clone()));
                                            Some(a.clone())
                                        }
                                        // (the first translation it got, whatever its source, held too: a machine translation of
                                        // a reading a word different came out differently, and the row flipped between the two)
                                        (Some(k), Some(a)) if !rows.contains_key(k) => {
                                            rows.insert(k.clone(), (p.en.clone(), a.clone()));
                                            Some(a.clone())
                                        }
                                        // (a clearly cleaner reading of it — more of its words real words: "Hey this is Joey from
                                        // Coa..." for "Hev this is Jov from Co" — its translation in place of a misreading's)
                                        (Some(k), Some(a)) if rows.get(k).is_some_and(|(en, _)| {
                                            let real = |t: &str| t.split_whitespace().filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 3).count();
                                            real(&p.en) > real(en) + 1
                                        }) => {
                                            rows.insert(k.clone(), (p.en.clone(), a.clone()));
                                            Some(a.clone())
                                        }
                                        (Some(k), _) => match rows.get(k) {
                                            Some((en, a)) if ocr::similar(en, &p.en) || {
                                                // (most of its words the same: "hon my rum is be..." for "thnx hon my rum is be...")
                                                let ws = |t: &str| t.to_lowercase().split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string()).filter(|w| w.len() > 1).collect::<std::collections::HashSet<_>>();
                                                let (a1, b1) = (ws(en), ws(&p.en));
                                                !b1.is_empty() && a1.intersection(&b1).count() * 3 >= b1.len().max(a1.len()) * 2
                                            } => Some(a.clone()),
                                            _ => ar,
                                        },
                                        _ => ar,
                                    }
                                };
                                // (a translation with no words in it for words: the translator gave up on a cut
                                // line, "thnx hon 😘 my rum is be..." came back as a row of dots: none, not that;
                                // asked again without the cut word at its end, "thnx hon my rum is", shown with "…")
                                let has_words = |a: &str| !p.en.chars().any(char::is_alphabetic) || a.replace(|c: char| c == '{' || c == '}' || c.is_ascii_digit(), "").chars().any(char::is_alphabetic);
                                let cut_en = {
                                    let t = p.en.trim_end_matches(['.', '…', ' ']);
                                    if t.len() < p.en.len() { t.rsplit_once(' ').map(|(a, _)| a.to_string()).unwrap_or_else(|| t.to_string()) } else { t.to_string() }
                                };
                                let gave_up = cache.map.get(&p.en).is_some_and(|a| !has_words(a));
                                let ar = ar
                                    .or_else(|| cache.map.get(&p.en).cloned())
                                    .or_else(|| cache.map.iter().find(|(k, _)| ocr::similar(k, &p.en)).map(|(_, v)| v.clone()))
                                    .filter(|a| has_words(a))
                                    .or_else(|| cache.map.get(&cut_en).filter(|a| has_words(a)).map(|a| format!("{}…", a.trim_end_matches(['.', '…', ' ']))));
                                let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
                                // (a translation without its slots: the emojis after it)
                                let ar = ar.map(|a| if p.emoji.is_empty() || a.contains('{') { a } else { format!("{a} {}", (1..=p.emoji.len()).map(|i| format!("{{{i}}}")).collect::<String>()) });
                                // (a chat list's row shows while its message's translation comes: its contact, its picture)
                                let ar = if p.avatar.is_some() && p.en.is_empty() { Some(String::new()) } else { ar };
                                let png = |o: (i32, i32, u32, u32), h: u32| {
                                    crate::phone::part_png(fr, f.w, f.h, p.rect, o, h).map(|png| {
                                        use base64::Engine as _;
                                        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                                    })
                                };
                                if ar.is_none() && p.avatar.is_some() {
                                    out.push(serde_json::json!({
                                        "rect": frac(p.rect), "uv": uv(p.rect), "box_uv": p.bubble.and_then(uv), "ar": "", "name": p.name.as_ref().map(|n| speaker::name_in(&lang, n, None)),
                                        "bg": hex(p.look.bg), "fg": hex(p.look.fg), "edge": p.look.edge.map(hex),
                                        "avatar": p.avatar.and_then(|a| png((a.0, a.1, a.2, a.2), 56)),
                                        "badge": p.badge.and_then(|b| png(b, 28)),
                                    }));
                                }
                                // (a chat's message not translated yet: its English meanwhile, marked pending — it's in its place
                                // and size from the first reading, and only its words change when its translation comes; before,
                                // it appeared only then, and the chat's layout moved round it)
                                let ask_needed = ar.is_none();
                                let (ar, pending) = match ar {
                                    Some(a) => (Some(a), false),
                                    None if p.avatar.is_none() && !p.title && !p.en.trim().is_empty() => (Some(p.en.clone()), true),
                                    None => (None, false),
                                };
                                if ask_needed {
                                    let ask = if gave_up { cut_en.clone() } else { p.en.clone() };
                                    if !ask.is_empty() && !menu_asked.contains(&ask) && !menu_asked.iter().any(|a| ocr::similar(a, &ask)) && menu_asked.insert(ask.clone()) {
                                        seq_counter += 1;
                                        let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: seq_counter, en: ask, phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: now, text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                                    }
                                }
                                match ar {
                                    Some(ar) => out.push(serde_json::json!({
                                        "rect": frac(p.rect), "uv": uv(p.rect), "box_uv": p.bubble.and_then(uv),
                                        "pending": pending,
                                        "ar": ar,
                                        "name": p.name.as_ref().map(|n| speaker::name_in(&lang, n, None)),
                                        "bg": hex(p.look.bg),
                                        "fg": hex(p.look.fg),
                                        "label": p.look.label,
                                        "end": p.look.end,
                                        "edge": p.look.edge.map(hex),
                                        "boxed": p.look.boxed,
                                        // (a chat list's row: its contact's picture, as on the phone)
                                        "avatar": p.avatar.and_then(|a| png((a.0, a.1, a.2, a.2), 56)),
                                        "preview": p.preview.and_then(|b| png(b, 28)),
                                        "badge": p.badge.and_then(|b| png(b, 28)),
                                        "emoji": p.emoji.iter().filter_map(|e| crate::phone::part_png(fr, f.w, f.h, *e, (0, 0, e.2, e.3), 40)).map(|png| {
                                            use base64::Engine as _;
                                            format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                                        }).collect::<Vec<_>>(),
                                    })),
                                    None => {}
                                }
                            }
                        }
                        let sbg = crate::phone::screen_bg(fr, f.w, f.h, scr, scr.1, scr.1 + scr.3);
                        let v = serde_json::json!({ "screen": frac(scr), "screen_bg": format!("#{:02x}{:02x}{:02x}", sbg[0], sbg[1], sbg[2]), "pieces": out, "list": pieces.iter().any(|p| p.avatar.is_some() && !p.title), "buttons": btns, "turn": turn, "slant": slant, "screen_own": screen_own.map(frac), "quad": quad.map(|q| q.map(|(x, y)| [x / w, y / h])), "photos": photos, "stickers": stickers });
                        let mut up = ctx.live.phone.lock().unwrap_or_else(|e| e.into_inner());
                        if up.as_ref() != Some(&v) {
                            *up = Some(v.clone());
                            ctx.live.phone_active.store(true, std::sync::atomic::Ordering::Relaxed);
                            ctx.sink.emit("phone", v);
                        }
                    }
                    None => {
                        // GTA VI's message bubble at the bottom right (see chat.rs): its translation in a
                        // bubble like it, above it. Read again only when its box changes.
                        let chat = if c.phone_bubble() && !phone_read { crate::chat::find_bubble(&f.rgba, f.w, f.h) } else { None };
                        let bubble = chat.and_then(|r| {
                            let frac_r = screens::Rect { x: r.0 as f64 / f.w as f64, y: r.1 as f64 / f.h as f64, w: r.2 as f64 / f.w as f64, h: r.3 as f64 / f.h as f64 };
                            let sig = screens::region_sig(f, &frac_r);
                            let mut memo = ctx.live.chat_read.lock().unwrap_or_else(|e| e.into_inner());
                            let same = memo.as_ref().is_some_and(|(s, mr, _)| {
                                let near = mr.0.abs_diff(r.0) <= 12 && mr.1.abs_diff(r.1) <= 12 && mr.2.abs_diff(r.2) <= 12 && mr.3.abs_diff(r.3) <= 12;
                                near && s.iter().zip(&sig).map(|(a, b)| a.abs_diff(*b) as u32).sum::<u32>() / (sig.len().max(1) as u32) < 6
                            });
                            if !same {
                                // (with the reader the player chose for it — PaddleOCR by default, where there is one: read once a
                                // bubble comes, not every frame)
                                *memo = Some((sig, r, crate::chat::read_bubble(ocr.reader(c.reader_paddle("bubble")), &f.rgba, f.w, f.h, r)));
                            }
                            memo.as_ref().and_then(|m| m.2.clone()).map(|b| crate::chat::Bubble { rect: r, ..b })
                        });
                        if let Some(b) = bubble.as_ref() {
                            *ctx.live.bubble_last.lock().unwrap_or_else(|e| e.into_inner()) = Some((b.rect, b.en.clone(), now));
                        }
                        let chat_v = bubble.and_then(|b| {
                            let lang = c.target_lang.clone();
                            let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
                            let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                            let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
                            // (its emojis as slots "{1}" … in the Arabic, their pictures drawn there)
                            let exact = m.get(&b.en, &crate::memory::slots(b.emoji.len()), &[]).map(|(segs, src)| (crate::memory::slot_text(&segs), src));
                            // (the words alone, for the translator)
                            let plain = b.en.split_whitespace().filter(|w| !w.starts_with('⟦')).collect::<Vec<_>>().join(" ");
                            // (a message the game cut off: the whole line it's the start of, cut as the game cut
                            // it; a reviewed whole line before a machine translation of the cut start)
                            let whole = if b.cut() && exact.as_ref().is_none_or(|(_, src)| src != "reviewed") {
                                m.starting_with(&b.en).map(|(en, ar, src)| (crate::chat::cut_like(&ar, &b.en, &en), src))
                            } else {
                                None
                            };
                            let ar = match (exact, whole) {
                                (_, Some((ar, src))) if src == "reviewed" => Some(ar),
                                (Some((ar, _)), _) => Some(ar),
                                (None, Some((ar, _))) => Some(ar),
                                (None, None) => None,
                            }
                            .or_else(|| cache.map.get(&plain).cloned());
                            if ar.is_none() && menu_asked.insert(plain.clone()) {
                                seq_counter += 1;
                                let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: seq_counter, en: plain.clone(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: now, text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                            }
                            // (a translation without its slots: the emojis after it, as they come)
                            let ar = ar.map(|a| {
                                if b.emoji.is_empty() || a.contains('{') {
                                    a
                                } else {
                                    format!("{a} {}", (1..=b.emoji.len()).map(|i| format!("{{{i}}}")).collect::<Vec<_>>().join(""))
                                }
                            });
                            let emoji: Vec<String> = b
                                .emoji
                                .iter()
                                .filter_map(|e| crate::phone::part_png(&f.rgba, f.w, f.h, *e, (0, 0, e.2, e.3), 40))
                                .map(|png| {
                                    use base64::Engine as _;
                                    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                                })
                                .collect();
                            let avatar = b.avatar.and_then(|a| crate::phone::part_png(&f.rgba, f.w, f.h, a, (0, 0, a.2, a.3), 56)).map(|png| {
                                use base64::Engine as _;
                                format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                            });
                            let badge = b.badge.and_then(|a| crate::phone::part_png(&f.rgba, f.w, f.h, a, (0, 0, a.2, a.3), 28)).map(|png| {
                                use base64::Engine as _;
                                format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                            });
                            let (w, h) = (f.w as f64, f.h as f64);
                            ar.map(|ar| {
                                serde_json::json!({
                                    "rect": [b.rect.0 as f64 / w, b.rect.1 as f64 / h, b.rect.2 as f64 / w, b.rect.3 as f64 / h],
                                    "name": b.name.as_ref().map(|n| speaker::name_in(&lang, n, None)),
                                    "ar": ar,
                                    "bg": hex(b.bg), "fg": hex(b.fg), "name_fg": hex(b.name_fg),
                                    "avatar": avatar,
                                    "badge": badge,
                                    "emoji": emoji,
                                })
                            })
                        });
                        let mut up = ctx.live.phone.lock().unwrap_or_else(|e| e.into_inner());
                        match chat_v {
                            Some(cv) => {
                                // (Gamefa, 0.2.31, "the messages blink": its picture, cut out of each frame, is never twice the same,
                                // and the bubble was sent and drawn anew every time it was looked at: the same words in about the same
                                // place stay as they are)
                                let cv = match up.as_ref().map(|u| &u["chat"]) {
                                    Some(old) if same_bubble(old, &cv) => old.clone(),
                                    _ => cv,
                                };
                                *ctx.live.phone_seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
                                let v = serde_json::json!({ "chat": cv });
                                if up.as_ref() != Some(&v) {
                                    *up = Some(v.clone());
                                    ctx.live.phone_active.store(true, std::sync::atomic::Ordering::Relaxed);
                                    ctx.sink.emit("phone", v);
                                }
                            }
                            None => {
                                // (put away: gone a moment after it was last seen, not on a frame it was missed)
                                // (not while the phone is read whole — `phone_whole` puts its chat up and takes it down: cleared
                                // here too, its chat went off and on again every time it was sent anew, a blink every couple of
                                // seconds)
                                let gone = !phone_read && ctx.live.phone_seen.lock().unwrap_or_else(|e| e.into_inner()).is_none_or(|t| now.saturating_duration_since(t) > Duration::from_millis(300));
                                if gone && up.is_some() {
                                    *up = None;
                                    *ctx.live.chat_read.lock().unwrap_or_else(|e| e.into_inner()) = None;
                                    ctx.live.phone_active.store(false, std::sync::atomic::Ordering::Relaxed);
                                    ctx.sink.emit("phone", serde_json::Value::Null);
                                }
                            }
                        }
                    }
                }
            }

            // an area turned off (or gone): its line ends now (else the presenter waits for it forever)
            states.retain(|id, st| {
                let keep = c.areas.iter().any(|a| a.enabled && &a.id == id);
                if !keep && st.current_seq != 0 {
                    let _ = present.send(PMsg::Ended { area: id.clone(), seq: st.current_seq, at: Instant::now() });
                }
                keep
            });
            // (a page up: only the areas it keeps — see ScreenLayout::keep_areas)
            let kept: Option<Vec<String>> = screen.as_ref().map(|s| s.keep_areas.clone());
            // GTA VI's help box, top left (helpbox.rs): found where the game puts it, read with the accurate reader, its
            // icons cut out of the picture, and its translation drawn in a box like it right under it — as the message
            // bubble is, not as a read area (the "help" area is its switch). Read again only when it changes.
            let info_on = c.game() == "gta6" && c.areas.iter().any(|a| a.id == "help" && a.enabled) && kept.is_none();
            // (Gamefa, F177: what a letter or a receipt in the hand says, listed down the left: its Persian down the right, see
            // doctext.rs. Drawn as the help box is, by the same windows; the two are never up together)
            let doc_up = match (info_on, frame, ocr_now) {
                (true, Some(f), Some(ocr)) => read_document(ctx, &c, f, ocr, &jobs, &mut seq_counter, &mut menu_asked),
                _ => false,
            };
            // (Gamefa, F208/F209/#1491: Resident Evil Requiem's files, panels and the things in the hand, see papers.rs: drawn as a letter is)
            // (and The Witcher 3's pages, notes and answers: witcher.rs)
            let papers_on = matches!(c.game().as_str(), "re9" | "witcher3") && kept.is_none() && c.areas.iter().any(|a| a.id == "subtitles" && a.enabled);
            let paper_up = match (papers_on, frame, ocr_now) {
                (true, Some(f), Some(ocr)) => read_papers(ctx, &c, f, ocr, &jobs, &mut seq_counter, &mut menu_asked),
                _ => None,
            };
            let help_on = info_on && !doc_up;
            if let (true, Some(f), Some(ocr)) = (help_on, frame, ocr_now) {
                let zone = crate::helpbox::find(&f.rgba, f.w, f.h);
                let unread = zone.is_some();
                let read = zone.and_then(|z| {
                    let mut memo = ctx.live.help_read.lock().unwrap_or_else(|e| e.into_inner());
                    // (read again only when its own letters change: F168)
                    if !ocr::Apart::busy() && !memo.as_ref().is_some_and(|m| m.holds(&f.rgba, f.w, f.h)) {
                        *memo = Some(crate::helpbox::Read::new(&f.rgba, f.w, f.h, crate::helpbox::read(ocr.reader(c.reader_paddle("area:help")), &f.rgba, f.w, f.h, z)));
                    }
                    memo.as_ref().and_then(|m| m.found.clone())
                });
                let unread = unread && read.is_none();
                let v = read.and_then(|hb| {
                    let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                    let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
                    // (its icons as slots "{1}" … in the Arabic, their pictures drawn there; words not remembered are
                    // asked of the translator, as a page's are)
                    let ar = crate::helpbox::translate(&hb, |en, n| {
                        let got = m.get(en, &crate::memory::slots(n), &[]).map(|(segs, _)| crate::memory::slot_text(&segs));
                        if n > 0 {
                            return got;
                        }
                        let got = got.or_else(|| cache.map.get(en).cloned());
                        if got.is_none() && menu_asked.insert(en.to_string()) {
                            seq_counter += 1;
                            let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: seq_counter, en: en.to_string(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                        }
                        got
                    })?;
                    let icons: Vec<String> = hb
                        .icons
                        .iter()
                        .filter_map(|e| crate::phone::part_png(&f.rgba, f.w, f.h, *e, (0, 0, e.2, e.3), 40))
                        .map(|png| {
                            use base64::Engine as _;
                            format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                        })
                        .collect();
                    let (w, h) = (f.w as f64, f.h as f64);
                    Some(serde_json::json!({
                        "rect": [hb.rect.0 as f64 / w, hb.rect.1 as f64 / h, hb.rect.2 as f64 / w, hb.rect.3 as f64 / h],
                        "ar": ar,
                        "fg": format!("#{:02x}{:02x}{:02x}", hb.fg[0], hb.fg[1], hb.fg[2]),
                        "pitch": hb.pitch as f64 / h,
                        "icons": icons,
                    }))
                });
                let now = Instant::now();
                let mut missed = HELP_MISSED.lock().unwrap_or_else(|e| e.into_inner());
                let mut up = ctx.live.help.lock().unwrap_or_else(|e| e.into_inner());
                match v {
                    Some(v) => {
                        *missed = None;
                        // (Gamefa: its icon cut out of each frame anew is a little different each time, and the box was sent and
                        // drawn again several times a second: the same words in the same place are the same box)
                        let same = up.as_ref().is_some_and(|u| {
                            u["ar"] == v["ar"] && (0..4).all(|i| (u["rect"][i].as_f64().unwrap_or(0.0) - v["rect"][i].as_f64().unwrap_or(1.0)).abs() < 0.008)
                        });
                        if !same {
                            *up = Some(v.clone());
                            ctx.sink.emit("help", v);
                        }
                    }
                    // (gone a moment after it was last seen, not on a frame it was missed)
                    None if up.is_some() && crate::helpbox::over(&mut missed, unread, now) => {
                        *missed = None;
                        *up = None;
                        ctx.sink.emit("help", serde_json::Value::Null);
                    }
                    None => {}
                }
            } else if !doc_up && paper_up.is_none() {
                put_help_away(ctx);
            }
            // (Gamefa, F040: the mission card's area lies over the phone: while the phone shows its messages, the card's
            // area read the first bubble again and put a second Persian box over the phone)
            let phone_open = states.get("phone").is_some_and(|s| !s.current.is_empty());
            // (Gamefa, F041: the phone's area reaches down into the subtitles' band: a subtitle line read there was
            // translated again as a phone message, at the top left. What the subtitles area reads is left out of it.)
            let sub_band: Option<(f64, String)> = c.areas.iter().find(|a| a.enabled && a.centered_only).and_then(|a| {
                states.get(&a.id).map(|s| (a.y.clamp(0.0, 1.0), format!("{} {}", s.current, s.candidate).to_lowercase()))
            });
            // (Gamefa, owner 2026-12-07: "15-20% CPU on a strong PC"; every enabled area is read one after another each
            // round, so a dozen areas made every round, and the subtitles, slower: the subtitles every round, every other
            // area (phone, cards, notices…) every AREA_EVERY rounds: they stay up for seconds. A page keeps its own areas.)
            // (owner 2026-12-16, "the PC version stutters, the one before the VI update didn't": on a PC by the clock: every
            // third round was many times a second, the instructions by the accurate reader on the processor each time)
            let round = AREA_ROUND.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let other_now = kept.is_some() || if c.phone { round % AREA_EVERY == 0 } else {
                let mut at = AREA_AT.lock().unwrap_or_else(|e| e.into_inner());
                let due = at.is_none_or(|t| t.elapsed() >= AREA_PAUSE);
                if due {
                    *at = Some(Instant::now());
                }
                due
            };
            // (Gamefa, support #692/#798/#672, 2026-12-11: the phone's area is a fixed box in the middle of the picture;
            // read on every round it took the game's settings, the map's cards and whatever stood there for a phone's
            // messages — put in the left third of the TV in the messages' letters — and its "phone up" held the subtitles
            // back. Read only while a phone in the hand is seen (its screen and its own buttons: `phone_whole`); with
            // the phone's reading off (no way to tell) as before.)
            let phone_in_hand = !c.phone_text()
                || ctx.live.phone_active.load(std::sync::atomic::Ordering::Relaxed)
                || PHONE_READ.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| {
                    s.buttons.1 && Instant::now().saturating_duration_since(s.seen) < Duration::from_millis(1500)
                });
            // (on a PC the chat beside the phone has its messages one by one: its area read too put them up a second time, in one
            // block at the top left)
            let chat_up = !c.phone && PHONE_READ.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.shown.is_some());
            let phone_in_hand = phone_in_hand && !chat_up;
            // (Gamefa, F161: on a PC, until the chat's own reading came the phone's area put the whole screen up in one block at the
            // top, then the chat beside the phone: twice. Only when the chat's reading hasn't come for a good while)
            let phone_up = !c.phone && c.phone_text() && PHONE_READ.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| {
                Instant::now().saturating_duration_since(s.seen) < Duration::from_millis(1500)
            });
            let phone_maybe = !c.phone && c.phone_text() && !phone_up && maybe_phone(PHONE_MAYBE.lock().unwrap_or_else(|e| e.into_inner()).as_ref(), Instant::now());
            let phone_in_hand = phone_in_hand
                && (c.phone || !c.phone_text() || PHONE_READ.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| !s.list && s.from.elapsed() > CHAT_LATE));
            // (Gamefa, F162-F164: a message's notice, bottom right, lies in the car card's area too: the same words twice. The
            // notices are read first, and the card's area leaves a notice alone)
            let mut notice_now: Option<String> = None;
            // (F169: the mission's card reaches into the car card's area, which read the piece of it inside: "him at")
            let mut mission_now: Option<String> = None;
            let notices_on = c.areas.iter().find(|a| a.enabled && a.id == "notices").map(|a| a.y);
            let mut areas: Vec<&crate::config::Area> = c.areas.iter().collect();
            areas.sort_by_key(|a| a.id == "car_card");
            for area_cfg in areas.into_iter().filter(|a| a.enabled && kept.as_ref().is_none_or(|k| k.contains(&a.id))) {
                if !other_now && !(area_cfg.centered_only || area_cfg.id == "subtitles") {
                    continue;
                }
                // (GTA VI's help box: read and drawn above, as the bubble is)
                if area_cfg.id == "help" && c.game() == "gta6" {
                    continue;
                }
                // (a document's text down the left lies in the cards' and the phone's areas: only its own translation)
                if doc_up && !(area_cfg.centered_only || area_cfg.id == "subtitles") {
                    continue;
                }
                // (an area whose lines stack up is read up to STACK_H above it too: see bottom_stack)
                let stacks = c.fx(&area_cfg.id).stacks(&area_cfg.id);
                // (when the English counts as gone: lines that stack up come and go quickly; an
                // instruction stays up and is read over every kind of ground, sunlit gravel missing it
                // for a moment now and then: gone after 350 ms at the least, not blinking)
                let clear_ms = clear_ms_for(stacks, clear_after_ms);
                // (Gamefa, owner 2026-12-16, F160: "the phone's messages' translation blinks": on a PC these areas are read twice a
                // second, and one reading that missed a line ended it, the next brought it back: gone after three misses)
                let clear_ms = if c.phone || kept.is_some() || area_cfg.centered_only || area_cfg.id == "subtitles" { clear_ms } else { clear_ms.max(AREA_PAUSE.as_millis() as u64 * 5 / 2) };
                // (read here, from the frame: grown; the host reads the area as it is)
                let own_read = matches!((&frame, &ocr_now), (Some(_), Some(_)));
                let grown;
                let area = if stacks && own_read {
                    // (not while a phone's chat is translated beside it: read up from the subtitles, its own text came
                    // in as a subtitle, garbled — only the area's own height then)
                    let phone_up = ctx.live.phone_active.load(std::sync::atomic::Ordering::Relaxed);
                    grown = crate::config::stack_grown(area_cfg, c.tall_stacks() && !phone_up);
                    &grown
                } else {
                    area_cfg
                };
                let st = states.entry(area.id.clone()).or_default();
                let now = Instant::now();
                // (the host read the area itself, or its OCR reads it here)
                // (the phone's area with no phone in the hand: nothing read there, its line ends as any other's)
                let frame = frame.filter(|_| area.id != "phone" || phone_in_hand);
                if area.id == "phone" && !phone_in_hand {
                    reads.remove("phone");
                }
                let (crop, words, sure) = match (frame, ocr_now) {
                    // (the subtitles with the reader the player chose for the area: the system's by default — PaddleOCR
                    // reads small letters better, but on every frame it's slow, and on a phone hot and short of memory)
                    // (Gamefa, F175/F176: where the system's reader reads them — a PC — it only finds the lines; their words are the
                    // accurate reader's, read once a line: see steady.rs)
                    (Some(frame), Some(ocr)) if stacks && c.game() == "gta6" && !c.phone && !c.reader_paddle(&format!("area:{}", area.id)) && ocr.pages_ready() => {
                        let crop = Crop::from_frame(&frame.rgba, fw, fh, area.x, area.y, area.w, area.h);
                        let mid = (area.x < 0.5).then(|| ((0.5 - area.x.max(0.0)) * fw as f64) as u32);
                        match crop.as_ref().map(|cr| st.steady.check(cr, now)) {
                            Some(crate::steady::Now::Same(words)) => (crop, words, true),
                            _ => {
                                let (crop, words, sure) = read_stacked(ocr, &frame.rgba, fw, fh, area_cfg, area, c.game() != "gta6");
                                match crop.as_ref().and_then(|cr| st.steady.read(ocr.pages(), cr, fh, mid, &words, now)) {
                                    Some(fine) => (crop, fine, true),
                                    None => (crop, words, sure),
                                }
                            }
                        }
                    }
                    (Some(frame), Some(ocr)) if stacks => {
                        let ocr = ocr.reader(c.reader_paddle(&format!("area:{}", area.id)));
                        // (the same picture as at the last reading: its words again, not read anew — a subtitle stays up for
                        // seconds, and the accurate reader takes a tenth of a second or more each time)
                        match same_read(&area.id, &frame.rgba, fw, fh, area) {
                            Some((words, sure)) => {
                                (Crop::from_frame(&frame.rgba, fw, fh, area.x, area.y, area.w, area.h), words, sure)
                            }
                            None => {
                                // (GTA VI's subtitles: their lines found by their light letters on the dark box, and read by the
                                // accurate reader's recognizer alone, without its slower search for text, where it has one)
                                let crop = Crop::from_frame(&frame.rgba, fw, fh, area.x, area.y, area.w, area.h);
                                let rows = crop.as_ref().filter(|_| c.game() == "gta6").map(|cr| ocr::subtitle_rows(cr, fh / 90, fh / 20));
                                // (no line found there: read the usual way, a subtitle over a bright scene missed by the finder
                                // isn't lost)
                                let quick = match (&crop, &rows) {
                                    (Some(cr), Some(r)) if !r.is_empty() => ocr.recognize_rows(cr, r),
                                    _ => None,
                                };
                                let (crop, words, sure) = match quick {
                                    Some(words) => {
                                        (crop, words, true)
                                    }
                                    None => {
                                        read_stacked(ocr, &frame.rgba, fw, fh, area_cfg, area, c.game() != "gta6")
                                    }
                                };
                                keep_read(&area.id, &frame.rgba, fw, fh, area, &words, sure);
                                (crop, words, sure)
                            }
                        }
                    }
                    (Some(frame), Some(ocr)) => {
                        // (each area with the reader the player chose for it: the system's by default, PaddleOCR for GTA
                        // VI's instructions)
                        let ocr = ocr.reader(c.reader_paddle(&format!("area:{}", area.id)));
                        let accurate = ocr.is_accurate();
                        let crop = Crop::from_frame(&frame.rgba, fw, fh, area.x, area.y, area.w, area.h);
                        let (words, sure) = match (accurate.then(|| same_read(&area.id, &frame.rgba, fw, fh, area)).flatten(), &crop) {
                            (Some(again), _) => {
                                again
                            }
                            (None, Some(cr)) => {
                                let mut got = ocr.recognize_checked(cr).unwrap_or((Vec::new(), true));
                                // (the accurate reader's boxes reach past the letters, above and below: as tall as that, the
                                // instruction's translation came out a size bigger than the game's — their letters' own height)
                                if accurate && area.id == "instructions" {
                                    for w in got.0.iter_mut() {
                                        let inner = (w.rect.3 as f64 * 0.7).round() as u32;
                                        w.rect = (w.rect.0, w.rect.1 + (w.rect.3 - inner) / 2, w.rect.2, inner.max(1));
                                    }
                                }
                                if accurate {
                                    keep_read(&area.id, &frame.rgba, fw, fh, area, &got.0, got.1);
                                }
                                got
                            }
                            (None, None) => (Vec::new(), true),
                        };
                        (crop, words, sure)
                    }
                    _ => match reads.remove(&area.id) {
                        Some(r) => (Some(r.crop), r.words, r.sure),
                        None => (None, Vec::new(), true),
                    },
                };
                // (a phone's chat translated beside it: the phone's own text — its last bubble, its white bottom edge — read
                // in the subtitles' area came out as a subtitle, garbled. A subtitle is light letters on the game's dark
                // box, the phone's dark letters on its light screen: only words lighter than what's round them are kept)
                let words = if stacks && ctx.live.phone_active.load(std::sync::atomic::Ordering::Relaxed) {
                    // (and none on the phone's screen itself: its blue bubbles are light letters on dark too)
                    let scr = PHONE_SCREEN.lock().unwrap_or_else(|e| e.into_inner()).map(|(r, _)| r);
                    let (ox, oy) = ((area.x * fw as f64) as u32, (area.y * fh as f64) as u32);
                    let on_screen = |w: &ocr::Word| {
                        let (cx, cy) = (ox + w.rect.0 + w.rect.2 / 2, oy + w.rect.1 + w.rect.3 / 2);
                        scr.is_some_and(|(x, y, sw, sh)| cx >= x && cx <= x + sw && cy >= y && cy <= y + sh)
                    };
                    match &crop {
                        // (told line by line, each line's box with a margin of what's round it: a short bold word's own
                        // box is mostly its letters, and "I", "do", "it" went, the line left in pieces)
                        Some(cr) => {
                            // (rows by where the words are, not by the reader's own lines: ML Kit numbers a whole block
                            // as one, the phone's text and the subtitle under it together)
                            let mid = |w: &ocr::Word| w.rect.1 as f64 + w.rect.3 as f64 / 2.0;
                            let mut order: Vec<usize> = (0..words.len()).collect();
                            order.sort_by(|&a, &b| mid(&words[a]).total_cmp(&mid(&words[b])));
                            let mut rows: Vec<Vec<usize>> = Vec::new();
                            for i in order {
                                let w = &words[i];
                                match rows.last_mut() {
                                    Some(r) if (mid(&words[r[0]]) - mid(w)).abs() < 0.5 * w.rect.3.max(words[r[0]].rect.3) as f64 => r.push(i),
                                    _ => rows.push(vec![i]),
                                }
                            }
                            let mut keep = vec![false; words.len()];
                            for r in rows {
                                let ws: Vec<&ocr::Word> = r.iter().map(|&i| &words[i]).collect();
                                let x0 = ws.iter().map(|w| w.rect.0).min().unwrap_or(0);
                                let y0 = ws.iter().map(|w| w.rect.1).min().unwrap_or(0);
                                let x1 = ws.iter().map(|w| w.rect.0 + w.rect.2).max().unwrap_or(0);
                                let y1 = ws.iter().map(|w| w.rect.1 + w.rect.3).max().unwrap_or(0);
                                let m = (y1 - y0) / 3;
                                if light_on_dark(cr, (x0.saturating_sub(m), y0.saturating_sub(m), x1 - x0 + 2 * m, y1 - y0 + 2 * m)) {
                                    for i in r {
                                        keep[i] = true;
                                    }
                                }
                            }
                            words.into_iter().enumerate().filter(|(i, w)| keep[*i] && !on_screen(w)).map(|(_, w)| w).collect()
                        }
                        None => words,
                    }
                } else {
                    words
                };
                // (GTA VI's instruction in its coloured frame: the frame's edge read as a letter at the line's start or end,
                // "m Cut the power" — no longer the memory's line, sent to the translator: a lone letter there goes)
                let words = if area.id == "instructions" && c.game() == "gta6" {
                    drop_frame_letters(words)
                } else if matches!(area.id.as_str(), "mission_card" | "car_card") && c.game() == "gta6" {
                    drop_icon_letters(words)
                } else {
                    words
                };
                let mut words = words;
                if papers_on && area.id == "subtitles" {
                    // (a file's page over the subtitles' place, and the game's own signs there)
                    if paper_up.is_some_and(|k| k.whole()) {
                        words.clear();
                    }
                    if c.game() == "witcher3" {
                        // (#1563: a long list of answers comes down into the subtitles' place and was read as their end)
                        ocr::keep_yellow(crop.as_ref(), &mut words, false);
                    } else {
                        crate::papers::no_signs(&mut words);
                    }
                }
                let (mut text, mut words) = (ocr::clean(&words), words);
                let read_raw = text.clone();
                // Subtitles are centred in the picture: text off-centre (a menu's "Browse" at the bottom
                // right) is not a subtitle, and a panel at the side of the area (a garage's car stats) is
                // left out of the line instead of pushing it off-centre.
                if area.centered_only && !words.is_empty() {
                    let x0 = area.x.clamp(0.0, 1.0) * fw as f64;
                    let game = c.game();
                    let kept = match game.as_str() {
                        "mw4" => ocr::named_rows(&words, x0, fw as f64),
                        "bf6" => ocr::centered_words(&ocr::without_prompts(&words), x0, fw as f64),
                        _ => ocr::centered_words(&words, x0, fw as f64),
                    };
                    if kept.len() != words.len() || game == "mw4" {
                        words = kept;
                        text = ocr::clean(&words);
                    }
                    // (U6: the name known by its colour, before anything looks at the line)
                    if matches!(game.as_str(), "crimson" | "kcd2") && ocr::tinted_names(&game, crop.as_ref(), &mut words) {
                        text = ocr::clean(&words);
                    }
                    // (Gamefa, F212: the other games' speaker written with no colon, or its colon lost)
                    if c.game() != "gta6" && speaker::colon_after_name(&c.game(), &mut words) {
                        text = ocr::clean(&words);
                    }
                }
                // Lines stacked up from the area's own line 1: only with a line there, and what's joined to it.
                // (always its words in reading order, top line first: the band read above line 1's came after
                // them, and the block's English came out of order — "…Oh! God… Tourist: Eyes on the road")
                let mut lines_now: Vec<String> = Vec::new();
                if let Some(cr) = crop.as_ref().filter(|_| stacks && !words.is_empty()) {
                    // (lines sliding up, line 1's place empty for a moment: what's up stays, for 400 ms at most)
                    let moving = ocr::stack_moving(&words, cr.h as f64);
                    let all = std::mem::take(&mut words);
                    words = ocr::bottom_stack(&all, cr.h as f64);
                    let lifted = if words.is_empty() { ocr::lifted_stack(&all, cr.h as f64) } else { Vec::new() };
                    if words.is_empty() && (moving || !lifted.is_empty()) {
                        // the block a place up: lines sliding up (what's up is what was on screen: it stays,
                        // 400 ms at most), or GTA VI's box keeping an empty line under a new line, which stays
                        // up: new text is read at once, and what's still up after the 400 ms too
                        let shown = |t: &str| {
                            let squash = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
                            let t = squash(t);
                            !t.is_empty() && squash(&st.current).contains(&t)
                        };
                        let recent = st.last_seen.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(400));
                        if !st.current.is_empty() && recent && (lifted.is_empty() || shown(&ocr::clean(&lifted))) {
                            continue;
                        }
                        words = lifted;
                    }
                    // (Gamefa: a speaker's colon the OCR lost put back: see restore_name_colons)
                    if c.game() == "gta6" {
                        // (by the colons really read, not the ones put back; kept ten minutes)
                        let mut read = NAMES_READ.lock().unwrap_or_else(|e| e.into_inner());
                        read.retain(|(_, t)| now.saturating_duration_since(*t) < Duration::from_secs(600));
                        if let Some(n) = ocr::split_name(&ocr::clean(&words)).map(|(n, _)| n.trim_end_matches(':').to_string()).filter(|n| speaker::is_known(n)) {
                            read.retain(|(m, _)| *m != n);
                            read.push((n, now));
                        }
                        words = ocr::restore_name_colons(crop.as_ref(), words, &|n| speaker::is_known(n), !read.is_empty(), &|n| read.iter().any(|(m, _)| m == n));
                    }
                    // (Gamefa, F176: «اریس اریس» over a line, the brand on a man's underwear: with the names on, the block's first line
                    // has one, the speaker's; words above it are the picture's, unless the memory knows them for a line)
                    if c.game() == "gta6" && NAMES_READ.lock().unwrap_or_else(|e| e.into_inner()).len() >= 2 {
                        let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                        words = drop_nameless_top(words, &|l| m.knows(l));
                    }
                    text = ocr::clean(&words);
                    let n = words.iter().map(|w| w.line + 1).max().unwrap_or(0);
                    lines_now = (0..n).map(|l| ocr::clean(&words.iter().filter(|w| w.line == l).cloned().collect::<Vec<_>>())).collect();
                    // (a HUD notice read where the subtitles are — "COLLECTION GONE FISHIN'", "!IOOKER" — in capitals
                    // and no line of the memory's: not a subtitle; it went to the translator as another speaker's line)
                    let hud: Vec<u32> = {
                        let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                        (0..n).filter(|&l| hud_notice(&lines_now[l as usize]) && !m.knows(&lines_now[l as usize])).collect()
                    };
                    if !hud.is_empty() {
                        words.retain(|w| !hud.contains(&w.line));
                        text = ocr::clean(&words);
                        lines_now = (0..n).filter(|l| !hud.contains(l)).map(|l| ocr::clean(&words.iter().filter(|w| w.line == l).cloned().collect::<Vec<_>>())).collect();
                    }
                }
                if area.id == "phone" && c.game() == "gta6" && !words.is_empty() {
                    let n = words.len();
                    words = crate::phone_read::drop_encrypted_note(words);
                    if words.len() != n {
                        text = ocr::clean(&words);
                    }
                }
                if area.bubbles && !words.is_empty() {
                    if let Some((sy, sub)) = sub_band.as_ref() {
                        let top = (sy - area.y.clamp(0.0, 1.0)) * fh as f64;
                        // (F042: the objective under it, "Go to the meet" with its pink word, read as "JIJ.ö JAD": not
                        // the subtitles' words, so while the subtitles show anything, all of their band is left out)
                        let (band, rest): (Vec<ocr::Word>, Vec<ocr::Word>) =
                            words.iter().cloned().partition(|w| w.rect.1 as f64 + w.rect.3 as f64 / 2.0 >= top);
                        if !band.is_empty() && !sub.trim().is_empty() {
                            words = rest;
                            text = ocr::clean(&words);
                        }
                    }
                }
                // (Gamefa PC 0.1.43, picture F020: a car's number plate in the middle of the picture isn't a subtitle)
                if area.centered_only && ocr::looks_like_plate(&text) {
                    text.clear();
                }
                // (Gamefa, F038: the game's button prompts alone, "SCROLL ⓡ BACK ○", are not translated; not in the
                // subtitles, where "HOLD UP!" is said)
                if !area.centered_only && ocr::only_buttons(&text) {
                    text.clear();
                }
                // (Gamefa, F161-F164: one text, one translation. A phone in the hand covers the cards' places: nothing of them is
                // read then. The car card's area leaves the notices to theirs (text no higher than their place, or what they
                // read), and a notice's area leaves a taller card, cut off at its top edge, to the card's)
                if !c.phone && matches!(area.id.as_str(), "mission_card" | "car_card" | "notices") && (phone_up || chat_up) {
                    text.clear();
                }
                // (F233: nor over what may be a phone just raised: nothing new goes up there until its buttons tell)
                if !c.phone && phone_maybe && !area.centered_only && area.id != "subtitles" && (st.current_seq == 0 || st.current_ended) {
                    text.clear();
                }
                if !area.centered_only && ps5_menu_words(&text) {
                    text.clear();
                }
                // (Gamefa, F040: the OCR's nonsense, "0941-4.3 j.i$lg Ülohö go åjLö-o", often our own Persian read back)
                if ocr::garbled(&text) || (area.id == "mission_card" && phone_open) {
                    text.clear();
                }
                // (Gamefa, F043: a phone call's card, "Dunk 00:24" at the bottom right, was read by the car card's, the
                // notices' and the mission card's areas: "Dunk k" in boxes here and there, «دانک؟» on the right. A read
                // with a call's timer is the card: its name is kept for a few seconds, and that name alone is left out too.)
                if !area.centered_only && !area.bubbles && !text.is_empty() {
                    let is_timer = |w: &str| {
                        let t = w.trim_matches(|ch: char| !ch.is_ascii_digit() && ch != ':');
                        let mut p = t.split(':');
                        matches!((p.next(), p.next(), p.next()), (Some(m), Some(sec), None)
                            if !m.is_empty() && m.len() <= 2 && sec.len() == 2 && m.chars().all(|c| c.is_ascii_digit()) && sec.chars().all(|c| c.is_ascii_digit()))
                    };
                    let toks: Vec<&str> = text.split_whitespace().collect();
                    if toks.iter().any(|w| is_timer(w)) {
                        let name: String = toks.iter().filter(|w| !is_timer(w)).copied().collect::<Vec<_>>().join(" ").to_lowercase();
                        call = Some((name, now + Duration::from_secs(8)));
                        text.clear();
                    } else if let Some((name, until)) = call.as_ref() {
                        if now < *until {
                            // (owner 2026-12-04, F109/F111: "the call better as it is, not a name everywhere": «دریکوان!»,
                            // «JJ$.واا!», "Wyman / SJ Cb oubfIJJ PL.) 0 0" in boxes while Dre'Quan / Wyman called. While a
                            // call's card is up, the caller's name anywhere in these areas (letters only: "Dre'Quan!"),
                            // and any short reading (the card's picture and timer misread), is left alone)
                            let norm = |w: &str| w.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
                            let first = norm(name.split_whitespace().next().unwrap_or(""));
                            let named = first.chars().count() >= 3 && toks.iter().any(|w| norm(w) == first);
                            if named || toks.len() <= 3 {
                                let until = if named { now + Duration::from_secs(8) } else { *until };
                                call = Some((name.clone(), until));
                                text.clear();
                            }
                        } else {
                            call = None;
                        }
                    }
                }
                // An area of the game's own box (GTA VI's help): no box around the text, no text here.
                // (only its words: not a shop's name above the box or a sign under it, read along with them)
                // (the game's box this frame, found or remembered: the translation goes right under it)
                let mut help_box = None;
                let anchor = crate::config::box_anchor(area).map(|[ax, ay, aw]| {
                    let (cx0, cy0) = ((area.x.clamp(0.0, 1.0) * fw as f64) as u32, (area.y.clamp(0.0, 1.0) * fh as f64) as u32);
                    (((ax * fw as f64).round() as u32).saturating_sub(cx0), ((ay * fh as f64).round() as u32).saturating_sub(cy0), (aw * fw as f64) as u32)
                });
                if let (true, Some(anchor)) = (area.needs_box && !text.is_empty(), anchor) {
                    // where the box always is: its text by its place and its lines, still from one read
                    // to the next (or with the box's edges seen around it)
                    match ocr::in_anchored_box(&words, anchor) {
                        Some((b, kept)) => {
                            let first = kept.first().map(|w| (w.rect.0, w.rect.1)).unwrap_or_default();
                            let still = st.anchored_at.is_some_and(|(x, y)| x.abs_diff(first.0) <= 3 && y.abs_diff(first.1) <= 3);
                            // the box's own edges, when they show: the translation takes exactly them
                            let edges = crop.as_ref().and_then(|cr| ocr::in_game_box(cr, &kept, None)).map(|(e, _, _)| e).filter(|e| e.0.abs_diff(b.0) <= 12 && e.1.abs_diff(b.1) <= 12);
                            st.anchored_at = Some(first);
                            if still || edges.is_some() {
                                words = kept;
                                text = ocr::clean(&words);
                                // (edges not seen this time: the ones seen for this instruction, if they were:
                                // the same text has the same box; else from its lines)
                                if let Some(e) = edges {
                                    st.game_box = Some((e, now));
                                    st.game_box_text = text.clone();
                                }
                                let same = st.game_box.filter(|_| ocr::similar(&text, &st.game_box_text)).map(|(e, _)| e);
                                help_box = Some(edges.or(same).unwrap_or(b));
                            } else {
                                text.clear();
                            }
                        }
                        None => {
                            st.anchored_at = None;
                            text.clear();
                        }
                    }
                    // (a sign in capitals, or a shop menu's item where the box would be: not sentences)
                    if ocr::mostly_capitals(&text) || !ocr::reads_as_sentences(&text) {
                        text.clear();
                    }
                } else if area.needs_box && !text.is_empty() {
                    let known = st.game_box.filter(|(_, at)| at.elapsed() < GAME_BOX_KEEP).map(|(b, _)| b);
                    match crop.as_ref().and_then(|cr| ocr::in_game_box(cr, &words, known)) {
                        // (its edges not found: only the same instruction going on, or one of two lines or
                        // more; not a word of the scene, or of a menu, where the box was a moment ago)
                        Some((_, kept, false))
                            if !ocr::similar(&ocr::clean(&kept), &st.game_box_text)
                                && kept.iter().map(|w| w.line).collect::<std::collections::HashSet<_>>().len() < 2 =>
                        {
                            text.clear()
                        }
                        Some((b, kept, seen)) => {
                            if seen {
                                st.game_box = Some((b, now));
                                st.game_box_text = ocr::clean(&kept);
                            }
                            help_box = Some(b);
                            if kept.len() != words.len() {
                                words = kept;
                                text = ocr::clean(&words);
                            }
                        }
                        None => text.clear(),
                    }
                    // (a sign or billboard with a frame around it: in capitals, not the game's sentences)
                    if ocr::mostly_capitals(&text) {
                        text.clear();
                    }
                }
                // (told by the words in the game's box alone: the scene's own words are gone from it by here)
                // (Gamefa, owner 2026-12-17, F179: a message's bubble at the bottom right has its translation in a bubble like it: the
                // notices' area over the same place put its words up a second time. What lies over the bubble is the bubble's)
                if matches!(area.id.as_str(), "notices" | "car_card" | "mission_card") && !text.is_empty() {
                    let over = ctx.live.chat_read.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(_, r, b)| {
                        let (ox, oy) = (area.x.clamp(0.0, 1.0) * fw as f64, area.y.clamp(0.0, 1.0) * fh as f64);
                        let inside = |w: &ocr::Word| {
                            let (x, y) = (ox + w.rect.0 as f64 + w.rect.2 as f64 / 2.0, oy + w.rect.1 as f64 + w.rect.3 as f64 / 2.0);
                            x >= r.0 as f64 - 12.0 && x <= (r.0 + r.2) as f64 + 12.0 && y >= r.1 as f64 - 12.0 && y <= (r.1 + r.3) as f64 + 12.0
                        };
                        b.as_ref().is_some_and(|b| same_words(&text, &b.en) || (!words.is_empty() && words.iter().filter(|w| inside(w)).count() * 2 > words.len()))
                    }) || {
                        // (F197: the bubble missed on this frame, seen a moment ago: still the bubble's words)
                        let last = ctx.live.bubble_last.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        let (ox, oy) = (area.x.clamp(0.0, 1.0) * fw as f64, area.y.clamp(0.0, 1.0) * fh as f64);
                        let boxes: Vec<(f64, f64, f64, f64)> = words.iter().map(|w| (ox + w.rect.0 as f64, oy + w.rect.1 as f64, w.rect.2 as f64, w.rect.3 as f64)).collect();
                        last.is_some_and(|(r, en, at)| bubble_lately(now.saturating_duration_since(at), r, &en, &text, &boxes))
                    };
                    if over {
                        text.clear();
                        // (read while the bubble was still sliding in: its words come off now, not when they'd count as gone)
                        if st.current_seq != 0 && !st.current_ended {
                            let _ = present.send(PMsg::Ended { area: area.id.clone(), seq: st.current_seq, at: now });
                            st.current_ended = true;
                        }
                    }
                }
                if let (Some(ny), false) = (notices_on, text.is_empty()) {
                    let top = words.iter().map(|w| w.rect.1).min().unwrap_or(0) as f64 / fh as f64 + area.y.clamp(0.0, 1.0);
                    if area.id == "car_card" && (top >= ny || notice_now.as_ref().is_some_and(|n| same_words(&text, n))) {
                        text.clear();
                    }
                    if area.id == "notices" && top < ny + 0.008 && c.areas.iter().any(|a| a.enabled && a.id == "car_card") {
                        text.clear();
                    }
                }
                // Not English at all (another script, icons, a map read as letters): no text here.
                if !ocr::looks_like_words(&text) {
                    text.clear();
                }
                if area.id == "car_card" && !c.phone && (cut_piece(&text) || mission_now.as_ref().is_some_and(|m| piece_of(&text, m))) {
                    text.clear();
                }
                // (Gamefa, F172: "یه لحظه" over a bus, its advertisement's "Drink in every moment": a framed sign of the street in the
                // card's place. The card itself is its name in capitals and then sentences)
                if area.id == "mission_card" && !mission_card_text(&text) {
                    text.clear();
                }
                if area.id == "mission_card" {
                    // (and as it was, over a reading that missed it)
                    mission_now = Some(text.clone()).filter(|t| !t.is_empty()).or_else(|| Some(st.current.clone()).filter(|t| !t.is_empty()));
                }
                if area.id == "notices" {
                    notice_now = (!text.is_empty()).then(|| text.clone());
                }
                if !read_raw.is_empty() {
                    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    let read: String = read_raw.chars().take(600).collect();
                    let kept: String = text.chars().take(600).collect();
                    ctx.live.last_read.lock().unwrap_or_else(|e| e.into_inner()).insert(area.id.clone(), serde_json::json!({ "read": read, "kept": kept, "sure": sure, "at": at }));
                }
                if !text.is_empty() {
                    let seen_before = st.last_seen;
                    st.last_seen = Some(now);
                    // The line on screen read again; or other text read in its place for as long as it takes
                    // the English to count as gone: it's gone (an instruction replaced by the next, which
                    // isn't translated yet: the old translation went on showing over it).
                    if same_text(&text, &lines_now, &st.current, &st.current_lines) {
                        st.current_seen = Some(now);
                    } else if !stacks && st.current_seq != 0 && !st.current_ended && st.current_seen.is_some_and(|t| now.saturating_duration_since(t) > Duration::from_millis(clear_ms)) {
                        let _ = present.send(PMsg::Ended { area: area.id.clone(), seq: st.current_seq, at: st.current_seen.unwrap_or(now) });
                        st.current_ended = true;
                    }
                    // (the same line, its pale coloured name faded out first or not read this time: the line
                    // on screen goes on, not a new one translated and shown again without its name)
                    if speaker::without_name(&st.candidate).is_some_and(|rest| ocr::similar(rest, &text)) {
                        text = st.candidate.clone();
                        lines_now = st.candidate_lines.clone();
                    }
                    // (the same line with a word or two not read this time — "Boobie: yo!" of "Boobie: 'Ey, yo!", the
                    // OCR missing the faint "'Ey," every other frame — read with no gap since the line: the line on
                    // screen goes on, not translated and shown again each time, flickering)
                    if !same_text(&text, &lines_now, &st.candidate, &st.candidate_lines)
                        && seen_before.is_some_and(|t| now.saturating_duration_since(t) <= Duration::from_millis(500))
                        && words_dropped(&text, &st.candidate)
                    {
                        text = st.candidate.clone();
                        lines_now = st.candidate_lines.clone();
                    }
                    if stacks && st.current_seq != 0 && !st.current_ended && !same_text(&text, &lines_now, &st.current, &st.current_lines) && still_that_line(&lines_now, &st.current_lines) {
                        text = st.current.clone();
                        lines_now = st.current_lines.clone();
                        st.current_seen = Some(now);
                    }
                    let mut is_new = false;
                    if !same_text(&text, &lines_now, &st.candidate, &st.candidate_lines) {
                        // A new line: with the "over the game's text" look its black box goes up now,
                        // before the line has settled or been translated (Read Areas).
                        // (and the lines that stack up, for the translations that ride above them, at once)
                        let fx = c.fx(&area.id);
                        // (an area placed under the game's box keeps that place with this look: no black box)
                        let tell = if c.cover_look() { fx.cover_early && area.placement != "under_text" } else { stacks && c.rides(&area.id) };
                        // (with the black box over the English: only when its translation is at hand, the
                        // memory knowing it, each of its lines: a line the translator takes half a second for
                        // left an empty black box up meanwhile; its English shows until its translation comes)
                        // (in an area with reviewed translations only — the instructions — only a line with a
                        // reviewed one, as read or with its button icons: a line the memory knew from the translator
                        // left an empty black box up, nothing ever coming to fill it)
                        let reviewed_only = c.reviewed_only(&area.id);
                        let iconed = if reviewed_only { crop.as_ref().map(|cr| ocr::text_with_icons(cr, &words).0).unwrap_or_default() } else { String::new() };
                        let at_hand = || {
                            let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                            if reviewed_only {
                                let reviewed = |l: &str| m.get(l, &[], &[]).is_some_and(|(_, src)| src == "reviewed");
                                return reviewed(&text) || (!iconed.is_empty() && reviewed(&iconed)) || speaker::without_name(&text).is_some_and(|r| reviewed(r)) || m.reviewed_like(&text).is_some();
                            }
                            let knows = |l: &str| known_reading(&m, &area.id, l);
                            knows(&text) || crop.as_ref().is_some_and(|cr| {
                                let (_, parts) = block_parts(&knows, &text, stack_parts(cr, &words));
                                parts.len() > 1 && parts.iter().all(|(p, _)| knows(p))
                            })
                        };
                        // (a line the memory doesn't know, while a box is up for the line before: the box stays, over
                        // the new English too, empty until its translation comes — the English showed bare meanwhile.
                        // Not where only reviewed lines go: nothing may ever come to fill it)
                        let box_up = || {
                            if reviewed_only {
                                return false;
                            }
                            // (one lock at a time: the presenter takes the shown lines', then the covers')
                            let covered = ctx.live.covers.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&area.id);
                            covered || ctx.live.shown.lock().unwrap_or_else(|e| e.into_inner()).get(&area.id).is_some_and(|e| e["segments"].as_array().is_some_and(|s| !s.is_empty()))
                        };
                        if tell && !same_text(&text, &lines_now, &st.current, &st.current_lines) && (!c.cover_look() || at_hand() || box_up()) {
                            if let Some((cr, b)) = crop.as_ref().zip(ocr::text_with_icons_block(crop.as_ref(), &words)) {
                                let (cx0, cy0) = ((area.x.clamp(0.0, 1.0) * fw as f64) as u32, (area.y.clamp(0.0, 1.0) * fh as f64) as u32);
                                let to_frame = |(x, y, w, h): (u32, u32, u32, u32)| {
                                    let (fw, fh) = (fw as f64, fh as f64);
                                    [(cx0 + x) as f64 / fw, (cy0 + y) as f64 / fh, w as f64 / fw, h as f64 / fh]
                                };
                                let raw = median_height(&words, fh);
                                let game_box = if fx.cover_min { ocr::box_around(cr, b, ((raw * fh as f64).round() as u32).max(1)).map(to_frame) } else { None };
                                // (at the size its translation will have: the locked one, not this reading's own height — the box
                                // changed size when the translation came)
                                let line_h = sizes.current(&area.id, text_height(&words, fh, 3).filter(|_| sure)).unwrap_or(raw);
                                // (`at`: the line's start, as its translation will have it — the same line's box, for the pages)
                                let v = serde_json::json!({ "seq": 0, "text_box": to_frame(b), "game_box": game_box, "line_h": line_h, "at": unix_ms(now) });
                                set_cover(&*ctx.sink, &ctx.live, &area.id, Some(v));
                            }
                        }
                        st.candidate = text;
                        st.candidate_lines = lines_now.clone();
                        st.candidate_since = Some(now);
                        is_new = true;
                    }
                    // (the English grown since its box went up — a word missed in the first readings, a line come under
                    // it: the box grows with it, never smaller, for as long as the line is up; also once its translation
                    // is up, the box it was sent with)
                    if !is_new && c.cover_look() && c.fx(&area.id).cover_early && area.placement != "under_text" {
                        if let Some(b) = words_box(&words) {
                            let (cx0, cy0) = ((area.x.clamp(0.0, 1.0) * fw as f64) as u32, (area.y.clamp(0.0, 1.0) * fh as f64) as u32);
                            let block = [(cx0 + b.0) as f64 / fw as f64, (cy0 + b.1) as f64 / fh as f64, b.2 as f64 / fw as f64, b.3 as f64 / fh as f64];
                            let up = ctx.live.covers.lock().unwrap_or_else(|e| e.into_inner()).get(&area.id).cloned();
                            let base = up.or_else(|| {
                                // (the line's translation up, its cover down: the box it was sent with)
                                let on = st.current_seq != 0 && !st.current_ended && same_text(&st.candidate, &st.candidate_lines, &st.current, &st.current_lines);
                                let (tb, gb) = st.line_boxes.filter(|_| on)?;
                                let line_h = sizes.current(&area.id, None)?;
                                Some(serde_json::json!({ "seq": st.current_seq, "text_box": tb?, "game_box": gb, "line_h": line_h, "at": unix_ms(st.current_start?) }))
                            });
                            if let Some(v) = base.and_then(|v| cover_grown(&v, block)) {
                                set_cover(&*ctx.sink, &ctx.live, &area.id, Some(v));
                            }
                        }
                    }
                    // A line the translation memory already knows needn't wait to settle: show it on
                    // first sight. Other lines wait `stable_ms` so a half-faded frame isn't translated.
                    // (on any reading of it, not only a clean first one: over bright ground the junk readings
                    // in between kept restarting the wait, and "Drive to the prison" came a second late)
                    let known = (is_new || !same_text(&st.candidate, &st.candidate_lines, &st.current, &st.current_lines))
                        && crop.as_ref().is_some_and(|cr| {
                            let (t, icons, _) = ocr::text_with_icons(cr, &words);
                            let line = if icons.is_empty() || stacks { &st.candidate } else { &t };
                            let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                            // (a speaker name in front is not part of what's remembered)
                            // (or the line expected next, from a poor or partial reading: see Memory::expect_match)
                            let knows = |l: &str| known_reading(&m, &area.id, l);
                            // (stacked lines: each line known, the block new — a line came or went)
                            // (and as read without the icons: a small word the reader took for a button icon —
                            // "Get in 🎮 vehicle" for "Get in a vehicle" — missed the line the memory has)
                            // (a glowing instruction: a reviewed one it's a start or a near reading of)
                            knows(line) || knows(&st.candidate) || (stacks && {
                                let (_, parts) = block_parts(&knows, &st.candidate, stack_parts(cr, &words));
                                parts.len() > 1 && parts.iter().all(|(p, _)| knows(p))
                            }) || (c.reviewed_only(&area.id) && m.reviewed_like(&st.candidate).is_some())
                        });
                    // A reading the app isn't sure of (text still animating in: GTA VI's instructions
                    // fade in with a glow) waits three times as long: by then the real text has
                    // replaced it, or it really is what's on screen.
                    let wait = if sure { stable_ms } else { stable_ms * 3 };
                    // (an instruction on screen is replaced by a reading that holds for a quarter of a second
                    // at least, unless the memory knows it: a junk reading over bright ground — "Drive tofthe
                    // pr.iSoi7" — replaced "Drive to the prison" for a moment)
                    let wait = if !stacks && !st.current.is_empty() { wait.max(250) } else { wait };
                    let settled = !is_new && st.candidate_since.is_some_and(|s| now - s >= Duration::from_millis(wait));
                    // The same line, sent without colours, now shows them: sent again with them (the same
                    // line on screen, not a new one: its start and the lines log stay as they are).
                    let recolor = st.colors_until.is_some_and(|t| now < t)
                        && !st.current.is_empty()
                        && same_text(&st.candidate, &st.candidate_lines, &st.current, &st.current_lines)
                        && crop.as_ref().is_some_and(|cr| !ocr::colored_phrases(cr, &words).is_empty());
                    if st.colors_until.is_some_and(|t| now >= t) {
                        st.colors_until = None;
                    }
                    // (a reading of the line on screen the OCR got wrong — "en, Get in a vehicle", "Get ima
                    // vehicle:" — that the memory takes for the same line, the same translation: the same line,
                    // not sent again, its box moving each time)
                    if !stacks && !recolor && !st.current.is_empty() && (known || settled) && !same_text(&st.candidate, &st.candidate_lines, &st.current, &st.current_lines) {
                        let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                        let ar = |l: &str| m.get(l, &[], &[]).map(|(segs, _)| segs.iter().map(|s| s.0.as_str()).collect::<String>().trim().to_string());
                        // (or a misreading the memory takes for another line, near the line up too: "Get ih vehicle"
                        // with "Get in a vehicle" up is a letter from "Get in vehicle", two from the line up — "اركب
                        // المركبة" for a moment over "اركب مركبة". Another line needs a clean reading of it to replace
                        // the line up; a misreading within two letters more of the line up stays on it. And once the
                        // line up hasn't been read for a while, the next goes up whatever its reading.)
                        let norm = |l: &str| l.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
                        let closer_to_up = !st.current_ended
                            && m.line_of(&st.candidate).is_some_and(|other| {
                                let (c, o) = (norm(&st.candidate), norm(&other));
                                c != o && edit_distance(&c, &norm(&st.current)) <= edit_distance(&c, &o) + 2
                            });
                        if closer_to_up || ar(&st.candidate).is_some_and(|a| Some(a) == ar(&st.current)) {
                            drop(m);
                            st.candidate = st.current.clone();
                            st.candidate_lines = st.current_lines.clone();
                            st.current_seen = Some(now);
                        }
                    }
                    // (only reviewed translations here: a reading matching no reviewed line — "Getin a vehigle",
                    // "Drive to the" — went to the translator, "أدخل في فيهيغل", "قُدْ إلى"; it isn't translated,
                    // what's up stays until its English counts as gone)
                    // (and as read with its button icons: "Hold L2 to interact with Andrew" read plain is not the
                    // reviewed "Hold ⟦1⟧ to interact with Andrew"; no instruction with a button was translated)
                    let reviewed_only = c.reviewed_only(&area.id);
                    let allowed = !reviewed_only || {
                        let iconed = crop.as_ref().map(|cr| ocr::text_with_icons(cr, &words).0).unwrap_or_default();
                        let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                        let reviewed = |l: &str| m.get(l, &[], &[]).is_some_and(|(_, src)| src == "reviewed");
                        reviewed(&st.candidate) || (!iconed.is_empty() && reviewed(&iconed)) || speaker::without_name(&st.candidate).is_some_and(|r| reviewed(r)) || m.reviewed_like(&st.candidate).is_some()
                    };
                    // (a line not let through with its black box up — it went up for a reading that was: no empty box stays)
                    if !allowed && is_new && c.cover_look() {
                        set_cover(&*ctx.sink, &ctx.live, &area.id, None);
                    }
                    // GTA VI's settings' sample line, up while the player picks another subtitle size: the same
                    // text, another size — sent again, its new size and box (the same text was never sent again,
                    // and the translation stayed at the size the line first had)
                    let resized = !recolor
                        && settings_sample(&st.current)
                        && same_text(&st.candidate, &st.candidate_lines, &st.current, &st.current_lines)
                        && st.line_boxes.and_then(|b| b.0).is_some_and(|tb| {
                            let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
                            hs.sort_unstable();
                            let now_h = hs.get(hs.len() / 2).map_or(0.0, |&h| h as f64 / fh as f64);
                            now_h > 0.0 && (now_h / tb[3] - 1.0).abs() > SIZE_DRIFT
                        });
                    if allowed && (((known || settled) && !same_text(&st.candidate, &st.candidate_lines, &st.current, &st.current_lines)) || recolor || resized) {
                        // Stable new text: translate it once. Colours are measured now (and again for a
                        // moment if there were none: see `colors_until`).
                        let prev_lines = std::mem::take(&mut st.current_lines);
                        st.current = st.candidate.clone();
                        st.current_seen = Some(now);
                        st.current_ended = false;
                        st.current_lines = st.candidate_lines.clone();
                        let mut phrases = crop.as_ref().map(|cr| ocr::colored_phrases(cr, &words)).unwrap_or_default();
                        // (a line's colours as seen the last time it was up: GTA VI fades its instructions in
                        // white, their pink word coming a moment later, and the line went up white, then pink)
                        {
                            // (by the line the memory takes it for: a misreading of it finds its colours too)
                            let key: String = ctx.memory.lock().unwrap_or_else(|e| e.into_inner()).line_of(&st.current).unwrap_or_else(|| st.current.clone()).to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
                            let mut seen = LINE_COLORS.lock().unwrap_or_else(|e| e.into_inner());
                            if !phrases.is_empty() {
                                if seen.len() > 2000 {
                                    seen.clear();
                                }
                                seen.insert(key, phrases.clone());
                                AREA_COLORS.lock().unwrap_or_else(|e| e.into_inner()).insert(area.id.clone(), phrases.iter().map(|p| p.1.clone()).collect());
                            } else if let Some(p) = seen.get(&key) {
                                phrases = p.clone();
                            }
                        }
                        st.colors_until = if phrases.is_empty() && !recolor { Some(now + Duration::from_millis(2000)) } else { None };
                        // (a line never seen in colour yet, its reviewed translation marking the highlighted words —
                        // from the game's own highlight tags: those words in the colours this area's were last
                        // seen in, else GTA VI's pink, from its first frame; its own colours, when they show, follow.
                        // Only where the translation is the reviewed one: the colours carry no English words)
                        if phrases.is_empty() && c.reviewed_only(&area.id) {
                            let colors = AREA_COLORS.lock().unwrap_or_else(|e| e.into_inner()).get(&area.id).cloned().unwrap_or_else(|| vec![GTA6_HIGHLIGHT.to_string()]);
                            phrases = (0..4).map(|i| (String::new(), colors.get(i).or(colors.last()).cloned().unwrap_or_default())).collect();
                        }
                        // Controller button icons inside the text ("Press ✕ to ...") come along as placeholders.
                        let (en_icons, icons_found, block) =
                            crop.as_ref().map(|cr| ocr::text_with_icons(cr, &words)).unwrap_or((String::new(), Vec::new(), None));
                        // (stacked subtitle lines have no button icons: one "found" beside them, a dark mark
                        // or the start of a pale name, made the lines one instruction, translated whole)
                        // (and none when the line as read without them is one the memory has: the "icon" was a word)
                        // (where only reviewed lines go, only a reviewed one as read plain: the translator's
                        // "Hold L2 to …" took the place of the reviewed "Hold ⟦1⟧ to …")
                        let plain_known = !icons_found.is_empty() && {
                            let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                            let has = |l: &str| if reviewed_only { m.get(l, &[], &[]).is_some_and(|(_, src)| src == "reviewed") } else { m.knows(l) };
                            has(&st.current) || speaker::without_name(&st.current).is_some_and(|r| has(r))
                        };
                        let named_game = matches!(c.game().as_str(), "mw4" | "bf6" | "crimson" | "kcd2");
                        let (en, icons) = if icons_found.is_empty() || stacks || plain_known || named_game { (st.current.clone(), Vec::new()) } else { (en_icons, icons_found) };
                        // stacked subtitle lines (not with button icons: those are instructions)
                        let parts = match &crop {
                            // (subtitles only: an instructions box's sentences read as one text)
                            Some(_) if area.centered_only && matches!(c.game().as_str(), "mw4" | "bf6" | "crimson" | "kcd2") => ocr::named_parts(&words),
                            Some(cr) if icons.is_empty() && area.centered_only => stack_parts(cr, &words),
                            // (F040: a bubble of nonsense is left out, not shown as English)
                            Some(_) if area.bubbles => ocr::bubbles(&words).into_iter().filter(|(t, _)| !ocr::garbled(t)).collect(),
                            _ => Vec::new(),
                        };
                        // (the whole block before its parts, parts joined, a junk last part left out: see block_parts;
                        // and what's looked up for a poor reading: the line expected next, a glowing instruction's
                        // reviewed line)
                        let (en, parts, look) = {
                            let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
                            let knows = |l: &str| known_reading(&m, &area.id, l);
                            let (en, parts) = if parts.len() > 1 { block_parts(&knows, &en, parts) } else { (en, parts) };
                            let look_for = |l: &str| {
                                if m.knows(l) || speaker::without_name(l).is_some_and(|r| m.knows(r)) || m.knows(&speaker::sentence_of(l)) {
                                    return String::new();
                                }
                                if reviewed_only {
                                    if let Some(k) = m.reviewed_like(l) {
                                        return k;
                                    }
                                }
                                expected_line(&m, &area.id, l).unwrap_or_default()
                            };
                            let look: Vec<String> = if parts.len() > 1 { parts.iter().map(|(p, _)| look_for(p)).collect() } else { vec![look_for(&en)] };
                            (en, parts, look)
                        };
                        // the block in frame fractions (the crop starts at the area's top-left)
                        let (cx0, cy0) = ((area.x.clamp(0.0, 1.0) * fw as f64) as u32, (area.y.clamp(0.0, 1.0) * fh as f64) as u32);
                        let to_frame = |(x, y, w, h): (u32, u32, u32, u32)| {
                            let (fw, fh) = (fw as f64, fh as f64);
                            [(cx0 + x) as f64 / fw, (cy0 + y) as f64 / fh, w as f64 / fw, h as f64 / fh]
                        };
                        let text_box = block.map(to_frame);
                        // the game's own box (only placed below it: "under_text")
                        let game_box = match (&crop, block) {
                            (Some(cr), Some(b)) if area.placement == "under_text" || (c.cover_look() && c.fx(&area.id).cover_min) => {
                                let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
                                hs.sort_unstable();
                                ocr::box_around(cr, b, hs.get(hs.len() / 2).copied().unwrap_or(20)).map(to_frame)
                            }
                            _ => None,
                        };
                        // (an area of the game's own box: the box it was read in, also when its edges
                        // weren't found this time but where it was found last)
                        let game_box = if area.needs_box { help_box.map(to_frame).or(game_box) } else { game_box };
                        seq_counter += 1;
                        latest.lock().unwrap_or_else(|e| e.into_inner()).insert(area.id.clone(), seq_counter);
                        // the previous English line ended when this one appeared
                        let en_start = if recolor { st.current_start.unwrap_or(now) } else { st.candidate_since.unwrap_or(now) };
                        // (stacked lines: the block up isn't over, a line joined or left it; the new block's
                        // translation replaces it as soon as it's ready, not a blank meanwhile)
                        // (lines all new, none of the ones up still there: those end now, not stay until
                        // the new ones' translation comes)
                        let goes_on = stacks && st.candidate_lines.iter().any(|l| prev_lines.iter().any(|p| ocr::similar(l, p)));
                        if st.current_seq != 0 && !goes_on {
                            let _ = present.send(PMsg::Ended { area: area.id.clone(), seq: st.current_seq, at: if recolor { now } else { en_start } });
                        }
                        st.current_seq = seq_counter;
                        // the English letters' height -> the Arabic is sized to match: measured on full lines only (see
                        // text_height), not on two speakers' lines or a block of more than two, nor a reading not sure
                        let raw = median_height(&words, fh);
                        let one_block = parts.len() < 2 && (!stacks || st.current_lines.len() <= 2);
                        let measured = if sure && one_block { text_height(&words, fh, 3) } else { None };
                        // same size for every line of this area (the game's settings' sample line: its new size at once)
                        let line_h = if settings_sample(&en) {
                            sizes.set(&area.id, text_height(&words, fh, 1).unwrap_or(raw))
                        } else {
                            sizes.size_read(&area.id, measured, raw)
                        };
                        st.current_start = Some(en_start);
                        // (the text seen there now has its seq: its translation takes its black box down)
                        {
                            let mut covers = ctx.live.covers.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(v) = covers.get_mut(&area.id).filter(|v| v["seq"].as_u64() == Some(0)) {
                                v["seq"] = seq_counter.into();
                            }
                        }
                        // (the same line sent again, its colours seen: its boxes as first sent)
                        let (text_box, game_box) = match (recolor, st.line_boxes) {
                            (true, Some(b)) => b,
                            _ => (text_box, game_box),
                        };
                        st.line_boxes = Some((text_box, game_box));
                        send_line(ctx, &c, present, jobs, Job { area: area.id.clone(), seq: seq_counter, en, phrases, icons, line_h, en_start, text_box, game_box, parts, look, recolor: false });
                    }
                } else if !st.current.is_empty()
                    && st.last_seen.is_some_and(|s| now - s > Duration::from_millis(clear_ms))
                {
                    // The English is gone (not just an OCR blink). It really ended when last seen; the
                    // presenter keeps the Arabic up for as long as the English was on screen.
                    if let Some(last) = st.last_seen {
                        let _ = present.send(PMsg::Ended { area: area.id.clone(), seq: st.current_seq, at: last });
                    }
                    st.current_start = None;
                    st.current.clear();
                    st.current_lines.clear();
                    st.candidate.clear();
                    st.candidate_lines.clear();
                    st.candidate_since = None;
                    st.current_seq = 0;
                    set_cover(&*ctx.sink, &ctx.live, &area.id, None);
                } else if st.current.is_empty()
                    && !st.candidate.is_empty()
                    && st.last_seen.is_some_and(|s| now - s > Duration::from_millis(clear_ms))
                {
                    // Text that came and went before it was ever translated: forget it, or its old start
                    // time would be reused when similar text shows up minutes later.
                    st.candidate.clear();
                    st.candidate_lines.clear();
                    st.candidate_since = None;
                    set_cover(&*ctx.sink, &ctx.live, &area.id, None);
                }
            }
        }
        let spent = t0.elapsed();
        perf_note(PerfKind::Read, spent.as_secs_f64() * 1000.0);
        done!(Duration::from_millis(interval_ms.max(MIN_INTERVAL_MS)).saturating_sub(spent));
    }
}

/// The reviewed translations the phone's contact rows were given, by contact: their message as read, its
/// translation (a row keeps it while its message reads much the same).
static PHONE_ROW_AR: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);

/// The phone screen's corners as last found (in the frame, and in the frame its pieces are in), and when.
static PHONE_QUAD: Mutex<Option<([(f64, f64); 4], [(f64, f64); 4], Instant)>> = Mutex::new(None);

/// The phone screen's place as last read, and when (phone::steady_screen).
/// When a chat's header was last read on the phone (a chat's overlay only: see the phone block).
static PHONE_CHAT_AT: Mutex<Option<Instant>> = Mutex::new(None);
static PHONE_SCREEN: Mutex<Option<((u32, u32, u32, u32), Instant)>> = Mutex::new(None);

/// The phone's buttons at the bottom right ("SELECT", "BACK"), each with its word: the layout's words for
/// them, else the memory's, else the translator's (asked once).
fn phone_button_words(ctx: &Context, f: &FrameData, read_btns: &[((u32, u32, u32, u32), String)], menu_asked: &mut std::collections::HashSet<String>, seq_counter: &mut u64, jobs: &mpsc::Sender<Job>, now: Instant) -> Vec<serde_json::Value> {
    let (w, h) = (f.w as f64, f.h as f64);
    let frac = |r: (u32, u32, u32, u32)| [r.0 as f64 / w, r.1 as f64 / h, r.2 as f64 / w, r.3 as f64 / h];
    let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
    let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
    let mut btns = Vec::new();
    for (r, en) in read_btns {
        let title: String = en.split(' ').map(|w| { let mut c = w.chars(); c.next().map(|f| f.to_string() + &c.as_str().to_lowercase()).unwrap_or_default() }).collect::<Vec<_>>().join(" ");
        let ar = screens::button_word(&title)
            .map(str::to_string)
            .or_else(|| m.get(&title, &[], &[]).map(|(segs, _)| segs.iter().map(|s| s.0.as_str()).collect::<String>().trim().to_string()))
            .or_else(|| cache.map.get(&title).cloned());
        match ar {
            // (a button's word plain: "تراجع!" is "تراجع")
            Some(ar) => {
                // (its icon after it, as the game's: "SEND ✕")
                let icon = crate::phone::button_icon(&f.rgba, f.w, f.h, *r).and_then(|ic| crate::phone::part_png(&f.rgba, f.w, f.h, ic, (0, 0, ic.2, ic.3), 40).map(|png| (ic, png)));
                btns.push(serde_json::json!({
                    "rect": frac(*r), "en": en, "ar": ar.trim_end_matches(['!', '.', '!']).trim(),
                    "icon": icon.as_ref().map(|(_, png)| {
                        use base64::Engine as _;
                        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
                    }),
                    "icon_rect": icon.map(|(ic, _)| frac(ic)),
                }))
            }
            None => {
                if menu_asked.insert(title.clone()) {
                    *seq_counter += 1;
                    let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: *seq_counter, en: title, phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: now, text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
                }
            }
        }
    }
    btns
}

/// The offline translator for the phone's messages, kept from one reading to the next (it holds a model).
static PHONE_TR: Mutex<Option<Translator>> = Mutex::new(None);

/// The phone's screen as read (phone_read.rs's `page`: its title and its pieces), for the overlay
/// ({"title", "items": [{"k", "from", "color", "en", "text"}]}): each message translated as a line of the
/// game's is — the memory first, then the translator in use. A message cut off at the screen's top or bottom
/// after a scroll — a piece of one the memory has whole — is shown as the whole message's translation (the
/// piece alone isn't in it, and each scroll showed another piece: another translation asked each time).
fn phone_page(c: &Config, memory: &Arc<Mutex<memory::Memory>>, model_dir: PathBuf, title: String, items: Vec<crate::phone_read::Item>) -> anyhow::Result<serde_json::Value> {
    // (the message bubbles only — the contact's and the player's: no chat title, no cards or labels; what's
    // drawn is the bubbles alone)
    let items: Vec<_> = items.into_iter().filter(|it| matches!(it.k, "msg" | "me" | "choice" | "note" | "link" | "card" | "photo" | "photo_in" | "photo_me" | "card_alone" | "contact" | "contact_alone")).collect();
    let _ = &title;
    let title = String::new();
    let translate = |tr: &mut Translator, en: &str| {
        let whole = {
            let m = memory.lock().unwrap_or_else(|e| e.into_inner());
            (m.lang() == c.target_lang && !m.knows(en)).then(|| m.containing(en)).flatten()
        };
        match whole {
            Some((_, ar, _)) => Ok(ar),
            None => translate_spoken(&mut Via { tr: Some(tr), wanted: &always, hits: Vec::new(), recolor: false }, c, memory, en, &[], &[], &|_| {}).0.map(|segs| segs.iter().map(|s| s.0.as_str()).collect::<String>()),
        }
    };
    // (a card is a place's or a contact's name, as the game writes it — but a map pin's own words are words: "Map Pin
    // Unavailable", "Map Pin Expired", its "Locating…" while it loads)
    let pin_words = |en: &str| en.starts_with("Map Pin") || en.trim_end_matches(['.', '…']).eq_ignore_ascii_case("locating");
    // (a sentence with an emoji in its middle — "thnx hon 😘 my rum is behind…": each part translated on its own, the
    // emoji back between them where it was. Translated whole, the translator dropped it, and it went to the end)
    let is_emoji = |c: char| matches!(c as u32, 0x1F300..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F);
    let translate = |tr: &mut Translator, en: &str| -> anyhow::Result<String> {
        let parts: Vec<String> = {
            let mut out = vec![String::new()];
            for c in en.chars() {
                let e = is_emoji(c);
                let last_e = out.last().unwrap().chars().last().is_some_and(is_emoji);
                if !out.last().unwrap().is_empty() && e != last_e {
                    out.push(String::new());
                }
                out.last_mut().unwrap().push(c);
            }
            out
        };
        let words = |p: &str| p.chars().any(char::is_alphabetic);
        if parts.iter().filter(|p| words(p)).count() < 2 {
            return translate(tr, en);
        }
        let mut done = Vec::new();
        for p in parts {
            done.push(if words(&p) { translate(tr, p.trim())? } else { p.trim().to_string() });
        }
        Ok(done.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" "))
    };
    // (Gamefa: the notes and the pins' words the app has in the language are not asked for)
    let has = |it: &crate::phone_read::Item| match it.k {
        "note" => crate::phone_read::notice(&it.en).is_some_and(|p| known_notice(&c.target_lang, &it.en, p.as_deref()).is_some()),
        "card" | "card_alone" => known_card(&c.target_lang, &it.en).is_some(),
        _ => false,
    };
    let needs = |it: &crate::phone_read::Item| !has(it) && (!it.k.starts_with("card") || pin_words(&it.en)) && !it.k.starts_with("contact") && !it.en.starts_with('@') && it.en.chars().any(char::is_alphabetic);
    // (a map pin's words asked as a sentence: "Map Pin Unavailable" came back from the offline translator as just
    // "unavailable", and "The map pin is unavailable." whole)
    let asked = |en: &str| -> String {
        match en.strip_prefix("Map Pin ").map(str::trim) {
            Some(w) if w.eq_ignore_ascii_case("expired") => "The map pin has expired.".into(),
            Some(w) if !w.is_empty() => format!("The map pin is {}.", w.to_lowercase()),
            _ => en.to_string(),
        }
    };
    let mut got: Vec<Option<anyhow::Result<String>>> = if c.engine == "local" {
        // (the offline translator: one, kept — it holds a model — a message after another)
        let mut guard = PHONE_TR.lock().unwrap_or_else(|e| e.into_inner());
        let tr = guard.get_or_insert_with(|| Translator::new(model_dir));
        items.iter().map(|it| needs(it).then(|| translate(tr, &asked(&it.en)))).collect()
    } else {
        // (a translator on the internet — DeepL, Claude: all the messages asked at once, the screen's translation
        // there in the time of its slowest one, not of them all)
        std::thread::scope(|s| {
            let asked: Vec<_> = items
                .iter()
                .map(|it| {
                    needs(it).then(|| {
                        let dir = model_dir.clone();
                        s.spawn(move || translate(&mut Translator::new(dir), &asked(&it.en)))
                    })
                })
                .collect();
            asked.into_iter().map(|h| h.map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("the translator stopped"))))).collect()
        })
    };
    let mut failed = None;
    let mut out = Vec::new();
    for (it, got) in items.iter().zip(got.drain(..)) {
        let mut not_done = None;
        let text = match got {
            Some(Ok(t)) => t,
            // (not translated — refused, came back in English: its English, in its place, and said so: the next
            // reading of the same screen replaces it — the offline translator still loading its model failed a
            // message once, and it stayed in English as long as the screen didn't change)
            Some(Err(e)) => {
                not_done = Some(format!("{e:#}"));
                failed.get_or_insert(e);
                it.en.clone()
            }
            // (a place's or a contact's name: as the game writes it — the map says the same — unless reviewed)
            None if it.k == "card" => memory.lock().unwrap_or_else(|e| e.into_inner()).get(&it.en, &[], &[]).filter(|(_, src)| src == "reviewed").map(|(segs, _)| segs.iter().map(|s| s.0.as_str()).collect::<String>()).unwrap_or_else(|| it.en.clone()),
            None => it.en.clone(),
        };
        let from = if it.from.is_empty() { String::new() } else { speaker::name_in(&c.target_lang, &it.from, None) };
        // (a known notice: its words as the app has them, the person in it written as the speakers are; a map pin's
        // own words, the same)
        let text = match (it.k, crate::phone_read::notice(&it.en)) {
            ("note", Some(person)) => known_notice(&c.target_lang, &it.en, person.as_deref()).unwrap_or(text),
            ("card" | "card_alone", _) => known_card(&c.target_lang, &it.en).unwrap_or(text),
            // (a contact's card: its name written as the speakers' are)
            ("contact" | "contact_alone", _) => known_contact(&c.target_lang, &it.en).unwrap_or_else(|| speaker::name_in(&c.target_lang, &it.en, None)),
            _ => text,
        };
        // (the emojis the sentence had: kept, after it if the translation lost them)
        let text = with_emojis_of(&it.en, text);
        let from = known_contact(&c.target_lang, &it.from).unwrap_or(from);
        // (a map pin's sentence back as a label: no full stop)
        let text = if it.k.starts_with("card") { text.trim().trim_end_matches(['.', '\u{6d4}', '\u{3002}']).to_string() } else { text };
        out.push(serde_json::json!({ "k": it.k, "from": from, "color": it.color, "en": it.en, "text": text.trim(), "failed": not_done.is_some(), "error": not_done, "emojis": it.emojis.iter().map(|(img, ch)| serde_json::json!({ "img": img, "ch": ch })).collect::<Vec<_>>(), "y": (it.top * 10000.0).round() / 10000.0, "x": (it.left * 10000.0).round() / 10000.0 }));
    }
    // (nothing translated at all: why, said — the language not downloaded, no key)
    if let Some(e) = failed.filter(|_| out.iter().all(|o| o["k"] == "card" || o["text"] == o["en"])) {
        return Err(e);
    }
    // (a group's chat is its people's names: each written as the speakers' are — "Moses Watkins, Jason, L…")
    let title = title
        .split(',')
        .map(|n| n.trim())
        .filter(|n| !n.is_empty())
        .map(|n| match n.strip_suffix('…') {
            Some(cut) => format!("{}…", speaker::name_in(&c.target_lang, cut, None)),
            None => speaker::name_in(&c.target_lang, n, None),
        })
        .collect::<Vec<_>>()
        .join(if langs::get(&c.target_lang).rtl { "، " } else { ", " });
    Ok(serde_json::json!({ "title": title, "items": out }))
}

/// A chat notice's words in a language the app has them in (Arabic): "Messages encrypted", "New message",
/// "<name> started a group chat" with the name written as the speakers' are. Else None: the translator's.
fn known_notice(lang: &str, en: &str, person: Option<&str>) -> Option<String> {
    // (Gamefa, owner 2026-12-16: they were only in Arabic; in Persian they waited for the translator, in English meanwhile)
    if lang == "fa" {
        let low = en.to_lowercase();
        if let Some(name) = person {
            let n = speaker::name_in(lang, name, None);
            return Some(if low.contains("was added") {
                format!("{n} به گروه اضافه شد")
            } else if low.contains(" left the group") {
                format!("{n} از گروه بیرون رفت")
            } else {
                format!("{n} یک گفتگوی گروهی ساخت")
            });
        }
        return Some(if low.contains("added to the group") {
            "شما به گروه اضافه شدید"
        } else if crate::phone_read::encrypted_note(en) {
            "پیام‌ها رمزگذاری شده‌اند"
        } else if low.contains("new messages") {
            "پیام‌های جدید"
        } else if low.contains("new message") {
            "پیام جدید"
        } else {
            return None;
        }.to_string());
    }
    if lang != "ar" {
        return None;
    }
    if let Some(name) = person {
        let n = known_contact(lang, name).unwrap_or_else(|| speaker::name_in(lang, name, None));
        let low = en.to_lowercase();
        return Some(if low.contains("was added") {
            format!("تمت إضافة {n} إلى المجموعة")
        } else if low.contains(" left the group") {
            format!("غادر {n} المجموعة")
        } else {
            format!("بدأ {n} محادثة جماعية")
        });
    }
    if en.to_lowercase().contains("added to the group") {
        return Some("تمت إضافتك إلى المحادثة الجماعية".into());
    }
    let low = en.trim().trim_end_matches('.').to_lowercase();
    Some(match low.trim_start_matches(|c: char| !c.is_alphabetic()) {
        "messages encrypted" | "message encrypted" => "الرسائل مشفّرة",
        "new message" => "رسالة جديدة",
        "new messages" => "رسائل جديدة",
        _ => return None,
    }.to_string())
}

/// A map pin's own words in a language the app has them in (Arabic): "Map Pin Expired", "Map Pin Unavailable",
/// "Locating…". Else None: the translator's.
fn known_card(lang: &str, en: &str) -> Option<String> {
    if lang == "fa" {
        let low = en.trim().trim_end_matches(['.', '…']).to_lowercase();
        return Some(match low.as_str() {
            "map pin expired" => "سنجاق نقشه منقضی شده",
            "map pin unavailable" => "سنجاق نقشه در دسترس نیست",
            "locating" => "در حال پیدا کردن مکان…",
            _ => return None,
        }.to_string());
    }
    if lang != "ar" {
        return None;
    }
    let low = en.trim().trim_end_matches(['.', '…']).to_lowercase();
    Some(match low.as_str() {
        "map pin expired" => "دبوس الخريطة منتهي",
        "map pin unavailable" => "دبوس الخريطة غير متوفر",
        "locating" => "جارٍ تحديد الموقع…",
        _ => return None,
    }.to_string())
}

/// A contact whose name is words, not a person's ("Automated Machine"): translated, not written out letter by letter.
fn known_contact(lang: &str, name: &str) -> Option<String> {
    if lang != "ar" {
        return None;
    }
    Some(match name.trim().to_lowercase().as_str() {
        "automated machine" => "الآلة المؤتمتة",
        _ => return None,
    }.to_string())
}

/// The emojis in an English sentence (the phone's: put in its place by the reader), kept in its translation — any the
/// translator dropped go after it.
fn with_emojis_of(en: &str, text: String) -> String {
    let is_emoji = |c: char| matches!(c as u32, 0x1F300..=0x1FAFF | 0x2600..=0x27BF);
    let mut out = text;
    for c in en.chars().filter(|c| is_emoji(*c)) {
        if !out.contains(c) {
            out = format!("{} {}", out.trim_end(), c);
        }
    }
    out
}

/// The phone being read whole (phone_read.rs).
struct PhoneRead {
    watch: crate::phone_read::Watch,
    /// where the second phone was put (the phone's box then, fractions of the picture), and the screen's colour
    at: [f64; 4],
    bg: String,
    /// when the phone's own buttons were last seen, and the phone
    buttons_at: Instant,
    seen: Instant,
    /// when it was first up
    from: Instant,
    /// the first frame it was missed in, since it was last seen, and how many were missed
    missed: Option<(Instant, u32)>,
    /// when the buttons were last read (a few times a second), and whether they're a phone's (what tells a
    /// phone: their words aren't put beside them here — "تراجع" by "BACK" was in the way, and no help)
    buttons: (Instant, bool),
    /// the last reading, translated, and the one awaited
    shown: Option<serde_json::Value>,
    rx: Option<mpsc::Receiver<anyhow::Result<serde_json::Value>>>,
    /// when what's shown went up, and a different reading that came sooner than SHOWN_FOR after it (shown then)
    shown_at: Option<Instant>,
    pending: Option<serde_json::Value>,
    /// the chat list is up, not a chat (its buttons: "SELECT" with "BACK"; a chat's are "SCROLL", "SEND",
    /// "BACK"): no bubbles for it
    list: bool,
    /// put away since: up again only with its buttons read anew
    down: bool,
}

/// What's shown of the phone stays at least this long before a different reading replaces it: the bubbles
/// changed with each reading of a phone held up, a moment apart, and were hard to read.
const SHOWN_FOR: Duration = Duration::from_secs(2);
/// The phone missed for less than this, its buttons for less than that, stays up (see `phone_whole`).
const PHONE_HELD: Duration = Duration::from_millis(1200);
/// On a PC the phone's area is read as one block only when the chat's own reading hasn't come for this long.
const CHAT_LATE: Duration = Duration::from_secs(8);
const PHONE_BUTTONS_HELD: Duration = Duration::from_secs(6);
static PHONE_READ: Mutex<Option<PhoneRead>> = Mutex::new(None);
/// Gamefa, F233 (owner 2026-12-24, film F217: over a phone just raised a dark box, «نیکول به گروه چت اضافه شد.», then the chat
/// beside it five seconds late): what looks like a phone, its buttons not read yet.
struct PhoneMaybe {
    from: Instant,
    seen: Instant,
    /// (is it still: told from its first frame on, not from when its buttons were read)
    watch: crate::phone_read::Watch,
}
static PHONE_MAYBE: Mutex<Option<PhoneMaybe>> = Mutex::new(None);
/// Its buttons are looked for more often this long, and the cards' places leave their first words: they may be the phone's.
const MAYBE_FOR: Duration = Duration::from_millis(2500);
/// Put away for longer than this, it's another one.
const MAYBE_ANEW: Duration = Duration::from_secs(4);

/// Something like a phone was found just now, and nothing has told it apart from a light wall yet.
fn maybe_phone(m: Option<&PhoneMaybe>, now: Instant) -> bool {
    m.is_some_and(|m| now.saturating_duration_since(m.from) < MAYBE_FOR && now.saturating_duration_since(m.seen) < Duration::from_millis(700))
}

/// When the accurate reader last looked for the phone's buttons, and whether it found them.
static PHONE_BUTTONS_AT: Mutex<(Option<Instant>, bool)> = Mutex::new((None, false));

/// GTA VI's phone read whole (phone_read.rs): once its screen is still, its picture is read in one go and
/// its messages translated; they're drawn in a second phone put beside the game's once and left there (the
/// hand sways the phone: its translation doesn't move). True when a phone is up — one with text on it, and
/// its buttons at the bottom right read now or a moment ago (a light doorway has none; the phone behind the
/// pause menu is a blur).
/// Since when GTA VI's help box isn't seen, and on how many frames (its translation stays up over a frame it was missed in).
static HELP_MISSED: Mutex<Option<(Instant, u32)>> = Mutex::new(None);

/// The document in the hand (doctext.rs): what was read of it, and the reading under way.
static DOC: Mutex<Option<crate::doctext::Doc>> = Mutex::new(None);

/// A document's text listed down the left of the picture, translated down its right: true while one is up.
fn read_document(ctx: &Context, c: &Config, f: &FrameData, ocr: &Ocr, jobs: &mpsc::Sender<Job>, seq: &mut u64, asked: &mut std::collections::HashSet<String>) -> bool {
    use crate::doctext as dt;
    let now = Instant::now();
    let mut state = DOC.lock().unwrap_or_else(|e| e.into_inner());
    let d = state.get_or_insert_with(Default::default);
    let Some(due) = d.look(&f.rgba, f.w, f.h, now) else { return false };
    if due && !ocr::Apart::busy() {
        let (x, y, w, h) = dt::zone();
        if let Some(crop) = Crop::from_frame(&f.rgba, f.w, f.h, x, y, w, h) {
            let (fw, fh) = (f.w, f.h);
            let (ox, oy) = ((x * fw as f64) as u32, (y * fh as f64) as u32);
            let read = move |ocr: &Ocr| {
                let mut words = ocr.recognize_checked(&crop).ok()?.0;
                for w in words.iter_mut() {
                    w.rect.0 += ox;
                    w.rect.1 += oy;
                }
                Some(dt::blocks(words, fw, fh))
            };
            let (tx, rx) = mpsc::channel();
            d.rx = Some(rx);
            // (on a thread of its own where the reader can: the subtitles don't wait for it)
            if let Some(engine) = ocr.apart() {
                let busy = ocr::Apart::new();
                std::thread::spawn(move || {
                    let got = read(&Ocr::of_pages(engine));
                    drop(busy);
                    let _ = tx.send(got);
                });
            } else {
                let _ = tx.send(read(ocr.pages()));
            }
        }
    } else if due {
        d.forget_read();
    }
    d.come(now);
    if d.blocks.is_empty() {
        return true;
    }
    let late = d.read_at.is_some_and(|t| now.saturating_duration_since(t) >= dt::WAIT);
    let (items, missing) = blocks_in_persian(ctx, &d.blocks, f.h, jobs, seq, asked);
    if missing && !late {
        return true;
    }
    put_document(ctx, serde_json::json!({"doc": items, "lang": c.target_lang}));
    true
}

/// A document's paragraphs with their translation, those not known yet asked for: (as the page draws them, whether one is missing).
fn blocks_in_persian(ctx: &Context, blocks: &[crate::doctext::Block], fh: u32, jobs: &mpsc::Sender<Job>, seq: &mut u64, asked: &mut std::collections::HashSet<String>) -> (Vec<serde_json::Value>, bool) {
    let mut missing = false;
    let m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
    let cache = ctx.live.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
    let mut find = |en: &str| {
        let got = cache.map.get(en).cloned().or_else(|| m.get(en, &[], &[]).map(|(segs, _)| crate::memory::slot_text(&segs)));
        if got.is_none() && asked.insert(en.to_string()) {
            translate::DOCUMENT.lock().unwrap_or_else(|e| e.into_inner()).insert(en.to_string());
            *seq += 1;
            let _ = jobs.send(Job { area: MENU_TEXT.into(), seq: *seq, en: en.to_string(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
        }
        got
    };
    let items = blocks
        .iter()
        .map(|b| {
            let cells: Vec<String> = b
                .cells
                .iter()
                .map(|t| {
                    crate::doctext::piece(t, &mut find).unwrap_or_else(|| {
                        missing = true;
                        t.clone()
                    })
                })
                .collect();
            serde_json::json!({"t": cells, "top": b.top as f64 / fh as f64, "bottom": b.bottom as f64 / fh as f64, "title": b.title})
        })
        .collect();
    (items, missing)
}

/// A document's translation on the screen, if it isn't there already.
fn put_document(ctx: &Context, v: serde_json::Value) {
    let mut up = ctx.live.help.lock().unwrap_or_else(|e| e.into_inner());
    if up.as_ref() != Some(&v) {
        *up = Some(v.clone());
        ctx.sink.emit("help", v);
    }
}

/// Resident Evil Requiem's page on screen (papers.rs): what was read of it, and the reading under way.
static PAPERS: Mutex<Option<crate::papers::Papers>> = Mutex::new(None);

/// A file, a panel or a thing in the hand of Resident Evil Requiem, translated beside it: which one is up.
fn read_papers(ctx: &Context, c: &Config, f: &FrameData, ocr: &Ocr, jobs: &mpsc::Sender<Job>, seq: &mut u64, asked: &mut std::collections::HashSet<String>) -> Option<crate::papers::Kind> {
    use crate::papers as pp;
    let now = Instant::now();
    let mut state = PAPERS.lock().unwrap_or_else(|e| e.into_inner());
    let witcher = c.game() == "witcher3";
    let d = state.get_or_insert_with(Default::default);
    if d.witcher != witcher {
        *d = pp::Papers::of(witcher);
    }
    let due = d.look(&f.rgba, f.w, f.h, now)?;
    if due && !ocr::Apart::busy() {
        let (fw, fh, panel) = (f.w, f.h, d.panel);
        let cut = |(x, y, w, h): (f64, f64, f64, f64)| Crop::from_frame(&f.rgba, fw, fh, x, y, w, h).map(|crop| (crop, (x * fw as f64) as u32, (y * fh as f64) as u32));
        let (row, page) = match (witcher, panel) {
            (false, _) => (cut(pp::ROW), cut(pp::PAGE)),
            (true, true) => (cut(crate::witcher::ANSWERS), cut(crate::witcher::PAGE)),
            (true, false) => (None, cut(crate::witcher::ANSWERS)),
        };
        let read = move |ocr: &Ocr| {
            if witcher {
                let words = |at: &Option<(Crop, u32, u32)>, answers: bool| {
                    let (crop, ox, oy) = at.as_ref()?;
                    let mut words = ocr.recognize_checked(crop).ok()?.0;
                    if answers {
                        ocr::choices(crop, &mut words, ((crate::witcher::LIST - crate::witcher::ANSWERS.0) * fw as f64) as u32);
                    }
                    for w in words.iter_mut() {
                        w.rect.0 += ox;
                        w.rect.1 += oy;
                    }
                    Some(words)
                };
                if !panel {
                    return crate::witcher::answers(words(&page, true)?, fw, fh);
                }
                // (F257: a dark picture that is no page: a talk at night, its answers looked for where they are written)
                return crate::witcher::page(words(&page, false)?, fw, fh).or_else(|| crate::witcher::answers(words(&row, true)?, fw, fh));
            }
            let words = |x: f64, _: f64, _: f64, _: f64| {
                let (crop, ox, oy) = if x == pp::ROW.0 { row.as_ref()? } else { page.as_ref()? };
                let mut words = ocr.recognize_checked(crop).ok()?.0;
                for w in words.iter_mut() {
                    w.rect.0 += ox;
                    w.rect.1 += oy;
                }
                Some(words)
            };
            pp::read(&words, panel, fw, fh)
        };
        let (tx, rx) = mpsc::channel();
        d.rx = Some(rx);
        // (on a thread of its own where the reader can: the subtitles don't wait for it)
        if let Some(engine) = ocr.apart() {
            let busy = ocr::Apart::new();
            std::thread::spawn(move || {
                let got = read(&Ocr::of_pages(engine));
                drop(busy);
                let _ = tx.send(got);
            });
        } else {
            let _ = tx.send(read(ocr.pages()));
        }
    } else if due {
        d.forget_read();
    }
    d.come(now);
    if due {
        // (F257: in a support report's "Core perf": what was found there and read)
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let read: String = d.blocks.iter().map(|b| b.cells.join(" ")).collect::<Vec<_>>().join(" / ").chars().take(300).collect();
        ctx.live.last_read.lock().unwrap_or_else(|e| e.into_inner()).insert("papers".into(), serde_json::json!({ "read": read, "kept": format!("{:?}", d.kind), "page": d.panel, "at": at }));
    }
    let kind = d.kind?;
    let late = d.read_at.is_some_and(|t| now.saturating_duration_since(t) >= crate::doctext::WAIT);
    let (items, missing) = blocks_in_persian(ctx, &d.blocks, f.h, jobs, seq, asked);
    if !missing || late {
        put_document(ctx, serde_json::json!({"doc": items, "lang": c.target_lang, "at": kind.place(&d.blocks, f.h), "look": kind.look()}));
    }
    Some(kind)
}

/// The help box's translation off the screen now (a page up, or it's switched off).
fn put_help_away(ctx: &Context) {
    let mut up = ctx.live.help.lock().unwrap_or_else(|e| e.into_inner());
    if up.is_some() {
        *up = None;
        *ctx.live.help_read.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ctx.sink.emit("help", serde_json::Value::Null);
    }
}

/// The phone's translation off the screen now (and its reading forgotten): the pause menu is up.
fn put_phone_away(ctx: &Context) {
    *PHONE_READ.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *ctx.live.phone_seen.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let mut up = ctx.live.phone.lock().unwrap_or_else(|e| e.into_inner());
    if up.is_some() {
        *up = None;
        *ctx.live.chat_read.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ctx.live.phone_active.store(false, std::sync::atomic::Ordering::Relaxed);
        ctx.sink.emit("phone", serde_json::Value::Null);
    }
}

/// An answer to pick ("choice") of the old reading that isn't one in the new.
fn answers_gone(old: &serde_json::Value, new: &serde_json::Value, like: &dyn Fn(&String, &String) -> bool) -> bool {
    let picks = |v: &serde_json::Value| -> Vec<String> { v["items"].as_array().map(|a| a.iter().filter(|i| i["k"] == "choice").map(|i| i["en"].as_str().unwrap_or("").to_lowercase()).collect()).unwrap_or_default() };
    let now = picks(new);
    picks(old).iter().any(|o| !now.iter().any(|n| like(o, n)))
}

/// The phone isn't in this frame: is what's shown of it kept up for the moment?
fn phone_missed(ctx: &Context, guard: &mut Option<PhoneRead>, now: Instant) -> bool {
    let since = |t: Instant| now.saturating_duration_since(t);
    // (missed in a frame or two: what's shown stays up for a moment)
    // (Gamefa, F160: counted from the first frame it was missed in: a reading of two seconds between two frames made one
    // blurred frame after it the phone put away)
    // (F170: and on three frames at the least: on a small processor two of them can be more than that apart)
    let held = guard.as_mut().is_some_and(|s| {
        let m = s.missed.get_or_insert((now, 0));
        m.1 += 1;
        since(m.0) < PHONE_HELD || m.1 < 3
    });
    if held {
        *ctx.live.phone_seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    } else if let Some(s) = guard.as_mut().filter(|s| !s.down) {
        // (0.2.31: put away: its chat comes back only over a phone whose buttons are read again — anything pale in the
        // street taken for a screen brought it back for half a second)
        s.down = true;
        s.buttons = (now.checked_sub(Duration::from_secs(1)).unwrap_or(now), false);
        PHONE_BUTTONS_AT.lock().unwrap_or_else(|e| e.into_inner()).1 = false;
    }
    held
}

/// The messages' words of a phone's reading, as two readings are compared by them.
fn chat_words(v: &serde_json::Value) -> Vec<String> {
    let of = |i: &serde_json::Value| i["en"].as_str().unwrap_or("").to_lowercase();
    v["items"].as_array().map(|a| a.iter().map(of).filter(|t| t.chars().filter(|c| c.is_alphanumeric()).count() >= 2).collect()).unwrap_or_default()
}

/// The message bubble at the bottom right shown already: the same name and words, about where it was.
fn same_bubble(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    let near = |i: usize| (a["rect"][i].as_f64().unwrap_or(-1.0) - b["rect"][i].as_f64().unwrap_or(-2.0)).abs() < 0.012;
    a.is_object() && a["ar"] == b["ar"] && a["name"] == b["name"] && a["bg"].is_string() && (0..4).all(near)
}

fn phone_whole(ctx: &Context, c: &Config, f: &FrameData, ocr: &Ocr) -> bool {
    use crate::phone_read as pr;
    let now = Instant::now();
    let since = |t: Instant| now.saturating_duration_since(t);
    let mut guard = PHONE_READ.lock().unwrap_or_else(|e| e.into_inner());
    // (a phone with text on it: behind the pause menu it's a blur)
    // (Gamefa, F198: a dark app's screen — BuckMe's car page — is no chat list, its "SELECT" notwithstanding)
    let how = crate::phone::find_phone_how(&f.rgba, f.w, f.h);
    let dark_app = how.is_some_and(|(_, dark)| dark);
    let found = how
        .map(|(s, _)| crate::phone::steady_screen(&mut PHONE_SCREEN.lock().unwrap_or_else(|e| e.into_inner()), s, now))
        .map(|scr| (scr, pr::sig(&f.rgba, f.w, f.h, pr::corners(scr))))
        .filter(|(_, (_, detail))| *detail >= pr::DETAIL_MIN);
    let Some((scr, (sig, detail))) = found else {
        return phone_missed(ctx, &mut guard, now);
    };
    let new_one = {
        let mut m = PHONE_MAYBE.lock().unwrap_or_else(|e| e.into_inner());
        if m.as_ref().is_none_or(|m| since(m.seen) > MAYBE_ANEW) {
            *m = Some(PhoneMaybe { from: now, seen: now, watch: Default::default() });
        }
        if let Some(m) = m.as_mut() {
            m.seen = now;
            if guard.is_none() {
                m.watch.due(sig.clone(), now);
            }
        }
        maybe_phone(m.as_ref(), now)
    };
    // (0.2.31: a "phone" a good way from where the one in the hand is: only with a phone's buttons read now, or something
    // pale in the street took its chat along)
    let middle = scr.0 as f64 / f.w as f64 + scr.2 as f64 / f.w as f64 / 2.0;
    let jumped = guard.as_ref().is_some_and(|s| s.shown.is_some() && (middle - s.at[0] - s.at[2] / 2.0).abs() > s.at[2] / 2.0);
    if jumped {
        PHONE_BUTTONS_AT.lock().unwrap_or_else(|e| e.into_inner()).1 = false;
    }
    // (the buttons at the bottom right, read a few times a second: they stay where they are)
    let read_now = jumped || !guard.as_ref().is_some_and(|s| since(s.buttons.0) < Duration::from_millis(300));
    let mut list_now = None;
    let is_phone = if read_now {
        // (a phone's buttons, or "BACK" alone: a short chat has no "SCROLL")
        // (F233: or a group's "EXIT")
        let told = |r: &[((u32, u32, u32, u32), String)]| crate::phone::phone_buttons(r) || crate::phone::way_out(r, || crate::phone::find_screen(&f.rgba, f.w, f.h).is_some());
        let mut read = crate::phone::read_buttons(ocr, &f.rgba, f.w, f.h);
        // (Gamefa, owner 2026-12-16: "the phone's messages are not translated in the Windows app": Windows' reader misses
        // these small words in a 720p stream, and with none of them nothing of the phone was read: the accurate reader then,
        // once a second at the most)
        let mut tried = PHONE_BUTTONS_AT.lock().unwrap_or_else(|e| e.into_inner());
        // (F170: found, they're looked for again only every four seconds — each time a good part of a second of a small
        // processor — and not while the chat itself is being read)
        // (F171: the list of chats up: soon again — one opened there waited four seconds to be read)
        // (F233: a phone on its way up has none yet: soon again, for its first moments)
        let again = Duration::from_millis(if tried.1 && !guard.as_ref().is_some_and(|s| s.list) { 4000 } else if new_one { 400 } else { 1000 });
        if !told(&read) && ocr.pages_ready() && !ocr::Apart::busy() && tried.0.is_none_or(|t| since(t) >= again) {
            read = crate::phone::read_buttons(ocr.pages(), &f.rgba, f.w, f.h);
            *tried = (Some(now), told(&read));
        } else if !told(&read) && tried.1 && (ocr::Apart::busy() || tried.0.is_some_and(|t| since(t) < again)) {
            // (told by the accurate reader a moment ago: still a phone)
            read = vec![((0, 0, 0, 0), if guard.as_ref().is_some_and(|s| s.list) { "SELECT".to_string() } else { "BACK".to_string() }), ((0, 0, 0, 0), "BACK".to_string())];
        }
        list_now = Some(!dark_app && read.iter().any(|(_, t)| t == "SELECT"));
        told(&read)
    } else {
        guard.as_ref().is_some_and(|s| s.buttons.1)
    };
    if jumped && !is_phone {
        return phone_missed(ctx, &mut guard, now);
    }
    // (put where the phone is, a phone's shape whatever was found of it — its screen, its lower half, the white
    // phone whole — and as tall as the picture has room for: more of its text fits)
    let (w, h) = (f.w as f64, f.h as f64);
    let place = || {
        let pw = (scr.2 as f64 / w).clamp(0.16, 0.24);
        let ph = (pw * w * 1.9 / h).min(0.76);
        let b = crate::phone::screen_bg(&f.rgba, f.w, f.h, scr, scr.1, scr.1 + scr.3);
        ([scr.0 as f64 / w, (1.0 - ph) / 2.0, scr.2 as f64 / w, ph], format!("#{:02x}{:02x}{:02x}", b[0], b[1], b[2]))
    };
    // (put away for three seconds and raised again, or no phone's buttons for as long: read and placed anew)
    // (Gamefa, F160: the buttons missed for longer — read once a second by the accurate reader — no longer took the chat down)
    if !guard.as_ref().is_some_and(|s| (since(s.seen) < Duration::from_secs(3) || s.missed.is_none_or(|(t, n)| since(t) < PHONE_HELD || n < 3)) && since(s.buttons_at) < PHONE_BUTTONS_HELD) {
        *guard = is_phone.then(|| {
            let (at, bg) = place();
            let watch = PHONE_MAYBE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|m| std::mem::take(&mut m.watch)).unwrap_or_default();
            PhoneRead { watch, at, bg, buttons_at: now, seen: now, from: now, missed: None, buttons: (now, true), shown: None, rx: None, shown_at: None, pending: None, list: false, down: false }
        });
    }
    let Some(s) = guard.as_mut() else { return false };
    if s.down && !is_phone {
        if read_now {
            s.buttons = (now, false);
        }
        return false;
    }
    s.down = false;
    s.seen = now;
    s.missed = None;
    if read_now {
        s.buttons = (now, is_phone);
    }
    if is_phone {
        s.buttons_at = now;
    }
    // (left where it was put — the hand sways the phone, what's found of it changes from frame to frame — until
    // the phone is more than half its width to one side of there)
    if (scr.0 as f64 / w + scr.2 as f64 / w / 2.0 - s.at[0] - s.at[2] / 2.0).abs() > s.at[2] / 2.0 {
        (s.at, s.bg) = place();
    }
    if let Some(got) = s.rx.as_ref().and_then(|rx| match rx.try_recv() {
        Err(mpsc::TryRecvError::Empty) => None,
        got => Some(got),
    }) {
        s.rx = None;
        match got {
            Ok(Ok(v)) => {
                // (the same screen read again — its pieces read alike: what's shown stays, word for word. Its first
                // and last pieces aside: a message cut off at the screen's top or bottom is read a line more or less
                // from one reading to the next)
                // (0.2.31: nor a photo's place, found in one reading and not in the next, nor a crumb of a letter or two)
                let starts = chat_words;
                // (a message left in English last time — its translation failed: not the same, whatever it reads)
                let failed = |v: &serde_json::Value| v["items"].as_array().is_some_and(|a| a.iter().any(|i| i["failed"] == true));
                let same = !failed(&v) && s.shown.as_ref().is_some_and(|old| !failed(old)) && s.shown.as_ref().is_some_and(|old| {
                    let (a, b) = (starts(old), starts(&v));
                    let inner = |x: &[String]| if x.len() >= 3 { x[1..x.len() - 1].to_vec() } else { x.to_vec() };
                    let (a, b) = (inner(&a), inner(&b));
                    let like = |a: &String, b: &String| a == b || ocr::similar(a, b);
                    // (Gamefa, F171: the last one aside only when it's the same one cut off: an answer sent took the place of
                    // the button it was picked with, and the old one stayed up in Persian)
                    let (la, lb) = (starts(old).pop().unwrap_or_default(), starts(&v).pop().unwrap_or_default());
                    let last_same = like(&la, &lb) || la.starts_with(&lb) || lb.starts_with(&la);
                    (a.len() == b.len() && last_same && a.iter().zip(&b).all(|(a, b)| like(a, b)))
                        // (Gamefa, F160: the same chat with one message this reading missed: what's shown stays)
                        || (b.len() >= 2 && a.len() == b.len() + 1 && b.iter().all(|n| a.iter().any(|o| like(o, n))))
                        // (F170: or several, a reading of a phone that sways or is dim: every message it has is up already.
                        // Not when an answer to pick is among what's gone: it was picked)
                        || (b.len() >= 2 && a.len() > b.len() && b.iter().all(|n| a.iter().any(|o| like(o, n))) && !answers_gone(old, &v, &like))
                });
                s.watch.answered(same);
                if same {
                    s.pending = None;
                } else if s.shown_at.is_some_and(|t| since(t) < SHOWN_FOR) {
                    s.pending = Some(v);
                } else {
                    (s.shown, s.shown_at, s.pending) = (Some(v), Some(now), None);
                }
            }
            // (a failure: said, and asked again after a longer wait each time)
            Ok(Err(e)) => {
                ctx.sink.emit("status-msg", serde_json::Value::String(format!("Phone: {e:#}")));
                s.watch.answered(true);
            }
            Err(_) => {}
        }
    }
    // (the chat list: nothing read or shown — and what a chat showed before is let go, the next chat starts afresh)
    if let Some(l) = list_now {
        s.list = l;
    }
    if s.list {
        (s.shown, s.shown_at, s.pending, s.rx) = (None, None, None, None);
    }
    // (a different reading that came too soon after the last one went up: shown now)
    if s.pending.is_some() && s.shown_at.is_some_and(|t| since(t) >= SHOWN_FOR) {
        (s.shown, s.shown_at) = (s.pending.take(), Some(now));
    }
    s.watch.detail(detail, now);
    let due = s.watch.due(sig, now);
    if due && s.rx.is_none() && is_phone && !s.list {
        if let Some(shot) = pr::shot(f, scr) {
            s.watch.asked(now);
            // (the screen's colour as it is now, still: when the phone was first seen it was on its way up)
            let b = crate::phone::screen_bg(&f.rgba, f.w, f.h, scr, scr.1, scr.1 + scr.3);
            // (kept once the chat is up: the light on the screen shifts a little from one reading to the next, and each
            // new colour sent the chat anew)
            if s.shown.is_none() {
                s.bg = format!("#{:02x}{:02x}{:02x}", b[0], b[1], b[2]);
            }
            // (read here, in one go — a tenth of a second, once a still screen — and its messages translated on
            // their own thread, with their own translator: the subtitles' never waits for the phone's)
            // (with the reader the player chose for it — PaddleOCR by default, where there is one: the phone is read
            // once it is still, not every frame)
            // (the phone's box as read now: the bubbles go along its right edge)
            let bx = [scr.0 as f64 / f.w as f64, scr.1 as f64 / f.h as f64, scr.2 as f64 / f.w as f64, scr.3 as f64 / f.h as f64];
            let fh_fw = (f.h as f64, f.w as f64);
            let (c2, dir, memory) = (c.clone(), ctx.paths.model_dir(), ctx.memory.clone());
            let page = move |lines: Vec<pr::Line>, shot: pr::Shot| {
                // (how the phone is tilted: its lines' slant, the middle one of the long ones — the bubbles are
                // drawn turned as much)
                let mut slants: Vec<f64> = lines.iter().filter(|l| l.r[0] - l.l[0] > 3.0 * l.h).map(|l| (l.r[1] - l.l[1]).atan2(l.r[0] - l.l[0]).to_degrees()).collect();
                slants.sort_by(f64::total_cmp);
                let tilt = slants.get(slants.len() / 2).copied().unwrap_or(0.0).clamp(-30.0, 30.0);
                let (title, mut items) = pr::page(lines, shot.col, shot.bottom, &|l| shot.tint(l), &|l| shot.ink(l), &|l| shot.white_on_blue(l), &|h, b| shot.art(h, b));
                // (each piece's top as a share of the frame's height: drawn level with it)
                for it in &mut items {
                    it.top = (shot.frame_y(it.top) / fh_fw.0).clamp(0.0, 1.0);
                    it.left = (shot.frame_x(it.left) / fh_fw.1).clamp(0.0, 1.0);
                }
                phone_page(&c2, &memory, dir, title, items).map(|mut v| {
                    v["tilt"] = serde_json::json!((tilt * 10.0).round() / 10.0);
                    v["box"] = serde_json::json!(bx);
                    v
                })
            };
            let (tx, rx) = mpsc::channel();
            // (Gamefa, F170: read on that thread too where the reader can: nothing here waits for it)
            if let Some(engine) = c.reader_paddle("chat").then(|| ocr.apart()).flatten() {
                let busy = ocr::Apart::new();
                s.rx = Some(rx);
                std::thread::spawn(move || {
                    let lines = Ocr::of_pages(engine).lines_with(&shot.crop, ocr::Prep::Brightest);
                    drop(busy);
                    let _ = tx.send(lines.and_then(|l| page(l, shot)));
                });
            } else {
            match ocr.reader(c.reader_paddle("chat")).lines_with(&shot.crop, ocr::Prep::Brightest) {
                Ok(lines) => {
                    s.rx = Some(rx);
                    std::thread::spawn(move || {
                        let _ = tx.send(page(lines, shot));
                    });
                }
                Err(e) => {
                    ctx.sink.emit("status-msg", serde_json::Value::String(format!("Phone: {e:#}")));
                    s.watch.answered(true);
                }
            }
            }
        }
    }
    let v = serde_json::json!({
        "screen": s.at,
        "screen_bg": s.bg,
        "read": s.shown,
        // (nothing to show yet: its first reading on its way. Once something's shown it stays, as it is, until a
        // reading differs: faded with "…" whenever the screen seemed to move, it blinked on and off on a phone held
        // still — a night or a sunset's light, a dim screen found a little bigger or smaller each frame — though
        // what it said didn't change)
        "wait": s.shown.is_none(),
    });
    *ctx.live.phone_seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    let mut up = ctx.live.phone.lock().unwrap_or_else(|e| e.into_inner());
    if up.as_ref() != Some(&v) {
        *up = Some(v.clone());
        ctx.live.phone_active.store(true, std::sync::atomic::Ordering::Relaxed);
        ctx.sink.emit("phone", v);
    }
    true
}

/// How a line is translated, and what was found for it on the way.
struct Via<'a> {
    /// the translator, for what the memory doesn't know (None: the memory alone — the reading thread)
    tr: Option<&'a mut Translator>,
    /// the line is still wanted (not replaced on screen meanwhile): a machine translation is kept in the
    /// memory only then
    wanted: &'a dyn Fn() -> bool,
    /// the memory's keys of the lines found (told to the memory when shown: `Memory::seen`)
    hits: Vec<String>,
    /// a remembered line with no colours of its own is coloured by the translator, a reviewed one too
    /// (a line shown already, sent again coloured: `Job::recolor`)
    recolor: bool,
}

impl Via<'_> {
    /// The memory alone (on the reading thread).
    fn memory() -> Via<'static> {
        Via { tr: None, wanted: &always, hits: Vec::new(), recolor: false }
    }
}

fn always() -> bool {
    true
}

/// What the memory-alone translation answers for a line it doesn't have.
const NOT_REMEMBERED: &str = "not in the translation memory";

/// The memory knows this reading: as read, without a speaker's name or a tag in front (read loosely
/// too: "|ason:", "San4San:", "Elli Italian:"), or it is the line expected next in the area.
fn known_reading(m: &memory::Memory, area: &str, l: &str) -> bool {
    m.knows(l)
        || speaker::without_name(l).is_some_and(|rest| m.knows(rest))
        || m.knows(&speaker::sentence_of(l))
        || speaker::loose_name(l).is_some_and(|(_, rest)| m.knows(rest) || m.knows(&speaker::sentence_of(rest)))
        || expected_line(m, area, l).is_some()
}

/// The line expected next in the area (`Memory::expect_match`) a reading is, when the memory doesn't
/// know it as read: the text to look up in its place — the expected line, the reading's name or tag
/// still in front.
fn expected_line(m: &memory::Memory, area: &str, l: &str) -> Option<String> {
    let with = |whole: &str, sentence: &str, key: String| match whole.rfind(sentence).filter(|_| !sentence.is_empty()) {
        Some(at) => format!("{}{key}", &whole[..at]),
        None => key,
    };
    let sentence = speaker::sentence_of(l);
    if let Some(k) = m.expect_match(area, &sentence) {
        return Some(with(l, &sentence, k));
    }
    let (_, rest) = speaker::loose_name(l)?;
    let sentence = speaker::sentence_of(rest);
    m.expect_match(area, &sentence).map(|k| with(l, &sentence, k))
}

/// A block's parts as they're translated: the whole block when the memory knows it as one line (a
/// two-sentence line split at its line end, looked up in halves); two parts next to each other
/// joined when the memory knows them together, not each (two lines joined, the upper's full stop
/// not read); a last part of two words or fewer that matches nothing (a misread last word read as
/// another speaker's line, "Nient", "Alen I"; a HUD word, "LOOT") left out. The block's English and its
/// parts (none: one line).
fn block_parts(knows: &dyn Fn(&str) -> bool, en: &str, parts: Vec<(String, f64)>) -> (String, Vec<(String, f64)>) {
    if parts.len() < 2 {
        return (en.to_string(), parts);
    }
    if knows(en) {
        return (en.to_string(), Vec::new());
    }
    let mut out: Vec<(String, f64, bool)> = Vec::new();
    for (p, b) in parts {
        let k = knows(&p);
        if let Some(last) = out.last_mut() {
            let joined = format!("{} {p}", last.0);
            if (!last.2 || !k) && knows(&joined) {
                *last = (joined, last.1, true);
                continue;
            }
        }
        out.push((p, b, k));
    }
    let changed = |out: &[(String, f64, bool)]| out.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(" ");
    let mut dropped = false;
    if out.len() > 1 && out.last().is_some_and(|(p, _, k)| !k && p.split_whitespace().count() <= 2) {
        out.pop();
        dropped = true;
    }
    let en = if dropped { changed(&out) } else { en.to_string() };
    if out.len() < 2 {
        return (out.pop().map_or(en, |p| p.0), Vec::new());
    }
    (en, out.into_iter().map(|(p, b, _)| (p, b)).collect())
}

/// The English of a job as the live translations show it (a block: its parts in lines).
fn job_en_segments(job: &Job) -> Segments {
    if job.parts.len() > 1 {
        let mut s: Segments = Vec::new();
        for (i, p) in job.parts.iter().enumerate() {
            if i > 0 {
                s.push(("\n".into(), None));
            }
            s.push((p.0.clone(), None));
        }
        with_phrase_colors(s, &job.phrases)
    } else {
        with_phrase_colors(english_segments(&job.en, &job.icons), &job.phrases)
    }
}

/// What's looked up for a job's line (or its i-th part): the expected line found for it, else as read.
fn job_text(job: &Job, i: usize) -> &str {
    match job.look.get(i).filter(|l| !l.is_empty()) {
        Some(l) => l,
        None if job.parts.len() > 1 => &job.parts[i].0,
        None => &job.en,
    }
}

/// A job translated: the whole line, or a block part by part (each part in its line, the other
/// speaker's in grey like the game's). Each part's translation (None: the memory alone, and it
/// hasn't got it), and whether they all came from the memory.
fn translate_job(via: &mut Via, c: &Config, memory: &Arc<Mutex<memory::Memory>>, job: &Job, status: &dyn Fn(String)) -> (Vec<Option<anyhow::Result<Segments>>>, bool) {
    // Two speakers' lines (white and grey) are translated one by one: as one sentence the translator
    // merges or drops one ("… so... What?" lost the "What?").
    let n = job.parts.len().max(1);
    let mut out = Vec::with_capacity(n);
    let mut hits = true;
    for i in 0..n {
        let icons: &[String] = if job.parts.len() > 1 { &[] } else { &job.icons };
        let (r, h) = translate_spoken(via, c, memory, job_text(job, i), icons, &job.phrases, status);
        hits &= h;
        let missing = via.tr.is_none() && r.as_ref().is_err_and(|e| e.to_string() == NOT_REMEMBERED);
        out.push(if missing { None } else { Some(r) });
    }
    (out, hits)
}

/// The parts' translations as one (a block: "\n" between its parts, the other speaker's grey; a
/// part not translated yet: an empty line in its place).
fn joined_parts(job: &Job, parts: Vec<Option<anyhow::Result<Segments>>>) -> anyhow::Result<Segments> {
    if job.parts.len() <= 1 {
        return parts.into_iter().next().flatten().unwrap_or_else(|| Err(anyhow::anyhow!(NOT_REMEMBERED)));
    }
    let mut all: Segments = Vec::new();
    let mut err = None;
    for (i, (r, (_, rel))) in parts.into_iter().zip(&job.parts).enumerate() {
        if i > 0 {
            all.push(("\n".into(), None));
        }
        match r {
            Some(Ok(segs)) => {
                // the game's grey, on the plain parts (a highlighted word keeps its colour); the pages
                // draw "dim" grey whatever the colour setting
                let grey = (*rel < 0.95).then(|| "dim".to_string());
                all.extend(segs.into_iter().map(|(t, col)| (t, col.or_else(|| grey.clone()))));
            }
            Some(Err(e)) => err = Some(e),
            None => {}
        }
    }
    match err {
        Some(e) => Err(e),
        None => Ok(all),
    }
}

/// A job's translation as the event the presenter shows.
fn line_event(job: &Job, en_segments: Segments, result: anyhow::Result<Segments>, hit: bool, stats: String) -> TranslationEvent {
    let ok = result.is_ok();
    let (segments, error) = match result {
        Ok(s) => (s, None),
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    TranslationEvent {
        area: job.area.clone(),
        en: strip_icon_tokens(&job.en),
        en_segments,
        segments,
        stats,
        error,
        line_h: job.line_h,
        text_box: job.text_box,
        game_box: job.game_box,
        cached: hit && ok,
        at: unix_ms(job.en_start),
        slots: Vec::new(),
        slot_run: 0,
        lines: Vec::new(),
    }
}

/// A translation has a coloured word (a highlighted word's colour: not a button icon, nor the other
/// speaker's grey).
fn has_colors(segs: &Segments) -> bool {
    segs.iter().any(|(_, c)| c.as_deref().is_some_and(|c| !c.starts_with("icon:") && c != "dim"))
}

/// The lines found told to the memory (the alternative translations' context, what's expected next);
/// a line none of whose parts it had: not expected.
fn tell_seen(memory: &Arc<Mutex<memory::Memory>>, c: &Config, area: &str, hits: &[String]) {
    let mut m = memory.lock().unwrap_or_else(|e| e.into_inner());
    if m.lang() != c.target_lang {
        return;
    }
    if hits.is_empty() {
        m.unexpected(area);
    }
    for k in hits {
        m.seen(area, k);
    }
}

/// A line read, translated from the memory here, on the reading thread, and sent straight to the
/// presenter when the memory has it all: a line known no longer waits behind the translator busy with
/// another (the offline one takes a second). What the memory hasn't got goes to the translator's
/// thread; a block's parts the memory has are shown meanwhile, each in its line.
fn send_line(ctx: &Context, c: &Config, present: &mpsc::Sender<PMsg>, jobs: &mpsc::Sender<Job>, job: Job) {
    let mut via = Via::memory();
    let t = Instant::now();
    let (parts, hit) = translate_job(&mut via, c, &ctx.memory, &job, &|_| {});
    perf_note(PerfKind::Translate, t.elapsed().as_secs_f64() * 1000.0);
    let any = parts.iter().any(|p| p.as_ref().is_some_and(|r| r.is_ok()));
    // (stacked lines: the new block replaces the one up at once; riding above them, each line keeps its place)
    let now = c.fx(&job.area).stacks(&job.area);
    let keep = keep_of(c, &job.area);
    if hit {
        let ready_ms = job.en_start.elapsed().as_secs_f64() * 1000.0;
        perf_note(PerfKind::Ready, ready_ms);
        {
            let mut m = ctx.memory.lock().unwrap_or_else(|e| e.into_inner());
            if m.lang() == c.target_lang {
                m.record(true, ready_ms);
            }
        }
        tell_seen(&ctx.memory, c, &job.area, &via.hits);
        let ev = line_event(&job, job_en_segments(&job), joined_parts(&job, parts), true, format!("memory hit · ready {ready_ms:.0} ms after the English"));
        // (the game highlights words the remembered line has no colours for: up now, plain; the translator
        // finds the highlighted words' Arabic and it's sent again coloured)
        let plain = ev.error.is_none() && !job.phrases.is_empty() && !has_colors(&ev.segments);
        let _ = present.send(PMsg::Ready { seq: job.seq, en_start: job.en_start, ev, now, keep, late: false });
        if plain {
            let _ = jobs.send(Job { recolor: true, ..job });
        }
        return;
    }
    // (a block: what the memory has, now; the rest when the translator has it)
    if job.parts.len() > 1 && any {
        let ev = line_event(&job, job_en_segments(&job), joined_parts(&job, parts), false, "memory hit (in part) · the rest translating".into());
        let _ = present.send(PMsg::Ready { seq: job.seq, en_start: job.en_start, ev, now: true, keep, late: false });
    }
    let _ = jobs.send(job);
}

/// Gamefa, F213 (owner 2026-12-23: "some of Red Dead's dialogues are not translated"): GTA VI's lines are on the device; another game's are
/// asked of the server, a second or three each the first time, one after another: in quick talk every second line had left the
/// screen before its turn came and was never asked for (so the next player lacked it too). They go side by side now, this many at once.
const LINE_HANDS: usize = 4;
/// A line whose translation comes this long after its English left the screen is not shown any more.
const LATE: Duration = Duration::from_millis(2500);

fn side_by_side(c: &Config, job: &Job) -> bool {
    job.area == "subtitles" && !job.recolor && c.engine == "libre" && c.game() != "gta6"
}

/// The threads the other games' lines are translated on; they end with the reader's own.
fn line_hands(ctx: &Context, latest: &Arc<Mutex<HashMap<String, u64>>>, present: &mpsc::Sender<PMsg>) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..LINE_HANDS {
        let (ctx, latest, present, rx) = (ctx.clone(), latest.clone(), present.clone(), rx.clone());
        std::thread::spawn(move || {
            let mut tr = Translator::new(ctx.paths.model_dir());
            loop {
                let Ok(job) = rx.lock().unwrap_or_else(|e| e.into_inner()).recv() else { return };
                // (a network that stood still: not a minute's lines one after another)
                if job.en_start.elapsed() > Duration::from_secs(10) && latest.lock().unwrap_or_else(|e| e.into_inner()).get(&job.area).copied() != Some(job.seq) {
                    continue;
                }
                let c = ctx.cfg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                // (one line that breaks the translator takes no hand away)
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| translate_one(&ctx, &latest, &present, &mut tr, &c, job, true)));
            }
        });
    }
    tx
}

/// The menu's words shown in the phone's own simple translation that are asked of the server again now: twice at the most (4 and 12
/// seconds after), a few at a time.
fn rough_again(rough: &mut HashMap<String, (Instant, u8)>, now: Instant) -> Vec<String> {
    const WAITS: [u64; 2] = [4, 12];
    // (the time is pushed on: not asked at every frame while the answer is on its way)
    let due = |r: &(Instant, u8)| WAITS.get(r.1 as usize - 1).is_some_and(|s| now.saturating_duration_since(r.0) >= Duration::from_secs(*s));
    let got: Vec<String> = rough.iter().filter(|(_, r)| due(r)).map(|(en, _)| en.clone()).take(4).collect();
    for en in &got {
        if let Some(r) = rough.get_mut(en) {
            r.0 = now + Duration::from_secs(20);
        }
    }
    got
}

/// One line (or a menu's words) from the memory or the translator to the presenter. `alone`: side by side with others (see LINE_HANDS).
fn translate_one(ctx: &Context, latest: &Mutex<HashMap<String, u64>>, present: &mpsc::Sender<PMsg>, tr: &mut Translator, c: &Config, job: Job, alone: bool) {
    let Context { live: shared, memory, sink, .. } = ctx;
    let current = |job: &Job| job.area == MENU_TEXT || latest.lock().unwrap_or_else(|e| e.into_inner()).get(&job.area).copied() == Some(job.seq);
    let status_sink = sink.clone();
    let status = move |s: String| {
        status_sink.emit("status-msg", serde_json::Value::String(s));
    };
    // Translation memory first: a known line needs no translator at all.
    // (the Mission Failed reason too: same game text, same reuse)
    // (from the memory of the job's language only: just after a language switch the memory may
    // not have followed yet, and its lines would be in the other language)
    let t_translate = Instant::now();
    // (a line replaced on screen while it was translated: its translation isn't kept)
    let wanted = || alone || current(&job);
    translate::SAID.set(if job.area == "subtitles" { job.en.clone() } else { String::new() });
    let mut via = Via { tr: Some(&mut *tr), wanted: &wanted, hits: Vec::new(), recolor: job.recolor };
    let (parts, hit) = translate_job(&mut via, c, memory, &job, &status);
    if job.recolor {
        // (shown already, plain: only sent again, coloured, while it's still up)
        drop(via);
        if let Ok(segs) = joined_parts(&job, parts) {
            if has_colors(&segs) && current(&job) {
                let ev = line_event(&job, job_en_segments(&job), Ok(segs), true, "memory hit · coloured".into());
                let _ = present.send(PMsg::Recolored { seq: job.seq, ev });
            }
        }
        return;
    }
    let found = std::mem::take(&mut via.hits);
    drop(via);
    let result = joined_parts(&job, parts);
    perf_note(PerfKind::Translate, t_translate.elapsed().as_secs_f64() * 1000.0);
    let hit_from = if hit { "memory" } else { "" };
    // time from the English line appearing to its Arabic being ready
    let ready_ms = job.en_start.elapsed().as_secs_f64() * 1000.0;
    if job.area != MENU_TEXT {
        perf_note(PerfKind::Ready, ready_ms);
    }
    let mem_note = {
        let mut m = memory.lock().unwrap_or_else(|e| e.into_inner());
        if m.lang() == c.target_lang {
            m.record(hit, ready_ms);
        }
        if hit { format!("{hit_from} hit · ready {ready_ms:.0} ms after the English") } else { format!("ready {ready_ms:.0} ms after the English · saved to memory") }
    };
    // pause-menu text: keep it for the menu page (it appears on the next read)
    if job.area == MENU_TEXT {
        let ar: String = result.as_ref().map(|segs| segs.iter().map(|s| s.0.as_str()).collect()).unwrap_or_default();
        let mut mc = shared.menu_cache.lock().unwrap_or_else(|e| e.into_inner());
        // (asked in another language than the one in use now: the menu asks again in this one)
        if mc.lang != c.target_lang {
            return;
        }
        if ar.trim().is_empty() {
            // (an error, or nothing: asked again later, when it's read again — see ocr_loop)
            shared.menu_failed.lock().unwrap_or_else(|e| e.into_inner()).push(job.en.clone());
        } else {
            mc.map.insert(job.en.clone(), ar.trim().to_string());
            drop(mc);
            let mut again = shared.menu_rough.lock().unwrap_or_else(|e| e.into_inner());
            if !hit && tr.rough {
                let times = again.get(&job.en).map_or(0, |r| r.1);
                again.insert(job.en.clone(), (Instant::now(), times + 1));
            } else {
                again.remove(&job.en);
            }
        }
        return;
    }
    // A line replaced on screen while the translator was at it: dropped (the next one is on its
    // way; shown late, it held the next one up).
    // (F213: not one of the other games' lines translated side by side: up until the next one's translation is here)
    let late = !current(&job);
    if late && !alone {
        return;
    }
    if job.area != SCREEN_REASON {
        tell_seen(memory, c, &job.area, &found);
    }
    let stats = if hit { mem_note } else { format!("{} · {mem_note}", tr.stats(c)) };
    let stats = if result.is_err() { tr.stats(c) } else { stats };
    let ev = line_event(&job, job_en_segments(&job), result, hit, stats);
    let (seq, en_start) = (job.seq, job.en_start);
    if ev.area == SCREEN_REASON && ev.error.is_none() {
        *shared.screen_reason.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::to_value(&ev.segments).unwrap_or_default();
        crate::live::push(shared, SCREEN_REASON, &ev.en, &ev.en_segments, &ev.segments, ev.at);
    }
    if ev.area == SCREEN_REASON || ev.error.is_some() {
        sink.emit("translation", serde_json::to_value(&ev).unwrap_or_default()); // errors go straight to the log
    } else {
        // (stacked lines: the new block replaces the one up at once — also the block shown in part)
        let now = c.fx(&ev.area).stacks(&ev.area) || job.parts.len() > 1;
        // (riding above the stacked lines, following them: each line keeps its place)
        let keep = keep_of(c, &ev.area);
        let _ = present.send(PMsg::Ready { seq, en_start, ev, now, keep, late });
    }
}

fn translate_loop(ctx: Context, latest: Arc<Mutex<HashMap<String, u64>>>, jobs: mpsc::Receiver<Job>, present: mpsc::Sender<PMsg>) {
    let mut tr = Translator::new(ctx.paths.model_dir());
    let mut hands: Option<mpsc::Sender<Job>> = None;
    // Subtitle lines (and a page's reason) first; a page's menu text only when nothing else waits,
    // newest first (the tab on screen now before an old backlog): a menu full of text never holds a
    // subtitle up for more than the one menu line being translated.
    let (mut lines_q, mut menu_q) = (std::collections::VecDeque::new(), std::collections::VecDeque::<Job>::new());
    loop {
        if lines_q.is_empty() && menu_q.is_empty() {
            match jobs.recv() {
                Ok(j) if j.area == MENU_TEXT => menu_q.push_back(j),
                Ok(j) => lines_q.push_back(j),
                Err(_) => return,
            }
        }
        for j in jobs.try_iter() {
            if j.area == MENU_TEXT {
                menu_q.push_back(j);
            } else {
                lines_q.push_back(j);
            }
        }
        let Some(job) = lines_q.pop_front().or_else(|| menu_q.pop_back()) else { continue };
        let c = ctx.cfg.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if side_by_side(&c, &job) {
            let _ = hands.get_or_insert_with(|| line_hands(&ctx, &latest, &present)).send(job);
            continue;
        }
        // Skip text that was already replaced on screen while we were busy. (Pause-menu lines
        // aren't an area: each is translated once and kept, so never skip those.)
        let current = |job: &Job| job.area == MENU_TEXT || latest.lock().unwrap_or_else(|e| e.into_inner()).get(&job.area).copied() == Some(job.seq);
        if !current(&job) {
            continue;
        }
        // (Gamefa, F208: a file's paragraphs together, see Translator::document: one after another a long page took ten seconds)
        let in_doc = |en: &str| translate::DOCUMENT.lock().unwrap_or_else(|e| e.into_inner()).contains(en);
        if job.area == MENU_TEXT && c.engine == "libre" && c.game() != "gta6" && in_doc(&job.en) {
            std::thread::sleep(Duration::from_millis(20));
            for j in jobs.try_iter() {
                if j.area == MENU_TEXT { menu_q.push_back(j) } else { lines_q.push_back(j) }
            }
            let mut page: Vec<String> = menu_q.iter().filter(|j| in_doc(&j.en)).map(|j| j.en.clone()).collect();
            if !page.is_empty() {
                // (in the page's order)
                page.insert(0, job.en.clone());
                tr.document(&c, &page);
            }
        }
        translate_one(&ctx, &latest, &present, &mut tr, &c, job, false);
    }
}

/// The speakers whose names were read with their colon in the subtitles lately, and when (the game's Speaker Names on).
static NAMES_READ: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// The speaker last named in front of a line, and when: a garbled name nothing else is known for
/// is taken for them (the same conversation going on).
static LAST_SPEAKER: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// One English line to the target language: from the translation memory when it knows it, else
/// the translator (and then into the memory). True when it came from the memory.
/// `translate_line`, with a speaker name in front ("Dobbs: …") kept out of the translation: only the
/// sentence is translated and remembered, and the name comes back in front in the game's colour, in
/// the target language's letters (see `speaker`).
fn translate_spoken(
    via: &mut Via,
    c: &Config,
    memory: &Arc<Mutex<memory::Memory>>,
    en: &str,
    icons: &[String],
    phrases: &[(String, String)],
    status: &dyn Fn(String),
) -> (anyhow::Result<translate::Segments>, bool) {
    // "[laughs]": the sound cues off first (each translated on its own), back where they were at the end
    if let Some((cues, clean)) = speaker::take_cues(en) {
        let shown: Vec<String> = cues
            .before
            .iter()
            .chain(&cues.after_name)
            .chain(&cues.after)
            .map(|cue| {
                speaker::cue_in(&c.target_lang, cue).unwrap_or_else(|| {
                    let (r, _) = translate_line(via, c, memory, cue, &[], &[], status);
                    r.ok().map(|segs| segs.iter().map(|s| s.0.as_str()).collect::<String>()).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| cue.clone())
                })
            })
            .collect();
        // a cue-only line ("Donnie: [laughs]", "[rattling]"): the name (if any) and the cues
        let words = clean.chars().filter(|ch| ch.is_alphabetic()).count();
        let probe = format!("{clean} xx");
        let only_name = speaker::plain_name(&probe).is_some_and(|(_, rest)| rest == "xx");
        if words < 2 || only_name {
            let named = if only_name { speaker::plain_name(&probe).map(|(n, _)| n) } else { None };
            let segs = match &named {
                Some(name) => {
                    let color = phrases.iter().find(|(p, _)| crate::ocr::plain_marks(p).starts_with(name.as_str())).map(|(_, col)| col.clone()).unwrap_or_else(|| speaker::PLAIN_NAME_COLOR.to_string());
                    let color = speaker::gamefa_color(name, &color);
                    let shown_name = speaker::name_in(&c.target_lang, name, reviewed_name(memory, c, name));
                    let mut s = speaker::with_name(&shown_name, &color, Vec::new());
                    s.truncate(2);
                    s
                }
                None => Vec::new(),
            };
            return (Ok(speaker::with_cues(&cues, &shown, named.is_some(), segs)), true);
        }
        let (result, hit) = translate_spoken(via, c, memory, &clean, icons, phrases, status);
        let named = speaker::split(&clean, phrases).is_some() || speaker::plain_name(&clean).is_some();
        return (result.map(|segs| speaker::with_cues(&cues, &shown, named, segs)), hit);
    }
    let named = speaker::split(en, phrases).or_else(|| plain_speaker(memory, c, en)).or_else(|| colonless_speaker(memory, c, en));
    let (line, phrases) = match &named {
        Some((name, _, rest)) => (*rest, speaker::phrases_without(phrases, name)),
        None => (en, phrases.to_vec()),
    };
    // "In Spanish: …": the sentence alone, the tag in front (as the app knows it, or translated too);
    // a garbled tag too ("Elli Italian: …"); an unknown language in Arabic: the speech alone
    let (result, hit) = match speaker::any_language_tag(line) {
        Some((language, sentence)) => {
            let (result, hit) = translate_line(via, c, memory, sentence, icons, &phrases, status);
            let tag = speaker::language_in(&c.target_lang, &language).or_else(|| {
                let (r, _) = translate_line(via, c, memory, &format!("In {language}:"), &[], &[], status);
                r.ok().map(|segs| segs.iter().map(|s| s.0.as_str()).collect::<String>())
            });
            match tag {
                Some(tag) => (result.map(|segs| speaker::with_language(&tag, segs)), hit),
                // (the memory alone, without the tag: the translator's, with it)
                None if via.tr.is_none() => (Err(anyhow::anyhow!(NOT_REMEMBERED)), false),
                None => (result, hit),
            }
        }
        None => translate_line(via, c, memory, line, icons, &phrases, status),
    };
    let Some((name, color, _)) = named else { return (result, hit) };
    // (Gamefa: before `name` may go into `shown` below)
    let color = speaker::gamefa_color(&name, &color);
    *LAST_SPEAKER.lock().unwrap_or_else(|e| e.into_inner()) = Some((name.clone(), Instant::now()));
    let mut reviewed = reviewed_name(memory, c, &name);
    if let Some(fa) = speaker::listed_fa(&name).filter(|_| c.target_lang == "fa") {
        return (result.map(|segs| speaker::with_name(&fa, &color, segs)), hit);
    }
    // a role ("Cop:") is translated; outside Arabic, by the translator when no reviewed line has it
    if reviewed.is_none() && c.target_lang != "ar" && speaker::is_role(&name) {
        let (r, _) = translate_line(via, c, memory, &name, &[], &[], status);
        reviewed = r.ok().map(|segs| segs.iter().map(|s| s.0.as_str()).collect());
    }
    let shown = if speaker::is_role(&name) && c.target_lang != "ar" {
        reviewed.map(|r| r.trim().trim_end_matches(|ch: char| matches!(ch, ':' | '.' | '!' | '?' | '،' | '؟' | '…')).trim().to_string()).filter(|r| !r.is_empty()).unwrap_or(name)
    } else {
        speaker::name_in(&c.target_lang, &name, reviewed)
    };
    (result.map(|segs| speaker::with_name(&shown, &color, segs)), hit)
}

/// A "Name:" the colour check missed, taken when the app knows it: one of the game's people, a name
/// with a reviewed translation, or a sentence it knows without the name. (name, colour, rest)
/// A garbled one ("|ason:", "lucia:", "San4San:") too: one of the game's people at 75 % (letters the OCR
/// mixes up made plain); else, when the memory knows the rest, the last speaker named (in the last
/// minute), else the name's letters alone.
fn plain_speaker<'a>(memory: &Arc<Mutex<memory::Memory>>, c: &Config, en: &'a str) -> Option<(String, String, &'a str)> {
    if let Some((name, rest)) = speaker::plain_name(en) {
        // (Gamefa, F212: in the other games only their subtitles are read, where a "Name:" in front is who speaks)
        let known = (c.game() != "gta6" && !speaker::is_label(&name)) || speaker::is_known(&name) || speaker::is_role(&name) || reviewed_name(memory, c, &name).is_some() || memory.lock().unwrap_or_else(|e| e.into_inner()).knows(rest);
        if known {
            return Some((name, speaker::PLAIN_NAME_COLOR.to_string(), rest));
        }
    }
    let (read, rest) = speaker::loose_name(en)?;
    if speaker::any_language_tag(en).is_some() {
        return None;
    }
    let name = match speaker::known_name(read) {
        Some(n) => n,
        None => {
            if !memory.lock().unwrap_or_else(|e| e.into_inner()).knows(rest) {
                return None;
            }
            // (Gamefa, F175: a name read badly right after Lucia's line was taken for hers: only one something like it)
            let last = LAST_SPEAKER.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|(n, at)| at.elapsed() < Duration::from_secs(60) && speaker::closeness(n, read) >= 0.4).map(|(n, _)| n);
            last.or_else(|| speaker::letters_only(read))?
        }
    };
    Some((name, speaker::PLAIN_NAME_COLOR.to_string(), rest))
}

/// The memory's lines a reading is made of (`Memory::pieces`) as one translation: two lines one under the
/// other; the most trusted source of the two, and the first's key (told to the memory when shown).
fn pieced(memory: &Arc<Mutex<memory::Memory>>, c: &Config, en: &str, icons: &[String], phrases: &[(String, String)]) -> Option<(Segments, String, String)> {
    let m = memory.lock().unwrap_or_else(|e| e.into_inner());
    if m.lang() != c.target_lang {
        return None;
    }
    let keys = m.pieces(en)?;
    let mut segs: Segments = Vec::new();
    let (mut src, mut first) = (String::new(), String::new());
    for (i, k) in keys.iter().enumerate() {
        // (the frame's icons and colours to the line that has them: one line, both; two, the first's)
        let (icons, phrases): (&[String], &[(String, String)]) = if i == 0 { (icons, phrases) } else { (&[], &[]) };
        let (s, source, key) = m.lookup(k, icons, phrases)?;
        if i > 0 {
            segs.push(("\n".into(), None));
        } else {
            (src, first) = (source, key);
        }
        segs.extend(s);
    }
    Some((segs, src, first))
}

/// A speaker's name in front read without its colon ("Jason it's not even just the cops…"): one of the game's
/// people, one or two words, exactly, and a rest the memory knows, the whole line being none it knows.
/// (name, its colour, the rest).
fn colonless_speaker<'a>(memory: &Arc<Mutex<memory::Memory>>, c: &Config, en: &'a str) -> Option<(String, String, &'a str)> {
    let m = memory.lock().unwrap_or_else(|e| e.into_inner());
    if m.lang() != c.target_lang || m.knows(en) {
        return None;
    }
    let mut ends = en.char_indices().filter(|(_, ch)| ch.is_whitespace()).map(|(i, _)| i);
    for _ in 0..2 {
        let at = ends.next()?;
        let (name, rest) = (en[..at].trim(), en[at..].trim_start());
        if speaker::is_known(name) && rest.split_whitespace().count() >= 2 && (m.knows(rest) || m.pieces(rest).is_some()) {
            return Some((speaker::known_name(name).unwrap_or_else(|| name.to_string()), speaker::PLAIN_NAME_COLOR.to_string(), rest));
        }
    }
    None
}

/// A reviewed translation of a name alone ("Dobbs" -> "دوبس") from the downloaded translations.
fn reviewed_name(memory: &Arc<Mutex<memory::Memory>>, c: &Config, name: &str) -> Option<String> {
    let m = memory.lock().unwrap_or_else(|e| e.into_inner());
    if m.lang() != c.target_lang {
        return None;
    }
    m.get(name, &[], &[]).filter(|(_, src)| src == "reviewed").map(|(segs, _)| segs.iter().map(|s| s.0.as_str()).collect())
}

fn translate_line(
    via: &mut Via,
    c: &Config,
    memory: &Arc<Mutex<memory::Memory>>,
    en: &str,
    icons: &[String],
    phrases: &[(String, String)],
    status: &dyn Fn(String),
) -> (anyhow::Result<translate::Segments>, bool) {
    // (Gamefa PC 0.1.29: no subscription when it is required -> nothing, not even the pack on this PC)
    if crate::config::GAMEFA_NO_SUB.load(std::sync::atomic::Ordering::Relaxed) {
        return (Err(anyhow::anyhow!(crate::config::GAMEFA_NO_SUB_MSG)), false);
    }
    // (from the memory of the job's language only: just after a language switch the memory may
    // not have followed yet, and its lines would be in the other language)
    let mut remembered = {
        let m = memory.lock().unwrap_or_else(|e| e.into_inner());
        if m.lang() == c.target_lang { m.lookup(en, icons, phrases) } else { None }
    };
    // (not one that mangled a term that must stay, like GTA+ — made before terms were protected)
    if remembered.as_ref().is_some_and(|(segs, _, _)| !translate::keeps_terms(en, &segs.iter().map(|s| s.0.as_str()).collect::<String>())) {
        remembered = None;
    }
    // A hand-written phrasebook line beats a machine translation remembered earlier (only an
    // reviewed line ranks above it).
    if remembered.as_ref().is_some_and(|(_, src, _)| src != "reviewed" && src != "phrasebook") {
        if phrasebook::find(&c.game(), &c.target_lang, en, icons).is_some() {
            remembered = None; // the translator below answers from the phrasebook, and memory is updated
        }
    }
    // (a reading the memory doesn't know that is lines of its read with more around them, two lines read as
    // one, or a line cut short: those lines, not the translator's take on the whole — see Memory::pieces)
    if remembered.is_none() {
        if let Some(found) = pieced(memory, c, en, icons, phrases) {
            remembered = Some(found);
        }
    }
    let hit = remembered.is_some();
    let result = match remembered {
        Some((segs, src, key)) => {
            via.hits.push(key);
            // (coloured here when the remembered line has no colours but the game highlights a word: a
            // reviewed line only once it's up — the translator asked for its words made it wait — sent
            // again coloured: see Job::recolor)
            let recolor = via.recolor;
            let segs = match via.tr.as_deref_mut() {
                Some(tr) if src != "reviewed" || recolor => tr.recolor(c, segs, phrases, status),
                _ => segs,
            };
            Ok(translate::polite(&c.target_lang, segs))
        }
        None => match via.tr.as_deref_mut() {
            // (Gamefa PC 0.1.21: offline, only the pack on this PC)
            // 0.1.41 (owner 2026-11-24: "Windows like the phone; the lines translated online also to the server, so our
            // database grows and the offline pack gets better"): a line in no pack on this PC is still asked of gtr when the
            // internet is there (gtr keeps it in `lines` for everyone, and it comes back to every PC and phone with the next
            // hourly pack); with no internet or no answer it stays as before (never an error on the screen)
            // 0.1.42 (owner 2026-11-24: "use the games of those who play offline to make our offline pack bigger"): with no
            // internet at all, the English kept and sent to gtr when it is back (gamefa_seen); a line through: it is back
            Some(tr) if c.gamefa_offline => match tr.translate(c, en, phrases, icons, status) {
                Ok(segs) => {
                    crate::gamefa_seen::ONLINE_AGAIN.store(true, std::sync::atomic::Ordering::Relaxed);
                    Ok(segs)
                }
                Err(e) => {
                    if format!("{e:#}").contains("network error") {
                        crate::gamefa_seen::add(en);
                    }
                    Err(anyhow::anyhow!("offline: not in the pack on this PC"))
                }
            },
            Some(tr) => tr.translate(c, en, phrases, icons, status),
            None => return (Err(anyhow::anyhow!(NOT_REMEMBERED)), false),
        },
    };
    if let (false, Ok(segs)) = (hit, &result) {
        let mut m = memory.lock().unwrap_or_else(|e| e.into_inner());
        // (translated for the language in use when the job started: if the player switched since,
        // it belongs to neither memory)
        // (not one that lost a term that must stay, like GTA+: it would be turned down when reused)
        // (nor one of a line replaced on screen meanwhile)
        if m.lang() == c.target_lang && translate::keeps_terms(en, &segs.iter().map(|s| s.0.as_str()).collect::<String>()) && (via.wanted)() {
            let source = if phrasebook::find(&c.game(), &c.target_lang, en, icons).is_some() { "phrasebook" } else { c.engine.as_str() };
            m.put(en, segs, source);
        }
    }
    (result, hit)
}

/// "Press ⟦1⟧ to jump" with its icons -> ["Press ", icon 1, " to jump"]: the English line as segments,
/// each "⟦n⟧" the game's own button icon (as in the translation). A mark with no icon becomes 🎮.
pub fn english_segments(en: &str, icons: &[String]) -> Segments {
    let mut segs: Segments = Vec::new();
    let mut text = String::new();
    let mut rest = en;
    while let Some(open) = rest.find('⟦') {
        let after = &rest[open + '⟦'.len_utf8()..];
        let Some(close) = after.find('⟧') else { break };
        text.push_str(&rest[..open]);
        let icon = after[..close].parse::<usize>().ok().and_then(|n| icons.get(n.wrapping_sub(1)));
        match icon {
            Some(png) => {
                if !text.is_empty() {
                    segs.push((std::mem::take(&mut text), None));
                }
                segs.push((String::new(), Some(format!("icon:{png}"))));
            }
            None => text.push('🎮'),
        }
        rest = &after[close + '⟧'.len_utf8()..];
    }
    text.push_str(rest);
    if !text.is_empty() {
        segs.push((text, None));
    }
    segs
}

/// The game's coloured words (`phrases`: text and colour, in reading order) as coloured segments of the
/// English, as the translation has them: "Restore the engine" with "engine" in pink. Icon segments and
/// text already coloured stay as they are; a phrase not found in the text is skipped.
pub fn with_phrase_colors(segs: Segments, phrases: &[(String, String)]) -> Segments {
    let mut out = segs;
    for (phrase, color) in phrases {
        let phrase = phrase.trim();
        if phrase.is_empty() {
            continue;
        }
        let mut next: Segments = Vec::with_capacity(out.len() + 2);
        let mut done = false;
        for (text, c) in out {
            let at = if done || c.is_some() { None } else { text.find(phrase).or_else(|| text.to_lowercase().find(&phrase.to_lowercase()).filter(|&i| text.is_char_boundary(i) && text.is_char_boundary(i + phrase.len()))) };
            match at {
                Some(i) => {
                    let (before, rest) = text.split_at(i);
                    let (word, after) = rest.split_at(phrase.len());
                    if !before.is_empty() {
                        next.push((before.to_string(), None));
                    }
                    next.push((word.to_string(), Some(color.clone())));
                    if !after.is_empty() {
                        next.push((after.to_string(), None));
                    }
                    done = true;
                }
                None => next.push((text, c)),
            }
        }
        out = next;
    }
    out
}

/// "Press ⟦1⟧ to jump" -> "Press 🎮 to jump" (for showing English lines in the log).
pub fn strip_icon_tokens(s: &str) -> String {
    s.split_whitespace()
        .map(|t| if t.starts_with('⟦') && t.ends_with('⟧') { "🎮" } else { t })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod size_lock_tests {
    use super::*;

    fn measured(l: &mut SizeLock, kind: &str, v: f64) -> f64 {
        (0..SIZE_SAMPLES).map(|_| l.size(kind, v)).last().unwrap()
    }

    fn word(text: &str, line: u32, h: u32) -> Word {
        Word { text: text.into(), rect: (0, 0, 10 * text.len() as u32, h), line }
    }

    #[test]
    fn another_resolution_measures_again() {
        let mut l = SizeLock::default();
        assert!(!l.at_resolution(1920, 1080), "the first picture: nothing to forget");
        assert_eq!(measured(&mut l, "subtitles", 0.03), 0.03);
        assert_eq!(l.size("subtitles", 0.05), 0.03, "locked");
        // same resolution: kept; and a picture a pixel or two off (a phone's capture cropped) is the same
        assert!(!l.at_resolution(1920, 1080));
        assert!(!l.at_resolution(1918, 1080) && !l.at_resolution(1920, 1078) && !l.at_resolution(1922, 1082));
        assert_eq!(l.size("subtitles", 0.05), 0.03);
        assert_eq!(l.current("subtitles", Some(0.05)), Some(0.03));
        // another one: measured again on the next lines
        assert!(l.at_resolution(1280, 720));
        assert!(l.locked.is_empty());
        assert_eq!(l.current("subtitles", None), None);
        assert_eq!(l.current("subtitles", Some(0.04)), Some(0.04));
        assert_eq!(measured(&mut l, "subtitles", 0.04), 0.04);
        // no picture size (no frame yet): nothing changes
        assert!(!l.at_resolution(0, 0));
        assert_eq!(l.size("subtitles", 0.05), 0.04);
    }

    #[test]
    fn the_first_lines_have_one_size() {
        // (the first line's size, the median of the first five near it: kept, no change on screen)
        let mut l = SizeLock::default();
        let got: Vec<f64> = [0.030, 0.027, 0.032, 0.029, 0.028, 0.031].iter().map(|&v| l.size("subtitles", v)).collect();
        assert!(got.iter().all(|&v| v == 0.030), "{got:?}");
        // (a first line clearly off the others: their median from the fifth on, once)
        let mut l = SizeLock::default();
        let got: Vec<f64> = [0.040, 0.030, 0.030, 0.031, 0.029, 0.041, 0.030].iter().map(|&v| l.size("subtitles", v)).collect();
        assert_eq!(got, vec![0.040, 0.040, 0.040, 0.040, 0.030, 0.030, 0.030]);
    }

    #[test]
    fn noise_never_moves_a_locked_size() {
        let mut l = SizeLock::default();
        assert_eq!(measured(&mut l, "subtitles", 0.030), 0.030);
        // short or misread lines, five and more in a row off on one side (a relock before), mixed with
        // the locked size: it stays
        let noise = [0.023, 0.023, 0.022, 0.023, 0.023, 0.023, 0.022, 0.030, 0.029, 0.031, 0.040, 0.030, 0.030, 0.030, 0.038, 0.030];
        for v in noise.iter().chain(&[0.030; 15]) {
            assert_eq!(l.size("subtitles", *v), 0.030, "{v}");
        }
        // off on both sides in turn: not a new size
        for v in [0.022, 0.040, 0.022, 0.040, 0.022, 0.040, 0.022, 0.040, 0.022, 0.040, 0.022, 0.040, 0.022, 0.040, 0.022, 0.040] {
            assert_eq!(l.size("subtitles", v), 0.030, "{v}");
        }
        // not measured well (None): the locked size, never 0
        assert_eq!(l.size_read("subtitles", None, 0.0), 0.030);
        assert_eq!(l.size_read("subtitles", None, 0.05), 0.030);
    }

    #[test]
    fn another_subtitle_size_in_the_game_measures_again() {
        let mut l = SizeLock::default();
        assert_eq!(measured(&mut l, "subtitles", 0.030), 0.030);
        // Large picked in the game's settings (the sample line not read): most of the last lines clearly bigger
        let big = [0.037, 0.037, 0.038, 0.037, 0.037, 0.030, 0.037, 0.038];
        for v in big {
            assert_eq!(l.size("subtitles", v), 0.030, "{v}");
        }
        assert_eq!(l.size("subtitles", 0.037), 0.037, "the eighth bigger line");
        assert_eq!(l.size("subtitles", 0.030), 0.037, "locked again");
        // other kinds of text keep their own size
        assert_eq!(measured(&mut l, "help", 0.02), 0.02);
        assert_eq!(l.size("subtitles", 0.024), 0.037);
    }

    #[test]
    fn the_settings_sample_line_locks_its_size_at_once() {
        let mut l = SizeLock::default();
        assert_eq!(measured(&mut l, "subtitles", 0.035), 0.035);
        // (Large picked: half a line's drift on the way, then the sample line)
        assert_eq!(l.size("subtitles", 0.053), 0.035);
        assert_eq!(l.set("subtitles", 0.053), 0.053);
        // back to Small: the next line has it
        assert_eq!(l.set("subtitles", 0.034), 0.034);
        assert_eq!(l.size("subtitles", 0.033), 0.034);
        // (a failed reading changes nothing)
        assert_eq!(l.set("subtitles", 0.0), 0.034);
        assert!(settings_sample("This is a subtitle.") && settings_sample("This is subtitle."));
        assert!(!settings_sample("Lucia: This is a subtitle, huh?") && !settings_sample("This is it."));
    }

    #[test]
    fn sizes_saved_before_the_resolution_was_kept_stay() {
        let mut l: SizeLock = serde_json::from_str(r#"{"locked":{"subtitles":0.03}}"#).unwrap();
        assert!(!l.at_resolution(1920, 1080));
        assert_eq!(l.size("subtitles", 0.032), 0.03);
        assert_eq!(l.res, Some((1920, 1080)));
    }

    #[test]
    fn a_size_kept_from_another_source_gives_way_at_once() {
        // (text-sizes.json from another session, 32 px at 1080p; this source's lines are 25 px: the first
        // line has its own size, not the kept one and then a jump five lines later)
        let mut l: SizeLock = serde_json::from_str(r#"{"locked":{"subtitles":0.0296},"res":[1920,1080]}"#).unwrap();
        assert!(!l.at_resolution(1920, 1080));
        assert_eq!(l.current("subtitles", None), Some(0.0296), "before any line: the kept size");
        assert_eq!(l.current("subtitles", Some(0.0285)), Some(0.0296), "a line near it: the kept size");
        assert_eq!(l.current("subtitles", Some(0.0231)), Some(0.0231), "a line clearly off it: its own");
        let got: Vec<f64> = [0.0231, 0.0233, 0.0231, 0.0240, 0.0231, 0.0231].iter().map(|&v| l.size("subtitles", v)).collect();
        assert!(got.iter().all(|&v| v == 0.0231), "{got:?}");
        assert_eq!(l.locked.get("subtitles"), Some(&0.0231));
        // a line not measured well before any other: the kept size, not 0
        let mut l: SizeLock = serde_json::from_str(r#"{"locked":{"subtitles":0.0296},"res":[1920,1080]}"#).unwrap();
        assert_eq!(l.size_read("subtitles", None, 0.02), 0.0296);
        // nothing kept: the reading's own, once (then the first line measured well, near it, keeps it)
        let mut l = SizeLock::default();
        assert_eq!(l.size_read("subtitles", None, 0.025), 0.025);
        assert_eq!(l.size_read("subtitles", None, 0.020), 0.025);
        assert_eq!(l.size_read("subtitles", None, 0.0), 0.025);
    }

    #[test]
    fn the_size_is_measured_on_full_lines() {
        let fh = 1000;
        // the long words of the full lines; the short words and the short line left out
        let words = vec![
            word("Hey", 0, 20),
            word("you", 0, 24),
            word("there,", 0, 30),
            word("come", 0, 25),
            word("on!", 0, 21),
            word("OK.", 1, 40),
            word("No", 1, 40),
        ];
        assert_eq!(text_height(&words, fh, 3), Some(0.025));
        // a short reply alone: not measured
        assert_eq!(text_height(&words[5..], fh, 3), None);
        assert_eq!(text_height(&[word("we", 0, 15), word("are", 0, 15)], fh, 3), None);
        // (the settings sample line: its words of three letters or more)
        assert_eq!(text_height(&[word("This", 0, 30), word("is", 0, 22), word("a", 0, 20), word("subtitle.", 0, 31)], fh, 1), Some(0.031));
        assert_eq!(median_height(&words, fh), 0.025);
        assert_eq!(median_height(&[], fh), 0.0);
    }
}

#[cfg(test)]
mod english_icon_tests {
    use super::*;

    fn icon(n: &str) -> (String, Option<String>) {
        (String::new(), Some(format!("icon:{n}")))
    }

    #[test]
    fn the_english_keeps_its_icons() {
        let icons = vec!["1.1|data:image/png;base64,AAA".to_string(), "data:image/png;base64,BBB".to_string()];
        assert_eq!(
            english_segments("Press ⟦1⟧ to jump", &icons),
            vec![("Press ".to_string(), None), icon("1.1|data:image/png;base64,AAA"), (" to jump".to_string(), None)]
        );
        // at the start, at the end, side by side
        assert_eq!(english_segments("⟦2⟧ ⟦1⟧", &icons), vec![icon("data:image/png;base64,BBB"), (" ".to_string(), None), icon("1.1|data:image/png;base64,AAA")]);
        // a mark with no icon cut for it: the game pad, as in the text
        assert_eq!(english_segments("Hold ⟦3⟧", &icons), vec![("Hold 🎮".to_string(), None)]);
        // no marks: the line as it is
        assert_eq!(english_segments("Meet me at the docks.", &icons), vec![("Meet me at the docks.".to_string(), None)]);
        assert!(english_segments("", &icons).is_empty());
    }
}

/// The fixed words of a game page that the script or the layout's words didn't translate: each from
/// the session's translations (`cache`, filled by MENU_TEXT jobs), else the translation memory and the ready
/// translations (`known`), else the translator (`ask` queues one). Until translated, tabs,
/// buttons and the name block keep the English, and no title is drawn. Returns true while any is
/// missing.
fn localize_screen(l: &mut screens::ScreenLayout, cache: &HashMap<String, String>, known: &dyn Fn(&str) -> Option<String>, ask: &mut dyn FnMut(&str)) -> bool {
    // "MAP", "MONDAY 05:00": translated as ordinary words ("Map"), not shouted letters
    let words = |en: &str| -> String {
        if en.chars().any(|c| c.is_lowercase()) {
            return en.to_string();
        }
        en.split(' ')
            .map(|w| {
                let mut cs = w.chars();
                cs.next().map(|f| f.to_uppercase().chain(cs.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
            })
            .collect::<Vec<String>>()
            .join(" ")
    };
    let mut missing = false;
    let mut get = |en: &str, missing: &mut bool| -> Option<String> {
        let key = words(en);
        // (the memory keeps the game's lines as read: the English as it is first, then as words)
        let hit = cache.get(&key).cloned().or_else(|| known(en)).or_else(|| if key != en { known(&key) } else { None });
        if hit.is_none() {
            ask(&key);
            *missing = true;
        }
        hit
    };
    // (what the script, or the layout's words, already translated stays; the English until then)
    let untranslated = |ar: &str, en: &str| ar.is_empty() || ar == en;
    if !l.title_en.is_empty() && untranslated(&l.title_ar, &l.title_en) {
        l.title_ar = get(&l.title_en, &mut missing).unwrap_or_default();
    }
    for c in l.cards.iter_mut() {
        if c.title_fixed && c.title_ar.is_empty() {
            c.title_ar = c.title_en.clone();
        }
        if !c.title_fixed && !c.title_en.is_empty() && untranslated(&c.title_ar, &c.title_en) {
            c.title_ar = get(&c.title_en, &mut missing).unwrap_or_default();
        }
        if !c.text_en.is_empty() && untranslated(&c.text_ar, &c.text_en) {
            c.text_ar = get(&c.text_en, &mut missing).unwrap_or_default();
        }
        if !c.head_en.is_empty() && untranslated(&c.head_ar, &c.head_en) {
            c.head_ar = get(&c.head_en, &mut missing).unwrap_or_default();
        }
        for x in c.sub.iter_mut() {
            if !x.en.is_empty() && untranslated(&x.ar, &x.en) {
                x.ar = get(&x.en, &mut missing).unwrap_or_default();
            }
        }
        // (a value of numbers or money stays as it is: the script gives it back unchanged)
        for r in c.rows.iter_mut() {
            if !r.en.is_empty() && untranslated(&r.ar, &r.en) {
                r.ar = get(&r.en, &mut missing).unwrap_or_default();
            }
            if r.value_en.chars().filter(|ch| ch.is_alphabetic()).count() >= 2 && untranslated(&r.value_ar, &r.value_en) {
                r.value_ar = get(&r.value_en, &mut missing).unwrap_or_default();
            }
        }
    }
    for lb in l.labels.iter_mut() {
        if untranslated(&lb.ar, &lb.en) {
            lb.ar = get(&lb.en, &mut missing).unwrap_or_else(|| lb.en.clone());
        }
    }
    for b in l.buttons.iter_mut() {
        if untranslated(&b.ar, &b.en) {
            b.ar = get(&b.en, &mut missing).unwrap_or_else(|| b.en.clone());
        }
    }
    if let Some(p) = l.player.as_mut() {
        // line by line: what the script translated stays (a time or a number reads the same anyway)
        p.ar.resize(p.en.len(), String::new());
        for (a, e) in p.ar.iter_mut().zip(&p.en) {
            if untranslated(a, e) && e.chars().any(char::is_alphabetic) {
                *a = get(e, &mut missing).unwrap_or_else(|| e.clone());
            } else if a.is_empty() {
                *a = e.clone();
            }
        }
    }
    missing
}

/// The alongside page up now: its id, its `present` key when read, its layout, and when it was last read and
/// last missed (see `alongside_pages`).
struct Alongside {
    id: String,
    key: serde_json::Value,
    layout: screens::ScreenLayout,
    read_at: Instant,
    missed: Option<Instant>,
    /// read again once what it shows had been still a moment (see `alongside_pages`)
    settled: bool,
}
static ALONGSIDE: Mutex<Option<Alongside>> = Mutex::new(None);
/// When an alongside page was last read and found nothing (its icons there, its words not: read again later).
static ALONGSIDE_TRIED: Mutex<Option<(serde_json::Value, Instant)>> = Mutex::new(None);

/// The pages up alongside the others (`alongside: true`, the game's buttons bottom right): each frame their
/// `present` (pixels only), read when what it sees changes, at most a few times a second; gone a moment after
/// it stops seeing them. `hidden`: the page up now has its own (drawn with it). Sent as "buttons".
fn alongside_pages(ctx: &Context, c: &Config, pages: Option<&pagescript::Pages>, frame: &FrameData, ocr: &Ocr, hidden: bool, cache: &HashMap<String, String>, ask: &mut dyn FnMut(&str)) {
    let ids: Vec<String> = pages.map(|p| p.list.iter().filter(|i| i.alongside && p.page_on(&c.profile_opts, i)).map(|i| i.id.clone()).collect()).unwrap_or_default();
    let mut up = ALONGSIDE.lock().unwrap_or_else(|e| e.into_inner());
    let send = |l: Option<&screens::ScreenLayout>| {
        let v = l.and_then(|l| serde_json::to_value(l).ok());
        *ctx.live.buttons.lock().unwrap_or_else(|e| e.into_inner()) = v.clone();
        ctx.live.buttons_active.store(v.is_some(), std::sync::atomic::Ordering::Relaxed);
        ctx.sink.emit("buttons", v.unwrap_or(serde_json::Value::Null));
    };
    let (Some(p), false) = (pages, ids.is_empty()) else {
        if up.take().is_some() {
            send(None);
        }
        return;
    };
    let memory = ctx.memory.clone();
    let known = move |en: &str| -> Option<String> {
        memory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(en, &[], &[])
            .map(|(segs, _)| segs.iter().map(|s| s.0.as_str()).collect::<String>())
            .filter(|ar| !ar.trim().is_empty() && translate::keeps_terms(en, ar))
    };
    // what's there now (the page up first: its key is what it's read again by)
    let order: Vec<&String> = up.as_ref().and_then(|u| ids.iter().find(|i| **i == u.id)).into_iter().chain(ids.iter().filter(|i| up.as_ref().is_none_or(|u| u.id != **i))).collect();
    let seen = order.iter().find_map(|id| p.present(id, frame, ocr).map(|k| ((*id).clone(), k)));
    let now = Instant::now();
    match seen {
        None => {
            // (gone for a moment — a frame the icons blur in — stays up; gone for a third of a second, goes)
            if let Some(u) = up.as_mut() {
                let since = *u.missed.get_or_insert(now);
                if now.duration_since(since) >= Duration::from_millis(350) {
                    *up = None;
                    send(None);
                }
            }
        }
        Some((id, key)) => {
            let same = up.as_ref().is_some_and(|u| u.id == id && u.key == key);
            if same {
                let u = up.as_mut().expect("checked");
                u.missed = None;
                // Read once more when it has been the same a moment: a change is read at once, often mid-animation
                // (switching a menu's tab: the buttons fading from white to grey, a word read beside the wrong icon),
                // and a reading taken then stayed until the next change.
                if !u.settled && now.duration_since(u.read_at) >= Duration::from_millis(700) {
                    u.settled = true;
                    if let Some(mut l) = p.read(&id, frame, ocr, &key) {
                        localize_screen(&mut l, cache, &known, ask);
                        if l != u.layout {
                            u.layout = l;
                            if !hidden {
                                send(Some(&u.layout));
                            }
                        }
                    }
                }
                // (words translated since: shown now)
                let waiting = u.layout.buttons.iter().any(|b| b.ar.is_empty() || b.ar == b.en);
                if waiting {
                    let mut l = u.layout.clone();
                    localize_screen(&mut l, cache, &known, ask);
                    if l != u.layout {
                        u.layout = l;
                        if !hidden {
                            send(Some(&u.layout));
                        }
                    }
                }
            } else {
                // something else there: read again (not more than every 300 ms; a reading that found nothing, again
                // in a second and a half)
                let recent = up.as_ref().is_some_and(|u| now.duration_since(u.read_at) < Duration::from_millis(300));
                let tried = ALONGSIDE_TRIED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(k, at)| *k == key && now.duration_since(*at) < Duration::from_millis(1500));
                if !recent && !tried {
                    match p.read(&id, frame, ocr, &key) {
                        Some(mut l) => {
                            localize_screen(&mut l, cache, &known, ask);
                            if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                                eprintln!("[page] alongside {id}: {:?}", l.buttons.iter().map(|b| (&b.en, &b.ar)).collect::<Vec<_>>());
                            }
                            *up = Some(Alongside { id, key, layout: l, read_at: now, missed: None, settled: false });
                        }
                        None => {
                            *ALONGSIDE_TRIED.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, now));
                            if up.take().is_some() {
                                send(None);
                            }
                            return;
                        }
                    }
                }
            }
        }
    }
    // shown, unless the page up has its own
    let shown = ctx.live.buttons_active.load(std::sync::atomic::Ordering::Relaxed);
    match up.as_ref() {
        Some(u) if !hidden => {
            if !shown || ctx.live.buttons.lock().unwrap_or_else(|e| e.into_inner()).as_ref() != serde_json::to_value(&u.layout).ok().as_ref() {
                send(Some(&u.layout));
            }
        }
        _ if shown => send(None),
        _ => {}
    }
}

/// Take the profile page down right away (the game's own page is gone).
fn hide_screen(sink: &dyn Sink, shared: &Live, latest: &Mutex<HashMap<String, u64>>, screen: &mut Option<screens::ScreenLayout>) {
    *screen = None;
    // its reason may still be with the translator: translate_loop drops it when it comes
    latest.lock().unwrap_or_else(|e| e.into_inner()).remove(SCREEN_REASON);
    shared.screen_active.store(false, std::sync::atomic::Ordering::Relaxed);
    *shared.screen.lock().unwrap_or_else(|e| e.into_inner()) = None;
    shared.screen_private.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *shared.screen_reason.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::json!([]);
    sink.emit("screen", serde_json::Value::Null);
}

/// Shortest time a line may be missed before it counts as gone (ms). A subtitle drops out of a reading
/// now and then (bright ground behind it, the text fading, a frame the stream dropped); ended after
/// 100 ms, it came back as a new line that had to settle again, and a short subtitle could be gone
/// before its translation, which the memory had, was shown.
// (Gamefa 2026-12-07, owner: "the blinking"): 500 ms, a subtitle missed a moment no longer ends and comes back
pub(crate) const DROPOUT_FLOOR_MS: u64 = 500;

/// When an area's English counts as gone: lines that stack up after the dropout floor at least; an
/// instruction stays up and is read over every kind of ground: 350 ms at least.
pub(crate) fn clear_ms_for(stacks: bool, clear_after_ms: u64) -> u64 {
    if stacks { clear_after_ms.max(DROPOUT_FLOOR_MS) } else { clear_after_ms.max(350) }
}

#[cfg(test)]
mod english_color_tests {
    #[test]
    fn a_short_dropout_never_ends_a_line() {
        // the old default, 100 ms: a subtitle missed for a moment stays up
        assert_eq!(super::clear_ms_for(true, 100), super::DROPOUT_FLOOR_MS);
        assert_eq!(super::clear_ms_for(true, 300), super::DROPOUT_FLOOR_MS);
        assert_eq!(super::clear_ms_for(false, 100), 350);
        assert_eq!(super::clear_ms_for(false, 900), 900);
    }

    use super::*;

    #[test]
    fn the_games_coloured_words_are_coloured_in_the_english() {
        let segs = with_phrase_colors(english_segments("Restore the engine", &[]), &[("engine".into(), "#ff86bf".into())]);
        assert_eq!(segs, vec![("Restore the ".to_string(), None), ("engine".to_string(), Some("#ff86bf".to_string()))]);
    }

    #[test]
    fn icons_stay_and_a_phrase_not_found_is_skipped() {
        let icons = vec!["data:x".to_string()];
        let segs = with_phrase_colors(english_segments("Press ⟦1⟧ to follow Nate", &icons), &[("Nate".into(), "#ff86bf".into()), ("Lucia".into(), "#ff86bf".into())]);
        assert_eq!(segs, vec![("Press ".to_string(), None), (String::new(), Some("icon:data:x".to_string())), (" to follow ".to_string(), None), ("Nate".to_string(), Some("#ff86bf".to_string()))]);
    }
}

#[cfg(test)]
mod localize_screen_tests {
    use super::*;

    #[test]
    fn the_maps_box_takes_known_translations_before_the_translator() {
        let mut l = screens::ScreenLayout {
            cards: vec![screens::Card {
                twin: true,
                head_en: "DUNK'S ROBBERY TIPS".into(),
                title_en: "LOST VISTA".into(),
                text_en: "There's a stash of pills somewhere.".into(),
                sub: vec![screens::CardLine { en: "Come back at night".into(), ..Default::default() }],
                rows: vec![
                    screens::CardRow { en: "SECURITY".into(), ar: "الحراسة".into(), value_en: "LOW".into(), ..Default::default() },
                    screens::CardRow { en: "TAKE VALUE".into(), value_en: "$1,000 - $10,000".into(), value_ar: "$1,000 - $10,000".into(), ..Default::default() },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        // this session's translations first, then the memory (the ready translations), the rest asked for
        let cache: HashMap<String, String> = [("Lost Vista".to_string(), "لوست فيستا".to_string())].into();
        let known = |en: &str| -> Option<String> {
            match en {
                "There's a stash of pills somewhere." => Some("هناك مخبأ حبوب في مكان ما.".into()),
                "Low" => Some("منخفض".into()),
                _ => None,
            }
        };
        let mut asked = Vec::new();
        let missing = localize_screen(&mut l, &cache, &known, &mut |en: &str| asked.push(en.to_string()));
        let c = &l.cards[0];
        assert_eq!(c.title_ar, "لوست فيستا");
        assert_eq!(c.text_ar, "هناك مخبأ حبوب في مكان ما.");
        assert_eq!(c.rows[0].ar, "الحراسة", "the script's own word stays");
        assert_eq!(c.rows[0].value_ar, "منخفض");
        assert_eq!(c.rows[1].value_ar, "$1,000 - $10,000", "money isn't sent");
        assert!(missing);
        assert_eq!(asked, ["Dunk's Robbery Tips", "Come back at night", "Take Value"]);
        // a place's name, fixed by the script: kept as it is, never asked for
        let mut l = screens::ScreenLayout { cards: vec![screens::Card { twin: true, title_en: "GAME HORDE".into(), title_ar: "GAME HORDE".into(), title_fixed: true, ..Default::default() }], ..Default::default() };
        let mut asked = Vec::new();
        localize_screen(&mut l, &cache, &known, &mut |en: &str| asked.push(en.to_string()));
        assert_eq!(l.cards[0].title_ar, "GAME HORDE");
        assert!(asked.is_empty());
    }
}

#[cfg(test)]
mod line_slot_tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    const A: &str = "Lucia: Get in the car, now.";
    const B: &str = "Jason: Okay, okay, I'm coming.";
    const C: &str = "Lucia: Drive to the motel.";

    #[test]
    fn a_line_alone_is_at_the_bottom() {
        let mut k = LineSlots::default();
        let (slots, run) = k.assign(&lines(&[A]), Instant::now());
        assert_eq!((slots, run), (vec![0], 1));
    }

    #[test]
    fn a_line_added_below_goes_on_top_and_the_first_stays() {
        let t = Instant::now();
        let mut k = LineSlots::default();
        k.assign(&lines(&[A]), t);
        // B comes under A in the game (A slides up): A keeps slot 0, B's translation above it
        let (slots, run) = k.assign(&lines(&[A, B]), t + ms(2000));
        assert_eq!((slots, run), (vec![0, 1], 1));
        // and the next one above those
        assert_eq!(k.assign(&lines(&[A, B, C]), t + ms(4000)).0, vec![0, 1, 2]);
    }

    #[test]
    fn the_first_gone_leaves_the_next_where_it_is() {
        let t = Instant::now();
        let mut k = LineSlots::default();
        k.assign(&lines(&[A]), t);
        k.assign(&lines(&[A, B]), t + ms(2000));
        // A leaves the top: B stays in slot 1, slot 0 empty under it
        assert_eq!(k.assign(&lines(&[B]), t + ms(4000)), (vec![1], 1));
        // long after, still there; a new line goes on top of it
        assert_eq!(k.assign(&lines(&[B]), t + ms(9000)), (vec![1], 1));
        assert_eq!(k.assign(&lines(&[B, C]), t + ms(9500)), (vec![1, 2], 1));
        // B gone too: C where it was
        assert_eq!(k.assign(&lines(&[C]), t + ms(11000)), (vec![2], 1));
    }

    #[test]
    fn a_line_missed_for_a_moment_comes_back_to_its_place() {
        let t = Instant::now();
        let mut k = LineSlots::default();
        k.assign(&lines(&[A, B]), t);
        // A read badly, then not at all for a frame, then again: always slot 0, B always slot 1
        assert_eq!(k.assign(&lines(&["Lucia: Get in the car. now", B]), t + ms(100)).0, vec![0, 1]);
        assert_eq!(k.assign(&lines(&[B]), t + ms(200)).0, vec![1]);
        assert_eq!(k.assign(&lines(&[A, "Jason: 0kay, okay, I'm comimg."]), t + ms(400)), (vec![0, 1], 1));
        // the top line missed for a moment: a new line doesn't take its place, and it comes back to it
        assert_eq!(k.assign(&lines(&[A]), t + ms(500)).0, vec![0]);
        assert_eq!(k.assign(&lines(&[A, C]), t + ms(600)).0, vec![0, 2]);
        assert_eq!(k.assign(&lines(&[A, B, C]), t + ms(700)).0, vec![0, 1, 2]);
    }

    #[test]
    fn a_line_gone_for_good_frees_its_place_on_top() {
        let t = Instant::now();
        let mut k = LineSlots::default();
        k.assign(&lines(&[A, B]), t);
        k.assign(&lines(&[A]), t + ms(100));
        // B gone longer than a misreading: the next line takes the place above A again
        k.assign(&lines(&[A]), t + ms(2000));
        assert_eq!(k.assign(&lines(&[A, C]), t + ms(2100)).0, vec![0, 1]);
    }

    #[test]
    fn a_block_of_new_lines_starts_again_at_the_bottom() {
        let t = Instant::now();
        let mut k = LineSlots::default();
        k.assign(&lines(&[A]), t);
        k.assign(&lines(&[A, B]), t + ms(1000));
        // the next line replaced them all (or the area was cleared): from slot 0, a new run
        assert_eq!(k.assign(&lines(&[C]), t + ms(2000)), (vec![0], 2));
        k.clear();
        assert_eq!(k.assign(&lines(&[A]), t + ms(5000)).0, vec![0]);
    }

    #[test]
    fn a_line_joined_by_the_next_keeps_its_place() {
        let t = Instant::now();
        let mut k = LineSlots::default();
        k.assign(&lines(&[A]), t);
        // (the same speaker going on: one part, read as A and more)
        assert_eq!(k.assign(&lines(&["Lucia: Get in the car, now. Hurry up!"]), t + ms(1500)), (vec![0], 1));
    }

    #[test]
    fn a_translation_in_parts_has_a_slot_for_each() {
        let t = Instant::now();
        let mut k = LineSlots::default();
        let ev = |en: Segments, ar: Segments| TranslationEvent {
            area: "subtitles".into(), en: String::new(), en_segments: en, segments: ar, stats: String::new(), error: None,
            line_h: 0.0, text_box: None, game_box: None, cached: false, at: 0, slots: Vec::new(), slot_run: 0, lines: Vec::new(),
        };
        let s = |t: &str| (t.to_string(), None);
        let one = ev(vec![s(A)], vec![s("اركبي السيارة")]);
        assert_eq!(slots_for(&mut k, &TranslationEvent { en: A.into(), ..one }, t).0, vec![0]);
        let two = ev(vec![s(A), s("\n"), s(B)], vec![s("اركبي السيارة"), s("\n"), ("حسنًا".into(), Some("dim".into()))]);
        assert_eq!(slots_for(&mut k, &two, t + ms(1000)).0, vec![0, 1]);
        // (parts that don't pair up: one slot for all of it)
        let odd = ev(vec![s(A), s("\n"), s(B)], vec![s("اركبي السيارة حسنًا")]);
        assert_eq!(slots_for(&mut k, &TranslationEvent { en: format!("{A} {B}"), ..odd }, t + ms(2000)).0.len(), 1);
    }
}

#[cfg(test)]
mod dropped_word_tests {
    use super::*;

    #[test]
    fn a_reading_with_a_word_missing_is_the_same_line() {
        assert!(words_dropped("Boobie: yo!", "Boobie: 'Ey, yo!"));
        assert!(words_dropped("Boobie: yo!", "Boobie: Ey yo!"));
        assert!(words_dropped("Jason: I ain't finished.", "Jason: Boobie, I ain't finished."));
        // another speaker, a word that isn't in the line, or too little of it: not the same
        assert!(!words_dropped("Mike: yo!", "Boobie: Ey yo!"));
        assert!(!words_dropped("Boobie: no!", "Boobie: Ey yo!"));
        assert!(!words_dropped("Jason: No.", "Jason: I said no to that, man."));
        assert!(!words_dropped("Boobie: Ey yo!", "Boobie: Ey yo!"));
    }
}

#[cfg(test)]
mod phone_page_tests {
    use super::*;
    use crate::phone_read::Item;

    /// A phone's reading for the overlay: a message the memory knows comes from it, with no translator asked;
    /// one that can't be translated (a translator with no server set) stays in English, in its place; an
    /// attachment's name stays as the game writes it; a label and the chat's title aren't shown.
    #[test]
    fn a_phone_s_messages_are_translated_the_memory_first() {
        let tmp = std::env::temp_dir().join(format!("vi-phone-page-{}", std::process::id()));
        let memory = Arc::new(Mutex::new(memory::Memory::load(tmp.clone(), "ar")));
        memory.lock().unwrap_or_else(|e| e.into_inner()).put("Thanks man.", &vec![("شكرًا يا رجل.".to_string(), None)], "reviewed");
        let mut c = Config::default();
        c.engine = "libre".into();
        let item = |k: &'static str, from: &str, en: &str| Item { k, from: from.into(), color: if from.is_empty() { String::new() } else { "#5c8259".into() }, en: en.into(), emojis: Vec::new(), top: 0.0, left: 0.0 };
        let items = vec![item("label", "", "???"), item("msg", "Jason", "Thanks man."), item("me", "", "All good here."), item("card", "", "Buckskin Swamp")];
        let v = phone_page(&c, &memory, tmp.clone(), "Moses Watkins, Jason, L…".into(), items).unwrap();
        let got: Vec<(&str, &str)> = v["items"].as_array().unwrap().iter().map(|i| (i["k"].as_str().unwrap(), i["text"].as_str().unwrap())).collect();
        assert_eq!(got, [("msg", "شكرًا يا رجل."), ("me", "All good here."), ("card", "Buckskin Swamp")]);
        assert_eq!(v["items"][0]["color"], "#5c8259");
        assert_ne!(v["items"][0]["from"], "Jason", "the sender's name in the language's letters");
        assert_eq!(v["title"], "", "no chat title: the bubbles only");
        // (nothing translated at all: why, not a screen of English)
        assert!(phone_page(&c, &memory, tmp.clone(), String::new(), vec![item("msg", "", "All good here.")]).is_err());
        let _ = std::fs::remove_dir_all(tmp);
    }
}

/// A word drawn light on dark (a subtitle on the game's box), not dark on light (a phone's screen): the light pixels
/// a minority in its box — its mean brighter than its median, the box's ground.
fn light_on_dark(cr: &Crop, r: (u32, u32, u32, u32)) -> bool {
    let (x0, y0) = (r.0.min(cr.w), r.1.min(cr.h));
    let (x1, y1) = ((r.0 + r.2).min(cr.w), (r.1 + r.3).min(cr.h));
    let mut lum: Vec<u32> = Vec::new();
    for y in (y0..y1).step_by(2) {
        for x in (x0..x1).step_by(2) {
            let i = ((y * cr.w + x) * 4) as usize;
            let (a, b, c) = (cr.rgba[i] as u32, cr.rgba[i + 1] as u32, cr.rgba[i + 2] as u32);
            lum.push((a * 299 + b * 587 + c * 114) / 1000);
        }
    }
    if lum.len() < 8 {
        return true;
    }
    let mean = lum.iter().sum::<u32>() as f64 / lum.len() as f64;
    lum.sort_unstable();
    let median = lum[lum.len() / 2] as f64;
    mean > median + 4.0
}

/// Each area's last reading by the accurate reader: the picture's fingerprint then, its words, and when.
static LAST_READ: Mutex<Option<HashMap<String, (Vec<u8>, Vec<ocr::Word>, bool, Instant)>>> = Mutex::new(None);

/// The area's picture, coarsely: the mean light of each of 64 × 8 cells (a line of text changed, its cells change).
fn read_print(rgba: &[u8], fw: u32, fh: u32, a: &crate::config::Area) -> Vec<u8> {
    let (cols, rows) = (64u32, 8u32);
    let x0 = (a.x.clamp(0.0, 1.0) * fw as f64) as u32;
    let y0 = (a.y.clamp(0.0, 1.0) * fh as f64) as u32;
    let w = ((a.w * fw as f64) as u32).min(fw.saturating_sub(x0)).max(cols);
    let h = ((a.h * fh as f64) as u32).min(fh.saturating_sub(y0)).max(rows);
    let mut out = Vec::with_capacity((cols * rows) as usize);
    for j in 0..rows {
        for i in 0..cols {
            let (cx0, cx1) = (x0 + i * w / cols, x0 + (i + 1) * w / cols);
            let (cy0, cy1) = (y0 + j * h / rows, y0 + (j + 1) * h / rows);
            let (mut sum, mut n) = (0u32, 0u32);
            for y in (cy0..cy1.min(fh)).step_by(2) {
                for x in (cx0..cx1.min(fw)).step_by(2) {
                    let k = ((y * fw + x) * 4) as usize;
                    sum += (rgba[k] as u32 * 3 + rgba[k + 1] as u32 * 6 + rgba[k + 2] as u32) / 10;
                    n += 1;
                }
            }
            out.push((sum / n.max(1)) as u8);
        }
    }
    out
}

/// The area's words from its last reading, while its picture is still the same (and that reading under two seconds
/// old: read anew now and then all the same).
fn same_read(id: &str, rgba: &[u8], fw: u32, fh: u32, a: &crate::config::Area) -> Option<(Vec<ocr::Word>, bool)> {
    let last = LAST_READ.lock().unwrap_or_else(|e| e.into_inner());
    let (print, words, sure, at) = last.as_ref()?.get(id)?;
    if at.elapsed() > Duration::from_secs(2) {
        return None;
    }
    let now = read_print(rgba, fw, fh, a);
    if now.len() != print.len() {
        return None;
    }
    let (sum, most) = now.iter().zip(print).fold((0u32, 0u8), |(s, m), (x, y)| (s + x.abs_diff(*y) as u32, m.max(x.abs_diff(*y))));
    (sum as f64 / now.len() as f64 <= 2.0 && most <= 18).then(|| (words.clone(), *sure))
}

fn keep_read(id: &str, rgba: &[u8], fw: u32, fh: u32, a: &crate::config::Area, words: &[ocr::Word], sure: bool) {
    let print = read_print(rgba, fw, fh, a);
    LAST_READ.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id.to_string(), (print, words.to_vec(), sure, Instant::now()));
}

/// A line's lone letter at its start or end, next to a word of two letters or more: a frame's edge read as a letter
/// ("m Cut the power"), not "a" or "I" (a word of their own).
fn drop_frame_letters(mut words: Vec<ocr::Word>) -> Vec<ocr::Word> {
    let lone = |w: &ocr::Word| {
        let t = w.text.trim();
        t.chars().count() == 1 && t.chars().all(|c| c.is_alphabetic()) && t != "a" && t != "A" && t != "I"
    };
    let lines: std::collections::BTreeSet<u32> = words.iter().map(|w| w.line).collect();
    for l in lines {
        let mut idx: Vec<usize> = (0..words.len()).filter(|&i| words[i].line == l).collect();
        if idx.len() < 2 {
            continue;
        }
        idx.sort_by_key(|&i| words[i].rect.0);
        let (first, last) = (idx[0], idx[idx.len() - 1]);
        let mut gone = Vec::new();
        if lone(&words[first]) && words[idx[1]].text.chars().count() >= 2 {
            gone.push(first);
        }
        if lone(&words[last]) && words[idx[idx.len() - 2]].text.chars().count() >= 2 {
            gone.push(last);
        }
        gone.sort_unstable();
        for i in gone.into_iter().rev() {
            words.remove(i);
        }
    }
    words
}

/// (Gamefa, F176: «ل فقط جیسون») A character's round mark before their name on a card, read as its letter: "J Jason only".
fn drop_icon_letters(words: Vec<ocr::Word>) -> Vec<ocr::Word> {
    let mark = |i: usize| {
        let (a, b) = (words[i].text.trim_matches(|c: char| !c.is_alphanumeric()), words.get(i + 1));
        let first = a.chars().next().filter(|c| c.is_ascii_uppercase() && a.len() == 1);
        first.is_some_and(|f| b.is_some_and(|b| b.line == words[i].line && b.text.chars().count() >= 4 && b.text.starts_with(f)))
    };
    let keep: Vec<bool> = (0..words.len()).map(|i| !mark(i)).collect();
    words.into_iter().zip(keep).filter(|(_, k)| *k).map(|(w, _)| w).collect()
}

/// The lines of a block above its first "Name:" line left out (short ones that no `knows`: a brand, a sign).
fn drop_nameless_top(words: Vec<ocr::Word>, knows: &dyn Fn(&str) -> bool) -> Vec<ocr::Word> {
    let n = words.iter().map(|w| w.line + 1).max().unwrap_or(0);
    let line = |l: u32| ocr::clean(&words.iter().filter(|w| w.line == l).cloned().collect::<Vec<_>>());
    let Some(first) = (0..n).find(|&l| ocr::split_name(&line(l)).is_some()).filter(|f| *f > 0) else { return words };
    let gone: Vec<u32> = (0..first).filter(|&l| { let t = line(l); t.split_whitespace().count() <= 3 && !knows(&t) }).collect();
    if gone.is_empty() {
        return words;
    }
    words.into_iter().filter(|w| !gone.contains(&w.line)).map(|w| ocr::Word { line: w.line - gone.iter().filter(|g| **g < w.line).count() as u32, ..w }).collect()
}

/// Gamefa (owner 2026-12-04, F108 «er» beside a Persian subtitle; F110 «@ جدا بشید و @ یواش‌تر برید»): a Persian line's
/// leftovers of the reading: a lone lowercase Latin piece of 1-3 letters at a line's start or end ("er" of "later"), and
/// the "@" / "©" / "®" OCR makes of a button icon. Only in Persian text: English lines are as read.
/// Gamefa: a translation with no Persian (or Arabic) letter in it, several English words: not translated.
pub(crate) fn still_english(segs: &Segments) -> bool {
    let t: String = segs.iter().filter(|(_, c)| !c.as_deref().is_some_and(|c| c.starts_with("icon:"))).map(|(t, _)| t.as_str()).collect::<Vec<_>>().join(" ");
    english_text(&t)
}

/// Gamefa (owner 2026-12-17, F169): words that begin in the middle of a sentence: a card's text cut by an area's edge.
fn cut_piece(t: &str) -> bool {
    t.chars().find(|c| c.is_alphanumeric()).is_some_and(|c| c.is_ascii_lowercase())
}

/// A mission card's words, not a sign's (F172): "TALK TO BOOBIE Jason only, Boobie has work for you. …".
fn mission_card_text(t: &str) -> bool {
    let words: Vec<&str> = t.split_whitespace().filter(|w| w.chars().any(|c| c.is_alphabetic())).collect();
    let lower = words.iter().filter(|w| w.chars().filter(|c| c.is_ascii_lowercase()).count() >= 2).count();
    let caps = words.first().is_some_and(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 2 && !w.chars().any(|c| c.is_lowercase()));
    !cut_piece(t) && (caps && words.len() >= 4 && lower >= 2 || words.len() >= 7 && lower >= 4 && ocr::reads_as_sentences(t))
}

/// Whether `t` is only a part of what's read in `whole`: its words, one after another.
fn piece_of(t: &str, whole: &str) -> bool {
    let words = |t: &str| -> Vec<String> { t.split_whitespace().map(|w| w.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>()).filter(|w| !w.is_empty()).collect() };
    let (t, whole) = (words(t), words(whole));
    !t.is_empty() && t.len() < whole.len() && whole.windows(t.len()).any(|w| w == t)
}

/// Gamefa (owner 2026-12-18, F184: "Help Mih" up in English as the mission line, "Help Mia" read with a wrong letter
/// and given back as it was): in the instructions and the subtitles, where no car's or place's name stands alone, two
/// English words are enough. A car's "Declasse Yosemite 1500" stays a translation elsewhere (still_english).
pub(crate) fn short_english(segs: &Segments) -> bool {
    let t: String = segs.iter().filter(|(_, c)| !c.as_deref().is_some_and(|c| c.starts_with("icon:"))).map(|(t, _)| t.as_str()).collect::<Vec<_>>().join(" ");
    let t = t.split_once(':').filter(|(n, _)| n.chars().count() <= 30).map_or(t.as_str(), |(_, said)| said);
    !t.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)) && t.split_whitespace().filter(|w| w.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 3).count() >= 2
}

/// `still_english` of a plain text.
pub(crate) fn english_text(t: &str) -> bool {
    // (F166: the speaker's name is in Persian whatever became of the line: only what's said is looked at)
    let t = t.split_once(':').filter(|(n, _)| n.chars().count() <= 30).map_or(t, |(_, said)| said);
    if t.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)) {
        return false;
    }
    // (F169: two words are enough when they're the middle of a sentence, "him at"; "OK", "GTA$ 500", a car's name stay)
    (t.split_whitespace().count() >= 2 && cut_piece(t)) || t.split_whitespace().filter(|w| w.chars().filter(|c| c.is_ascii_lowercase()).count() >= 2).count() >= 3
}

/// Gamefa (owner 2026-12-16: "the dialogues must not come twice either"): a line up twice in one block, the same Persian
/// under itself (a line read in two ways across two parts of the picture): once. A short one ("نه!") may well be said twice.
fn one_of_each(segs: &mut Segments, en: &mut Segments) {
    let lines = |s: &Segments| -> Vec<Segments> {
        let mut out: Vec<Segments> = vec![Vec::new()];
        for x in s {
            if x.0 == "\n" && x.1.is_none() {
                out.push(Vec::new());
            } else {
                out.last_mut().unwrap().push(x.clone());
            }
        }
        out
    };
    let key = |l: &Segments| l.iter().filter(|(_, c)| !c.as_deref().is_some_and(|c| c.starts_with("icon:"))).flat_map(|(t, _)| t.chars()).filter(|c| c.is_alphanumeric()).collect::<String>();
    let all = lines(segs);
    let keys: Vec<String> = all.iter().map(key).collect();
    let keep: Vec<bool> = keys.iter().enumerate().map(|(i, k)| k.chars().count() < 10 || !keys[..i].contains(k)).collect();
    if keep.iter().all(|k| *k) {
        return;
    }
    let only = |all: Vec<Segments>| all.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(l, _)| l).collect::<Vec<_>>().join(&("\n".to_string(), None));
    let en_all = lines(en);
    if en_all.len() == all.len() {
        *en = only(en_all);
    }
    *segs = only(all);
}

/// Gamefa, F197 (owner 2026-12-21: a message's notice translated twice, in the bubble like the game's and in the notices'
/// dark box over it): the message bubble seen `ago` with box `r` and English `en`, and the notices' (or a card's) reading
/// `text` with its words' boxes (picture pixels): the same message when it was seen within BUBBLE_HOLD and the reading has
/// its words or lies mostly over its box. The bubble's translation stays up that long (PHONE_HOLD_MS) after a frame
/// misses it; the notices' area took the words in that time and put them up a second time.
const BUBBLE_HOLD: Duration = Duration::from_millis(4000);
fn bubble_lately(ago: Duration, r: (u32, u32, u32, u32), en: &str, text: &str, boxes: &[(f64, f64, f64, f64)]) -> bool {
    if ago > BUBBLE_HOLD || text.trim().is_empty() {
        return false;
    }
    let inside = |&(x, y, w, h): &(f64, f64, f64, f64)| {
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        cx >= r.0 as f64 - 12.0 && cx <= (r.0 + r.2) as f64 + 12.0 && cy >= r.1 as f64 - 12.0 && cy <= (r.1 + r.3) as f64 + 12.0
    };
    same_words(text, en) || (!boxes.is_empty() && boxes.iter().filter(|b| inside(b)).count() * 2 > boxes.len())
}

/// Gamefa, F164: one reading's words are mostly the other's (a name or a word more or less).
fn same_words(a: &str, b: &str) -> bool {
    let set = |s: &str| -> std::collections::HashSet<String> {
        s.split_whitespace().map(|w| w.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>()).filter(|w| w.len() >= 2).collect()
    };
    let (a, b) = (set(a), set(b));
    let few = a.len().min(b.len());
    few > 0 && a.intersection(&b).count() * 10 >= few * 6
}

/// Gamefa, F161/F163: the PS5's own menu over the game.
fn ps5_menu_words(t: &str) -> bool {
    let t = t.to_lowercase();
    ["discover more", "new tips available", "view objectives", "track your progress", "remote play connected", "to take over control"].iter().any(|p| t.contains(p))
}

fn gamefa_tidy(segs: &mut [(String, Option<String>)]) {
    let persian = |t: &str| t.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c));
    if !segs.iter().any(|(t, c)| !c.as_deref().is_some_and(|c| c.starts_with("icon:")) && persian(t)) {
        return;
    }
    let stray = |w: &str| {
        let core = w.trim_matches(|c: char| c.is_ascii_punctuation());
        matches!(core, "@" | "©" | "®") || (w.chars().count() <= 4 && !core.is_empty() && core.chars().count() <= 3 && core.chars().all(|c| c.is_ascii_lowercase()))
    };
    let icon_only = |w: &str| matches!(w.trim_matches(|c: char| c.is_ascii_punctuation() && c != '@'), "@" | "©" | "®");
    let n = segs.len();
    for (i, (t, c)) in segs.iter_mut().enumerate() {
        if c.as_deref().is_some_and(|c| c.starts_with("icon:")) {
            continue;
        }
        let lines: Vec<String> = t
            .split('\n')
            .map(|l| {
                let mut w: Vec<&str> = l.split(' ').collect();
                // (the icon marks anywhere; a Latin piece only at the line's very start or end, of a Persian line)
                w.retain(|x| !icon_only(x));
                if persian(l) {
                    if i + 1 == n || l.len() < t.len() {
                        while w.len() > 1 && w.last().is_some_and(|x| stray(x)) {
                            w.pop();
                        }
                    }
                    if i == 0 || l.len() < t.len() {
                        while w.len() > 1 && w.first().is_some_and(|x| stray(x)) {
                            w.remove(0);
                        }
                    }
                }
                w.join(" ")
            })
            .collect();
        let j = lines.join("\n");
        if j != *t {
            *t = j;
        }
    }
}

#[cfg(test)]
mod gamefa_tidy_tests {
    use super::gamefa_tidy;
    fn run(v: &[&str]) -> Vec<String> {
        let mut s: Vec<(String, Option<String>)> = v.iter().map(|t| (t.to_string(), None)).collect();
        gamefa_tidy(&mut s);
        s.into_iter().map(|x| x.0).collect()
    }
    #[test]
    fn a_line_once_in_its_block() {
        let s = |t: &[&str]| t.iter().map(|t| (t.to_string(), None)).collect::<crate::translate::Segments>();
        let (mut fa, mut en) = (s(&["جیسون: ", "بهترین لحظه‌م نبود", "\n", "لوسیا: باشه", "\n", "جیسون: بهترین لحظه‌م نبود."]), s(&["Jason: That wasn't my finest hour", "\n", "Lucia: Okay", "\n", "Jason: That wasnt my finest hour."]));
        super::one_of_each(&mut fa, &mut en);
        assert_eq!((fa, en), (s(&["جیسون: ", "بهترین لحظه‌م نبود", "\n", "لوسیا: باشه"]), s(&["Jason: That wasn't my finest hour", "\n", "Lucia: Okay"])));
        let (mut fa, mut en) = (s(&["نه!", "\n", "نه!"]), s(&["No!", "\n", "No!"]));
        super::one_of_each(&mut fa, &mut en);
        assert_eq!(fa.len(), 3);
    }
    #[test]
    fn words_of_the_picture_over_a_named_line_go() {
        use super::{drop_icon_letters, drop_nameless_top};
        use crate::ocr;
        let w = |t: &str, line: u32| t.split(' ').enumerate().map(|(i, t)| ocr::Word { text: t.into(), rect: (i as u32 * 40, line * 40, 38, 24), line }).collect::<Vec<_>>();
        let two = |a: &str, b: &str| [w(a, 0), w(b, 1)].concat();
        let no = |_: &str| false;
        assert_eq!(ocr::clean(&drop_nameless_top(two("ERIS ERIS", "Tyrone: you feel me?"), &no)), "Tyrone: you feel me?");
        assert_eq!(drop_nameless_top(two("ERIS ERIS", "Tyrone: you feel me?"), &no)[0].line, 0);
        // (a speaker's line over another's, a line going on under its name, a line the memory has: all stay)
        for (a, b) in [("Jason: Hello?", "Lucia: Hey."), ("Yasmani: You don't mind, Boobie gave me", "And Lucia's."), ("what do you want from me", "Lucia: Hey.")] {
            assert_eq!(drop_nameless_top(two(a, b), &no).len(), two(a, b).len());
        }
        assert_eq!(ocr::clean(&drop_icon_letters(w("TALK TO BOOBIE J Jason only, I said I will", 0))), "TALK TO BOOBIE Jason only, I said I will");
        assert_eq!(drop_nameless_top(two("Come on!", "Lucia: Hey."), &|_| true).len(), 4);
    }

    #[test]
    fn one_text_one_translation() {
        use super::{ps5_menu_words, same_words, short_english, still_english};
        let s = |t: &str| vec![(t.to_string(), None)];
        assert!(still_english(&s("Vicki, Jason, Lucia thanks again for everythin... Donnie L mk how it goes Messages")));
        assert!(still_english(&[("هلیفکس:".to_string(), Some("#8ceeff".into())), (" I intend to what's what for you and let you know.".to_string(), None)].to_vec()));
        assert!(!still_english(&s("لوسیا: اوه لعنتی")));
        // (F169: a piece of the mission's card in the car card's area)
        assert!(still_english(&s("him at")) && !still_english(&s("Declasse Yosemite 1500")));
        assert!(short_english(&s("Help Mih")) && !short_english(&s("به میا کمک کن")) && !short_english(&s("OK")) && !short_english(&s("GTA$ 500")));
        assert!(super::piece_of("him at", "TALK TO BOOBIE Jason only Boobie has work for you. Go see him at the Jack of Hearts."));
        assert!(!super::piece_of("DECLASSE YOSEMITE 1500", "Go see him at the Jack of Hearts.") && !super::piece_of("him at", "him at"));
        for sign in ["moment", "Drink in every moment", "JOY E a E NOS", "a moment.", "Vice City Transit Patriot BEER"] {
            assert!(!super::mission_card_text(sign), "{sign}");
        }
        assert!(super::mission_card_text("TALK TO BOOBIE Jason only Boobie has work for you. Go see him at the Jack of Hearts."));
        assert!(super::mission_card_text("ROB A STORE Rob the store."));
        assert!(super::cut_piece("him at") && !super::cut_piece("Declasse Yosemite") && !super::cut_piece("1500 hp"));
        assert!(!still_english(&s("ویکی، thanks again for everything")) && !still_english(&s("OK")) && !still_english(&s("GTA$ 500")));
        let lucia = "Lucia Hey man, we're in Vice now, let us know if you've got anything cooking.";
        assert!(same_words(lucia, "Hey man, we're in Vice now, let us know if you've got anything cooking."));
        assert!(same_words("Vicki", "Vicki good luck out there gangstaz.") && !same_words("Bulldog Coupe Top speed", lucia) && !same_words("", lucia));
        assert!(ps5_menu_words("New Tips Available Discover More") && !ps5_menu_words("Throw money to the dancers"));
    }

    /// Gamefa, F197 (owner 2026-12-21): a message's notice translated twice, in the bubble and in the notices' dark box over
    /// it. The bubble seen a moment ago (a frame missed it) still holds its words and its place; not after BUBBLE_HOLD, nor
    /// another notice elsewhere.
    #[test]
    fn f197_the_bubble_a_moment_ago_still_holds_its_message() {
        use super::bubble_lately;
        use std::time::Duration;
        let en = "yooo jason! I told u I was serious man when u coming thru to help me with my ride?";
        let r = (1010, 597, 246, 104);
        let read = "Yago yooo jason! I told u I was serious man when u coming thru to help me with my ride?";
        assert!(bubble_lately(Duration::from_millis(800), r, en, read, &[]));
        // (read a little differently, but over its place)
        assert!(bubble_lately(Duration::from_millis(1500), r, en, "Yaqo vooo iason! ltold u", &[(1030.0, 640.0, 120.0, 14.0), (1030.0, 660.0, 150.0, 14.0)]));
        assert!(!bubble_lately(Duration::from_millis(4500), r, en, read, &[]));
        assert!(!bubble_lately(Duration::from_millis(500), r, en, "Map updated", &[(1110.0, 185.0, 110.0, 16.0)]));
        assert!(!bubble_lately(Duration::from_millis(500), r, en, "", &[]));
    }

    #[test]
    fn tidy() {
        assert_eq!(run(&["غریبه: ", "آره، بقیه تازه رسیدن اونجا. er"]), vec!["غریبه: ", "آره، بقیه تازه رسیدن اونجا."]);
        assert_eq!(run(&["@ جدا بشید و @ یواش‌تر برید"]), vec!["جدا بشید و یواش‌تر برید"]);
        assert_eq!(run(&["Hold on er"]), vec!["Hold on er"]);
        assert_eq!(run(&["با PS5 بازی کن"]), vec!["با PS5 بازی کن"]);
    }
}

#[cfg(test)]
mod dump_hit_tests {
    use super::*;

    fn memory_with(lines: &[(&str, &str)], name: &str) -> Arc<Mutex<memory::Memory>> {
        let tmp = std::env::temp_dir().join(format!("vi-dump-hits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut m = memory::Memory::load(tmp, "ar");
        let entries = lines
            .iter()
            .enumerate()
            .map(|(i, (en, ar))| memory::Entry { en: memory::key_of(en), ar: ar.to_string(), source: "reviewed".into(), n: Some(i as u64), ..Default::default() })
            .collect();
        m.set_shared("ar", entries);
        Arc::new(Mutex::new(m))
    }

    fn text(segs: &Segments) -> String {
        segs.iter().map(|s| s.0.as_str()).collect()
    }

    #[test]
    fn the_whole_block_before_its_parts_and_a_junk_last_part_left_out() {
        let known = ["Same thing that happened to everyone else in here. I had a shitty day.", "Right, baby? She's fine.", "Get in.", "Now."];
        let knows = |l: &str| known.iter().any(|k| memory::key_of(k) == memory::key_of(l));
        let parts = |ps: &[&str]| ps.iter().map(|p| (p.to_string(), 1.0)).collect::<Vec<_>>();
        // a two-sentence line, split at its line end: as one
        let en = "Same thing that happened to everyone else in here. I had a shitty day.";
        assert_eq!(block_parts(&knows, en, parts(&["Same thing that happened to everyone else in here.", "I had a shitty day."])), (en.to_string(), Vec::new()));
        // a misread last word read as another line: left out
        let (en, ps) = block_parts(&knows, "Right, baby? She's fine. Nient", parts(&["Right, baby? She's fine.", "Nient"]));
        assert_eq!((en.as_str(), ps.len()), ("Right, baby? She's fine.", 0));
        // two lines that are each known: as they are
        let (_, ps) = block_parts(&knows, "Get in. Now.", parts(&["Get in.", "Now."]));
        assert_eq!(ps.len(), 2);
        // a part known only with the one before it: joined
        let (_, ps) = block_parts(&knows, "x", parts(&["Same thing that happened to everyone else", "in here. I had a shitty day.", "Get in."]));
        assert_eq!(ps.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["Same thing that happened to everyone else in here. I had a shitty day.", "Get in."]);
    }

    #[test]
    fn a_hud_notice_is_not_a_subtitle() {
        assert!(hud_notice("COLLECTION GONE FISHIN'"));
        assert!(hud_notice("!IOOKER"));
        assert!(!hud_notice("NO!"));
        assert!(!hud_notice("Lucia: Get in the car."));
    }

    #[test]
    fn garbled_names_and_tags_find_the_dump_line_from_the_memory_alone() {
        let memory = memory_with(&[("Get in the car.", "اركب السيارة.")], "names");
        let c = Config { target_lang: "ar".into(), ..Config::default() };
        let spoken = |en: &str| {
            let mut via = Via::memory();
            let (r, hit) = translate_spoken(&mut via, &c, &memory, en, &[], &[], &|_| {});
            (r.map(|s| text(&s)), hit, via.hits)
        };
        let (r, hit, hits) = spoken("|ason: Get in the car.");
        assert_eq!((r.unwrap().as_str(), hit), ("جيسون: اركب السيارة.", true));
        assert_eq!(hits, vec!["get in the car".to_string()]);
        assert_eq!(spoken("lucia: Get in the car.").0.unwrap(), "لوسيا: اركب السيارة.");
        assert_eq!(spoken("Lucia : Get in the car.").0.unwrap(), "لوسيا: اركب السيارة.");
        // a name nobody knows, the rest a dump line: a name in front, the dump's line
        let (r, hit, _) = spoken("San4San: Get in the car.");
        assert!(hit && r.unwrap().ends_with(": اركب السيارة."));
        // tags, garbled or not; an unknown language: the speech alone
        assert_eq!(spoken("Elli Italian: Get in the car.").0.unwrap(), "بالإيطالية: اركب السيارة.");
        assert_eq!(spoken("Unknown Language: Get in the car.").0.unwrap(), "اركب السيارة.");
        // not in the memory: left to the translator
        let (r, hit, _) = spoken("Something nobody said.");
        assert!(!hit && r.unwrap_err().to_string() == NOT_REMEMBERED);
        let m = memory.lock().unwrap_or_else(|e| e.into_inner());
        assert!(known_reading(&m, "subtitles", "|ason: Get in the car."));
        assert!(known_reading(&m, "subtitles", "Jason:Get in the car."));
    }

    #[test]
    fn a_known_line_goes_straight_to_the_presenter_and_the_next_one_is_expected() {
        let memory = memory_with(&[("Anything good in there?", "أي شيء جيد هناك؟"), ("Yeah, like seven things my dumbass lawyer missed out.", "نعم، سبعة أشياء فوّتها محاميّ الغبي."), ("Figures.", "طبيعي.")], "send");
        let tmp = std::env::temp_dir().join(format!("vi-dump-hits-send-{}", std::process::id()));
        let c = Config { target_lang: "ar".into(), ..Config::default() };
        let ctx = Context { cfg: Arc::new(Mutex::new(c.clone())), live: Arc::new(Live::default()), memory: memory.clone(), sink: Arc::new(crate::NoSink), paths: Paths { data: tmp.clone(), db: tmp.clone(), config: tmp.join("config.json") } };
        let (ptx, prx) = mpsc::channel();
        let (jtx, jrx) = mpsc::channel();
        let job = |seq: u64, en: &str, look: Vec<String>| Job { area: "subtitles".into(), seq, en: en.into(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look, recolor: false };
        send_line(&ctx, &c, &ptx, &jtx, job(1, "Anything good in there?", Vec::new()));
        match prx.try_recv() {
            Ok(PMsg::Ready { ev, .. }) => assert!(ev.cached && text(&ev.segments) == "أي شيء جيد هناك؟"),
            _ => panic!("a hit goes to the presenter"),
        }
        assert!(jrx.try_recv().is_err(), "no translator job for a hit");
        // the next line, read in part: taken for the expected line, its whole Arabic shown
        let look = {
            let m = memory.lock().unwrap_or_else(|e| e.into_inner());
            assert!(known_reading(&m, "subtitles", "Yeah, like seven things my"));
            expected_line(&m, "subtitles", "Yeah, like seven things my").unwrap()
        };
        send_line(&ctx, &c, &ptx, &jtx, job(2, "Yeah, like seven things my", vec![look]));
        match prx.try_recv() {
            Ok(PMsg::Ready { ev, .. }) => assert_eq!(text(&ev.segments), "نعم، سبعة أشياء فوّتها محاميّ الغبي."),
            _ => panic!("the expected line goes to the presenter"),
        }
        // a line the memory hasn't got: to the translator
        send_line(&ctx, &c, &ptx, &jtx, job(3, "Something nobody said.", Vec::new()));
        assert!(prx.try_recv().is_err() && jrx.try_recv().is_ok());
    }
}

/// Gamefa, F213 (owner 2026-12-23: "some of Red Dead's dialogues are not translated"): the other games' lines are new to the server the
/// first time they are said, a second or three each.
#[cfg(test)]
mod quick_talk_tests {
    use super::*;
    use std::io::{BufRead, Read, Write};

    /// A server that takes `ms` for each line; it tells how many it was asked.
    fn slow_server(ms: u64) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let seen = seen.clone();
                std::thread::spawn(move || {
                    let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                    let mut s = s;
                    loop {
                        let mut n = 0;
                        loop {
                            let mut h = String::new();
                            if r.read_line(&mut h).unwrap_or(0) == 0 {
                                return;
                            }
                            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                                n = v.trim().parse().unwrap();
                            }
                            if h.trim().is_empty() {
                                break;
                            }
                        }
                        let mut b = vec![0; n];
                        r.read_exact(&mut b).unwrap();
                        let v: serde_json::Value = serde_json::from_slice(&b).unwrap();
                        let en: Vec<String> = v["q"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect();
                        seen.lock().unwrap().extend(en.clone());
                        std::thread::sleep(Duration::from_millis(ms));
                        let out = serde_json::json!({ "translatedText": en.iter().map(|t| format!("جمله {}", t.len())).collect::<Vec<_>>() }).to_string();
                        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{out}", out.len());
                    }
                });
            }
        });
        (url, asked)
    }

    const TALK: [&str; 6] = [
        "He's been gambling, and drinking, and other things...",
        "he wasn't always this way. But...",
        "He's drinking and gambling more than ever,",
        "pawning things off left and right,",
        "mixing with bad people.",
        "I should have asked someone else to help me...",
    ];

    /// The lines said `every` ms, each replacing the one before; what the server was asked, and what went to the presenter in order.
    fn say(game: &str, every: u64, server_ms: u64) -> (Vec<String>, Vec<u64>) {
        let (url, asked) = slow_server(server_ms);
        let tmp = std::env::temp_dir().join(format!("vi-quick-{game}-{every}-{}", std::process::id()));
        let c = Config { target_lang: "fa".into(), engine: "libre".into(), libre_url: url, profile: game.into(), ..Config::default() };
        assert_eq!(c.game(), game);
        let memory = Arc::new(Mutex::new(memory::Memory::load(tmp.clone(), "fa")));
        let ctx = Context { cfg: Arc::new(Mutex::new(c.clone())), live: Arc::new(Live::default()), memory, sink: Arc::new(crate::NoSink), paths: Paths { data: tmp.clone(), db: tmp.join("db"), config: tmp.join("c.json") } };
        let latest = Arc::new(Mutex::new(HashMap::new()));
        let (ptx, prx) = mpsc::channel();
        let (jtx, jrx) = mpsc::channel();
        {
            let (c2, l, p) = (ctx.clone(), latest.clone(), ptx.clone());
            std::thread::spawn(move || translate_loop(c2, l, jrx, p));
        }
        for (i, en) in TALK.iter().enumerate() {
            let seq = i as u64 + 1;
            latest.lock().unwrap().insert("subtitles".to_string(), seq);
            send_line(&ctx, &c, &ptx, &jtx, Job { area: "subtitles".into(), seq, en: en.to_string(), phrases: Vec::new(), icons: Vec::new(), line_h: 0.0, en_start: Instant::now(), text_box: None, game_box: None, parts: Vec::new(), look: Vec::new(), recolor: false });
            std::thread::sleep(Duration::from_millis(every));
        }
        std::thread::sleep(Duration::from_millis(server_ms + 400));
        let shown = prx.try_iter().filter_map(|m| if let PMsg::Ready { seq, .. } = m { Some(seq) } else { None }).collect();
        let _ = std::fs::remove_dir_all(&tmp);
        let asked = asked.lock().unwrap().clone();
        (asked, shown)
    }

    #[test]
    fn f213_quick_lines_of_the_other_games_are_all_translated() {
        // (Mary in Saint Denis: a line a second, the server's answer after two)
        let (asked, mut shown) = say("rdr2", 200, 500);
        assert_eq!(asked.len(), TALK.len(), "every line is asked: {asked:?}");
        shown.sort_unstable();
        assert_eq!(shown, [1, 2, 3, 4, 5, 6], "and every one comes back to the presenter");
    }

    /// F263 (#1759, a talk's answer in the phone's own clumsy words for as long as it was up, the server's there a moment later): asked
    /// again after 4 and 12 seconds, no more; the server's takes its place and is then left alone.
    #[test]
    fn f263_a_menus_rough_words_are_asked_again() {
        let mut m = HashMap::new();
        let t = Instant::now();
        m.insert("I doubt it.".to_string(), (t, 1u8));
        assert!(rough_again(&mut m, t + ms(3900)).is_empty());
        assert_eq!(rough_again(&mut m, t + ms(4000)), ["I doubt it."]);
        assert!(rough_again(&mut m, t + ms(4100)).is_empty(), "on its way");
        m.insert("I doubt it.".to_string(), (t + ms(5000), 2));
        assert!(rough_again(&mut m, t + ms(12000)).is_empty());
        assert_eq!(rough_again(&mut m, t + ms(17000)).len(), 1);
        m.insert("I doubt it.".to_string(), (t + ms(18000), 3));
        assert!(rough_again(&mut m, t + ms(99000)).is_empty(), "no internet: no more than that");
        m.clear();
        for i in 0..9 {
            m.insert(format!("line {i}"), (t, 1));
        }
        assert_eq!([4000, 4100, 4200, 4300].map(|n| rough_again(&mut m, t + ms(n)).len()), [4, 4, 1, 0]);
    }

    /// GTA VI as before: one at a time, a line replaced meanwhile not asked for (its lines are on the device).
    #[test]
    fn f213_gta_vi_is_as_before() {
        let (asked, shown) = say("gta6", 200, 500);
        assert!(asked.len() < TALK.len() && shown.len() <= asked.len(), "{asked:?} {shown:?}");
        assert_eq!(shown.last(), Some(&6), "the line on screen is");
    }

    const A: &str = "subtitles";
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Late lines go up one after the other, each long enough to read, never over a newer one.
    #[test]
    fn f213_late_lines_follow_each_other() {
        let t = Instant::now();
        let mut p = Presenter { follow: true, ..Presenter::default() };
        // line 1 at 0, line 2 at 1 s, line 3 at 2 s; each translation takes 1.4 s
        p.ended(A, 1, t + ms(1000));
        assert!(!p.too_late(A, 1, t + ms(1400)));
        assert!(p.ready(A, 1, t));
        assert_eq!(p.tick(t + ms(1400)), vec![Act::Show { area: A.into(), seq: 1 }]);
        assert!(p.tick(t + ms(2200)).is_empty(), "up while the next one is on its way");
        p.ended(A, 2, t + ms(2000));
        assert!(p.ready(A, 2, t + ms(1000)));
        assert_eq!(p.tick(t + ms(2400)), vec![Act::Show { area: A.into(), seq: 2 }]);
        assert!(p.ready(A, 3, t + ms(2000)));
        assert!(p.tick(t + ms(2900)).is_empty(), "line 2 has its moment");
        assert_eq!(p.tick(t + ms(3000)), vec![Act::Show { area: A.into(), seq: 3 }]);
        // an older one that comes back only now
        assert!(!p.ready(A, 2, t + ms(1000)));
        // the last one, its English gone at 5 s: as ever
        p.ended(A, 3, t + ms(5000));
        assert!(p.tick(t + ms(5900)).is_empty());
        assert_eq!(p.tick(t + ms(6000)), vec![Act::Hide { area: A.into() }]);
        // a line up for 1.2 s whose translation comes 1 s after it went, nothing after it: up for 1.2 s; one 3 s late is not shown
        p.ended(A, 4, t + ms(8200));
        assert!(p.ready(A, 4, t + ms(7000)));
        assert_eq!(p.tick(t + ms(9200)), vec![Act::Show { area: A.into(), seq: 4 }]);
        assert!(p.tick(t + ms(10_300)).is_empty());
        assert_eq!(p.tick(t + ms(10_400)), vec![Act::Hide { area: A.into() }]);
        assert!(p.too_late(A, 4, t + ms(10_701)));
    }
}

#[cfg(test)]
mod broken_reading_tests {
    use super::*;

    struct Heard(Mutex<Vec<(String, serde_json::Value)>>);
    impl Sink for Heard {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).push((event.to_string(), payload));
        }
    }

    /// Gamefa, owner 2026-12-16, F157: the map's tabs stayed over the game: a reading that broke while a page was up.
    #[test]
    fn a_page_up_when_a_reading_breaks_is_taken_down_by_the_next() {
        let dir = std::env::temp_dir().join(format!("gf-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let heard = Arc::new(Heard(Mutex::new(Vec::new())));
        let live: Arc<Live> = Default::default();
        let ctx = Context {
            cfg: Arc::new(Mutex::new(Config::default())),
            live: live.clone(),
            memory: Arc::new(Mutex::new(memory::Memory::load(dir.clone(), "fa"))),
            sink: heard.clone(),
            paths: Paths { db: dir.join("db"), config: dir.join("c.json"), data: dir.clone() },
        };
        let mut r = start(ctx);
        *live.screen.lock().unwrap_or_else(|e| e.into_inner()) = Some(serde_json::json!({ "id": "gta6_pause" }));
        live.screen_active.store(true, std::sync::atomic::Ordering::Relaxed);
        // (as a panic leaves it)
        r.state = None;
        r.step(Input::Nothing);
        assert!(live.screen.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        assert!(!live.screen_active.load(std::sync::atomic::Ordering::Relaxed));
        assert!(heard.0.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(e, p)| e == "screen" && p.is_null()));
        // and the reading goes on
        assert!(r.state.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod still_tests {
    use super::*;

    /// 0.2.31, "the messages blink"
    #[test]
    fn the_same_bubble_is_not_drawn_anew() {
        let b = |ar: &str, x: f64, png: &str| serde_json::json!({ "rect": [x, 0.9, 0.2, 0.08], "name": "یاسمانی", "ar": ar, "bg": "#cccccc", "avatar": png });
        assert!(same_bubble(&b("سلام", 0.78, "a"), &b("سلام", 0.785, "b")));
        assert!(!same_bubble(&b("سلام", 0.78, "a"), &b("خداحافظ", 0.78, "a")));
        assert!(!same_bubble(&b("سلام", 0.78, "a"), &b("سلام", 0.70, "a")));
        assert!(!same_bubble(&serde_json::Value::Null, &b("سلام", 0.78, "a")));
        let chat = serde_json::json!({ "items": [{ "k": "photo", "en": "" }, { "k": "msg", "en": "Want me to come?" }, { "k": "me", "en": "1." }] });
        assert_eq!(chat_words(&chat), vec!["want me to come?"]);
    }
}

/// Gamefa, F231 / F232 (owner 2026-12-24, films F214-F217): the subtitles jumped and changed their looks.
#[cfg(test)]
mod f231_a_line_stays_where_and_as_it_is {
    use super::*;

    fn fa(t: &str) -> Segments {
        vec![(t.to_string(), None)]
    }
    fn grey(t: &str) -> Segments {
        vec![(t.to_string(), Some("dim".into()))]
    }
    fn v(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }
    fn up(c: &Column) -> Vec<(u64, String, bool)> {
        c.up.iter().map(|l| (l.id, l.fa.iter().map(|s| s.0.as_str()).collect(), is_grey(&l.fa))).collect()
    }
    const RAUL: &str = "Raul: That is unfortunate... she have somewhere more important to be, huh?";
    const STAFF: &str = "Staff Member: No. No, no, no, no. Not at all.";
    const GUARD: &str = "Guard: In Spanish: 'Cause he only fought last week. Last week we thought he was dead.";
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_new_line_leaves_the_one_up_alone() {
        let (mut c, t) = (Column::default(), Instant::now());
        c.put(v(&[RAUL]), vec![fa("یک")], true, t);
        c.put(v(&[RAUL, STAFF]), vec![grey("یک"), fa("دو")], true, t + ms(100));
        // (its number, its words and its looks as they were: the game's grey doesn't come over it)
        assert_eq!(up(&c), [(1, "یک".into(), false), (2, "دو".into(), false)]);
        // the first is over: a moment longer (a reading may have missed it), then gone; the other stays the same
        c.put(v(&[STAFF]), vec![fa("دو")], true, t + ms(400));
        assert_eq!(up(&c).len(), 2);
        assert!(!c.drop_gone(t + ms(600)) && c.drop_gone(t + ms(950)));
        assert_eq!(up(&c), [(2, "دو".into(), false)]);
        // it was only missed: back in its place
        c.put(v(&[RAUL, STAFF]), vec![grey("یک"), fa("دو")], true, t + ms(2000));
        c.put(v(&[STAFF]), vec![fa("دو")], true, t + ms(2100));
        c.put(v(&[RAUL, STAFF]), vec![grey("یک"), fa("دو")], true, t + ms(2300));
        assert_eq!(up(&c).iter().map(|l| l.0).collect::<Vec<_>>(), [3, 2]);
        // something new said: the ones over go at once
        c.put(v(&[STAFF]), vec![fa("دو")], true, t + ms(2400));
        c.put(v(&["Raul: Yeah. Yeah, yeah."]), vec![fa("سه")], true, t + ms(2500));
        assert_eq!(up(&c), [(4, "سه".into(), false)]);
    }

    #[test]
    fn other_readings_of_a_line_change_nothing() {
        let (mut c, t) = (Column::default(), Instant::now());
        c.put(v(&[GUARD]), vec![fa("نگهبان: یک")], true, t);
        // its name missed, in two parts; whole again with another translation; grey beside the next speaker's
        c.put(v(&["In Spanish: 'Cause he only fought last week.", "Last week we thought he was dead."]), vec![fa("دو"), fa("سه")], true, t + ms(300));
        c.put(v(&[GUARD]), vec![fa("نگهبان: چهار")], true, t + ms(600));
        assert_eq!(up(&c), [(1, "نگهبان: یک".into(), false)]);
        c.put(v(&[GUARD, "Jason: Go get her, just be firm and direct."]), vec![grey("نگهبان: چهار"), fa("پنج")], true, t + ms(900));
        assert_eq!(up(&c), [(1, "نگهبان: یک".into(), false), (2, "پنج".into(), false)]);
        // (a letter of the name wrong: "Guaro:")
        c.put(v(&[&GUARD.replace("Guard", "Guaro"), "Jason: Go get her, just be firm and direct."]), vec![fa("گوارو: شش"), fa("پنج")], true, t + ms(1200));
        assert_eq!(up(&c)[0], (1, "نگهبان: یک".into(), false));
    }

    #[test]
    fn a_line_read_right_later_is_put_right_once() {
        let (mut c, t) = (Column::default(), Instant::now());
        c.put(v(&["Jason: Go get hen, just be firm and direct."]), vec![grey("مرغ رو بگیر")], false, t);
        c.put(v(&["Jason: Go get her, just be firm and direct."]), vec![fa("برو سراغش")], true, t + ms(300));
        assert_eq!(up(&c), [(1, "برو سراغش".into(), true)]);
        c.put(v(&["Jason: Go get hen, just be firm and direct."]), vec![fa("مرغ رو بگیر")], false, t + ms(600));
        c.put(v(&["Jason: Go get her, just be firm and direct."]), vec![fa("برو دنبالش")], true, t + ms(900));
        assert_eq!(up(&c), [(1, "برو سراغش".into(), true)]);
    }

    #[test]
    fn what_a_reading_adds_does_go_up() {
        let (mut c, t) = (Column::default(), Instant::now());
        // read without its name first (no voice for it): its name once it's read, the same line
        c.put(v(&["In Spanish: 'Cause he only fought last week.", "Last week we thought he was dead."]), vec![fa("دو"), fa("سه")], true, t);
        c.put(v(&[GUARD]), vec![fa("نگهبان: یک")], true, t + ms(300));
        assert_eq!(up(&c).iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["نگهبان: یک"]);
        // a line still coming in, and its translation come later
        let (mut c, t) = (Column::default(), Instant::now());
        c.put(v(&["Jason: Go get her,"]), vec![fa("یک")], true, t);
        c.put(v(&["Jason: Go get her, just be firm and direct."]), vec![fa("یک دو")], true, t + ms(200));
        assert_eq!(up(&c), [(1, "یک دو".into(), false)]);
        c.put(v(&["Jason: Go get her, just be firm and direct.", STAFF]), vec![fa("یک دو"), Vec::new()], true, t + ms(400));
        c.put(v(&["Jason: Go get her, just be firm and direct.", STAFF]), vec![fa("یک دو"), fa("سه")], true, t + ms(600));
        assert_eq!(up(&c), [(1, "یک دو".into(), false), (2, "سه".into(), false)]);
        // two speakers, the same word: two lines
        let mut c = Column::default();
        c.put(v(&["Jason: Yeah."]), vec![fa("آره")], true, t);
        c.put(v(&["Jason: Yeah.", "Lucia: Yeah."]), vec![fa("آره"), fa("آره دیگه")], true, t + ms(300));
        assert_eq!(up(&c).len(), 2);
        c.put(v(&["Lucia: Yeah."]), vec![fa("آره دیگه")], true, t + ms(500));
        c.drop_gone(t + ms(1100));
        assert_eq!(up(&c), [(2, "آره دیگه".into(), false)]);
    }

    #[test]
    fn a_row_read_alone_is_not_a_new_line() {
        let up = v(&["Guard: In Spanish: I don't think I'm gonna put my money on him", "tonight."]);
        assert!(still_that_line(&v(&["tonight."]), &up));
        assert!(still_that_line(&v(&["In Spanish: I don't think I'm gonna put my money on him", "tonight."]), &up));
        assert!(still_that_line(&v(&["think I'm gonna put my money on him", "tonight."]), &up));
        // another line, one with a name, a word of the middle of it, names switched off in the game
        assert!(!still_that_line(&v(&["Go get her, just be firm and direct."]), &up));
        assert!(!still_that_line(&v(&["Jason: tonight."]), &up));
        assert!(!still_that_line(&v(&["money"]), &up) && !still_that_line(&[], &up));
        assert!(!still_that_line(&v(&["tonight."]), &v(&["I don't think I'm gonna put my money on him", "tonight."])));
    }

    #[test]
    fn the_event_has_a_number_for_each_line() {
        let mut c = Column::default();
        let mut ev = TranslationEvent {
            area: "subtitles".into(), en: format!("{RAUL} {STAFF}"), en_segments: vec![(RAUL.into(), None), ("\n".into(), None), (STAFF.into(), None)],
            segments: vec![("یک".into(), Some("dim".into())), ("\n".into(), None), ("دو".into(), None)], stats: String::new(), error: None,
            line_h: 0.0, text_box: None, game_box: None, cached: false, at: 0, slots: Vec::new(), slot_run: 0, lines: Vec::new(),
        };
        put_in_column(&mut c, &mut ev, Instant::now());
        assert_eq!((ev.lines.clone(), split_parts(&ev.segments), split_parts(&ev.en_segments)), (vec![1, 2], v(&["یک", "دو"]), v(&[RAUL, STAFF])));
        // the subtitles at their own place keep to it: GTA VI's; following the game's lines, as they did
        let mut cfg = Config::default();
        cfg.normalize();
        assert_eq!((keep_of(&cfg, "subtitles"), keep_of(&cfg, "instructions")), (Keep::Fixed, Keep::No));
    }
}

#[cfg(test)]
mod f233_a_phone_just_raised {
    use super::*;

    #[test]
    fn nothing_new_over_it_for_a_moment() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        let m = |seen: u64| PhoneMaybe { from: t, seen: at(seen), watch: Default::default() };
        assert!(maybe_phone(Some(&m(400)), at(500)));
        // a light wall there all along, one gone from the picture, none: the cards are read as ever
        assert!(!maybe_phone(Some(&m(2600)), at(2600)) && !maybe_phone(Some(&m(400)), at(1200)) && !maybe_phone(None, t));
    }

    #[test]
    fn a_groups_chat_has_exit() {
        let b = |l: &[&str]| l.iter().map(|t| ((0, 0, 0, 0), t.to_string())).collect::<Vec<_>>();
        use crate::phone::{phone_buttons, way_out};
        assert!(phone_buttons(&b(&["SCROLL", "EXIT"])) && phone_buttons(&b(&["SCROL"])) && phone_buttons(&b(&["SELECT", "EXIT"])));
        assert!(!phone_buttons(&b(&["EXIT"])) && !phone_buttons(&b(&["SELECT"])) && !phone_buttons(&b(&["SKIP"])));
        assert!(way_out(&b(&["BACK"]), || false) && way_out(&b(&["EXIT"]), || true) && !way_out(&b(&["EXIT"]), || false) && !way_out(&b(&["SKIP"]), || true));
    }
}
