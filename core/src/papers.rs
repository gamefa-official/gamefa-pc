//! Gamefa (owner 2026-12-23, F208, F209, support #1491: "for Resident Evil Requiem these translated too"): what Resident Evil Requiem
//! writes outside its subtitles. A file's page in the middle ("Investigation Report", 2/8), the panel on the right of a thing looked at
//! ("Wrenwood City Guide"), the line under a thing in the hand ("Let's talk. Room 204."), a thing's own card ("Ada pendant"). Told by the
//! game's own signs (the row of buttons at the bottom, the panel's round button), read once they stand still, their Persian put where
//! the picture is free: never on the English. Measured on four screenshots at 16:9 (the owner's two, a player's, one from Steam).

use crate::doctext::{Block, same_rows};
use crate::ocr::Word;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const STILL: Duration = Duration::from_millis(250);
const GONE: Duration = Duration::from_millis(500);
/// A sign that turned out to be none of these is looked at again at most this often; a thing in the hand (it turns, its line changes) too.
const AGAIN: Duration = Duration::from_millis(1200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// a file's page: its text down the middle
    File,
    /// the panel on the right
    Panel,
    /// a thing in the hand: the line under it
    Line,
    /// a thing in the hand: its card on the right
    Card,
    /// The Witcher 3 (witcher.rs): a character, a beast or a quest, its text down the right
    Story,
    /// its books in the glossary: the text in the middle
    Book,
    /// one too long for the room beside it: its Persian over the English
    LongBook,
    /// a note opened in the world, in a frame in the middle
    Note,
    /// the answers to choose from in a talk
    Answers,
}

impl Kind {
    /// Where its Persian goes (x, y, w, h, parts of the picture): beside or under the English.
    pub fn place(self, blocks: &[Block], fh: u32) -> [f64; 4] {
        let low = blocks.iter().map(|b| b.bottom).max().unwrap_or(0) as f64 / fh.max(1) as f64;
        match self {
            Kind::File => [0.722, 0.15, 0.258, 0.78],
            Kind::Panel => [0.03, 0.17, 0.34, 0.70],
            Kind::Line => {
                let y = (low + 0.012).min(0.84);
                [0.14, y, 0.72, 0.925 - y]
            }
            Kind::Card => [0.664, 0.795, 0.262, 0.155],
            // (over the figure in the middle, or the list of what was done for a quest)
            Kind::Story => [0.368, 0.205, 0.288, 0.70],
            Kind::Book => [0.803, 0.205, 0.182, 0.70],
            Kind::LongBook => [0.392, 0.205, 0.415, 0.70],
            Kind::Note => [0.692, 0.125, 0.29, 0.70],
            // (left of them, each beside its own)
            Kind::Answers => [0.27, 0.50, 0.335, 0.33],
        }
    }

    pub fn look(self) -> &'static str {
        match self {
            Kind::File => "page",
            Kind::Panel => "panel",
            Kind::Line => "line",
            Kind::Card => "card",
            Kind::Story | Kind::LongBook => "cover",
            Kind::Book | Kind::Note => "page",
            Kind::Answers => "answers",
        }
    }

    /// It takes the whole picture: nothing written on it is a subtitle.
    pub fn whole(self) -> bool {
        matches!(self, Kind::File | Kind::Story | Kind::Book | Kind::LongBook | Kind::Note)
    }
}

pub(crate) fn lum(rgba: &[u8], i: usize) -> i32 {
    (rgba[i] as i32 * 299 + rgba[i + 1] as i32 * 587 + rgba[i + 2] as i32 * 114) / 1000
}

/// The row of buttons: where it may be written (x, y, w, h).
pub const ROW: (f64, f64, f64, f64) = (0.26, 0.925, 0.48, 0.068);
/// Everything a page may have to say.
pub const PAGE: (f64, f64, f64, f64) = (0.12, 0.13, 0.86, 0.79);

fn columns(rgba: &[u8], fw: u32, fh: u32, (x, y, w, h): (f64, f64, f64, f64)) -> Vec<u16> {
    let (x0, x1, y0, y1) = ((x * fw as f64) as u32, ((x + w) * fw as f64) as u32, (y * fh as f64) as u32, ((y + h) * fh as f64) as u32);
    (x0..x1.min(fw)).step_by(4).map(|x| (y0..y1.min(fh)).filter(|&y| lum(rgba, ((y * fw + x) * 4) as usize) >= 150).count() as u16).collect()
}

fn lines_of(rgba: &[u8], fw: u32, fh: u32, (x, y, w, h): (f64, f64, f64, f64)) -> Vec<u16> {
    let (x0, x1, y0, y1) = ((x * fw as f64) as u32, ((x + w) * fw as f64) as u32, (y * fh as f64) as u32, ((y + h) * fh as f64) as u32);
    (y0..y1.min(fh)).step_by(2).map(|y| (x0..x1.min(fw)).step_by(2).filter(|&x| lum(rgba, ((y * fw + x) * 4) as usize) >= 165).count() as u16).collect()
}

/// Light writing in the row of buttons, and no more than writing: its columns, to know it again.
fn row_of(rgba: &[u8], fw: u32, fh: u32) -> Option<Vec<u16>> {
    let c = columns(rgba, fw, fh, ROW);
    let (ink, high) = (c.iter().map(|&n| n as u32).sum::<u32>(), (ROW.3 * fh as f64) as u32);
    let inked = c.iter().filter(|&&n| n > 0).count();
    // ("Close" and its button alone: ~3% of the row's columns; the longest row: ~45%; a light floor: nearly all)
    (inked >= 8 && inked * 100 <= c.len() * 62 && ink * 100 <= c.len() as u32 * high * 16).then_some(c)
}

/// The panel's round button (a light disc, a dark ring in it, a light ring round it), on its line down the right: its height.
fn round_button(rgba: &[u8], fw: u32, fh: u32) -> Option<u32> {
    let at = |x: f64, y: f64| lum(rgba, (((y.round() as u32).min(fh - 1) * fw + (x.round() as u32).min(fw - 1)) * 4) as usize);
    let s = fh as f64 / 1080.0;
    let dirs: Vec<(f64, f64)> = (0..16).map(|i| (i as f64 * std::f64::consts::PI / 8.0).sin_cos()).collect();
    let around = |x: f64, y: f64, r: f64, ok: &dyn Fn(i32) -> bool| dirs.iter().filter(|(sn, cs)| ok(at(x + r * cs, y + r * sn))).count();
    let (x0, x1) = ((0.7723 * fw as f64) as u32, (0.7923 * fw as f64) as u32);
    for y in ((0.45 * fh as f64) as u32..(0.93 * fh as f64) as u32).step_by(2) {
        for x in x0..x1 {
            let (fx, fy) = (x as f64, y as f64);
            if at(fx, fy) < 185 {
                continue;
            }
            for r in 14..=22 {
                let r = r as f64 * s;
                if around(fx, fy, r * 0.86, &|l| l >= 175) >= 14 && around(fx, fy, r * 0.58, &|l| l <= 168) >= 10 && around(fx, fy, r * 1.35, &|l| l <= 135) >= 14 {
                    return Some(y);
                }
            }
        }
    }
    None
}

/// Words put together in their lines, top to bottom.
pub(crate) fn lines(mut words: Vec<Word>) -> Vec<Vec<Word>> {
    words.retain(|w| !w.text.trim().is_empty());
    words.sort_by_key(|w| w.rect.1 + w.rect.3 / 2);
    let mut out: Vec<Vec<Word>> = Vec::new();
    for w in words {
        let m = w.rect.1 + w.rect.3 / 2;
        match out.last_mut() {
            Some(l) if m < l[0].rect.1 + l[0].rect.3 * 8 / 10 => l.push(w),
            _ => out.push(vec![w]),
        }
    }
    for l in out.iter_mut() {
        l.sort_by_key(|w| w.rect.0);
    }
    out
}

pub(crate) struct Line {
    pub text: String,
    pub x0: f64,
    pub x1: f64,
    pub top: u32,
    pub bottom: u32,
    /// (its letters' height, a part of the picture's)
    pub h: f64,
}

pub(crate) fn line_of(ws: &[Word], fw: u32, fh: u32) -> Line {
    let mut hs: Vec<u32> = ws.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    Line {
        text: ws.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" "),
        x0: ws.iter().map(|w| w.rect.0).min().unwrap_or(0) as f64 / fw as f64,
        x1: ws.iter().map(|w| w.rect.0 + w.rect.2).max().unwrap_or(0) as f64 / fw as f64,
        top: ws.iter().map(|w| w.rect.1).min().unwrap_or(0),
        bottom: ws.iter().map(|w| w.rect.1 + w.rect.3).max().unwrap_or(0),
        h: hs[hs.len() / 2] as f64 / fh as f64,
    }
}

/// The longest a paragraph is sent as one (the server cuts at 600 letters).
const LONG: usize = 480;

/// Lines as their paragraphs: a new one after a gap, after a short line, or after one that ended its sentence before the column's end.
pub(crate) fn paragraphs(ls: Vec<Line>, fh: u32) -> Vec<Block> {
    paragraphs_by(ls, fh, None)
}

/// [gap]: how far under each other two paragraphs' lines are, a part of the picture (none: by the letters' height).
pub(crate) fn paragraphs_by(ls: Vec<Line>, fh: u32, gap: Option<f64>) -> Vec<Block> {
    let left = ls.iter().map(|l| l.x0).fold(1.0, f64::min);
    let wide = (ls.iter().map(|l| l.x1).fold(0.0, f64::max) - left).max(0.001);
    let mut out: Vec<Block> = Vec::new();
    let mut last: Option<(u32, f64, f64)> = None; // (the line before: its top, its share of the column, its height)
    for l in ls {
        let new = match (&last, out.last()) {
            (Some((top, share, h)), Some(b)) => {
                let ended = b.cells[0].trim_end_matches(['"', '”', '’', ')']).ends_with(['.', '!', '?', ':']);
                l.top.saturating_sub(*top) as f64 > gap.unwrap_or((h.max(l.h) * 2.15).max(0.040)) * fh as f64 || *share < 0.45 || (ended && *share < 0.75)
            }
            _ => true,
        };
        last = Some((l.top, (l.x1 - left) / wide, l.h));
        match out.last_mut() {
            Some(b) if !new => {
                b.cells[0] = format!("{} {}", b.cells[0], l.text);
                b.bottom = l.bottom;
            }
            _ => out.push(Block { cells: vec![l.text], top: l.top, bottom: l.bottom, title: false }),
        }
    }
    out.into_iter().flat_map(shorter).collect()
}

/// A paragraph too long for one request: cut between its sentences.
fn shorter(b: Block) -> Vec<Block> {
    if b.cells[0].chars().count() <= LONG {
        return vec![b];
    }
    let mut parts: Vec<String> = vec![String::new()];
    for w in b.cells[0].split_whitespace() {
        let p = parts.last_mut().expect("one at least");
        if p.chars().count() + w.chars().count() > LONG || (p.chars().count() > LONG / 2 && p.ends_with(['.', '!', '?'])) {
            parts.push(w.to_string());
        } else {
            if !p.is_empty() {
                p.push(' ');
            }
            p.push_str(w);
        }
    }
    parts.into_iter().map(|t| Block { cells: vec![t], ..b.clone() }).collect()
}

pub(crate) fn letters(t: &str) -> usize {
    t.chars().filter(|c| c.is_alphabetic()).count()
}

/// What the row of buttons says is up: a file's ("Close" alone), a thing in the hand ("Rotate … Zoom Out/In … Reset").
fn row_says(text: &str) -> Option<Kind> {
    let low = text.to_lowercase();
    let has = |w: &str| low.contains(w);
    if [has("rotate"), has("zoom"), has("reset")].iter().filter(|&&b| b).count() >= 2 {
        return Some(Kind::Line);
    }
    (has("close") && letters(&low) <= 8).then_some(Kind::File)
}

/// A column's lines: those that start where most of them do, in letters of one size.
pub(crate) fn column(ws: Vec<Word>, fw: u32, fh: u32) -> Vec<Line> {
    let ls: Vec<Line> = lines(ws).iter().map(|l| line_of(l, fw, fh)).filter(|l| (0.012..0.04).contains(&l.h)).collect();
    let most = ls.iter().map(|a| ls.iter().filter(|b| (a.x0 - b.x0).abs() < 0.012).count()).enumerate().max_by_key(|&(i, n)| (n, usize::MAX - i)).map(|(i, _)| ls[i].x0);
    let Some(left) = most else { return Vec::new() };
    ls.into_iter().filter(|l| l.x0 > left - 0.012).collect()
}

/// The page's words (frame pixels) as what it says; `None`: none of these.
pub fn page(sign: Kind, words: Vec<Word>, fw: u32, fh: u32) -> Option<(Kind, Vec<Block>)> {
    let (w, h) = (fw, fh);
    let y = |v: u32| v as f64 / h as f64;
    let all: Vec<Line> = lines(words.clone()).iter().map(|l| line_of(l, w, h)).collect();
    let within = |x0: f64, x1: f64, y0: f64, y1: f64| -> Vec<Word> {
        words
            .iter()
            .filter(|q| {
                let (a, b) = (q.rect.0 as f64 / w as f64, (q.rect.0 + q.rect.2) as f64 / w as f64);
                a >= x0 && b <= x1 && y(q.rect.1) >= y0 && y(q.rect.1 + q.rect.3) <= y1
            })
            .cloned()
            .collect()
    };
    let title_at = |x0: f64, x1: f64, y0: f64, y1: f64, mid: f64| {
        let ls: Vec<Line> = lines(within(x0, x1, y0, y1)).iter().map(|l| line_of(l, w, h)).collect();
        ls.into_iter().find(|l| ((l.x0 + l.x1) / 2.0 - mid).abs() < 0.02 && letters(&l.text) >= 3 && (0.012..0.045).contains(&l.h))
    };
    let titled = |t: Line, body: Vec<Block>| {
        let mut out = vec![Block { cells: vec![t.text], top: t.top, bottom: t.bottom, title: true }];
        out.extend(body);
        out
    };
    let column = |ws: Vec<Word>| column(ws, w, h);
    match sign {
        Kind::File => {
            let t = title_at(0.25, 0.75, 0.13, 0.235, 0.5)?;
            // (the number of the page, "2/8", is under it)
            let body = column(within(0.335, 0.672, 0.24, 0.90)).into_iter().filter(|l| letters(&l.text) > 0).collect::<Vec<_>>();
            Some((Kind::File, titled(t, paragraphs(body, h))))
        }
        Kind::Panel => {
            let t = title_at(0.62, 0.95, 0.15, 0.70, 0.7825)?;
            let body = column(within(0.632, 0.95, y(t.bottom) + 0.01, 0.92));
            // (its text starts at the panel's own left edge: else a round button of something else)
            let ours = body.first().is_some_and(|l| (l.x0 - 0.6535).abs() < 0.016);
            (ours && body.iter().map(|l| letters(&l.text)).sum::<usize>() >= 8).then(|| (Kind::Panel, titled(t, paragraphs(body, h))))
        }
        Kind::Line | Kind::Card => {
            let mut card = column(within(0.665, 0.935, 0.55, 0.80));
            if card.first().is_some_and(|l| (l.x0 - 0.684).abs() < 0.014) && card.len() >= 2 {
                let t = card.remove(0);
                return Some((Kind::Card, titled(t, paragraphs(card, h))));
            }
            // (centred, the lowest one and those right over it: writing on the thing itself is hardly ever just there)
            let mut got: Vec<&Line> = Vec::new();
            for l in all.iter().rev().filter(|l| y(l.top) >= 0.58 && y(l.bottom) <= 0.915) {
                let centred = ((l.x0 + l.x1) / 2.0 - 0.5).abs() < 0.014 && l.x1 - l.x0 > 0.03 && (0.015..0.045).contains(&l.h) && letters(&l.text) >= 3;
                match got.last() {
                    None if centred => got.push(l),
                    Some(under) if centred && y(under.top) - y(l.top) < 0.055 => got.push(l),
                    Some(_) => break,
                    None => {}
                }
            }
            let (first, end) = (got.last()?, got.first()?);
            let text = got.iter().rev().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
            Some((Kind::Line, vec![Block { cells: vec![text], top: first.top, bottom: end.bottom, title: false }]))
        }
        // (The Witcher 3's: witcher.rs)
        Kind::Story | Kind::Book | Kind::LongBook | Kind::Note | Kind::Answers => None,
    }
}

/// The game's own signs in a line of its subtitles' area: the buttons' row and a file's page number are no one speaking.
pub fn is_sign(text: &str) -> bool {
    let t = text.trim();
    row_says(t).is_some() || (letters(t) == 0 && t.split_once('/').is_some_and(|(a, b)| [a, b].iter().all(|n| !n.trim().is_empty() && n.trim().chars().all(|c| c.is_ascii_digit()))))
}

/// The subtitles' words without the lines that are such signs.
pub fn no_signs(words: &mut Vec<Word>) {
    let signs: Vec<(u32, u32, u32, u32)> =
        lines(words.clone()).iter().filter(|l| is_sign(&l.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" "))).flatten().map(|w| w.rect).collect();
    if !signs.is_empty() {
        words.retain(|w| !signs.contains(&w.rect));
    }
}

pub type Found = Option<(Kind, Vec<Block>)>;

/// Read a frame's page: the row first (or the round button's panel), then what it's a sign of.
pub fn read(ocr: &dyn Fn(f64, f64, f64, f64) -> Option<Vec<Word>>, panel: bool, fw: u32, fh: u32) -> Found {
    let (x, y, w, h) = ROW;
    let sign = ocr(x, y, w, h).and_then(|ws| row_says(&ws.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" "))).or(panel.then_some(Kind::Panel))?;
    let (x, y, w, h) = PAGE;
    page(sign, ocr(x, y, w, h)?, fw, fh)
}

/// What's known of the page on screen.
#[derive(Default)]
pub struct Papers {
    seen: Option<Instant>,
    sig: Vec<u16>,
    still: Option<Instant>,
    read_sig: Vec<u16>,
    asked: Option<Instant>,
    /// (the panel's button in the frame that's to be read; The Witcher 3: it's a page, not a talk's answers)
    pub panel: bool,
    /// The Witcher 3's pages and answers (witcher.rs), not Resident Evil's
    pub witcher: bool,
    /// (a page was up in the frame before, or a talk's answers)
    page: bool,
    /// (something was read here: what follows it is read without waiting)
    known: bool,
    pub rx: Option<mpsc::Receiver<Found>>,
    pub kind: Option<Kind>,
    pub blocks: Vec<Block>,
    pub read_at: Option<Instant>,
    /// (F238: frames in a row without it; when it was first seen; readings in a row that missed some of a talk's answers)
    missed: u8,
    since: Option<Instant>,
    lost: u8,
}

/// F238: a talk's answers read once more: every line of the new reading is a line of the old one.
fn among(new: &[Block], old: &[Block]) -> bool {
    let like = |a: &Block, b: &Block| a.cells[0] == b.cells[0] || crate::ocr::similar(&a.cells[0], &b.cells[0]);
    new.iter().all(|n| old.iter().any(|o| like(n, o)))
}

impl Papers {
    /// Nothing known yet, of The Witcher 3 or of Resident Evil Requiem.
    pub fn of(witcher: bool) -> Papers {
        Papers { witcher, ..Papers::default() }
    }

    /// The frame's page: `Some(true)`: it's to be read now; `None`: there's none (any more).
    pub fn look(&mut self, rgba: &[u8], fw: u32, fh: u32, now: Instant) -> Option<bool> {
        if fw < 640 || fh < 360 || rgba.len() < (fw * fh * 4) as usize {
            return None;
        }
        if self.witcher {
            return self.look_witcher(rgba, fw, fh, now);
        }
        let row = row_of(rgba, fw, fh);
        let button = round_button(rgba, fw, fh);
        if row.is_none() && button.is_none() {
            return self.gone(now);
        }
        self.seen = Some(now);
        // (a file's page and a panel by their writing; a thing in the hand turns: by its row alone, and looked at again now and then)
        let turning = matches!(self.kind, Some(Kind::Line | Kind::Card));
        let mut sig = row.unwrap_or_default();
        if button.is_some() {
            sig = lines_of(rgba, fw, fh, (0.64, 0.17, 0.29, 0.68));
        } else if self.kind == Some(Kind::File) {
            sig.extend(lines_of(rgba, fw, fh, (0.33, 0.14, 0.34, 0.72)));
        }
        if self.still.is_none() || !same_rows(&self.sig, &sig) {
            (self.sig, self.still) = (sig, Some(now));
            return Some(false);
        }
        let since = self.asked.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
        let changed = !same_rows(&self.read_sig, &sig);
        let due = self.rx.is_none() && now.saturating_duration_since(self.still?) >= STILL && if turning { since >= AGAIN } else { changed && (self.kind.is_some() || since >= AGAIN) };
        if due {
            (self.read_sig, self.asked, self.panel) = (sig, Some(now), button.is_some());
        }
        Some(due)
    }

    /// Nothing of it in this frame: put away a moment later.
    fn gone(&mut self, now: Instant) -> Option<bool> {
        // (F238, #1630: on a slow phone two frames can be more than that apart: The Witcher 3's on three frames at the least)
        self.missed = self.missed.saturating_add(1);
        if self.seen.is_some_and(|t| now.saturating_duration_since(t) < GONE || (self.witcher && self.missed < 3)) {
            return Some(false);
        }
        *self = Papers::of(self.witcher);
        None
    }

    fn look_witcher(&mut self, rgba: &[u8], fw: u32, fh: u32, now: Instant) -> Option<bool> {
        let Some((page, sig)) = crate::witcher::look(rgba, fw, fh) else { return self.gone(now) };
        // (a page opened over a talk, or closed: what was read of the other goes at once)
        // (F257: a talk in the dark is taken for a page now and then: its answers stay until something else is read)
        if self.still.is_some() && self.page != page && self.kind != Some(Kind::Answers) {
            *self = Papers::of(true);
        }
        (self.seen, self.page, self.missed) = (Some(now), page, 0);
        let up = now.saturating_duration_since(*self.since.get_or_insert(now));
        let since = self.asked.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
        // (F238: the world behind a talk moves and its yellow with it: the answers don't wait for it for ever)
        let waited = !page && up >= AGAIN && since >= AGAIN;
        if self.still.is_none() || !same_rows(&self.sig, &sig) {
            (self.sig, self.still) = (sig.clone(), Some(now));
            if !waited {
                return Some(false);
            }
        }
        let due = self.rx.is_none()
            && (waited || now.saturating_duration_since(self.still?) >= STILL)
            && !same_rows(&self.read_sig, &sig)
            && (self.known || since >= AGAIN);
        if due {
            (self.read_sig, self.asked, self.panel) = (sig, Some(now), page);
            // (the next one of the list: the one before's Persian does not stay beside it)
            if page && self.kind != Some(Kind::Answers) {
                (self.kind, self.blocks) = (None, Vec::new());
            }
        }
        Some(due)
    }

    /// The reader was busy: the page is read at the next look.
    pub fn forget_read(&mut self) {
        self.read_sig.clear();
        self.asked = None;
    }

    /// The reading, if it has come.
    pub fn come(&mut self, now: Instant) {
        let Some(got) = self.rx.as_ref().map(|r| r.try_recv()) else { return };
        match got {
            Ok(found) => {
                self.rx = None;
                // (F238, #1630 "their Persian comes and goes": one reading that missed the answers, or some of them, took them away;
                // the same ones read again a letter or a pixel off were drawn anew. Read once more before anything goes)
                if self.kind == Some(Kind::Answers) && found.as_ref().is_none_or(|(k, _)| *k == Kind::Answers) {
                    let new = found.as_ref().map_or(&[][..], |(_, b)| b);
                    if among(new, &self.blocks) {
                        if new.len() == self.blocks.len() {
                            self.lost = 0;
                            return;
                        }
                        if self.lost < 1 {
                            self.lost += 1;
                            self.forget_read();
                            return;
                        }
                    }
                }
                self.lost = 0;
                match found {
                    Some((kind, blocks)) => {
                        self.known = true;
                        if self.kind != Some(kind) || self.blocks != blocks {
                            (self.kind, self.blocks, self.read_at) = (Some(kind), blocks, Some(now));
                        }
                    }
                    None => (self.kind, self.blocks, self.known) = (None, Vec::new(), false),
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => self.rx = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line's words at 1920x1080, spread over its measured width (parts of the picture).
    fn line(t: &str, x0: f64, x1: f64, y0: f64, y1: f64) -> Vec<Word> {
        let n = t.chars().count() as f64;
        let mut at = 0.0;
        t.split(' ')
            .map(|w| {
                let len = w.chars().count() as f64;
                let x = x0 + (x1 - x0) * at / n;
                at += len + 1.0;
                Word { text: w.into(), rect: ((x * 1920.0) as u32, (y0 * 1080.0) as u32, ((x1 - x0) * len / n * 1920.0) as u32, ((y1 - y0) * 1080.0) as u32), line: 0 }
            })
            .collect()
    }

    fn said(b: &[Block]) -> Vec<&str> {
        b.iter().map(|b| b.cells[0].as_str()).collect()
    }

    /// F208: the panel on the right of a thing looked at, by its paragraphs; its Persian on the left.
    #[test]
    fn f208_the_panel_on_the_right() {
        let mut w = line("Wrenwood City Guide", 0.7235, 0.8435, 0.331, 0.361);
        for (i, (t, x1, y)) in [
            ("Welcome to the beautiful and historic city", 0.879, 0.408),
            ("of Wrenwood!", 0.733, 0.437),
            ("Come soak in the nostalgia of a bygone era", 0.885, 0.494),
            ("with chic art galleries, classic restaurants,", 0.872, 0.522),
            ("and plenty of stores where you can shop", 0.870, 0.551),
            ("till you drop.", 0.722, 0.579),
            ("If you want to get away from the modern hustle", 0.912, 0.637),
            ("and bustle, Wrenwood is the place to be!", 0.873, 0.666),
        ]
        .into_iter()
        .enumerate()
        {
            w.extend(line(t, 0.6535 + (i % 2) as f64 * 0.001, x1, y, y + 0.024));
        }
        // (the poster itself, on the left, and the game's note at the top)
        w.extend(line("Wrenwood City Guide", 0.22, 0.42, 0.26, 0.40));
        let (k, b) = page(Kind::Panel, w.clone(), 1920, 1080).unwrap();
        assert_eq!(k, Kind::Panel);
        assert_eq!(
            said(&b),
            [
                "Wrenwood City Guide",
                "Welcome to the beautiful and historic city of Wrenwood!",
                "Come soak in the nostalgia of a bygone era with chic art galleries, classic restaurants, and plenty of stores where you can shop till you drop.",
                "If you want to get away from the modern hustle and bustle, Wrenwood is the place to be!"
            ]
        );
        assert!(b[0].title && !b[1].title);
        let [x, _, wd, _] = k.place(&b, 1080);
        assert!(x + wd < 0.60, "the Persian beside the panel, not on it");
        // (a round button with no such panel)
        assert!(page(Kind::Panel, line("Open the door", 0.70, 0.86, 0.60, 0.625), 1920, 1080).is_none());
    }

    /// Support #1491: a file's page, its title and text; the page's number and what the picture under it says left out.
    #[test]
    fn a_files_page() {
        let mut w = line("Investigation Report", 0.439, 0.561, 0.166, 0.195);
        w.extend(line("Overview:", 0.360, 0.420, 0.629, 0.652));
        w.extend(line("On September 28, 2026 at 11:20 p.m., the body", 0.360, 0.641, 0.658, 0.683));
        w.extend(line("of a man was found at an abandoned hotel", 0.360, 0.619, 0.688, 0.711));
        w.extend(line("in the midwestern city of Wrenwood.", 0.360, 0.583, 0.717, 0.741));
        w.extend(line("2/8", 0.487, 0.514, 0.815, 0.843));
        let (k, b) = page(Kind::File, w, 1920, 1080).unwrap();
        assert_eq!(k, Kind::File);
        assert_eq!(said(&b), ["Investigation Report", "Overview:", "On September 28, 2026 at 11:20 p.m., the body of a man was found at an abandoned hotel in the midwestern city of Wrenwood."]);
        assert!(k.place(&b, 1080)[0] > 0.71, "beside the page");
        // ("LEON SURVIVED", a result with "Close" under it, is no file)
        assert!(page(Kind::File, line("LEON SURVIVED", 0.637, 0.864, 0.105, 0.145), 1920, 1080).is_none());
    }

    /// F209: the line under a thing in the hand; its Persian under it, over the row of buttons.
    #[test]
    fn f209_the_line_under_a_thing() {
        let mut w = line("\"Let's talk. Room 204.\"", 0.424, 0.581, 0.685, 0.723);
        w.extend(line("Room 20", 0.44, 0.49, 0.50, 0.53));
        let (k, b) = page(Kind::Line, w, 1920, 1080).unwrap();
        assert_eq!((k, said(&b)), (Kind::Line, vec!["\"Let's talk. Room 204.\""]));
        let [_, y, _, h] = k.place(&b, 1080);
        assert!(y > 0.723 && y + h < 0.93);
        assert!(page(Kind::Line, line("MADE IN USA", 0.30, 0.38, 0.62, 0.64), 1920, 1080).is_none());
    }

    #[test]
    fn a_things_card() {
        let mut w = line("Ada pendant", 0.684, 0.756, 0.630, 0.656);
        w.extend(line("A charm for shotguns.", 0.684, 0.804, 0.660, 0.684));
        w.extend(line("Increases mid-range firepower,", 0.684, 0.853, 0.687, 0.711));
        w.extend(line("sacrificing close-quarter potency.", 0.684, 0.863, 0.713, 0.737));
        let (k, b) = page(Kind::Line, w, 1920, 1080).unwrap();
        assert_eq!(k, Kind::Card);
        assert_eq!(said(&b), ["Ada pendant", "A charm for shotguns.", "Increases mid-range firepower, sacrificing close-quarter potency."]);
        assert!(k.place(&b, 1080)[1] >= 0.788, "under the card");
    }

    #[test]
    fn the_row_of_buttons_and_the_page_number_are_no_subtitles() {
        for t in ["L / L1 R1 Rotate L2 / R2 Zoom Out/In Reset", "Rotate ZoomOut/ln Reset", "O Close", "2/8", "12 / 14"] {
            assert!(is_sign(t), "{t}");
        }
        for t in ["Stay close to me, Grace.", "Close the door!", "Leon: Reset the breaker.", "Rotate the statue.", ""] {
            assert!(!is_sign(t), "{t}");
        }
        assert_eq!(row_says("Close"), Some(Kind::File));
        assert_eq!(row_says("Rotate Zoom Out/In Reset Close"), Some(Kind::Line));
        assert_eq!(row_says("Options"), None);
    }

    #[test]
    fn a_long_paragraph_is_cut_between_its_sentences() {
        let one = "The subject showed no response to the serum for eleven days. ".repeat(14);
        let got = shorter(Block { cells: vec![one.trim().into()], top: 0, bottom: 9, title: false });
        assert!(got.len() >= 2 && got.iter().all(|b| b.cells[0].chars().count() <= LONG && b.cells[0].ends_with('.')));
        assert_eq!(got.iter().map(|b| b.cells[0].as_str()).collect::<Vec<_>>().join(" "), one.trim());
    }

    /// The signs in the picture itself: a page is read once it stands still, and let go of a moment after it's gone.
    #[test]
    fn read_once_it_is_still_and_gone_with_its_sign() {
        let (fw, fh) = (1280u32, 720u32);
        let dark = vec![20u8; (fw * fh * 4) as usize];
        let mut f = dark.clone();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut p = Papers::default();
        assert_eq!(p.look(&f, fw, fh, at(0)), None);
        for x in (620..690u32).filter(|x| x % 6 < 4) {
            for y in 690..706u32 {
                let i = ((y * fw + x) * 4) as usize;
                f[i..i + 3].fill(220);
            }
        }
        assert_eq!(p.look(&f, fw, fh, at(100)), Some(false));
        assert_eq!(p.look(&f, fw, fh, at(200)), Some(false));
        assert_eq!(p.look(&f, fw, fh, at(400)), Some(true));
        assert!(!p.panel);
        assert_eq!(p.look(&f, fw, fh, at(500)), Some(false), "once");
        assert_eq!(p.look(&dark, fw, fh, at(700)), Some(false));
        assert_eq!(p.look(&dark, fw, fh, at(1200)), None);
        // the panel's round button
        let mut f = dark.clone();
        let (cx, cy, s) = (0.7823 * fw as f64, 0.7944 * fh as f64, fh as f64 / 1080.0);
        for y in 540..604u32 {
            for x in 970..1034u32 {
                let r = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt() / s;
                if r < 9.0 || (13.5..19.5).contains(&r) {
                    let i = ((y * fw + x) * 4) as usize;
                    f[i..i + 3].fill(236);
                }
            }
        }
        assert!(round_button(&f, fw, fh).is_some_and(|y| y.abs_diff(cy as u32) <= 3));
        assert!(round_button(&dark, fw, fh).is_none() && round_button(&vec![240u8; (fw * fh * 4) as usize], fw, fh).is_none());
    }
}
