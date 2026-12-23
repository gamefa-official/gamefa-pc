//! Gamefa (owner 2026-12-17, F177: "these show-text things: on the right side, opposite the English, would be great"):
//! what a letter, a receipt or a note in the hand says, which GTA VI lists down the left of the picture ("SHOW TEXT"):
//! told by the thin line under its title, read once it is still, and its Persian put down the right side, line beside line.

use crate::ocr::Word;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The panel at 720p: its text's left edge and its furthest right, the line under its title, where its text may be.
const LEFT: f64 = 22.0 / 1280.0;
const RIGHT: f64 = 325.0 / 1280.0;
const LINE: f64 = 78.0 / 720.0;
const TOP: f64 = 20.0 / 720.0;
const BOTTOM: f64 = 650.0 / 720.0;

/// The panel's picture has to be still this long before it's read; gone this long, its translation comes off.
const STILL: Duration = Duration::from_millis(250);
const GONE: Duration = Duration::from_millis(500);
/// Words the translator hasn't brought by now are left in English: the rest isn't kept waiting.
pub const WAIT: Duration = Duration::from_millis(2500);

fn lum(rgba: &[u8], i: usize) -> i32 {
    (rgba[i] as i32 * 299 + rgba[i + 1] as i32 * 587 + rgba[i + 2] as i32 * 114) / 1000
}

/// Whether the panel is up: the line under its title, a little lighter than the picture above and below it all the way
/// from the text's left edge to its right, and not a pixel further left.
pub fn up(rgba: &[u8], fw: u32, fh: u32) -> bool {
    if fw < 640 || fh < 360 || rgba.len() < (fw * fh * 4) as usize {
        return false;
    }
    let s = fh as f64 / 720.0;
    let at = |x: u32, y: u32| lum(rgba, ((y * fw + x) * 4) as usize);
    let gap = (3.0 * s).round().max(2.0) as u32;
    let (x0, x1) = ((LEFT * fw as f64) as u32 + gap, (RIGHT * fw as f64) as u32 - gap * 2);
    let mid = (LINE * fh as f64) as u32;
    (mid.saturating_sub(gap)..=mid + gap).any(|y| {
        let (mut on, mut all) = (0, 0);
        for x in (x0..x1).step_by(3) {
            all += 1;
            let here = at(x, y).max(at(x, y + 1));
            on += (here - at(x, y - gap) >= 9 && here - at(x, y + 1 + gap) >= 9) as u32;
        }
        let before = (gap..(LEFT * fw as f64) as u32 - gap).filter(|&x| at(x, y).max(at(x, y + 1)) - at(x, y - gap) >= 9).count() as u32;
        on * 100 >= all * 92 && before * 4 < (LEFT * fw as f64) as u32
    })
}

/// How much light writing each row of the panel has: the same while its text stands still, whatever moves behind it.
pub fn rows(rgba: &[u8], fw: u32, fh: u32) -> Vec<u16> {
    let (x0, x1) = ((LEFT * fw as f64) as u32, (RIGHT * fw as f64) as u32);
    ((TOP * fh as f64) as u32..(BOTTOM * fh as f64) as u32)
        .step_by(2)
        .map(|y| (x0..x1).filter(|&x| lum(rgba, ((y * fw + x) * 4) as usize) >= 165).count() as u16)
        .collect()
}

pub fn same_rows(a: &[u16], b: &[u16]) -> bool {
    let (sum, off) = a.iter().zip(b).fold((0u32, 0u32), |(s, d), (a, b)| (s + (*a).max(*b) as u32, d + a.abs_diff(*b) as u32));
    a.len() == b.len() && off * 100 <= sum.max(50) * 18
}

/// The part of the picture its text is in (x, y, w, h, shares of it).
pub fn zone() -> (f64, f64, f64, f64) {
    (LEFT - 0.006, TOP, RIGHT - LEFT + 0.008, BOTTOM - TOP)
}

/// A paragraph of the panel: its pieces (a line "SUBTOTAL … 17.10" has two), where it starts and a line's height (frame pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub cells: Vec<String>,
    pub top: u32,
    pub bottom: u32,
    pub title: bool,
}

/// The panel's words (frame pixels) as its paragraphs, top to bottom: a line goes on in the next where the next one's
/// first word had no room left on it.
pub fn blocks(mut words: Vec<Word>, fw: u32, fh: u32) -> Vec<Block> {
    words.retain(|w| !w.text.trim().is_empty());
    words.sort_by_key(|w| w.rect.1 + w.rect.3 / 2);
    let mut lines: Vec<Vec<Word>> = Vec::new();
    for w in words {
        let m = w.rect.1 + w.rect.3 / 2;
        match lines.last_mut() {
            Some(l) if m < l[0].rect.1 + l[0].rect.3 * 8 / 10 => l.push(w),
            _ => lines.push(vec![w]),
        }
    }
    let (edge, divider) = ((RIGHT * fw as f64) as u32, (LINE * fh as f64) as u32);
    let mut out: Vec<Block> = Vec::new();
    let mut last: Option<(u32, u32)> = None; // (the line before: its right edge, its top)
    for mut l in lines {
        l.sort_by_key(|w| w.rect.0);
        let (top, h) = (l.iter().map(|w| w.rect.1).min().unwrap_or(0), l.iter().map(|w| w.rect.3).max().unwrap_or(1).max(1));
        let right = l.iter().map(|w| w.rect.0 + w.rect.2).max().unwrap_or(0);
        let title = top + h / 2 < divider;
        let mut cells: Vec<String> = Vec::new();
        let mut end = None;
        for w in &l {
            let wide = end.is_some_and(|e| w.rect.0 > e && (w.rect.0 - e) * 4 > h * 3);
            match cells.last_mut() {
                Some(c) if !wide => {
                    c.push(' ');
                    c.push_str(w.text.trim());
                }
                _ => cells.push(w.text.trim().to_string()),
            }
            end = Some(w.rect.0 + w.rect.2);
        }
        let first_w = l[0].rect.2;
        // (a list in capitals, "STORE: 0001" under "REGISTER: 001", is lines of its own however long they are)
        let goes_on = out.last().is_some_and(|b| b.title == title && b.cells.len() == 1 && (title || b.cells[0].chars().any(|c| c.is_lowercase())))
            && cells.len() == 1
            && last.is_some_and(|(r, t)| r + first_w + h / 3 > edge && top.saturating_sub(t) < h * 2);
        last = Some((right, top));
        if goes_on {
            let b = out.last_mut().expect("just looked");
            b.cells[0] = format!("{} {}", b.cells[0], cells[0]);
            b.bottom = top + h;
        } else {
            out.push(Block { cells, top, bottom: top + h, title });
        }
    }
    out
}

/// Words as the translator and the memory know them: "CUSTOMER RECEIPT COPY" -> "Customer Receipt Copy".
fn as_words(t: &str) -> String {
    if t.chars().any(|c| c.is_lowercase()) {
        return t.to_string();
    }
    t.split(' ')
        .map(|w| {
            let mut cs = w.chars();
            cs.next().map(|f| f.to_uppercase().chain(cs.flat_map(char::to_lowercase)).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A piece in Persian by `find`: one without letters as it is, "STORE: 0001" its label alone, each such pair of a line
/// ("STORE: 0001 REGISTER: 001") on its own. None: not known yet.
pub fn piece(t: &str, find: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
    let letters = |t: &str| t.chars().filter(|c| c.is_alphabetic()).count();
    if letters(t) < 2 {
        return Some(t.to_string());
    }
    // ("Overview:" alone over what it's about: the translators take it for someone speaking and leave it)
    if let Some(l) = t.strip_suffix(':').filter(|l| !l.contains(':')) {
        return Some(format!("{}:", piece(l, find)?.trim_end_matches([':', '.', '،'])));
    }
    // (label: number, over and over)
    let mut pairs: Vec<(String, String)> = Vec::new();
    let (mut label, mut value): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    for w in t.split_whitespace() {
        let labelled = label.last().is_some_and(|l: &&str| l.ends_with(':'));
        if labelled && letters(w) == 0 {
            value.push(w);
            continue;
        }
        if labelled && !value.is_empty() {
            pairs.push((label.join(" "), value.join(" ")));
            label.clear();
            value.clear();
        }
        label.push(w);
    }
    let whole = value.is_empty();
    // ("SUBTOTAL 17.10", "Vice City Leonida 302022": the number at the end stays too)
    if whole {
        let words: Vec<&str> = t.split_whitespace().collect();
        let n = words.iter().rev().take_while(|w| letters(w) == 0 && w.chars().any(|c| c.is_ascii_digit())).count();
        if n > 0 {
            return Some(format!("{} {}", piece(&words[..words.len() - n].join(" "), find)?, words[words.len() - n..].join(" ")));
        }
    }
    pairs.push((label.join(" "), value.join(" ")));
    if whole {
        return find(&as_words(t));
    }
    let mut out = Vec::new();
    for (l, v) in pairs {
        out.push(format!("{}: {v}", find(&as_words(l.trim_end_matches(':')))?.trim_end_matches([':', '.'])));
    }
    Some(out.join("   "))
}

/// What's known of the panel on screen.
#[derive(Default)]
pub struct Doc {
    seen: Option<Instant>,
    rows: Vec<u16>,
    still: Option<Instant>,
    /// the rows as they were read, and the reading under way
    read_rows: Vec<u16>,
    pub rx: Option<mpsc::Receiver<Option<Vec<Block>>>>,
    pub blocks: Vec<Block>,
    pub read_at: Option<Instant>,
}

impl Doc {
    /// The frame's panel: true when it's to be read now. `None`: there's none (any more).
    pub fn look(&mut self, rgba: &[u8], fw: u32, fh: u32, now: Instant) -> Option<bool> {
        if !up(rgba, fw, fh) {
            if self.seen.is_some_and(|t| now.saturating_duration_since(t) < GONE) {
                return Some(false);
            }
            *self = Doc::default();
            return None;
        }
        self.seen = Some(now);
        let rows = rows(rgba, fw, fh);
        if self.still.is_none() || !same_rows(&self.rows, &rows) {
            (self.rows, self.still) = (rows, Some(now));
            return Some(false);
        }
        let due = self.rx.is_none() && now.saturating_duration_since(self.still?) >= STILL && !same_rows(&self.read_rows, &rows);
        if due {
            self.read_rows = rows;
        }
        Some(due)
    }

    /// The reader was busy: the panel is read at the next look.
    pub fn forget_read(&mut self) {
        self.read_rows.clear();
    }

    /// The reading, if it has come.
    pub fn come(&mut self, now: Instant) {
        let Some(got) = self.rx.as_ref().map(|r| r.try_recv()) else { return };
        match got {
            Ok(b) => {
                self.rx = None;
                if let Some(b) = b.filter(|b| !b.is_empty()) {
                    (self.blocks, self.read_at) = (b, Some(now));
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

    fn w(t: &str, x: u32, y: u32, wd: u32) -> Word {
        Word { text: t.into(), rect: (x, y, wd, 18), line: 0 }
    }

    #[test]
    fn a_receipt_line_by_line_and_a_letter_by_its_paragraphs() {
        let b = blocks(
            vec![
                w("THRIFT", 22, 30, 80), w("STORE", 108, 30, 70), w("RECEIPT", 184, 30, 80),
                w("SUBTOTAL", 22, 602, 84), w("17.10", 134, 602, 36),
                w("We", 22, 200, 25), w("hope", 50, 200, 44), w("to", 98, 200, 16), w("see", 118, 200, 180),
                w("you", 22, 226, 34), w("again.", 60, 226, 50),
                w("Rosa", 22, 252, 40),
            ],
            1280,
            720,
        );
        let t: Vec<(Vec<&str>, bool)> = b.iter().map(|b| (b.cells.iter().map(|c| c.as_str()).collect(), b.title)).collect();
        assert_eq!(t, vec![(vec!["THRIFT STORE RECEIPT"], true), (vec!["We hope to see you again."], false), (vec!["Rosa"], false), (vec!["SUBTOTAL", "17.10"], false)]);
    }

    #[test]
    fn labels_are_translated_and_numbers_stay() {
        let mut asked = Vec::new();
        let mut find = |t: &str| {
            asked.push(t.to_string());
            Some(format!("<{t}>"))
        };
        assert_eq!(piece("STORE: 0001 REGISTER: 001", &mut find).unwrap(), "<Store>: 0001   <Register>: 001");
        assert_eq!(piece("(786) 555 0167", &mut find).unwrap(), "(786) 555 0167");
        assert_eq!(piece("CASHIER: ROSA", &mut find).unwrap(), "<Cashier: Rosa>");
        assert_eq!(piece("CUSTOMER RECEIPT COPY", &mut find).unwrap(), "<Customer Receipt Copy>");
        assert_eq!(piece("SUBTOTAL 17.10", &mut |t| Some(format!("<{t}>"))).unwrap(), "<Subtotal> 17.10");
        assert_eq!(asked, ["Store", "Register", "Cashier: Rosa", "Customer Receipt Copy"]);
        assert_eq!(piece("STORE: 0001", &mut |_| None), None);
        assert_eq!(piece("Overview:", &mut |t| Some(format!("{t}."))).unwrap(), "Overview:");
    }

    #[test]
    fn the_panel_is_told_by_the_line_under_its_title() {
        let (fw, fh) = (1280u32, 720u32);
        let mut f = vec![50u8; (fw * fh * 4) as usize];
        assert!(!up(&f, fw, fh));
        for x in 22..326u32 {
            let i = ((78 * fw + x) * 4) as usize;
            f[i..i + 3].fill(78);
        }
        assert!(up(&f, fw, fh));
        // (a line right across the picture isn't it)
        for x in 0..22u32 {
            let i = ((78 * fw + x) * 4) as usize;
            f[i..i + 3].fill(78);
        }
        assert!(!up(&f, fw, fh));
    }
}
