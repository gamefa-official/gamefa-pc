//! Gamefa (owner 2026-12-17, films F175/F176: "look at the subtitles' problems and put them right"): a subtitle line
//! read well once, and then held for as long as its very letters stay on the picture.
//!
//! On a PC the subtitles are read by the system's reader, every time anew: over a moving road it read the same line
//! another way each time ("Tyrone" as "Jyrone" and "Tyrom", "Yasmani" as "Pasmani", "Dook: Yeah." as "Dook"), each
//! with a translation of its own. Here it only tells where the lines are; their words come from the accurate reader's
//! recognizer (PaddleOCR's, about a tenth of a second for a line, once a line), and while the letters it read are
//! still lit and their dark outline still dark, the line is the same one: nothing is read again.

use crate::ocr::{self, Crop, Ocr, Word};
use std::time::{Duration, Instant};

/// How often the system's reader still looks for a line come beside the ones held.
const LOOK_EVERY: Duration = Duration::from_millis(300);
/// A line is read a second time this long after the first (it may have been fading in).
const CONFIRM_AFTER: Duration = Duration::from_millis(250);
/// Nothing in it, or gone again at once (a number plate going by): not looked at again before this.
const PAUSE: Duration = Duration::from_millis(400);
/// The recognizer too slow on this processor (the usual time of a look): the system's words are kept as they are.
const TOO_SLOW_MS: f64 = 450.0;
const SLOW_AGAIN: Duration = Duration::from_secs(20);
/// Gamefa, F232: a line the system's reader misses (the game's grey, over a bright floor) is looked for where it was for this long.
const WAS_FOR: Duration = Duration::from_millis(1200);
/// Fewer letter pixels than this are no line.
const FEW: usize = 60;

type Row = (u32, u32, u32, u32);

/// A line held: where it is, the pixels that tell it's still there, and how bright its letters are at the least.
struct Line {
    row: Row,
    letters: Vec<u32>,
    edges: Vec<u32>,
    lit: u32,
    dark: u32,
}

struct Held {
    words: Vec<Word>,
    lines: Vec<Line>,
    size: (u32, u32),
    at: Instant,
    looked: Instant,
    confirmed: bool,
}

/// The recognizer's usual time, ms, and how many looks: for the support report.
pub static USUAL: std::sync::Mutex<(f64, u32)> = std::sync::Mutex::new((0.0, 0));

/// The lines as read last: where, their words, and when (F232).
struct Was {
    /// (and how many looks in a row didn't find it)
    lines: Vec<(Row, String, u8)>,
    words: Vec<Word>,
    size: (u32, u32),
    at: Instant,
}

#[derive(Default)]
pub struct Steady {
    held: Option<Held>,
    was: Option<Was>,
    /// the usual time of a look, ms (a running mean), and how many
    ms: f64,
    n: u32,
    /// looks that came to nothing, one after another, and the last look
    vain: u32,
    last: Option<Instant>,
}

/// What to do with the frame: the words held; or look for lines with the system's reader.
pub enum Now {
    Same(Vec<Word>),
    Look,
}

fn lum(c: &Crop, i: u32) -> u32 {
    let p = i as usize * 4;
    c.rgba[p].max(c.rgba[p + 1]).max(c.rgba[p + 2]) as u32
}

/// The letters' pixels in a row (as bright as `lit`, with a dark outline on both sides) and the outline's own.
fn marks(c: &Crop, (x0, y0, rw, rh): Row, lit: u32, dark: u32) -> (Vec<u32>, Vec<u32>) {
    let (w, h) = (c.w as i64, c.h as i64);
    let (mut letters, mut edges) = (Vec::new(), Vec::new());
    for y in y0 as i64..(y0 + rh).min(c.h) as i64 {
        for x in x0 as i64..(x0 + rw).min(c.w) as i64 {
            let i = (y * w + x) as u32;
            if lum(c, i) < lit {
                continue;
            }
            let side = |dx: i64, dy: i64| {
                (1..=4).find_map(|k| {
                    let (nx, ny) = (x + dx * k, y + dy * k);
                    (nx >= 0 && ny >= 0 && nx < w && ny < h).then_some((ny * w + nx) as u32).filter(|&j| lum(c, j) < dark)
                })
            };
            let pair = side(-1, 0).zip(side(1, 0)).or_else(|| side(0, -1).zip(side(0, 1)));
            if let Some((a, b)) = pair {
                letters.push(i);
                edges.extend([a, b]);
            }
        }
    }
    edges.sort_unstable();
    edges.dedup();
    (letters, edges)
}

/// A line's letters in a row: white ones, else the grey of the speaker before.
fn line_in(c: &Crop, row: Row) -> Option<Line> {
    [(180, 110), (115, 60)].into_iter().find_map(|(lit, dark)| {
        let (letters, edges) = marks(c, row, lit, dark);
        (letters.len() >= FEW).then_some(Line { row, letters, edges, lit, dark })
    })
}

/// The line's letters are still lit, and their outline still dark.
fn here(c: &Crop, l: &Line) -> bool {
    let part = |v: &[u32], ok: &dyn Fn(u32) -> bool| v.iter().filter(|&&i| ok(lum(c, i))).count() as f64 / v.len().max(1) as f64;
    part(&l.letters, &|x| x + 30 >= l.lit) >= 0.8 && part(&l.edges, &|x| x < l.dark + 30) >= 0.7
}

/// How many letter pixels are in a row of the picture.
pub fn ink(c: &Crop, row: Row) -> usize {
    marks(c, row, 180, 110).0.len()
}

/// The ink of a line by column: its run around the most of it (a gap of two line heights ends it).
fn reach(c: &Crop, l: &Line, lh: u32) -> (u32, u32, Vec<u32>) {
    let mut cols = vec![0u32; c.w as usize];
    for i in &l.letters {
        cols[(i % c.w) as usize] += 1;
    }
    let (mut best, mut at) = ((0u32, 0u32, 0u32), None::<(u32, u32, u32)>);
    for x in 0..c.w {
        if cols[x as usize] < 2 {
            continue;
        }
        at = Some(match at {
            Some((x0, x1, n)) if x - x1 <= 2 * lh => (x0, x, n + cols[x as usize]),
            _ => (x, x, cols[x as usize]),
        });
        if at.is_some_and(|a| a.2 > best.2) {
            best = at.unwrap();
        }
    }
    (best.0, best.1, cols)
}

impl Steady {
    /// The frame's crop: the lines held are still there (their words), or it's to be read.
    pub fn check(&mut self, c: &Crop, now: Instant) -> Now {
        let Some(h) = self.held.as_mut() else { return Now::Look };
        if h.size != (c.w, c.h) || !h.lines.iter().all(|l| here(c, l)) {
            self.vain = if now.saturating_duration_since(h.at) < PAUSE { self.vain + 1 } else { 0 };
            self.held = None;
            return Now::Look;
        }
        if (!h.confirmed && now.saturating_duration_since(h.at) >= CONFIRM_AFTER) || now.saturating_duration_since(h.looked) >= LOOK_EVERY {
            return Now::Look;
        }
        if let Some(w) = self.was.as_mut() {
            w.at = now;
        }
        Now::Same(h.words.clone())
    }

    /// The system's reading of the frame (`sys`: every word of the crop it read) made good by the recognizer of `fine`.
    /// None: nothing to do with it, `sys` is as good as it gets.
    /// `mid`: the picture's middle in the crop (the game centres each row of its subtitles there).
    pub fn read(&mut self, fine: &Ocr, c: &Crop, frame_h: u32, mid: Option<u32>, sys: &[Word], now: Instant) -> Option<Vec<Word>> {
        self.read_by(&|rows| fine.recognize_rows(c, rows), c, frame_h, mid, sys, now)
    }

    fn read_by(&mut self, fine: &dyn Fn(&[Row]) -> Option<Vec<Word>>, c: &Crop, frame_h: u32, mid: Option<u32>, sys: &[Word], now: Instant) -> Option<Vec<Word>> {
        // (too slow here, or the processor was busy for a while: tried again now and then)
        if self.n >= 4 && self.ms > TOO_SLOW_MS && self.last.is_some_and(|t| now.saturating_duration_since(t) < SLOW_AGAIN) {
            self.held = None;
            return None;
        }
        let (mut rows, lh) = rows_of(&ocr::bottom_stack(sys, c.h as f64), c, frame_h, mid);
        let middle = |r: &Row| r.1 + r.3 / 2;
        let near = |a: &Row, b: &Row| middle(a).abs_diff(middle(b)) < a.3 / 2;
        self.was = self.was.take().filter(|w| w.size == (c.w, c.h) && now.saturating_duration_since(w.at) < WAS_FOR);
        if let Some(h) = self.held.as_mut() {
            h.looked = now;
            let mid = |r: &Row| r.1 + r.3 / 2;
            rows.retain(|r| !h.lines.iter().any(|o| mid(&o.row).abs_diff(mid(r)) < r.3 / 2));
            if rows.is_empty() && h.confirmed {
                return Some(h.words.clone());
            }
            rows.extend(h.lines.iter().map(|l| l.row));
            rows.sort_by_key(|r| std::cmp::Reverse(r.1));
        } else if self.vain >= 2 && self.last.is_some_and(|t| now.saturating_duration_since(t) < PAUSE) {
            // (F232: nothing where no line was: the lines read a moment ago, not the system's reading with half of them gone)
            return self.was.as_ref().filter(|w| !rows.is_empty() && rows.iter().all(|r| w.lines.iter().any(|(o, ..)| near(r, o)))).map(|w| w.words.clone());
        }
        // (F232: the lines that were there a moment ago and the system's reader has none of now: looked for where they were)
        let missed: Vec<(Row, String, u8)> = match &self.was {
            Some(w) if self.held.is_none() => w.lines.iter().filter(|(o, ..)| !rows.iter().any(|r| near(r, o))).cloned().collect(),
            _ => Vec::new(),
        };
        if !missed.is_empty() {
            rows.extend(missed.iter().map(|m| m.0));
            rows.sort_by_key(|r| std::cmp::Reverse(r.1));
        }
        if rows.is_empty() {
            return None;
        }
        self.last = Some(now);
        let t = Instant::now();
        let got = fine(&rows)?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        // (the first one loads the recognizer)
        if self.n > 0 {
            self.ms = if self.n == 1 { ms } else { self.ms * 0.8 + ms * 0.2 };
        }
        self.n += 1;
        *USUAL.lock().unwrap_or_else(|e| e.into_inner()) = (self.ms.round(), self.n);
        let had = self.held.take();
        let mut words = Vec::new();
        let mut lines = Vec::new();
        let mut read = Vec::new();
        for (n, row) in rows.iter().enumerate() {
            let text = got.iter().filter(|w| w.line == n as u32).map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            // (F232: where a line was: that line, or nothing)
            let text = match missed.iter().find(|m| m.0 == *row) {
                Some((_, was, _)) if ocr::similar(was, &text) => was.clone(),
                Some((_, was, tries)) => {
                    if *tries == 0 {
                        read.push((*row, was.clone(), 1));
                    }
                    continue;
                }
                None => text,
            };
            // (no words, or a car's number plate going by under a line: "FH47R")
            if text.chars().filter(|c| c.is_alphabetic()).count() < 2 || (!text.contains(' ') && text.chars().any(|c| c.is_ascii_digit())) {
                continue;
            }
            let h = got.iter().filter(|w| w.line == n as u32).map(|w| w.rect).next().unwrap_or(*row);
            let line = line_in(c, *row);
            words.extend(placed(c, &text, line.as_ref(), *row, (h.1, h.3), lh, lines.len() as u32));
            lines.push((*row, line));
            read.push((*row, text, 0));
        }
        if words.is_empty() {
            self.vain += 1;
            return None;
        }
        // (the lines as they were, read again: the better of the two readings, and sure of it now)
        let mut confirmed = false;
        if let Some(h) = had.filter(|h| h.lines.len() == lines.len() && h.lines.iter().zip(&lines).all(|(a, b)| a.row == b.0)) {
            if ocr::similar(&ocr::clean(&h.words), &ocr::clean(&words)) {
                confirmed = true;
                let score = |w: &[Word]| (w.len(), w.iter().map(|w| w.text.chars().count()).sum::<usize>());
                if score(&h.words) >= score(&words) {
                    words = h.words;
                }
            }
        }
        self.was = Some(Was { lines: read, words: words.clone(), size: (c.w, c.h), at: now });
        // (a line whose letters can't be told from what's behind it isn't held: read again each time)
        if lines.iter().all(|l| l.1.is_some()) {
            let lines = lines.into_iter().filter_map(|l| l.1).collect();
            self.held = Some(Held { words: words.clone(), lines, size: (c.w, c.h), at: now, looked: now, confirmed });
        }
        Some(words)
    }

    /// The recognizer's usual time for a look, ms, and how many looks (the support report).
    pub fn usual(&self) -> (f64, u32) {
        (self.ms, self.n)
    }
}

/// A line's words put where its ink is: shared out by their letters, each gap moved to the widest one near it; a
/// colon with no space after it ("Dook:Yeah.") gets one.
fn placed(c: &Crop, text: &str, line: Option<&Line>, row: Row, (y, h): (u32, u32), lh: u32, n: u32) -> Vec<Word> {
    let text = spaced(text);
    let (x0, x1, cols) = match line {
        Some(l) => reach(c, l, lh),
        None => (row.0, row.0 + row.2, Vec::new()),
    };
    let total = text.chars().count().max(1) as f64;
    let at = |i: usize| x0 as f64 + (x1.saturating_sub(x0) + 1) as f64 * i as f64 / total;
    // (the middle of the widest gap of the ink within a line height of where the space should be)
    let gap = |x: f64| -> f64 {
        let (a, b) = (((x - lh as f64).max(x0 as f64)) as u32, ((x + lh as f64) as u32).min(x1));
        let (mut best, mut from) = ((0u32, x), None::<u32>);
        for i in a..=b {
            if cols.get(i as usize).is_some_and(|&n| n == 0) && i < b {
                from.get_or_insert(i);
            } else if let Some(f) = from.take() {
                if i - f > best.0 {
                    best = (i - f, (f + i) as f64 / 2.0);
                }
            }
        }
        best.1
    };
    let mut out: Vec<Word> = Vec::new();
    let (mut i, mut left) = (0, x0 as f64);
    for w in text.split(' ') {
        let k = w.chars().count();
        let end = i + k;
        let right = if end as f64 >= total { (x1 + 1) as f64 } else { gap(at(end) + (at(1) - at(0)) / 2.0).max(left + 2.0) };
        out.push(Word { text: w.to_string(), rect: (left as u32, y, (right - left).max(2.0) as u32, h), line: n });
        left = right;
        i = end + 1;
    }
    out
}

/// "Dook:Yeah." -> "Dook: Yeah.", "dude,what" -> "dude, what" (the recognizer leaves a narrow space out now and then).
fn spaced(text: &str) -> String {
    let cs: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    let mut out = String::new();
    for (i, &ch) in cs.iter().enumerate() {
        out.push(ch);
        let (before, after) = (i.checked_sub(1).map(|j| cs[j]), cs.get(i + 1).copied());
        if matches!(ch, ':' | ',' | '?' | '!') && before.is_some_and(|c| c.is_alphabetic()) && after.is_some_and(|c| c.is_alphabetic()) {
            out.push(' ');
        }
    }
    out
}

/// A row of the picture for each line found (bottom line first), and the lines' height: a little taller than the
/// letters, as wide as the line's ink, with what the system's reader missed at its ends.
fn rows_of(found: &[Word], c: &Crop, frame_h: u32, centre: Option<u32>) -> (Vec<Row>, u32) {
    let mut hs: Vec<u32> = found.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let lh = hs.get(hs.len() / 2).copied().unwrap_or(0).clamp(frame_h / 54, frame_h / 30);
    let half = (lh * 4 / 5).max(frame_h / 54);
    let mut rows = Vec::new();
    let n = found.iter().map(|w| w.line + 1).max().unwrap_or(0);
    for l in 0..n {
        let ws: Vec<&Word> = found.iter().filter(|w| w.line == l).collect();
        if ws.is_empty() {
            continue;
        }
        let mut mids: Vec<u32> = ws.iter().map(|w| w.rect.1 + w.rect.3 / 2).collect();
        mids.sort_unstable();
        let mid = mids[mids.len() / 2];
        let (y0, y1) = (mid.saturating_sub(half), (mid + half).min(c.h));
        let (mut x0, mut x1) = (ws.iter().map(|w| w.rect.0).min().unwrap_or(0), ws.iter().map(|w| w.rect.0 + w.rect.2).max().unwrap_or(0));
        if let Some(line) = line_in(c, (0, y0, c.w, y1 - y0)) {
            let (a, b, _) = reach(c, &line, lh);
            (x0, x1) = (x0.min(a), x1.max(b));
        }
        // (F232: each row is centred on the picture: one that reaches further on one side has its name, or its end, unread on the other)
        if let Some(m) = centre.filter(|m| (x0..x1).contains(m)) {
            let half = (m - x0).max(x1 - m);
            (x0, x1) = (m.saturating_sub(half), (m + half).min(c.w));
        }
        let (x0, x1) = (x0.saturating_sub(lh), (x1 + lh).min(c.w));
        rows.push((x0, y0, x1 - x0, y1 - y0));
    }
    rows.reverse();
    (rows, lh)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with a row of "letters" (white strokes in a dark outline) at `y` on a ground of `g`, each `on`.
    fn picture(g: u8, rows: &[(u32, &[bool])]) -> Crop {
        let (w, h) = (800u32, 120u32);
        let mut rgba = vec![g; (w * h * 4) as usize];
        for &(y, on) in rows {
            for (k, _) in on.iter().enumerate().filter(|(_, o)| **o) {
                let x = 200 + k as u32 * 12;
                for yy in y - 2..y + 22 {
                    for xx in x - 2..x + 6 {
                        let ink = (y..y + 20).contains(&yy) && (x..x + 4).contains(&xx);
                        let i = ((yy * w + xx) * 4) as usize;
                        rgba[i..i + 3].fill(if ink { 240 } else { 20 });
                    }
                }
            }
        }
        Crop { w, h, rgba }
    }

    #[test]
    fn a_line_is_there_while_its_letters_are() {
        let a: Vec<bool> = (0..30).map(|k| k % 5 != 4).collect();
        let b: Vec<bool> = (0..30).map(|k| k % 3 != 1).collect();
        for g in [30u8, 200] {
            let line = line_in(&picture(g, &[(60, &a)]), (0, 50, 800, 40)).expect("a line");
            // (the ground behind it another: the road goes by)
            assert!(here(&picture(if g == 30 { 90 } else { 170 }, &[(60, &a)]), &line));
            // (another line in its place, or none, on a dark ground and a bright one)
            assert!(!here(&picture(g, &[(60, &b)]), &line) && !here(&picture(g, &[]), &line));
            assert!(line_in(&picture(g, &[]), (0, 50, 800, 40)).is_none());
        }
    }

    #[test]
    fn words_are_put_at_the_gaps_of_the_ink() {
        // 5 letters, a gap, 14 letters
        let on: Vec<bool> = (0..20).map(|k| k != 5).collect();
        let c = picture(30, &[(60, &on)]);
        let line = line_in(&c, (0, 50, 800, 40)).unwrap();
        let ws = placed(&c, "Dook:Yeah, man. Yes.", Some(&line), line.row, (60, 20), 24, 0);
        assert_eq!(ocr::clean(&ws), "Dook: Yeah, man. Yes.");
        assert_eq!(ws[0].rect.0, 200);
        let end = ws[0].rect.0 + ws[0].rect.2;
        assert!((252..=272).contains(&end), "{end}");
    }

    #[test]
    fn spaces_come_back() {
        assert_eq!(spaced("Local: My dude,what? What?"), "Local: My dude, what? What?");
        assert_eq!(spaced("It's 4:28 pm, $1,500..."), "It's 4:28 pm, $1,500...");
    }

    /// F232 (film F215): the game's grey over a sunlit floor. The system's reader finds only the second row, or misses the name.
    #[test]
    fn a_row_missed_is_looked_for_where_it_was() {
        let c = picture(200, &[]);
        let word = |t: &str, x: u32, y: u32, w: u32| Word { text: t.into(), rect: (x, y, w, 20), line: u32::from(y > 75) };
        let whole = [word("Guard:", 200, 60, 60), word("Hola,", 270, 60, 330), word("tonight.", 360, 90, 80)];
        // (what the recognizer reads at a place: the first row whole only when the row is as wide as it)
        let there = |rows: &[Row]| {
            Some(rows.iter().enumerate().map(|(n, r)| Word { text: if r.1 > 65 { "tonight." } else if r.0 <= 200 { "Guard: Hola, amigo" } else { "Hola, amigo" }.into(), rect: (r.0, r.1 + 10, r.2, 20), line: n as u32 }).collect::<Vec<_>>())
        };
        let said = |w: Option<Vec<Word>>| ocr::clean(&ocr::bottom_stack(&w.unwrap_or_default(), 120.0));
        let (mut s, t) = (Steady::default(), Instant::now());
        assert_eq!(said(s.read_by(&there, &c, 1080, Some(400), &whole, t)), "Guard: Hola, amigo tonight.");
        // only the second row found: the first is read where it was
        let at = |n: u64| t + Duration::from_millis(n);
        assert_eq!(said(s.read_by(&there, &c, 1080, Some(400), &whole[2..], at(300))), "Guard: Hola, amigo tonight.");
        // the name not found: the row is as wide on its other side as on this one
        assert_eq!(said(s.read_by(&there, &c, 1080, Some(400), &whole[1..], at(600))), "Guard: Hola, amigo tonight.");
        // the first row really gone: something else, or nothing, read there twice, then no longer looked for
        let gone = |rows: &[Row]| Some(rows.iter().enumerate().map(|(n, r)| Word { text: if r.1 > 65 { "tonight." } else { "ii l" }.into(), rect: (r.0, r.1 + 10, r.2, 20), line: n as u32 }).collect::<Vec<_>>());
        let asked = std::cell::Cell::new(0);
        let count = |rows: &[Row]| { asked.set(rows.len()); gone(rows) };
        for (ms, rows) in [(900, 2), (1200, 2), (1500, 1)] {
            assert_eq!(said(s.read_by(&count, &c, 1080, Some(400), &whole[2..], at(ms))), "tonight.");
            assert_eq!(asked.get(), rows, "{ms}");
        }
    }
}
