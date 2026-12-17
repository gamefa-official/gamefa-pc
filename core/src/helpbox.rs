//! GTA VI's help box, top left ("Press Ⓐ to jump or climb."): found where the game always puts it, read with the
//! accurate reader, its icons cut out of the picture, and its translation drawn in a box like it right under it
//! (web/common.js, `renderHelp`) — as the message bubble is (chat.rs), not as a read area: its edges, its size and
//! its icons come from the picture, not from the reader's word boxes.

use crate::ocr::{self, Crop, Ocr, Word};

/// A help box read from the frame (frame pixels).
#[derive(Clone, Debug)]
pub struct HelpBox {
    /// the game's box: its left edge, its top, its width and height
    pub rect: (u32, u32, u32, u32),
    /// its English, its icons as slots ("Press ⟦1⟧ to jump or climb.")
    pub en: String,
    /// its English line by line (a list of controls, "⟦1⟧ Accelerate" / "⟦2⟧ Take Off", is translated so)
    pub rows: Vec<String>,
    /// each icon's place, in reading order
    pub icons: Vec<(u32, u32, u32, u32)>,
    /// its letters' colour
    pub fg: [u8; 3],
    /// from one line of its text to the next
    pub pitch: u32,
}

/// Little words an icon is often read run into ("Crouch" ⓑ "and" read "Crouchand"): where to cut such a word.
const COMMON: &[&str] = &["and", "or", "to", "the", "a", "an", "your", "you", "on", "in", "at", "with", "for", "of", "is", "it", "by", "from", "then", "while", "when", "into", "up", "down"];

/// Where the box always is at 1080p: its left edge, its top, its widest, a line's pitch, the room under its text.
const LEFT: f64 = 32.0;
const TOP: f64 = 288.0;
const WIDEST: f64 = 445.0;
const PITCH: f64 = 33.0;
const UNDER: f64 = 11.0;

fn lum(rgba: &[u8], fw: u32, x: u32, y: u32) -> u32 {
    let i = ((y * fw + x) * 4) as usize;
    (rgba[i] as u32 * 299 + rgba[i + 1] as u32 * 587 + rgba[i + 2] as u32 * 114) / 1000
}

/// The part of the picture the box is in, when one looks up: its first line's row, dark with light letters on it.
pub fn find(rgba: &[u8], fw: u32, fh: u32) -> Option<(u32, u32, u32, u32)> {
    let s = fh as f64 / 1080.0;
    let (x0, y0) = ((LEFT * s) as u32, (TOP * s) as u32);
    let (w, h) = ((WIDEST * s) as u32, (fh as f64 * 0.045) as u32);
    if x0 + w >= fw || y0 + h >= fh {
        return None;
    }
    let mut ground = Vec::new();
    let mut letters = 0;
    for y in (y0 + 2..y0 + h).step_by(2) {
        for x in (x0 + 2..x0 + (w * 6 / 10)).step_by(3) {
            let l = lum(rgba, fw, x, y);
            ground.push(l);
            if l >= 190 {
                letters += 1;
            }
        }
    }
    ground.sort_unstable();
    (ground[ground.len() / 2] <= 90 && letters >= 12).then_some((x0, y0, w, (fh as f64 * 0.3) as u32))
}

/// Where the box's light letters are (Gamefa, owner 2026-12-17, F168: "it blinks a little"): a grid over the box, each
/// cell's share of letters. The box is see-through and stands over the moving game: told by its brightness, with the road
/// under it in the same part of the picture, it was "another box" at every move of the camera: read again each time by the
/// accurate reader (seconds on a small processor), and its Persian gone meanwhile. Its letters don't move.
pub fn letters(rgba: &[u8], fw: u32, fh: u32, (x, y, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
    const COLS: u32 = 32;
    const ROWS: u32 = 8;
    let (x1, y1) = ((x + w).min(fw), (y + h).min(fh));
    if x1 < x + COLS || y1 < y + ROWS {
        return Vec::new();
    }
    let (w, h) = (x1 - x, y1 - y);
    let mut out = Vec::with_capacity((COLS * ROWS) as usize);
    for j in 0..ROWS {
        for i in 0..COLS {
            let (mut all, mut light) = (0u32, 0u32);
            for py in y + j * h / ROWS..y + (j + 1) * h / ROWS {
                for px in x + i * w / COLS..x + (i + 1) * w / COLS {
                    all += 1;
                    light += (lum(rgba, fw, px, py) >= 170) as u32;
                }
            }
            out.push((light * 100 / all.max(1)) as u8);
        }
    }
    out
}

/// The same words still in the box: measured on F168, the game moving under it changes a cell by under 1 on average,
/// other words by 7 and more.
pub fn same_letters(a: &[u8], b: &[u8]) -> bool {
    !a.is_empty() && a.len() == b.len() && a.iter().zip(b).map(|(a, b)| a.abs_diff(*b) as u32).sum::<u32>() * 10 < a.len() as u32 * 30
}

/// What was read in the help box's place, and when.
#[derive(Clone, Debug)]
pub struct Read {
    at: std::time::Instant,
    /// its letters as they were (none: nothing readable there)
    sig: Vec<u8>,
    pub found: Option<HelpBox>,
}

/// A place that gave nothing is tried again after this long, not on every frame.
const TRY_AGAIN: std::time::Duration = std::time::Duration::from_millis(500);

impl Read {
    pub fn new(rgba: &[u8], fw: u32, fh: u32, found: Option<HelpBox>) -> Read {
        let sig = found.as_ref().map(|b| letters(rgba, fw, fh, b.rect)).unwrap_or_default();
        Read { at: std::time::Instant::now(), sig, found }
    }

    /// Still what the picture shows (or too soon to try again): nothing to read.
    pub fn holds(&self, rgba: &[u8], fw: u32, fh: u32) -> bool {
        match &self.found {
            Some(b) => same_letters(&self.sig, &letters(rgba, fw, fh, b.rect)),
            None => self.at.elapsed() < TRY_AGAIN,
        }
    }
}

/// Whether the translation comes off, the box not seen (or not read) on this frame: `missed` is when that began. The box
/// gone from the picture: a moment later, and not on the first frame without it, however slow the frames come. The box
/// still there and only not read this time: after a good while.
pub fn over(missed: &mut Option<(std::time::Instant, u32)>, still_there: bool, now: std::time::Instant) -> bool {
    let m = missed.get_or_insert((now, 0));
    m.1 += 1;
    let wait = std::time::Duration::from_millis(if still_there { 2500 } else { 400 });
    m.1 >= 3 && now.saturating_duration_since(m.0) >= wait
}

/// The box read: its lines from the top down (a gap of two lines ends it), its first line just inside its left edge,
/// its icons (the shapes between its words the reader left out, or read as one sign) in their places.
pub fn read(ocr: &Ocr, rgba: &[u8], fw: u32, fh: u32, zone: (u32, u32, u32, u32)) -> Option<HelpBox> {
    let s = fh as f64 / 1080.0;
    let (zx, zy, zw, zh) = zone;
    let crop = Crop::from_frame(rgba, fw, fh, zx as f64 / fw as f64, zy as f64 / fh as f64, zw as f64 / fw as f64, zh as f64 / fh as f64)?;
    let x0 = (LEFT * s) as u32;
    let mut words: Vec<Word> = ocr.recognize_checked(&crop).ok()?.0;
    if words.is_empty() {
        return None;
    }
    // (to frame pixels)
    for w in words.iter_mut() {
        w.rect.0 += zx;
        w.rect.1 += zy;
    }
    // lines, top to bottom
    words.sort_by_key(|w| w.rect.1 + w.rect.3 / 2);
    let mut lines: Vec<Vec<Word>> = Vec::new();
    for wd in words {
        let m = wd.rect.1 + wd.rect.3 / 2;
        match lines.last_mut() {
            Some(l) if m <= l[0].rect.1 + l[0].rect.3 => l.push(wd),
            _ => lines.push(vec![wd]),
        }
    }
    let band = |l: &[Word]| (l.iter().map(|w| w.rect.1).min().unwrap_or(0), l.iter().map(|w| w.rect.1 + w.rect.3).max().unwrap_or(0));
    // the box's own lines: the first at its top, each a line under the last (the scene's text further down isn't its)
    let pitch_px = (PITCH * s) as u32;
    let mut kept: Vec<Vec<Word>> = Vec::new();
    for l in lines {
        let (t, _) = band(&l);
        match kept.last() {
            None if t <= zy + pitch_px => kept.push(l),
            None => return None,
            Some(prev) if t <= band(prev).1 + pitch_px => kept.push(l),
            Some(_) => break,
        }
    }
    let mut lines = kept;
    for l in lines.iter_mut() {
        l.sort_by_key(|w| w.rect.0);
    }
    // its text starts just inside its left edge (a sign or a name in the corner doesn't)
    let left = lines.iter().map(|l| l[0].rect.0).min()?;
    if left < x0 || left > x0 + (40.0 * s) as u32 {
        return None;
    }
    // the icons, from the picture (as the bubble's emojis): a button's sign, a solid light shape (letters are thin
    // strokes), or a colourful mark (the text is white); a line's height, about as wide as tall
    // (inside the box: from its left edge to a line's pitch past its text — the scene past it isn't the box's)
    let text_right = lines.iter().flatten().map(|w| w.rect.0 + w.rect.2).max()?;
    let text_bottom = lines.iter().map(|l| band(l).1).max()?;
    // the box's own right edge, where the picture shows one (see `right_edge`); else a line's pitch past its text
    let y0 = (TOP * s) as u32;
    let measured = right_edge(rgba, fw, fh, text_right, (x0 + ((WIDEST + 12.0) * s) as u32).min(fw - 2), y0 + (3.0 * s) as u32, text_bottom);
    let (bx0, bx1) = (x0 + (4.0 * s) as u32, measured.unwrap_or((text_right + pitch_px).min(x0 + (WIDEST * s) as u32)).min(fw - 1));
    let mut icons: Vec<(u32, u32, u32, u32)> = Vec::new();
    for l in lines.iter_mut() {
        let (t, b) = band(l);
        let b = b.min(fh - 1);
        let h = b.saturating_sub(t).max(4);
        let at = |x: u32, y: u32| {
            let k = ((y * fw + x) * 4) as usize;
            let (r, g, bb) = (rgba[k] as i32, rgba[k + 1] as i32, rgba[k + 2] as i32);
            let (hi, lo) = (r.max(g).max(bb), r.min(g).min(bb));
            // (a dim colour too: the wanted level's dark red star; the box's ground and its letters are grey)
            let dim = hi - lo >= 40 && hi >= 80 && (hi - lo) * 2 >= hi;
            let l = lum(rgba, fw, x, y);
            let grey = (95..150).contains(&l) && hi - lo < 40;
            (l >= 150 || dim || grey, hi - lo >= 70 && hi >= 110, dim, grey)
        };
        let in_word = |x: u32| l.iter().any(|w| x >= w.rect.0 && x < w.rect.0 + w.rect.2);
        let col = |x: u32| (t..b).fold((0u32, 0u32, 0u32, 0u32), |(n, c, d, g), y| {
            let (ink, colour, dim, grey) = at(x, y);
            (n + ink as u32, c + colour as u32, d + dim as u32, g + grey as u32)
        });
        let mut x = bx0;
        while x < bx1 {
            if col(x).0 == 0 {
                x += 1;
                continue;
            }
            // a shape: columns with ink, a gap of one column at most inside it
            let (a, mut e, mut gap, mut area, mut colour, mut dim, mut grey, mut tall) = (x, x, 0, 0u32, 0u32, 0u32, 0u32, 0u32);
            while x < bx1 && gap <= 1 {
                let (n, c, d, g) = col(x);
                if n > 0 {
                    e = x;
                    gap = 0;
                    area += n;
                    colour += c;
                    dim += d;
                    grey += g;
                    // (a column inked most of the line's height: a button's solid side — letters don't reach it)
                    if n * 10 >= h * 8 {
                        tall += 1;
                    }
                } else {
                    gap += 1;
                }
                x += 1;
            }
            let w = e + 1 - a;
            let fill = area as f64 / (w * h) as f64;
            let sized = w * 10 >= h * 5 && w * 10 <= h * 22;
            // (or a shape none of the reader's words covers)
            let loose = !in_word(a + w / 2) && area >= h;
            // (dim colour only where the reader read no word: a coloured word isn't an icon)
            let dimmed = !in_word(a + w / 2) && dim * 10 >= area * 5;
            // (a shape mostly grey: a D-pad, its arms grey but the one to press; letters are white, grey only at
            // their edges)
            let greyed = grey * 10 >= area * 6;
            // (fill and the loose rule as before, on the white and coloured ink only: grey letter edges don't count)
            let area_w = area - grey;
            let fill = if greyed { fill } else { area_w as f64 / (w * h) as f64 };
            let loose = loose && (greyed || area_w >= h);
            if sized && (fill >= 0.42 || colour * 10 >= area * 3 || tall >= 3 || loose || dimmed || greyed) {
                icons.push((a, t, w, h));
            }
        }
        // the reader's words over an icon: a sign it made of it goes; a word it ran across it, read with no space
        // ("Crouchand"), is split where the icon is
        let mut out: Vec<Word> = Vec::new();
        for wd in l.drain(..) {
            let inside: Vec<&(u32, u32, u32, u32)> = icons.iter().filter(|r| r.1 == t && r.0 + r.2 / 2 > wd.rect.0 && r.0 + r.2 / 2 < wd.rect.0 + wd.rect.2).collect();
            let letters = wd.text.chars().filter(|c| c.is_alphanumeric()).count();
            if inside.is_empty() {
                out.push(wd);
                continue;
            }
            let r = inside[0];
            let covered = r.2 * 10 >= wd.rect.2 * 6;
            if covered || letters <= 1 {
                continue;
            }
            let chars: Vec<char> = wd.text.chars().collect();
            // (the letters share the word's width without the icon's; among the cuts near there, one leaving a common
            // little word beside the icon — "Crouch|and", "profile|and", "Hold|to")
            let letters_w = wd.rect.2.saturating_sub(r.2).max(1);
            let guess = (((r.0 - wd.rect.0) as f64 / letters_w as f64) * chars.len() as f64).round() as i64;
            let at = |k: i64| k.clamp(1, chars.len() as i64 - 1) as usize;
            let common = |t: &str| COMMON.contains(&t.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()));
            let cut = [0i64, -1, 1, -2, 2]
                .iter()
                .map(|d| at(guess + d))
                .find(|&k| common(&chars[k..].iter().collect::<String>()) || common(&chars[..k].iter().collect::<String>()))
                .unwrap_or_else(|| at(guess));
            let (left, right): (String, String) = (chars[..cut].iter().collect(), chars[cut..].iter().collect());
            out.push(Word { text: left, rect: (wd.rect.0, wd.rect.1, r.0.saturating_sub(wd.rect.0), wd.rect.3), line: wd.line });
            out.push(Word { text: right, rect: (r.0 + r.2, wd.rect.1, (wd.rect.0 + wd.rect.2).saturating_sub(r.0 + r.2), wd.rect.3), line: wd.line });
        }
        *l = out;
    }
    lines.retain(|l| !l.is_empty());
    if lines.is_empty() {
        return None;
    }
    // (in reading order: by line — an icon has its line's top — then across)
    icons.sort_by_key(|r| (r.1, r.0));
    // the icons as slots in their lines
    let lines = crate::chat::with_emojis(lines, &icons, (0, 0));
    // (a line's words are checked without its icons' slots: "⟦3⟧ Take Off ⟦4⟧" is more slot than letters)
    let line_text = |l: &[Word]| {
        let whole = ocr::clean(l);
        if !whole.is_empty() {
            return whole;
        }
        let plain: Vec<Word> = l.iter().filter(|w| !w.text.starts_with('⟦')).cloned().collect();
        // (inside the box every line is its text: a line of numbers and a few words is kept, a speck isn't)
        let letters = plain.iter().flat_map(|w| w.text.chars()).filter(|c| c.is_alphanumeric()).count();
        if !plain.is_empty() && ocr::clean(&plain).is_empty() && letters < 4 {
            return String::new();
        }
        l.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    };
    let rows: Vec<String> = lines.iter().map(|l| line_text(l)).filter(|t| !t.is_empty()).collect();
    let en = rows.join(" ");
    let words_only = en.replace(|c: char| c == '⟦' || c == '⟧' || c.is_ascii_digit(), "");
    if words_only.chars().filter(|c| c.is_alphabetic()).count() < 3 || !ocr::looks_like_words(&words_only) {
        return None;
    }
    // its size and place: a line's pitch apart (one line: the game's), a line's pitch past its text on the right, a
    // little under its last line
    let tops: Vec<u32> = lines.iter().filter(|l| l.iter().any(|w| !w.text.starts_with('⟦'))).map(|l| band(l).0).collect();
    let mut steps: Vec<u32> = tops.windows(2).map(|p| p[1].saturating_sub(p[0])).filter(|&d| d > 0).collect();
    steps.sort_unstable();
    let pitch = steps.get(steps.len() / 2).copied().filter(|&p| p * 10 >= pitch_px * 7 && p * 10 <= pitch_px * 14).unwrap_or(pitch_px);
    let right = lines.iter().flatten().map(|w| w.rect.0 + w.rect.2).chain(icons.iter().map(|r| r.0 + r.2)).max()?;
    let x1 = measured.unwrap_or((right + pitch).min(x0 + (WIDEST * s) as u32));
    let last = lines.iter().map(|l| band(l).1).max()?;
    let y1 = measured.and_then(|r| bottom_edge(rgba, fw, fh, x0, r, last)).unwrap_or(last + (UNDER * s) as u32);
    if not_the_box(rgba, fw, fh, y1) {
        return None;
    }
    // its letters' colour: the light pixels of its words
    let mut ink: Vec<[u8; 3]> = Vec::new();
    for w in lines.iter().flatten().filter(|w| !w.text.starts_with('⟦')) {
        for y in (w.rect.1..(w.rect.1 + w.rect.3).min(fh)).step_by(2) {
            for x in (w.rect.0..(w.rect.0 + w.rect.2).min(fw)).step_by(2) {
                let k = ((y * fw + x) * 4) as usize;
                let p = [rgba[k], rgba[k + 1], rgba[k + 2]];
                if lum(rgba, fw, x, y) >= 170 {
                    ink.push(p);
                }
            }
        }
    }
    ink.sort_by_key(|p| p[0] as u32 + p[1] as u32 + p[2] as u32);
    let fg = ink.get(ink.len() / 2).copied().unwrap_or([235, 235, 235]);
    // (each icon's picture: its own pixels, its dim rim too, not the line's height)
    let icons = icons.iter().map(|&r| fitted(rgba, fw, fh, r)).collect();
    Some(HelpBox { rect: (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)), en, rows, icons, fg, pitch })
}

/// An icon's picture fitted to it: the pixels lighter or more colourful than the box's dark ground, a few pixels
/// round where it was found (a round icon's rim is dimmer than its middle), with a pixel to spare.
fn fitted(rgba: &[u8], fw: u32, fh: u32, (x, y, w, h): (u32, u32, u32, u32)) -> (u32, u32, u32, u32) {
    let s = fh as f64 / 1080.0;
    let (px, py) = ((3.0 * s) as u32, (5.0 * s) as u32);
    let (ax, ay) = (x.saturating_sub(px), y.saturating_sub(py));
    let (bx, by) = ((x + w + px).min(fw - 1), (y + h + py).min(fh - 1));
    let lit = |x: u32, y: u32| {
        let k = ((y * fw + x) * 4) as usize;
        let (r, g, b) = (rgba[k] as i32, rgba[k + 1] as i32, rgba[k + 2] as i32);
        let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
        lum(rgba, fw, x, y) >= 80 || (hi - lo >= 40 && hi >= 70)
    };
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for yy in ay..by {
        for xx in ax..bx {
            if lit(xx, yy) {
                (x0, y0, x1, y1) = (x0.min(xx), y0.min(yy), x1.max(xx), y1.max(yy));
            }
        }
    }
    if x0 > x1 || y0 > y1 {
        return (x, y, w, h);
    }
    let (x0, y0) = (x0.saturating_sub(1), y0.saturating_sub(1));
    let (x1, y1) = ((x1 + 1).min(fw - 1), (y1 + 1).min(fh - 1));
    (x0, y0, x1 + 1 - x0, y1 + 1 - y0)
}

/// Text in the help box's place that isn't the help box: a menu's list (the wardrobe, the map's lists — their lines go
/// on above it, starting where its text would) or a sign in the street (its letters in the box's margin). The box
/// has an empty margin left of its text; above it, the scene, not lines of text; a list there with no box edge on
/// the left is a menu. (fitted on 28 frames of the help box's place, 5 of them menus or a sign)
fn not_the_box(rgba: &[u8], fw: u32, fh: u32, bottom: u32) -> bool {
    let s = fh as f64 / 1080.0;
    let px = |v: f64| (v * s) as u32;
    let top = (TOP * s) as u32;
    let rows: Vec<u32> = (top + px(3.0)..bottom.saturating_sub(px(2.0)).min(fh - 1)).collect();
    if rows.is_empty() {
        return false;
    }
    // letters in the margin, between its left edge and its text
    let margin = rows.iter().filter(|&&y| (px(34.0)..px(46.0)).any(|x| lum(rgba, fw, x, y) >= 150)).count();
    if margin * 10 > rows.len() {
        return true;
    }
    // text's sharp edges above it, all over: a menu
    let mut busy = 0;
    for y in (px(150.0)..px(282.0)).step_by(2) {
        for x in (px(40.0)..px(400.0)).step_by(2) {
            if step(rgba, fw, (x, y), (x + 2, y)) >= 80 {
                busy += 1;
            }
        }
    }
    if busy as f64 >= 600.0 * s * s {
        return true;
    }
    // lines starting where its text starts, just above it, and no box edge on its left
    let listed = (px(170.0)..px(284.0))
        .filter(|&y| (px(46.0)..px(72.0)).any(|x| step(rgba, fw, (x, y), (x + 2, y)) >= 70 && lum(rgba, fw, x, y).max(lum(rgba, fw, x + 2, y)) >= 170))
        .count();
    let edge = rows.iter().filter(|&&y| step(rgba, fw, (px(29.0), y), (px(35.0), y)) >= 25).count();
    listed as f64 >= 20.0 * s && edge * 2 < rows.len()
}

/// How far the light steps from one pixel to another: the box's edge against the scene behind.
fn step(rgba: &[u8], fw: u32, (ax, ay): (u32, u32), (bx, by): (u32, u32)) -> u32 {
    lum(rgba, fw, ax, ay).abs_diff(lum(rgba, fw, bx, by))
}

/// The box's right edge: the first column past its text where the light steps on nearly every row from the box's
/// top to its last line (its rim against the scene: a letter's or a sign's edge doesn't run the box's whole height).
/// None when the scene behind is as dark as the box (no edge to see).
fn right_edge(rgba: &[u8], fw: u32, fh: u32, from: u32, to: u32, top: u32, bottom: u32) -> Option<u32> {
    let bottom = bottom.min(fh - 1);
    let rows: Vec<u32> = (top..bottom).collect();
    if rows.len() < 6 {
        return None;
    }
    (from.max(1)..to).find(|&x| {
        let n = rows.iter().filter(|&&y| step(rgba, fw, (x - 1, y), (x + 1, y)) >= 18).count();
        n * 100 >= rows.len() * 85
    })
}

/// The box's bottom edge: the first row under its last line where the light steps across nearly all of its width.
fn bottom_edge(rgba: &[u8], fw: u32, fh: u32, left: u32, right: u32, last: u32) -> Option<u32> {
    let s = fh as f64 / 1080.0;
    let cols: Vec<u32> = (left + 3..right.saturating_sub(3)).step_by(2).collect();
    if cols.len() < 6 {
        return None;
    }
    (last + 1..(last + (3.0 * UNDER * s) as u32).min(fh - 2)).find(|&y| {
        let n = cols.iter().filter(|&&x| step(rgba, fw, (x, y - 1), (x, y + 1)) >= 18).count();
        n * 100 >= cols.len() * 85
    })
}

/// The box's Arabic, its icons as slots "{1}" …: `find` gives the Arabic for an English with `n` slots "⟦1⟧" …
/// (0: plain words; it may ask for them to be translated). A list of controls, each line a button and what it
/// does ("⟦1⟧ Accelerate" / "⟦2⟧ Take Off"): line by line, each line's buttons before it. Else the box's whole
/// text, or its words without the icons with the icons after them. None until all of it is there.
pub fn translate(hb: &HelpBox, mut find: impl FnMut(&str, usize) -> Option<String>) -> Option<String> {
    let num = |t: &str| t.trim_start_matches('⟦').trim_end_matches('⟧').parse::<usize>().ok();
    let list = hb.rows.len() >= 2 && hb.rows.iter().all(|r| r.starts_with('⟦'));
    if list {
        let rows: Vec<Option<String>> = hb
            .rows
            .iter()
            .map(|r| {
                let words: Vec<&str> = r.split_whitespace().collect();
                let lead = words.iter().take_while(|w| w.starts_with('⟦')).count();
                // (the line's other icons numbered from 1 for its own translation, then back)
                let mut own: Vec<usize> = Vec::new();
                let rest: Vec<String> = words[lead..]
                    .iter()
                    .map(|w| match num(w) {
                        Some(g) if w.starts_with('⟦') => {
                            own.push(g);
                            format!("⟦{}⟧", own.len())
                        }
                        _ => w.to_string(),
                    })
                    .collect();
                let mut a = find(&rest.join(" "), own.len())?;
                for (k, g) in own.iter().enumerate() {
                    a = a.replace(&format!("{{{}}}", k + 1), &format!("{{#{g}}}"));
                }
                let a = a.replace("{#", "{");
                let lead: Vec<String> = words[..lead].iter().filter_map(|w| num(w)).map(|g| format!("{{{g}}}")).collect();
                Some(format!("{} {a}", lead.join(" ")))
            })
            .collect();
        return rows.into_iter().collect::<Option<Vec<String>>>().map(|r| r.join("\n"));
    }
    // (the icons its text has slots for; its words without them, the icons after them)
    let n = hb.en.split_whitespace().filter(|w| w.starts_with('⟦')).count();
    if let Some(a) = (n > 0).then(|| find(&hb.en, n)).flatten().filter(|a| a.contains('{')) {
        return Some(a);
    }
    let plain = hb.en.split_whitespace().filter(|w| !w.starts_with('⟦')).collect::<Vec<_>>().join(" ");
    find(&plain, 0).map(|a| if n == 0 || a.contains('{') { a } else { format!("{a} {}", (1..=n).map(|i| format!("{{{i}}}")).collect::<Vec<_>>().join(" ")) })
}

#[cfg(test)]
mod steady_tests {
    use super::*;
    use std::time::{Duration, Instant};

    const W: u32 = 1280;
    const H: u32 = 720;
    const BOX: (u32, u32, u32, u32) = (22, 192, 273, 94);

    /// A see-through dark box with rows of letters on it, over a scene moved by `shift`.
    fn frame(shift: u32, words: u32) -> Vec<u8> {
        let mut f = vec![255u8; (W * H * 4) as usize];
        for y in 0..H {
            for x in 0..W {
                let scene = (((x + shift) / 23 * 71 + y / 19 * 53) % 160 + 40) as u8;
                let inside = x >= BOX.0 && x < BOX.0 + BOX.2 && y >= BOX.1 && y < BOX.1 + BOX.3;
                let (ix, iy) = (x.wrapping_sub(BOX.0 + 10), y.wrapping_sub(BOX.1 + 8));
                let letter = inside && ix < 240 && iy % 20 < 14 && iy < 80 && (ix / 9 * 37 + iy / 20 * 17 + words) % 7 < 4 && ix % 4 < 2;
                let v = if letter { 230 } else if inside { 20 + scene / 5 } else { scene };
                let i = ((y * W + x) * 4) as usize;
                f[i..i + 3].fill(v);
            }
        }
        f
    }

    fn hb() -> HelpBox {
        HelpBox { rect: BOX, en: "x".into(), rows: vec![], icons: vec![], fg: [255; 3], pitch: 22 }
    }

    /// F168: the camera moves under the box: not read again; other words in it: read.
    #[test]
    fn the_game_moving_under_the_box_is_the_same_box() {
        let f = frame(0, 0);
        let r = Read::new(&f, W, H, Some(hb()));
        for shift in [0, 7, 20, 60, 200] {
            assert!(r.holds(&frame(shift, 0), W, H), "moved by {shift}");
        }
        assert!(!r.holds(&frame(0, 3), W, H), "other words");
        // (nothing readable there: not tried on every frame)
        assert!(Read::new(&f, W, H, None).holds(&f, W, H));
    }

    #[test]
    fn a_slow_frame_without_the_box_does_not_take_it_down() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut m = None;
        // (frames a second apart on a slow PC: one missed, or two, isn't the box gone)
        assert!(!over(&mut m, false, at(0)) && !over(&mut m, false, at(1000)) && over(&mut m, false, at(2000)));
        let mut m = None;
        assert!(!over(&mut m, false, at(0)) && !over(&mut m, false, at(100)) && !over(&mut m, false, at(200)) && over(&mut m, false, at(420)));
        let mut m = None;
        assert!((0..20).all(|i| !over(&mut m, true, at(i * 100))) && over(&mut m, true, at(2600)));
    }
}
