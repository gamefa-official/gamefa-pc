//! English text recognition, plus detection of words drawn in a colour (game highlights) instead
//! of white. The OCR engine itself is the host's (`TextEngine`): on the desktop the platform's
//! (Windows OCR, Apple Vision, Tesseract), on a phone ML Kit or Apple Vision. It only reads words in
//! a prepared dark-on-light picture; everything around that (the passes, which reading is kept,
//! speaker names, icons, colours) is here.

use anyhow::Result;

/// The host's text recognizer: the words in a dark-on-light picture (BGRA, 4 bytes per pixel, rows
/// `w * 4` bytes; grey, so the channel order doesn't matter), with their line numbers and boxes in
/// that picture's pixels. Called several times per area and frame (see `Ocr::recognize_checked`).
pub trait TextEngine {
    fn read(&self, bgra: &[u8], w: u32, h: u32) -> Result<Vec<RawWord>>;
    /// The largest picture side the engine accepts (bigger pictures are halved until they fit).
    fn max_dim(&self) -> u32 {
        2600
    }
    /// The picture's lines of text, each as it lies (see `TextLine`): for text that isn't level — GTA VI's
    /// phone, held tilted in the hand. The engine's own where it knows a line's corners (Apple Vision); else
    /// from `read`'s words (`lines_of`).
    fn read_lines(&self, bgra: &[u8], w: u32, h: u32) -> Result<Vec<TextLine>> {
        Ok(lines_of(self.read(bgra, w, h)?))
    }
    /// Ready to read now (a reader whose model is still downloading isn't: the other reader is used).
    fn ready(&self) -> bool {
        true
    }
    /// The words of lines whose places are known already (`rows`: x, y, w, h in the picture), read without looking
    /// for text first: None when the engine can't (only a reader with a recognizer of its own, PaddleOCR's, can).
    fn read_rows(&self, _bgra: &[u8], _w: u32, _h: u32, _rows: &[(u32, u32, u32, u32)]) -> Option<Result<Vec<RawWord>>> {
        None
    }
    /// (Gamefa) The same reader for another thread, where it can be used from one (see `Ocr::apart`).
    fn apart(&self) -> Option<Box<dyn TextEngine + Send>> {
        None
    }
}

/// (Gamefa, F170) The accurate reader is at work on another thread: one that asked for it now would wait seconds.
static APART_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Held while the reader works apart.
pub struct Apart(());

impl Apart {
    pub fn new() -> Apart {
        APART_BUSY.store(true, std::sync::atomic::Ordering::Relaxed);
        Apart(())
    }
    pub fn busy() -> bool {
        APART_BUSY.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Default for Apart {
    fn default() -> Self {
        Apart::new()
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        APART_BUSY.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A text line's height as the system's readers give it, from its letters' top to their baseline (`row_letters`).
const ROW_LINE_HEIGHT: f64 = 1.2;

/// The light letters in a row of the crop (one of `subtitle_rows`): where their top is (crop pixels) and how far
/// they go down to their baseline — not the tails of a g, p or y, whose few lit pixels go on below it.
fn row_letters(crop: &Crop, (x0, y0, rw, rh): (u32, u32, u32, u32)) -> Option<(f64, f64)> {
    let lum = |x: u32, y: u32| {
        let i = ((y * crop.w + x) * 4) as usize;
        (crop.rgba[i] as u32 * 299 + crop.rgba[i + 1] as u32 * 587 + crop.rgba[i + 2] as u32 * 114) / 1000
    };
    let (x1, y1) = ((x0 + rw).min(crop.w), (y0 + rh).min(crop.h));
    let counts: Vec<u32> = (y0..y1).map(|y| (x0..x1).filter(|&x| lum(x, y) >= 165).count() as u32).collect();
    let peak = *counts.iter().max()?;
    let top = counts.iter().position(|&c| c >= 4)?;
    let base = counts.iter().rposition(|&c| c * 4 >= peak)?;
    (base >= top && peak >= 4).then(|| ((y0 as usize + top) as f64, (base + 1 - top) as f64))
}

/// The rows of light text on a dark ground in a crop (GTA VI's subtitles on their see-through box): rows of pixels
/// with light ones on them, a line's height (`min_h`..`max_h` px), as wide as their light pixels go (the widest run
/// of them, a gap of three line heights ending it), on a dark ground. Bottom line first.
pub fn subtitle_rows(crop: &Crop, min_h: u32, max_h: u32) -> Vec<(u32, u32, u32, u32)> {
    let (w, h) = (crop.w, crop.h);
    if w < 16 || h < 8 {
        return Vec::new();
    }
    let lum = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        (crop.rgba[i] as u32 * 299 + crop.rgba[i + 1] as u32 * 587 + crop.rgba[i + 2] as u32 * 114) / 1000
    };
    let light = |x: u32, y: u32| lum(x, y) >= 165;
    let counts: Vec<u32> = (0..h).map(|y| (0..w).step_by(2).filter(|&x| light(x, y)).count() as u32).collect();
    let mut rows = Vec::new();
    let mut y = 0;
    while y < h {
        if counts[y as usize] < 4 {
            y += 1;
            continue;
        }
        // (a gap of two rows inside a line: between a letter's dot and its body)
        let y0 = y;
        let mut y1 = y;
        let mut gap = 0;
        while y < h && gap <= 2 {
            if counts[y as usize] >= 4 {
                y1 = y;
                gap = 0;
            } else {
                gap += 1;
            }
            y += 1;
        }
        let lh = y1 + 1 - y0;
        if lh < min_h || lh > max_h {
            continue;
        }
        // its light columns, in runs; the widest run (by light pixels) is the line
        let cols: Vec<u32> = (0..w).map(|x| (y0..=y1).filter(|&yy| light(x, yy)).count() as u32).collect();
        let mut runs: Vec<(u32, u32, u32)> = Vec::new();
        let mut x = 0;
        while x < w {
            if cols[x as usize] == 0 {
                x += 1;
                continue;
            }
            let (x0, mut x1, mut n, mut gap) = (x, x, 0u32, 0u32);
            while x < w && gap <= 3 * lh {
                if cols[x as usize] > 0 {
                    x1 = x;
                    n += cols[x as usize];
                    gap = 0;
                } else {
                    gap += 1;
                }
                x += 1;
            }
            runs.push((x0, x1, n));
        }
        let Some(&(x0, x1, _)) = runs.iter().max_by_key(|r| r.2) else { continue };
        if x1 - x0 < 2 * lh {
            continue;
        }
        // on a dark ground: the line's box mostly dark
        let mut ground: Vec<u32> = Vec::new();
        for yy in (y0..=y1).step_by(2) {
            for xx in (x0..=x1).step_by(3) {
                ground.push(lum(xx, yy));
            }
        }
        ground.sort_unstable();
        if ground[ground.len() / 2] > 100 {
            continue;
        }
        let (px, py) = (lh / 2, lh / 4 + 1);
        let rx0 = x0.saturating_sub(px);
        let ry0 = y0.saturating_sub(py);
        rows.push((rx0, ry0, (x1 + px).min(w - 1) - rx0, (y1 + py).min(h - 1) - ry0));
    }
    rows.reverse();
    rows
}

/// This build has the phones' reader for the game's pages (`phone_pages`): PaddleOCR, on 64-bit Android
/// and iOS.
pub const HAS_PAGES_READER: bool = cfg!(feature = "paddle");

/// A reader for the game's pages the app turns on (getting it ready the first time: downloading its
/// models, loading them) or off.
pub trait PagesSwitch: Send + Sync {
    /// `status` hears what it's doing (downloading, ready, unavailable) when it is got ready.
    fn set(&self, on: bool, status: Box<dyn Fn(String) + Send>);
}

/// The phones' accurate reader for the game's pages (PaddleOCR, its models kept under `data_dir`) when
/// this build has one: its engine (for `Ocr::with_pages`; not ready until it's on and loaded) and its
/// switch. Off until it's switched on.
pub fn phone_pages(data_dir: &std::path::Path) -> Option<(Box<dyn TextEngine + Send>, std::sync::Arc<dyn PagesSwitch>)> {
    #[cfg(feature = "paddle")]
    {
        use crate::ocr_paddle::{Engine, PHONE, Reader, models_dir};
        // (two threads: the stream's decoding and drawing keep the others)
        let reader = Reader::new(&PHONE, models_dir(data_dir, &PHONE), 2);
        reader.set_on(false);
        return Some((Box::new(Engine(reader.clone())), reader));
    }
    #[cfg(not(feature = "paddle"))]
    {
        let _ = data_dir;
        None
    }
}

/// A reading's words as its lines, each as it lies: a line runs from its first word's middle to its last
/// one's (Windows' reader and Tesseract give each word its own box: along a tilted line they step down or up),
/// and its text is as tall as its words' boxes are, most of them (the box round a whole tilted line is twice
/// as tall as its letters).
pub fn lines_of(words: Vec<RawWord>) -> Vec<TextLine> {
    let mut by_line: std::collections::BTreeMap<u32, Vec<RawWord>> = Default::default();
    for word in words {
        by_line.entry(word.line).or_default().push(word);
    }
    by_line
        .into_values()
        .map(|mut ws| {
            ws.sort_by(|a, b| a.x.total_cmp(&b.x));
            let (first, last) = (&ws[0], &ws[ws.len() - 1]);
            let mut hs: Vec<f64> = ws.iter().map(|w| w.h).collect();
            hs.sort_by(f64::total_cmp);
            TextLine {
                t: ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
                l: [first.x, first.y + first.h / 2.0],
                r: [last.x + last.w, last.y + last.h / 2.0],
                h: hs[hs.len() / 2],
            }
        })
        .collect()
}

/// A word as the engine reports it, in the (prepared) image's pixels.
#[derive(Clone)]
pub struct RawWord {
    pub line: u32,
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A line of text as it lies in a picture: its words, the middle of its left and right ends and its text's
/// height — the picture's pixels, from its top left.
#[derive(Clone, Debug)]
pub struct TextLine {
    pub t: String,
    pub l: [f64; 2],
    pub r: [f64; 2],
    pub h: f64,
}

/// An RGBA image crop.
pub struct Crop {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Crop {
    /// Cut a rectangle given as fractions (0..1) out of a full RGBA frame.
    pub fn from_frame(rgba: &[u8], fw: u32, fh: u32, x: f64, y: f64, w: f64, h: f64) -> Option<Crop> {
        let x0 = ((x.clamp(0.0, 1.0)) * fw as f64) as u32;
        let y0 = ((y.clamp(0.0, 1.0)) * fh as f64) as u32;
        let x1 = (((x + w).clamp(0.0, 1.0)) * fw as f64) as u32;
        let y1 = (((y + h).clamp(0.0, 1.0)) * fh as f64) as u32;
        let (cw, ch) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        if cw < 8 || ch < 8 {
            return None;
        }
        let mut out = Vec::with_capacity((cw * ch * 4) as usize);
        for row in y0..y1 {
            let start = ((row * fw + x0) * 4) as usize;
            out.extend_from_slice(&rgba[start..start + (cw * 4) as usize]);
        }
        Some(Crop { w: cw, h: ch, rgba: out })
    }

    pub fn px(&self, x: u32, y: u32) -> (i32, i32, i32) {
        let i = ((y * self.w + x) * 4) as usize;
        (self.rgba[i] as i32, self.rgba[i + 1] as i32, self.rgba[i + 2] as i32)
    }
}

#[derive(Clone)]
pub struct Word {
    pub text: String,
    /// Box in crop pixels: x, y, w, h.
    pub rect: (u32, u32, u32, u32),
    /// Which text line the OCR put this word on (0 = first line).
    pub line: u32,
}

/// The game pages' readers as the player chose them on their switches (`Config::page_readers`; set by the engine
/// before it reads a frame): None until then (a page read as the host made its `Ocr`).
static PAGE_READERS: std::sync::RwLock<Option<std::collections::BTreeMap<String, String>>> = std::sync::RwLock::new(None);

thread_local! {
    /// The page being read now: the reader for the parts its script asks the accurate one for (a map place's box).
    /// 0: the accurate one (the default), 1: the system's (the page set to it), 2: PaddleOCR.
    static PART_READER: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// The game page switches whose text is read on its own (`f.ocr`'s `part`), not with the rest of its page: GTA VI's
/// map's objective card and place box (the pause menu is one page of many switches). Their reader is theirs alone.
pub const OWN_READER_PARTS: [&str; 2] = ["pause_map", "pause_map_box"];

/// The game pages' readers as chosen, by their switch's id.
/// The iPhone app reads everything with the system's reader unless the player picks PaddleOCR (PaddleOCR there ran
/// the phones out of memory): its read areas, game pages and their parts alike.
pub const SYSTEM_BY_DEFAULT: bool = cfg!(target_os = "ios");

pub fn set_page_readers(readers: std::collections::BTreeMap<String, String>) {
    *PAGE_READERS.write().unwrap() = Some(readers);
}

pub struct Ocr {
    engine: Box<dyn TextEngine>,
    /// An accurate reader that needs one pass only (PaddleOCR): `recognize` and `read_screen` read once.
    one_pass: bool,
    /// The reader for the game's pages, when the host has a more accurate one than for the subtitles
    /// (see `pages`).
    pages: Option<Box<Ocr>>,
    /// The accurate reader only where a page asks for it (`page_script`): the phones', where it takes a
    /// second or more for a whole page.
    pages_where_asked: bool,
}

impl Ocr {
    /// Reading with the host's recognizer.
    pub fn with_engine(engine: Box<dyn TextEngine>) -> Self {
        Self { engine, one_pass: false, pages: None, pages_where_asked: false }
    }

    /// And a more accurate reader for the game's pages and snapshots (slower: read only when a page is
    /// read, not every frame). It reads once, as it is: no second or third pass.
    pub fn with_pages(mut self, engine: Box<dyn TextEngine>) -> Self {
        self.pages = Some(Box::new(Ocr { engine, one_pass: true, pages: None, pages_where_asked: false }));
        self
    }

    /// The same, but the game's pages read with this reader except the parts that ask for the accurate one
    /// (a map place's box, the help box, the phone's chats and message bubble): the phones, where the accurate
    /// one takes a second or more for a whole page.
    pub fn with_pages_where_asked(self, engine: Box<dyn TextEngine>) -> Self {
        Self { pages_where_asked: true, ..self.with_pages(engine) }
    }

    /// The reader a game's pages script reads with: the accurate one (`pages`), or this one where the accurate
    /// one is kept to the parts that ask for it (`with_pages_where_asked`).
    pub fn page_script(&self) -> &Ocr {
        if self.pages_where_asked { self } else { self.pages() }
    }

    /// The words of the given rows of the crop (see `subtitle_rows`), read by the engine's recognizer alone, the
    /// rows' places taken as found: None when the engine has no recognizer of its own.
    pub fn recognize_rows(&self, crop: &Crop, rows: &[(u32, u32, u32, u32)]) -> Option<Vec<Word>> {
        let mut bgra = crop.rgba.clone();
        for p in bgra.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let got = self.engine.read_rows(&bgra, crop.w, crop.h, rows)?.ok()?;
        // (each row's letters: from their top to their baseline)
        let letters: Vec<Option<(f64, f64)>> = rows.iter().map(|&r| row_letters(crop, r)).collect();
        Some(
            got.into_iter()
                // (each word as tall as the system's readers make a line of those letters: its letters' top to baseline
                // × 1.2, as Windows' words measure on GTA VI's subtitles. The row's whole height — cut with a quarter of a
                // line above and below — drew the translation a size bigger; its lit rows alone a size smaller, and
                // smaller still on a line without a g, p or y going down)
                .map(|r| {
                    let (h, y) = match letters.get(r.line as usize).copied().flatten() {
                        Some((top, cap)) => {
                            let h = cap * ROW_LINE_HEIGHT;
                            (h, top - (h - cap) / 2.0)
                        }
                        None => {
                            let inner = ((r.h - 2.0) / 1.5).max(1.0);
                            (inner, r.y + (r.h - inner) / 2.0)
                        }
                    };
                    Word { text: r.text, rect: (r.x.max(0.0) as u32, y.max(0.0) as u32, r.w.max(1.0) as u32, h.round().max(1.0) as u32), line: r.line }
                })
                .collect(),
        )
    }

    /// The reader a page whose switches are `switches` is read with: PaddleOCR when one of them is set to it, the
    /// system's otherwise (the parts its script asks the accurate reader for keep PaddleOCR unless the page is set
    /// to the system's reader). Before the engine set the readers: as `page_script`.
    pub fn for_page(&self, switches: &[&str]) -> &Ocr {
        let readers = PAGE_READERS.read().unwrap();
        let Some(m) = readers.as_ref() else {
            PART_READER.with(|p| p.set(0));
            return self.page_script();
        };
        let chosen: Vec<&str> = switches.iter().filter(|s| !OWN_READER_PARTS.contains(s)).filter_map(|s| m.get(*s).map(String::as_str)).collect();
        let (part, ocr) = if chosen.contains(&"paddle") {
            (2, self.pages())
        } else if chosen.contains(&"system") {
            (1, self)
        } else {
            (0, self)
        };
        PART_READER.with(|p| p.set(part));
        ocr
    }

    /// The reader for a part a page script asks the accurate reader for (the map's place box): the accurate one
    /// unless its page is set to the system's reader.
    pub fn for_asked_part(&self) -> &Ocr {
        match PART_READER.with(|p| p.get()) {
            1 => self,
            0 if SYSTEM_BY_DEFAULT => self,
            _ => self.pages(),
        }
    }

    /// The reader for a part of a page with a switch of its own (the map's objective card, its place box, the
    /// card of a place looked for): PaddleOCR unless that switch is set to the system's reader.
    pub fn for_own_part(&self, part: &str) -> &Ocr {
        let chosen = PAGE_READERS.read().unwrap().as_ref().and_then(|m| m.get(part).cloned());
        let system = match chosen.as_deref() {
            Some("system") => true,
            Some("paddle") => false,
            _ => SYSTEM_BY_DEFAULT,
        };
        if system { self } else { self.pages() }
    }

    /// Whether this is the accurate reader (PaddleOCR), not the system's.
    pub fn is_accurate(&self) -> bool {
        self.one_pass
    }

    /// The accurate reader (`pages`) when `paddle`, else this one.
    pub fn reader(&self, paddle: bool) -> &Ocr {
        if paddle { self.pages() } else { self }
    }

    /// Is there an accurate reader, ready now (`pages` is it then, not this one)?
    pub fn pages_ready(&self) -> bool {
        self.pages.as_deref().is_some_and(|p| p.engine.ready())
    }

    /// (Gamefa, F170) The accurate reader for a thread of its own, when it's ready and the host's can: a phone's chat took it
    /// up to five seconds on a small processor, and the subtitles, and everything told by the time, waited for it.
    pub fn apart(&self) -> Option<Box<dyn TextEngine + Send>> {
        self.pages.as_deref().filter(|p| p.engine.ready()).and_then(|p| p.engine.apart())
    }

    /// The reader of such an engine (one pass, as `pages`).
    pub fn of_pages(engine: Box<dyn TextEngine>) -> Ocr {
        Ocr { engine, one_pass: true, pages: None, pages_where_asked: false }
    }

    /// The reader for the game's pages: the accurate one when the host gave one and it's ready, else
    /// this one.
    pub fn pages(&self) -> &Ocr {
        self.pages.as_deref().filter(|p| p.engine.ready()).unwrap_or(self)
    }

    /// Prepare for OCR: take each pixel's brightest channel (so coloured words are as bright as white
    /// ones), invert to dark-on-light, and upscale tiny text. Returns BGRA bytes, size, and the factor
    /// that maps OCR-image pixels back to crop pixels.
    fn preprocess(crop: &Crop, mode: Prep, max_dim: u32) -> (Vec<u8>, u32, u32, f64) {
        let scale = if crop.h < 60 { 2 } else { 1 };
        let (w, h) = (crop.w * scale, crop.h * scale);
        let inside = matches!(mode, Prep::Outlined).then(|| outlined_letters(crop));
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let v = match &inside {
                    Some(m) => if m[((y / scale) * crop.w + x / scale) as usize] { 0 } else { 255 },
                    None => {
                        let (r, g, b) = crop.px(x / scale, y / scale);
                        255 - prep_value(mode, r, g, b)
                    }
                };
                out.extend_from_slice(&[v, v, v, 255]);
            }
        }
        if w > max_dim || h > max_dim {
            // Very wide crops: halve until it fits (rare; OCR limit is ~2600 px).
            let mut img = image::RgbaImage::from_raw(w, h, out).unwrap();
            while img.width() > max_dim || img.height() > max_dim {
                img = image::imageops::resize(&img, img.width() / 2, img.height() / 2, image::imageops::FilterType::Triangle);
            }
            let (nw, nh) = img.dimensions();
            return (img.into_raw(), nw, nh, crop.w as f64 / nw as f64);
        }
        (out, w, h, 1.0 / scale as f64)
    }

    /// Read the crop twice — once as is (best for outlined subtitles), once keeping only near-white
    /// and strongly coloured pixels (best when a lamp or sky shows through GTA's see-through
    /// instructions box) — and keep whichever reading has more real-looking words. A reading can
    /// look clean yet have silently lost words, so both always run.
    pub fn recognize(&self, crop: &Crop) -> Result<Vec<Word>> {
        Ok(self.recognize_checked(crop)?.0)
    }

    /// Snapshots: every word on a whole frame, read both ways (bright text; white or coloured text),
    /// the second reading adding the words the first one missed.
    pub fn read_screen(&self, crop: &Crop) -> Result<Vec<Word>> {
        let mut words = drop_junk(self.recognize_with(crop, Prep::Brightest)?);
        if self.one_pass {
            return Ok(words);
        }
        let overlaps = |a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)| {
            let w = (a.0 + a.2).min(b.0 + b.2) as i64 - a.0.max(b.0) as i64;
            let h = (a.1 + a.3).min(b.1 + b.3) as i64 - a.1.max(b.1) as i64;
            w > 0 && h > 0 && (w * h) as f64 > 0.3 * (a.2 as f64 * a.3 as f64).min(b.2 as f64 * b.3 as f64)
        };
        for w in drop_junk(self.recognize_with(crop, Prep::WhiteOrColour)?) {
            if !words.iter().any(|o| overlaps(o.rect, w.rect)) {
                words.push(w);
            }
        }
        Ok(words)
    }

    /// `recognize`, and whether the reading is sure: the two ways of reading agree (or one only
    /// missed a line the other has, like a grey speaker's). Not sure: text still animating in —
    /// GTA VI's instructions start with a white glow around their outline that fades away.
    pub fn recognize_checked(&self, crop: &Crop) -> Result<(Vec<Word>, bool)> {
        let (words, sure, first) = self.recognize_passes(crop, false)?;
        Ok((with_speaker_name(words, &first), sure))
    }

    /// As `recognize_checked`, for a game whose lines start with their speaker (Gamefa F244): a first pass that reads "Name: a
    /// clean sentence" is enough. The second pass, half of it lost in the scenery ("Atreus: Youwatc!"), made it wait three times
    /// as long. (it is still read the same twice before it is translated)
    pub fn recognize_named(&self, crop: &Crop) -> Result<(Vec<Word>, bool)> {
        let (words, sure, first) = self.recognize_passes(crop, true)?;
        Ok((with_speaker_name(words, &first), sure))
    }

    /// The part above an area's own lines (`engine::read_stacked`): one look, and the other passes only when it saw words.
    pub fn recognize_above(&self, crop: &Crop) -> Result<(Vec<Word>, bool)> {
        let first = drop_junk(self.recognize_with(crop, Prep::Brightest)?);
        let txt = first.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join(" ");
        if quality(&first).0 < 4 || !looks_like_words(&txt) {
            return Ok((Vec::new(), true));
        }
        self.recognize_checked(crop)
    }

    /// The reading taken, whether it is sure, and the first pass's reading (see `with_speaker_name`).
    fn recognize_passes(&self, crop: &Crop, named: bool) -> Result<(Vec<Word>, bool, Vec<Word>)> {
        let first = drop_junk(self.recognize_with(crop, Prep::Brightest)?);
        if self.one_pass {
            return Ok((first.clone(), true, first));
        }
        // (F308: read cleanly already, and sure whatever the second pass says: one picture, not two or three — on a phone each
        // takes 100 to 400 ms, and a quarrel's short lines were gone before they had been read twice)
        if named && (clean_named(&first) || clean_sentence(&first)) {
            return Ok((first.clone(), true, first));
        }
        let second = drop_junk(self.recognize_with(crop, Prep::WhiteOrColour)?);
        let score = |w: &[Word]| {
            let (g, b) = quality(w);
            g - 2 * b
        };
        if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
            let txt = |w: &[Word]| w.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join(" ");
            eprintln!("[ocr] pass1 {:?} (score {}) | pass2 {:?} (score {})", txt(&first), score(&first), txt(&second), score(&second));
        }
        // The second reading must clearly win: a 1-character edge is usually a misread ("time" for "the").
        // (a pass that read nothing never replaces one that read something: "nothing" scores 0, which
        // can beat a junky but useful read such as "gussian FaiLedj" for the Pricedown title)
        let txt = |w: &[Word]| w.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join(" ");
        // the two readings disagree, or the one taken looks wrong ("to aim uold", "aim7ät")
        let unsure = !agree(&txt(&first), &txt(&second));
        let (t1, t2) = (txt(&first), txt(&second));
        // (the first read nothing, the second read words: a rough reading of what's there beats nothing —
        // white letters over sunlit gravel, "Drive t0'the prisgn": as nothing, the line on screen went and
        // came back every few frames, its translation flickering)
        let rough = first.is_empty() && quality(&second).0 >= 6 && looks_like_words(&txt(&second));
        let took_second = !second.is_empty() && (score(&second) >= score(&first) + 3 || rough);
        let first_kept = first.clone();
        let second_kept = second.clone();
        let best = if took_second { second } else { first };
        // Outlined letters over a bright floor (GTA VI's instructions under the subtitles): read once
        // more with only the letters inside their outline.
        // (and when neither pass read anything: white letters in a thin outline over sunlit sand or
        // concrete are as bright as the ground, so the plain passes see no text at all)
        if unsure || best.is_empty() || quality(&best).1 > 0 || words_out_of_order(&best) {
            let third = drop_junk(self.recognize_with(crop, Prep::Outlined)?);
            if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                eprintln!("[ocr] pass3 {:?} (score {})", txt(&third), score(&third));
            }
            // (and only with as many words the other passes read too: "tix myeleg" scores as plain
            // letters, but no other pass saw those words)
            let t3 = txt(&third);
            let best_others = if took_second { [t1.as_str(), &t3] } else { [t2.as_str(), &t3] }.join(" ");
            let third_ok = agreed(&third, &[t1.as_str(), &t2].join(" ")) >= agreed(&best, &best_others);
            // (a clear edge, like the second pass: "lget's" beat "Let's" by one point)
            if !third.is_empty() && score(&third) >= score(&best) + 2 && !words_out_of_order(&third) && third_ok {
                return Ok((third, false, first_kept));
            }
            // Half the line over sunlit ground, half over shade: each pass reads its own half
            // ("Good that good" | "You don't fix it too good"). Clean words the others read where
            // the reading taken has a gap go in.
            let filled = fill_gaps(&best, &[&first_kept, &third, if took_second { &[][..] } else { &second_kept }]);
            if filled.len() > best.len() {
                return Ok((filled, false, first_kept));
            }
        }
        Ok((best, !unsure, first_kept))
    }

    /// The crop's lines of text, each as it lies (`TextEngine::read_lines`), in the crop's pixels.
    pub fn lines_with(&self, crop: &Crop, mode: Prep) -> Result<Vec<TextLine>> {
        let (bgra, w, h, back) = Self::preprocess(crop, mode, self.engine.max_dim());
        let scaled = |p: [f64; 2]| [p[0] * back, p[1] * back];
        Ok(self.engine.read_lines(&bgra, w, h)?.into_iter().map(|l| TextLine { t: l.t, l: scaled(l.l), r: scaled(l.r), h: l.h * back }).collect())
    }

    pub fn recognize_with(&self, crop: &Crop, mode: Prep) -> Result<Vec<Word>> {
        let (bgra, w, h, back) = Self::preprocess(crop, mode, self.engine.max_dim());
        Ok(self
            .engine
            .read(&bgra, w, h)?
            .into_iter()
            .map(|r| Word {
                line: r.line,
                text: r.text,
                rect: ((r.x * back) as u32, (r.y * back) as u32, (r.w * back).ceil() as u32 + 1, (r.h * back).ceil() as u32 + 1),
            })
            .collect())
    }
}

/// Two words OCR glued with a dot it saw in the gap: "my.leg" -> "my leg" (both sides at least two
/// lower-case letters, so "e.g." and "U.S." stay).
fn split_glued(w: &str) -> String {
    if let Some((a, b)) = w.split_once('.') {
        let low = |t: &str, n: usize| t.chars().take_while(|c| c.is_ascii_lowercase()).count() >= n;
        let a_tail: String = a.chars().rev().take_while(|c| c.is_ascii_lowercase()).collect();
        if a_tail.len() >= 2 && a_tail.len() == a.trim_start_matches(|c: char| !c.is_alphanumeric()).len() && low(b, 2) && !b.contains('.') {
            return format!("{a} {b}");
        }
    }
    w.to_string()
}

/// "Name: a sentence", every word of it read cleanly.
fn clean_named(words: &[Word]) -> bool {
    let (good, bad) = quality(words);
    let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    good >= 10 && bad == 0 && name_words(words).is_some_and(|(n, ..)| words.len() > n) && looks_like_words(&text) && !words_out_of_order(words)
}

/// "A whole sentence, its end read too." (F308, games without speaker names): every word of it read cleanly, from a capital
/// letter to the mark that ends it — a line half faded in, or cut by something bright, has no end.
fn clean_sentence(words: &[Word]) -> bool {
    let (good, bad) = quality(words);
    let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    let quote = |c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\'' | '\u{2019}');
    good >= 8
        && bad == 0
        && words.len() >= 2
        && text.trim_start_matches(quote).starts_with(|c: char| c.is_ascii_uppercase())
        && text.trim_end_matches(quote).ends_with(['.', '?', '!', '\u{2026}'])
        && looks_like_words(&text)
        && !words_out_of_order(words)
}

/// GTA VI's speaker names ("Dobbs: Not to be annoying…"): a pale colour that only the first pass
/// (brightest channel) reads when it sits over something bright. When that pass starts a line with
/// "Name:" left of where the reading taken starts that line, the name goes in front of it.
fn with_speaker_name(mut words: Vec<Word>, first: &[Word]) -> Vec<Word> {
    let Some((n, name, (nx, ny, nw, nh))) = name_words(first) else { return words };
    if name_words(&words).is_some() {
        return words;
    }
    // the same name read without its colon ("Cal I will"): give it back
    let bare: Vec<String> = name.trim_end_matches(':').split_whitespace().map(String::from).collect();
    let line: Vec<(u32, String)> = top_line(&words).iter().map(|w| (w.rect.0, w.text.clone())).collect();
    if line.len() > n && line[..n].iter().map(|(_, t)| t).eq(bare.iter()) && line[0].0 < nx + nw {
        let x = line[n - 1].0;
        if let Some(w) = words.iter_mut().find(|w| w.rect.0 == x && w.text == bare[n - 1]) {
            w.text.push(':');
        }
        return words;
    }
    let cy = ny + nh / 2;
    // the words of the same line, all to the right of the name
    let same_line: Vec<&Word> = words.iter().filter(|w| w.rect.1 <= cy && cy <= w.rect.1 + w.rect.3).collect();
    if same_line.is_empty() || same_line.iter().any(|w| w.rect.0 < nx + nw) {
        return words;
    }
    let line = same_line[0].line;
    let at = words.iter().position(|w| w.line == line).unwrap_or(0);
    // (each word of the name, from the first pass, in front)
    let named: Vec<Word> = top_line(first)[..n].iter().map(|w| Word { line, text: w.text.clone(), rect: w.rect }).collect();
    for (k, w) in named.into_iter().enumerate() {
        words.insert(at + k, w);
    }
    words
}

/// How many words at the start of a line make a speaker name: "Dobbs:" (1) or "Real Dimez:",
/// "Officer Smith:" (2), "Bae - Luxe:" (3, the hyphen read apart) — capitalised words, the last ending with a colon.
pub fn name_len(tokens: &[&str]) -> Option<usize> {
    let first = tokens.first()?;
    if speaker_name(first).is_some() {
        return Some(1);
    }
    let capital_word = first.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && first.chars().count() >= 2
        && first.chars().all(|c| c.is_alphabetic() || is_apostrophe(c) || is_dash(c) || c == '.');
    if !capital_word {
        return None;
    }
    // (the second word may start with the name's apostrophe or hyphen, read apart: "Dre 'Quan:", "Bae -Luxe:")
    let mark = |c: char| is_apostrophe(c) || is_dash(c);
    if tokens.get(1).is_some_and(|t| speaker_name(t.trim_start_matches(mark)).is_some()) {
        return Some(2);
    }
    // (or the hyphen read as a word of its own: "Bae - Luxe:")
    let lone_dash = tokens.get(1).is_some_and(|t| !t.is_empty() && t.chars().all(is_dash));
    (lone_dash && tokens.get(2).is_some_and(|t| speaker_name(t).is_some())).then_some(3)
}

/// A hyphen as the OCR reads one: - ‐ ‑ ‒ – — − (and the small and full-width ones).
pub fn is_dash(c: char) -> bool {
    matches!(c, '-' | '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' | '\u{fe63}' | '\u{ff0d}')
}

/// An apostrophe as the OCR reads one: ' ’ ‘ ʼ ` ´.
pub fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '\u{2018}' | '\u{02bc}' | '`' | '\u{00b4}')
}

/// The OCR's apostrophes and hyphens as the plain ones ("Dre’Quan" -> "Dre'Quan", "Bae–Luxe" -> "Bae-Luxe").
pub fn plain_marks(s: &str) -> String {
    s.chars().map(|c| if is_apostrophe(c) { '\'' } else if is_dash(c) { '-' } else { c }).collect()
}

/// A name with plain marks, joined where the OCR split it at one ("Dre' Quan" -> "Dre'Quan",
/// "Bae - Luxe" -> "Bae-Luxe").
pub fn joined_name(s: &str) -> String {
    let mut name = plain_marks(s);
    for (from, to) in [(" - ", "-"), ("' ", "'"), (" '", "'"), ("- ", "-"), (" -", "-")] {
        name = name.replace(from, to);
    }
    name
}

/// A line starting with a speaker name: (the name with its colon, "Real Dimez:"; the rest of the line).
pub fn split_name(text: &str) -> Option<(String, &str)> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let n = name_len(&tokens)?;
    let last = tokens[n - 1];
    let end = text.find(last)? + last.len();
    // (the marks made plain, and a name split at one joined: "Dre' Quan:" -> "Dre'Quan:", "Bae - Luxe:" -> "Bae-Luxe:")
    let name = joined_name(&tokens[..n].join(" "));
    Some((name, text[end..].trim_start()))
}

/// The words of the top line, left to right (by position: the OCR can number two stacked lines alike).
pub(crate) fn top_line(words: &[Word]) -> Vec<&Word> {
    let Some(top) = words.iter().min_by_key(|w| w.rect.1 + w.rect.3 / 2) else { return Vec::new() };
    let (ty0, ty1) = (top.rect.1, top.rect.1 + top.rect.3);
    let mut line: Vec<&Word> = words.iter().filter(|w| (ty0..=ty1).contains(&(w.rect.1 + w.rect.3 / 2))).collect();
    line.sort_by_key(|w| w.rect.0);
    line
}

/// The speaker name at the start of the top line: (how many words, their text with the colon, their box).
fn name_words(words: &[Word]) -> Option<(usize, String, (u32, u32, u32, u32))> {
    let line = top_line(words);
    let n = name_len(&line.iter().map(|w| w.text.as_str()).collect::<Vec<_>>())?;
    let (x0, y0) = (line[..n].iter().map(|w| w.rect.0).min()?, line[..n].iter().map(|w| w.rect.1).min()?);
    let x1 = line[..n].iter().map(|w| w.rect.0 + w.rect.2).max()?;
    let y1 = line[..n].iter().map(|w| w.rect.1 + w.rect.3).max()?;
    Some((n, line[..n].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "), (x0, y0, x1 - x0, y1 - y0)))
}

/// The text block (crop pixels) of a reading, words and icons together; None without a crop or words.
pub fn text_with_icons_block(c: Option<&Crop>, words: &[Word]) -> Option<(u32, u32, u32, u32)> {
    c.and_then(|c| text_with_icons(c, words).2)
}

/// The game's own box around a text block (GTA's see-through help box): its edges found where the
/// brightness leaves the box's own level, scanning out from the text (crop pixels: x, y, w, h). The
/// level inside is the median brightness of the block's columns (letters are a minority of each
/// column); an edge is the first of 3 columns (rows) in a row that differ from it by 14 or more,
/// within 3 line heights of the text. None when an edge isn't clear (no box, or busy scenery).
pub fn box_around(c: &Crop, block: (u32, u32, u32, u32), line_h: u32) -> Option<(u32, u32, u32, u32)> {
    let (bx, by, bw, bh) = block;
    if bw == 0 || bh == 0 || c.w == 0 || c.h == 0 {
        return None;
    }
    let lum = |x: u32, y: u32| {
        let i = ((y * c.w + x) * 4) as usize;
        c.rgba[i].max(c.rgba[i + 1]).max(c.rgba[i + 2]) as i32
    };
    let median = |mut v: Vec<i32>| {
        v.sort_unstable();
        v[v.len() / 2]
    };
    let (y0, y1) = (by, (by + bh).min(c.h));
    let col = |x: u32| median((y0..y1).map(|y| lum(x, y)).collect());
    let (x0, x1) = (bx, (bx + bw).min(c.w));
    let reach = 3 * line_h.max(4);
    // walks out from the text: the box's own level is taken right next to it (its padding; the box
    // is lighter over a bright sky), and the edge is the first of 3 values in a row 14 or more off it
    let edge = |steps: Vec<u32>, at: &dyn Fn(u32) -> i32| -> Option<u32> {
        if steps.len() < 8 {
            return None;
        }
        let inside = median(steps[1..4].iter().map(|&s| at(s)).collect());
        let mut run = 0;
        for (i, &s) in steps.iter().enumerate().skip(1) {
            if (at(s) - inside).abs() >= 14 {
                run += 1;
                if run == 3 {
                    return Some(steps[i - 2]);
                }
            } else {
                run = 0;
            }
        }
        None
    };
    // The left edge must be clear (GTA VI's box has a darker rim there): no box, no edge — credits or
    // scenery read as text have none. The game pads the text alike on both sides, so a right or bottom
    // edge lost in dark scenery (a step of only ~15) is taken from that padding.
    let left = edge((x0.saturating_sub(reach)..x0).rev().collect(), &col)?; // first column outside, going left
    let lx = left + 1;
    let pad = x0.saturating_sub(lx);
    let lh = line_h.max(4) as f64;
    if !(0.3 * lh..=2.5 * lh).contains(&(pad as f64)) {
        return None; // not a box's padding
    }
    let rx = edge((x1..(x1 + reach).min(c.w)).collect(), &col)
        .filter(|&r| r.saturating_sub(x1) <= 2 * pad + 4)
        .unwrap_or((x1 + pad).min(c.w));
    // To the pixel: an edge is where the brightness crosses halfway from the box's to the scene's (the
    // step above takes the first column well off the box's level, a pixel or two out: the box's rim
    // and its soft edge went outside it, and its translation's box came out narrower on the left).
    let lx = {
        let (out, inn) = (col(lx.saturating_sub(4)), col((lx + 4).min(c.w - 1)));
        (lx.saturating_sub(3)..=(lx + 3).min(c.w - 1)).find(|&x| (col(x) - inn).abs() < (col(x) - out).abs()).unwrap_or(lx)
    };
    let rx = {
        let (out, inn) = (col((rx + 3).min(c.w - 1)), col(rx.saturating_sub(5)));
        (rx.saturating_sub(4)..(rx + 3).min(c.w)).rev().find(|&x| (col(x) - inn).abs() < (col(x) - out).abs()).map(|x| x + 1).unwrap_or(rx)
    };
    let row = |y: u32| median((lx..rx).step_by(2).map(|x| lum(x, y)).collect());
    let bottom = edge((y1..(y1 + reach).min(c.h)).collect(), &row)
        .filter(|&b| b.saturating_sub(y1) <= 2 * pad + 4)
        .unwrap_or((y1 + pad * 3 / 5).min(c.h));
    let top = edge((y0.saturating_sub(reach)..y0).rev().collect(), &row).map(|t| t + 1).unwrap_or(y0.saturating_sub(pad * 3 / 5));
    (rx > lx && bottom > top).then_some((lx, top, rx - lx, bottom - top))
}

/// "Dobbs:" -> "Dobbs": a capitalised name of letters (an apostrophe or hyphen inside) ending with a colon.
pub fn speaker_name(word: &str) -> Option<&str> {
    let n = word.strip_suffix(':')?;
    let mut ch = n.chars();
    let ok = ch.next().is_some_and(|c| c.is_ascii_uppercase())
        // (one letter is a misreading, but for Cyberpunk's V)
        && (n.chars().count() >= 2 || n == "V")
        && n.chars().all(|c| c.is_alphabetic() || is_apostrophe(c) || is_dash(c) || c == '.');
    ok.then_some(n)
}

/// Letters in the words of `words` that `other` (another reading of the same text) has too.
fn agreed(words: &[Word], other: &str) -> usize {
    let norm = |t: &str| t.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let seen: std::collections::HashSet<String> = other.split_whitespace().map(norm).filter(|t| !t.is_empty()).collect();
    words.iter().map(|w| norm(&w.text)).filter(|t| seen.contains(t)).map(|t| t.chars().count()).sum()
}

/// Areas that read only centred text (subtitles): the words of the centred part. Another block of text at
/// the side of the area (a garage's or shop's panel on the right: "STRENGTH", "RATING") is dropped, so it
/// doesn't push the subtitle off-centre and lose it. Words are grouped in columns (a gap wider than three
/// text heights splits them); while the columns together are off-centre, the outermost one on that side
/// goes; a column whose middle is far to the side goes first. Nothing is left when even one column is
/// off-centre (a menu's "Browse" at the bottom right).
/// `crop_x` is where the crop starts in the frame and `frame_w` the frame's width, in pixels.
pub fn centered_words(words: &[Word], crop_x: f64, frame_w: f64) -> Vec<Word> {
    if words.is_empty() || frame_w <= 0.0 {
        return Vec::new();
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let gap = (hs[hs.len() / 2] as f64 * 3.0).max(24.0);
    // columns: runs of words (by x) with no gap wider than `gap` between them
    let mut order: Vec<usize> = (0..words.len()).collect();
    order.sort_by_key(|&i| words[i].rect.0);
    let mut cols: Vec<(f64, f64, Vec<usize>)> = Vec::new();
    for i in order {
        let (x0, x1) = (words[i].rect.0 as f64, (words[i].rect.0 + words[i].rect.2) as f64);
        match cols.last_mut() {
            Some(c) if x0 <= c.1 + gap => {
                c.1 = c.1.max(x1);
                c.2.push(i);
            }
            _ => cols.push((x0, x1, vec![i])),
        }
    }
    // side panels first: with more than one column, a column whose own middle is far from the
    // picture's (a quarter of its width) isn't part of a subtitle, even when a panel on each side
    // balances out in the middle (a garage: the upgrade's name on the left, the car's stats on the right)
    if cols.len() > 1 {
        cols.retain(|c| ((crop_x + (c.0 + c.1) / 2.0) / frame_w - 0.5).abs() <= 0.25);
        if cols.is_empty() {
            return Vec::new();
        }
    }
    loop {
        let x0 = cols.first().map_or(0.0, |c| c.0);
        let x1 = cols.iter().map(|c| c.1).fold(0.0, f64::max);
        let cx = (crop_x + (x0 + x1) / 2.0) / frame_w;
        if (cx - 0.5).abs() <= 0.04 {
            let keep: std::collections::HashSet<usize> = cols.iter().flat_map(|c| c.2.iter().copied()).collect();
            return words.iter().enumerate().filter(|(i, _)| keep.contains(i)).map(|(_, w)| w.clone()).collect();
        }
        if cols.len() <= 1 {
            return Vec::new();
        }
        if cx > 0.5 {
            cols.pop();
        } else {
            cols.remove(0);
        }
    }
}

/// The words' rows on the picture, top to bottom, each left to right (by position: the reader can number them otherwise).
fn rows_of(words: &[Word]) -> (f64, Vec<Vec<Word>>) {
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let mh = hs.get(hs.len() / 2).map_or(1.0, |&h| h.max(4) as f64);
    let cy = |w: &Word| w.rect.1 as f64 + w.rect.3 as f64 / 2.0;
    let mut by_y: Vec<Word> = words.to_vec();
    by_y.sort_by(|a, b| cy(a).total_cmp(&cy(b)));
    let mut rows: Vec<(f64, Vec<Word>)> = Vec::new();
    for w in by_y {
        match rows.last_mut() {
            Some((y, row)) if cy(&w) - *y < 0.6 * mh => row.push(w),
            _ => rows.push((cy(&w), vec![w])),
        }
    }
    let rows = rows.into_iter().map(|(_, mut r)| {
        r.sort_by_key(|w| w.rect.0);
        r
    });
    (mh, rows.collect())
}

/// Where Call of Duty: Modern Warfare 4's column of names ends and its lines begin, in parts of the picture's width.
const NAMES_END: f64 = 0.388;

/// Gamefa, F214 (owner 2026-12-23: "add the newest Modern Warfare and Battlefield"; measured on players' videos): Modern Warfare 4's films
/// have a centred "Park: [He called me 'sir'. We're the same rank.]"; in play its lines are a table, up to four rows, one for each thing
/// said: who speaks in a column of its own that ends at 0.384 of the picture's width, with no colon, the words from 0.392 on. A row reaches
/// as far to the right as its line is long, so `centered_words` lost most of them. Here each row's name gets its colon, and what
/// stands beside the lines (the gun's counter) is left out.
pub fn named_rows(words: &[Word], crop_x: f64, frame_w: f64) -> Vec<Word> {
    if words.is_empty() || frame_w <= 0.0 {
        return Vec::new();
    }
    let (mh, rows) = rows_of(words);
    let left = |w: &Word| (crop_x + w.rect.0 as f64) / frame_w;
    let right = |w: &Word| (crop_x + (w.rect.0 + w.rect.2) as f64) / frame_w;
    let mut out: Vec<Word> = Vec::new();
    let (mut line, mut table) = (0, false);
    for row in rows {
        // (its pieces, a gap wider than three text heights between them: the one over the names' edge, else the one in the middle)
        let mut runs: Vec<Vec<Word>> = Vec::new();
        for w in row {
            match runs.last_mut() {
                Some(r) if (w.rect.0 as f64) <= r.last().map_or(0.0, |l| (l.rect.0 + l.rect.2) as f64) + 3.0 * mh => r.push(w),
                _ => runs.push(vec![w]),
            }
        }
        let ends = |r: &[Word]| (left(&r[0]), r.iter().map(&right).fold(0.0, f64::max));
        let at_edge = |r: &Vec<Word>| ends(r).0 <= NAMES_END + 0.02 && ends(r).1 >= NAMES_END - 0.02;
        let middle = |r: &Vec<Word>| ((ends(r).0 + ends(r).1) / 2.0 - 0.5).abs() <= 0.04;
        let Some(mut r) = runs.iter().position(at_edge).or_else(|| runs.iter().position(middle)).map(|i| runs.swap_remove(i)) else { continue };
        let tokens: Vec<&str> = r.iter().map(|w| w.text.as_str()).collect();
        let has_name = name_len(&tokens).is_some();
        let split = (1..r.len().min(5)).find(|&i| right(&r[i - 1]) <= NAMES_END + 0.006 && left(&r[i]) >= NAMES_END - 0.006 && is_name_cell(&tokens[..i]));
        if let Some(n) = split.filter(|_| !has_name) {
            // (at most two words of it, no number: "Marine 2", "LT. WEST" -> "Marine:", "Lt. West:")
            let mut name: Vec<Word> = r.drain(..n).filter(|w| w.text.chars().any(char::is_alphabetic)).collect();
            name.drain(..name.len().saturating_sub(2));
            for w in &mut name {
                let letters = w.text.chars().filter(|c| c.is_alphabetic()).count();
                if letters > 2 && !w.text.chars().any(char::is_lowercase) || w.text.ends_with('.') && letters == 2 {
                    w.text = w.text.chars().enumerate().map(|(i, c)| if i == 0 { c } else { c.to_ascii_lowercase() }).collect();
                }
            }
            if let Some(w) = name.last_mut() {
                w.text.push(':');
            }
            name.append(&mut r);
            r = name;
            table = true;
        } else if !has_name && !middle(&r) && !(table && left(&r[0]) >= NAMES_END - 0.006) {
            // (neither a name's row, nor a centred line, nor a row's words going on under it)
            continue;
        }
        for mut w in r {
            w.line = line;
            out.push(w);
        }
        line += 1;
    }
    out
}

/// A cell of `named_rows`' column of names: words with their capital ("Valeria", "Lt. West", "SK Marine", "Marine 2"), not a sentence's.
fn is_name_cell(tokens: &[&str]) -> bool {
    const TITLES: [&str; 12] = ["lt.", "sgt.", "col.", "cpl.", "pvt.", "pfc.", "capt.", "gen.", "maj.", "mr.", "mrs.", "dr."];
    tokens[0].chars().next().is_some_and(char::is_uppercase)
        && tokens.iter().all(|t| {
            let c = t.chars().next().unwrap_or(' ');
            (c.is_uppercase() || c.is_ascii_digit())
                && t.chars().all(|c| c.is_alphanumeric() || is_dash(c) || is_apostrophe(c) || c == '.')
                && (!t.ends_with('.') || TITLES.contains(&t.to_lowercase().as_str()))
        })
        && tokens.iter().any(|t| t.chars().filter(|c| c.is_alphabetic()).count() >= 2)
}

/// `named_rows`' and the like: each thing said on its own, a row with no name of its own the one's above it going on. (`speaker_lines` goes
/// by GTA VI's brightness and by a sentence's end: two people's rows became one when the first ended with "(chuckles)".) Fewer than two: none.
pub fn named_parts(words: &[Word]) -> Vec<(String, f64)> {
    let mut out: Vec<String> = Vec::new();
    for row in rows_of(words).1 {
        let text = row.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let text = fix_contractions(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        match out.last_mut() {
            Some(p) if split_name(&text).is_none() => {
                p.push(' ');
                p.push_str(&text);
            }
            _ => out.push(text),
        }
    }
    if out.len() < 2 { Vec::new() } else { out.into_iter().map(|t| (t, 1.0)).collect() }
}

/// F214: Battlefield 6 writes a tank's and a boat's buttons where its lines are on foot ("ZOOM", "SWITCH WEAPON", "BOOST"), the lines going up
/// over them: a row with hardly a small letter in it is no line ("Carter: GO!" has its name's).
pub fn without_prompts(words: &[Word]) -> Vec<Word> {
    let mut out = Vec::new();
    for row in rows_of(words).1 {
        let count = |f: fn(char) -> bool| row.iter().flat_map(|w| w.text.chars()).filter(|&c| f(c)).count();
        if count(char::is_lowercase) * 5 >= count(char::is_alphabetic) {
            out.extend(row);
        }
    }
    out
}

/// F285 (support #1850, #1851: "the dub says some things two and three times, and late"): Battlefield 6's hints ("SQUAD ORDERS: DESTROY", "Check
/// defeated enemies for weapons and ammo.") are a box in the middle, wider than the area its lines are in: their rows begin before it, cut
/// ("nade.", "ket launcher."), and were read, translated and said as lines. A row that begins at the area's very edge is none of a line's:
/// those are centred and at least a tenth of the area away from it.
pub fn without_cut_rows(words: &[Word], frame_w: f64) -> Vec<Word> {
    rows_of(words).1.into_iter().filter(|row| row.iter().map(|w| w.rect.0).min().is_some_and(|x| x as f64 >= frame_w * 0.01)).flatten().collect()
}

/// U6 (owner 2026-12-24: "every game with a map gets subtitles and dub too"): who speaks, in a game that shows it by its colour alone.
/// Crimson Desert writes the name before its line ("Barden Middler The Marquis insisted…", Kliff's orange, the others' cream, the words white),
/// one row for each thing said; Kingdom Come: Deliverance II (its "Speaker name" on) alone on the row over the line, with a colon in one version
/// of the game and none in another. The name gets its colon and is made one the rest of the app knows as a name: "Tristan, the Flame Knight" is
/// Tristan, "Widow Johanka of Zhernov" Widow Johanka; "???", someone not met yet, is left out. True: something was changed.
pub fn tinted_names(game: &str, crop: Option<&Crop>, words: &mut Vec<Word>) -> bool {
    let (over, rows) = (game == "kcd2", rows_of(words).1);
    let last = rows.len().saturating_sub(1);
    let mut out: Vec<Word> = Vec::new();
    let mut changed = false;
    for (r, row) in rows.into_iter().enumerate() {
        let inks: Vec<Option<Ink>> = row.iter().map(|w| crop.and_then(|c| ink_of(c, w.rect))).collect();
        let n = if over {
            // (the first row alone, with a line under it)
            if r == 0 && last > 0 && whole_name_row(&row, &inks) { row.len() } else { 0 }
        } else {
            tinted_start(&row, &inks)
        };
        let unknown = row.iter().take_while(|w| !w.text.is_empty() && w.text.chars().all(|c| matches!(c, '?' | '？' | ':'))).count();
        if n == 0 && unknown == 1 && row[0].text.chars().count() >= 2 && (row.len() > 1 || (over && last > 0 && r == 0)) {
            out.extend(row.into_iter().skip(1));
            changed = true;
            continue;
        }
        if n == 0 || (n == row.len() && !over) {
            out.extend(row);
            continue;
        }
        let texts: Vec<&str> = row[..n].iter().map(|w| w.text.as_str()).collect();
        let keep = short_name(&texts);
        if keep.is_empty() {
            out.extend(row);
            continue;
        }
        let had = keep.len() == n && row[n - 1].text.ends_with(':');
        for (i, mut w) in row.into_iter().enumerate() {
            if i < n {
                let Some(at) = keep.iter().position(|&k| k == i) else { continue };
                // (a comma read glued to what follows: "Myurdin,the")
                w.text = w.text.split(',').next().unwrap_or("").trim_end_matches(|c: char| !c.is_alphanumeric()).to_string();
                if at + 1 == keep.len() {
                    w.text.push(':');
                }
            }
            out.push(w);
        }
        changed |= !had;
    }
    if changed {
        *words = out;
    }
    changed
}

/// The Witcher 3's answers to choose from are yellow, everything said is white: only the yellow words stay ([yellow]), or only the others.
/// By rows: a word whose colour can't be told goes with its row.
pub fn keep_yellow(crop: Option<&Crop>, words: &mut Vec<Word>, yellow: bool) {
    let Some(crop) = crop else { return };
    by_yellow(crop, words, yellow, 0.6);
}

/// (F257, #1744) The same where the answers alone are looked for: their yellow washed out too (1, 0.97, 0.7 to 0.75; white is 0.9 and up).
pub fn only_yellow(crop: &Crop, words: &mut Vec<Word>) {
    by_yellow(crop, words, true, 0.8);
}

/// (F262, #1759 "only the yellow ones are translated") The answers of a talk, all of them: the yellow ones take the story on, the white
/// ones under or over them only ask. A white row counts where it stands in the yellow ones' list: begun at the same place, a line away.
/// [left]: how far to the right a row begins at the least (the subtitle, centred, begins before the crop does).
pub fn choices(crop: &Crop, words: &mut Vec<Word>, left: u32) {
    let all = words.clone();
    only_yellow(crop, words);
    let at = |row: &[Word]| {
        let h = row.iter().map(|w| w.rect.3).max().unwrap_or(1) as f64;
        (row.iter().map(|w| w.rect.1 as f64 + w.rect.3 as f64 / 2.0).sum::<f64>() / row.len().max(1) as f64, h)
    };
    // (each row of the list: where it begins, the mark of the one chosen before it or not; its middle and its height)
    let begins = |row: &[Word]| -> Vec<u32> { row.iter().take(1 + row[0].text.chars().all(|c| !c.is_alphanumeric()) as usize).map(|w| w.rect.0).collect() };
    let mut list: Vec<(Vec<u32>, (f64, f64))> = rows_of(words).1.iter().filter(|r| r[0].rect.0 >= left).map(|r| (begins(r), at(r))).collect();
    if list.is_empty() {
        return;
    }
    let far = (0.045 * crop.w as f64) as u32;
    let white = |w: &Word| ink_of(crop, w.rect).is_some_and(|i| i.c.iter().all(|c| *c >= 0.6) && i.light >= 130.0);
    // (what is said runs on into the crop from the left, its cut word there not always read: white at the crop's very edge)
    let edge = ((0.026 * crop.w as f64) as u32).max(3);
    let runs_in = |w: &Word| {
        let (mut n, mut lit) = (0usize, 0usize);
        for y in w.rect.1..(w.rect.1 + w.rect.3).min(crop.h) {
            for x in 0..edge.min(crop.w) {
                let i = ((y * crop.w + x) * 4) as usize;
                let (lo, hi) = (crop.rgba[i..i + 3].iter().min().copied().unwrap_or(0), crop.rgba[i..i + 3].iter().max().copied().unwrap_or(0));
                n += 1;
                lit += (lo >= 150 && hi - lo <= 80) as usize;
            }
        }
        lit * 100 >= n * 6
    };
    let mut rest: Vec<Vec<Word>> = rows_of(&all.into_iter().filter(|w| !words.iter().any(|y| y.rect == w.rect)).collect::<Vec<_>>()).1;
    while let Some((n, row, (y, h))) = rest.iter().enumerate().find_map(|(n, row)| {
        list.iter().find_map(|(from, (y, h))| {
            // (the row from its first word in the list's place on, as far as its words follow each other)
            let i = row.iter().position(|w| w.rect.0 >= left && w.text.chars().any(char::is_alphanumeric) && from.iter().any(|x| w.rect.0.abs_diff(*x) <= far))?;
            // (the middle of a line begun before: no answer)
            if i > 0 && row[i - 1].text.chars().any(char::is_alphanumeric) && row[i - 1].rect.0 + row[i - 1].rect.2 + *h as u32 > row[i].rect.0 {
                return None;
            }
            let mut end = row[i].rect.0 + row[i].rect.2;
            let line: Vec<Word> = row[i..].iter().take_while(|w| w.rect.0 <= end + (1.2 * h) as u32 && { end = end.max(w.rect.0 + w.rect.2); true }).cloned().collect();
            let (cy, ch) = at(&line);
            // (a line away: by the picture, not by the letters' boxes: some readers' are half as high as others')
            let away = (cy - y).abs();
            let near = away >= 0.7 * ch.max(*h) && away <= 0.2 * crop.h as f64 && (0.6..=1.7).contains(&(ch / h));
            (near && !runs_in(&line[0]) && line.iter().filter(|w| white(w)).count() * 2 > line.len()).then_some((n, line, (cy, ch)))
        })
    }) {
        rest.remove(n);
        list.push((begins(&row), (y, h)));
        words.extend(row);
    }
}

fn by_yellow(crop: &Crop, words: &mut Vec<Word>, yellow: bool, blue: f64) {
    let mut out = Vec::new();
    for row in rows_of(words).1 {
        let is = |w: &Word| ink_of(crop, w.rect).map(|i| i.c[0] >= 0.9 && (0.62..1.02).contains(&i.c[1]) && i.c[2] <= blue);
        let each: Vec<Option<bool>> = row.iter().map(is).collect();
        let most = each.iter().filter(|v| **v == Some(true)).count() * 2 > each.iter().flatten().count();
        out.extend(row.into_iter().zip(each).filter(|(_, v)| v.unwrap_or(most) == yellow).map(|(w, _)| w));
    }
    *words = out;
}

/// A word's letters: their colour, its strongest channel 1 (white: 1, 1, 1), and how bright they are (0 to 255).
struct Ink {
    c: [f64; 3],
    light: f64,
}

/// The middle one of a word's lit pixels, so that a neighbour's letter in the box changes nothing. None: hardly anything lit there.
fn ink_of(crop: &Crop, (x0, y0, w, h): (u32, u32, u32, u32)) -> Option<Ink> {
    let mut px: Vec<(i32, i32, i32)> = Vec::new();
    for y in y0..(y0 + h).min(crop.h) {
        for x in x0..(x0 + w).min(crop.w) {
            px.push(crop.px(x, y));
        }
    }
    let top = |p: &(i32, i32, i32)| p.0.max(p.1).max(p.2);
    px.sort_by_key(|p| -top(p));
    let most = top(px.get(px.len() / 50)?);
    let lit: Vec<(i32, i32, i32)> = px.into_iter().take_while(|p| top(p) * 4 >= most * 3).collect();
    if most < 70 || lit.len() < 6 {
        return None;
    }
    let mid = |f: fn(&(i32, i32, i32)) -> i32| {
        let mut v: Vec<i32> = lit.iter().map(f).collect();
        v.sort_unstable();
        v[v.len() / 2] as f64
    };
    let (r, g, b) = (mid(|p| p.0), mid(|p| p.1), mid(|p| p.2));
    let m = r.max(g).max(b).max(1.0);
    Some(Ink { c: [r / m, g / m, b / m], light: most as f64 })
}

/// How far from white it is (0: white or grey).
fn tint(i: &Ink) -> f64 {
    1.0 - i.c[0].min(i.c[1]).min(i.c[2])
}

/// How many words at a row's start are in a colour of their own, all in the same one, white words after them (0: none).
fn tinted_start(row: &[Word], inks: &[Option<Ink>]) -> usize {
    let Some(Some(first)) = inks.first() else { return 0 };
    let near = |i: &Ink| (0..3).all(|k| (i.c[k] - first.c[k]).abs() < 0.12) && (i.light - first.light).abs() < 40.0;
    let low = |f: fn(&Ink) -> f64, at: fn(usize) -> usize| {
        let mut v: Vec<f64> = inks.iter().skip(1).flatten().map(f).collect();
        v.sort_by(f64::total_cmp);
        v.get(at(v.len())).copied()
    };
    let (white, light) = (low(tint, |n| n / 3).unwrap_or(1.0), low(|i| i.light, |n| n * 2 / 3).unwrap_or(0.0));
    let small = |i: usize| i > 0 && matches!(row[i].text.as_str(), "the" | "of");
    let run = |own: &dyn Fn(&Ink) -> bool| inks.iter().take_while(|i| i.as_ref().is_some_and(|i| own(i) && near(i))).count();
    // (the letters of "the" are too few to tell their colour)
    let run_over = |own: &dyn Fn(&Ink) -> bool| {
        let n = inks.iter().enumerate().take_while(|(k, i)| small(*k) || i.as_ref().is_some_and(|i| own(i) && near(i))).count();
        (0..n).rev().find(|&k| !small(k)).map_or(0, |k| k + 1)
    };
    // (a pale one, in a bright scene or as it fades, or one that is only greyer than its line: nothing but capitals, "the" or "of" between
    // them, and the line after it opening with one)
    let capital = |i: usize| row.get(i).and_then(|w| w.text.chars().find(|c| c.is_alphanumeric())).is_some_and(|c| c.is_uppercase());
    let sure = |n: usize| n > 0 && capital(0) && capital(n - 1) && capital(n) && (0..n).all(|i| capital(i) || small(i));
    let pale = |n: usize| if sure(n) { n } else { 0 };
    let n = run(&|i| tint(i) >= 0.075 && tint(i) - white >= 0.05)
        .max(pale(run_over(&|i| tint(i) >= 0.045 && tint(i) - white >= 0.035)))
        .max(pale(run_over(&|i| i.light <= light * 0.78)));
    // (a word of one letter is the line's own, its box over the name's end: "Kliff I was given a second chance")
    let n = (0..n).rev().find(|&i| row[i].text.chars().filter(|c| c.is_alphabetic()).count() >= 2).map_or(0, |i| i + 1);
    if capital(0) && n <= 6 { n } else { 0 }
}

/// A row that is who speaks and nothing more: its colon there, or its words with their capitals and no mark at the end.
fn whole_name_row(row: &[Word], inks: &[Option<Ink>]) -> bool {
    let small = |t: &str| matches!(t, "of" | "the" | "and" | "in" | "from" | "von" | "hand");
    let bare = |t: &str| t.trim_end_matches([':', ',']).to_string();
    let word = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_alphabetic() || is_dash(c) || is_apostrophe(c) || c == '.');
    let colon = row.last().is_some_and(|w| w.text.ends_with(':'));
    let tinted = inks.iter().flatten().count() * 2 > row.len() && inks.iter().flatten().all(|i| tint(i) >= 0.045);
    row.len() <= 6
        && row[0].text.chars().next().is_some_and(char::is_uppercase)
        && row.iter().all(|w| word(&bare(&w.text)))
        && row.iter().map(|w| w.text.chars().count()).sum::<usize>() >= 3
        && (colon || row.iter().all(|w| small(&w.text) || w.text.chars().next().is_some_and(char::is_uppercase)))
        && (colon || tinted)
}

/// Which words of a name stay (at most two, as `name_len` knows them): what comes before a comma, "of" or "the", the last two of it.
fn short_name(words: &[&str]) -> Vec<usize> {
    let mut upto = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 && matches!(w.to_lowercase().as_str(), "of" | "the" | "from" | "and") {
            break;
        }
        if w.chars().next().is_some_and(char::is_uppercase) {
            upto.push(i);
        }
        if w.contains(',') {
            break;
        }
    }
    let from = upto.len().saturating_sub(2);
    let mut keep = upto[from..].to_vec();
    // (one letter before a mark is a misreading: no name)
    keep.retain(|&i| words[i].chars().filter(|c| c.is_alphabetic()).count() >= 2);
    keep
}

/// Join words and drop OCR noise (almost no letters).
pub fn clean(words: &[Word]) -> String {
    let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    let text = text.split_whitespace().map(split_glued).collect::<Vec<_>>().join(" ");
    let text = drop_icon_misreads(&text);
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let total = text.chars().count().max(1);
    if letters >= 4 && letters as f64 / total as f64 > 0.5 { fix_contractions(&text) } else { String::new() }
}

/// Real words made of the letters an icon is misread as: alone at a line's start they're kept.
const ICON_LIKE_WORDS: &[&str] = &["coco", "cocoa", "cocoon", "coon", "coop", "goo", "goon", "goop", "noon", "poo", "poop", "pogo", "capo", "agog"];

/// The icon before a subtitle (a music note on the radio's lyrics, a TV or a speaker off screen) read
/// as letters: "0000 to do today?", "cocoa pooo and the smoke…", "cocoa nooc Especially you." Leading
/// words made only of the letters such a round icon reads as (o 0 c n p g a), at least three long with
/// two o's or zeros, are dropped when one of them isn't a real word, so the line finds its translation
/// and doesn't flip between the clean reading and the one with the prefix.
pub fn drop_icon_misreads(text: &str) -> String {
    let icon_like = |w: &str| {
        let n = w.chars().count();
        (3..=6).contains(&n)
            && w.chars().all(|c| matches!(c, 'o' | '0' | 'c' | 'n' | 'p' | 'g' | 'a'))
            && w.chars().filter(|&c| c == 'o' || c == '0').count() >= 2
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    let run = words.iter().take_while(|w| icon_like(w)).count();
    // (the run is the whole line: nothing after the icon, nothing to keep)
    if run == 0 || run == words.len() || words[..run].iter().all(|w| ICON_LIKE_WORDS.contains(w)) {
        return text.to_string();
    }
    words[run..].join(" ")
}

/// The text of the game's box that's always in one place (GTA VI's help, top left), told from a sign
/// or a shop's name by where it is and how it's laid out, not by the box's edges (its see-through dark
/// panel has none over a dark street): its first line starts at the box's top-left corner (a margin
/// in), each next line one line pitch under the one before and starting at the same left edge (or a
/// button icon's width in), none past the box's widest. `anchor`: the box's left, top and widest, in
/// the crop's pixels. (the box around the lines, its words in reading order), or None.
pub fn in_anchored_box(words: &[Word], anchor: (u32, u32, u32)) -> Option<((u32, u32, u32, u32), Vec<Word>)> {
    if words.is_empty() {
        return None;
    }
    let (left, top, widest) = anchor;
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let lh = hs[(hs.len() * 9 / 10).min(hs.len() - 1)].max(6);
    // visual lines, top first
    let mut order: Vec<usize> = (0..words.len()).collect();
    order.sort_by_key(|&i| words[i].rect.1 + words[i].rect.3 / 2);
    let mut lines: Vec<(u32, Vec<usize>)> = Vec::new(); // (first word's middle, words)
    for i in order {
        let m = words[i].rect.1 + words[i].rect.3 / 2;
        match lines.last_mut() {
            Some(l) if m <= l.0 + lh / 2 => l.1.push(i),
            _ => lines.push((m, vec![i])),
        }
    }
    let span = |idx: &[usize]| {
        let x0 = idx.iter().map(|&i| words[i].rect.0).min().unwrap_or(0);
        let x1 = idx.iter().map(|&i| words[i].rect.0 + words[i].rect.2).max().unwrap_or(0);
        let y0 = idx.iter().map(|&i| words[i].rect.1).min().unwrap_or(0);
        let y1 = idx.iter().map(|&i| words[i].rect.1 + words[i].rect.3).max().unwrap_or(0);
        (x0, x1, y0, y1)
    };
    // (a line starts at the box's left, a margin in: up to an icon's width further at the most)
    let starts_left = |x0: u32| x0 >= left && x0 <= left + 3 * lh;
    let within = |x1: u32| x1 <= left + widest + lh;
    let first = lines.iter().position(|(_, idx)| {
        let (x0, x1, y0, _) = span(idx);
        y0 >= top && y0 <= top + 2 * lh && starts_left(x0) && within(x1)
    })?;
    let mut kept: Vec<(u32, Vec<usize>)> = vec![lines[first].clone()];
    for l in &lines[first + 1..] {
        let (x0, x1, _, _) = span(&l.1);
        let pitch = l.0 - kept.last().expect("one").0;
        if !(lh..=2 * lh).contains(&pitch) || !starts_left(x0) || !within(x1) {
            break;
        }
        kept.push(l.clone());
    }
    let mut out = Vec::new();
    let (mut right, mut bottom) = (0, 0);
    for (n, (_, idx)) in kept.iter().enumerate() {
        let (_, x1, _, y1) = span(idx);
        right = right.max(x1);
        bottom = bottom.max(y1);
        let mut idx = idx.clone();
        idx.sort_by_key(|&i| words[i].rect.0);
        out.extend(idx.into_iter().map(|i| Word { line: n as u32, ..words[i].clone() }));
    }
    // (the box's right edge a line height past the text's, its bottom about half a line under it:
    // measured where its edges show)
    Some(((left, top, (right + lh).saturating_sub(left).min(widest), (bottom + lh * 9 / 20).saturating_sub(top)), out))
}

/// The words inside the game's own box (GTA VI's help box), when there is one: (the box, its words,
/// whether its edges were found in this picture). Text around it in the area (a shop's
/// "SUPERMARKET" above it, a sign under it) is left out. With that text, the words' block reaches
/// past the box and its edges may not be found: then each group of lines on its own (lines a line
/// pitch or less apart), the biggest first.
///
/// `known`: where the box was found last (it doesn't move: GTA VI's help is always there, as wide).
/// Its see-through dark panel over a dark street has no edges to find, and its text would be lost:
/// then the lines in the known box's left and right edges, from its top down while they follow one
/// another, are its text. And edges found elsewhere than the known box (a window or a sign's frame
/// in the text's block) give way to it.
pub fn in_game_box(c: &Crop, words: &[Word], known: Option<(u32, u32, u32, u32)>) -> Option<((u32, u32, u32, u32), Vec<Word>, bool)> {
    let found = in_game_box_found(c, words);
    let Some(k) = known else { return found.map(|(b, w)| (b, w, true)) };
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let mh = hs.get(hs.len() / 2).copied().unwrap_or(20).max(4);
    let like_known = |b: (u32, u32, u32, u32)| b.0.abs_diff(k.0) <= 2 * mh && b.2.abs_diff(k.2) <= 4 * mh && b.1.abs_diff(k.1) <= 2 * mh;
    if let Some((b, w)) = found.as_ref().filter(|(b, _)| like_known(*b)) {
        return Some((*b, w.clone(), true));
    }
    // the lines in the known box: from its top down while one follows the other
    let mut cand: Vec<&Word> = words.iter().filter(|w| (k.0..k.0 + k.2).contains(&(w.rect.0 + w.rect.2 / 2)) && w.rect.1 + w.rect.3 / 2 >= k.1).collect();
    cand.sort_by_key(|w| w.rect.1 + w.rect.3 / 2);
    let mut kept: Vec<Word> = Vec::new();
    let mut last = None::<u32>;
    for w in cand {
        let m = w.rect.1 + w.rect.3 / 2;
        let ok = match last {
            None => m <= k.1 + 3 * mh, // (the text starts at the box's top)
            Some(l) => m <= l + 2 * mh,
        };
        if !ok {
            break;
        }
        last = Some(last.map_or(m, |l| l.max(m)));
        kept.push(w.clone());
    }
    if kept.is_empty() {
        return found.map(|(b, w)| (b, w, true));
    }
    // in reading order: line by line (middles within half a line), each left to right
    let (mut line, mut first) = (0u32, None::<u32>);
    for w in kept.iter_mut() {
        let m = w.rect.1 + w.rect.3 / 2;
        if first.is_some_and(|f| m > f + mh / 2) {
            line += 1;
            first = None;
        }
        first.get_or_insert(m);
        w.line = line;
    }
    kept.sort_by_key(|w| (w.line, w.rect.0));
    let bottom = kept.iter().map(|w| w.rect.1 + w.rect.3).max().unwrap_or(k.1) + mh;
    Some(((k.0, k.1, k.2, bottom.saturating_sub(k.1)), kept, false))
}

fn in_game_box_found(c: &Crop, words: &[Word]) -> Option<((u32, u32, u32, u32), Vec<Word>)> {
    if words.is_empty() {
        return None;
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let mh = hs[hs.len() / 2].max(4);
    let inside = |b: (u32, u32, u32, u32)| -> Vec<Word> {
        words
            .iter()
            .filter(|w| {
                let (cx, cy) = (w.rect.0 + w.rect.2 / 2, w.rect.1 + w.rect.3 / 2);
                cx >= b.0 && cx < b.0 + b.2 && cy >= b.1 && cy < b.1 + b.3
            })
            .cloned()
            .collect()
    };
    let found = |ws: &[Word]| text_with_icons(c, ws).2.and_then(|blk| box_around(c, blk, mh));
    if let Some(b) = found(words) {
        let kept = inside(b);
        if !kept.is_empty() {
            return Some((b, kept));
        }
    }
    // groups of lines, top to bottom: a line joins the group above when it's at most 2 line heights under it
    let mut order: Vec<usize> = (0..words.len()).collect();
    order.sort_by_key(|&i| words[i].rect.1 + words[i].rect.3 / 2);
    let mut groups: Vec<(u32, Vec<usize>)> = Vec::new(); // (the lowest middle, words)
    for i in order {
        let m = words[i].rect.1 + words[i].rect.3 / 2;
        match groups.last_mut() {
            Some(g) if m <= g.0 + 2 * mh => {
                g.0 = g.0.max(m);
                g.1.push(i);
            }
            _ => groups.push((m, vec![i])),
        }
    }
    if groups.len() < 2 {
        return None;
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.1.len()));
    for (_, idx) in groups {
        let ws: Vec<Word> = idx.iter().map(|&i| words[i].clone()).collect();
        if let Some(b) = found(&ws) {
            let kept = inside(b);
            if !kept.is_empty() {
                return Some((b, kept));
            }
        }
    }
    None
}

/// Reads as one of the game's instructions: a sentence (it ends with . ! ? or …) or five words or more.
/// A shop menu's item where the help box would be ("Tactical Rifles", "Curated Liveries") is neither.
pub fn reads_as_sentences(text: &str) -> bool {
    let t = text.trim_end_matches(|c: char| matches!(c, '"' | '\'' | ')') || c.is_whitespace());
    t.ends_with(['.', '!', '?', '…']) || t.split_whitespace().filter(|w| w.chars().any(|c| c.is_alphabetic())).count() >= 5
}

/// Text in capitals for the most part (4 letters or more, nine in ten capitals): a sign or a
/// billboard ("BOAT STORAGE … CALL TODAY!", a road sign's "NORTH WEST"), never GTA VI's help, which
/// is written in sentences.
pub fn mostly_capitals(text: &str) -> bool {
    let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
    letters.len() >= 4 && letters.iter().filter(|c| c.is_uppercase()).count() * 10 >= letters.len() * 9
}

/// Lines stacked up from a bottom line (GTA VI's subtitles, up to six lines and more), in a crop
/// that ends where the area ends: the lowest line must have its middle within two line heights of
/// the crop's bottom (where line 1 is), and the lines above count while each sits one line pitch
/// over the one under it (GTA VI: 1.9 line heights; up to 2.4 between two speakers' blocks), centred
/// like it, and reads as words. Text with no line at the bottom (a car's "KEY LENTO POLICE" up in
/// the picture) is none of it: empty; a plate or a sign next to the lines is left out.
///
/// The line height is the tall words' (capitals and descenders: the 90th percentile), not the median
/// word's: short words ("on", "re") are a third smaller, and with lines of mostly short ones the pitch
/// between two lines of one block read as a gap now and then, dropping the top line from one frame
/// to the next.
pub fn bottom_stack(words: &[Word], crop_h: f64) -> Vec<Word> {
    stack_over(words, |lh| crop_h - 2.0 * lh, false)
}

/// The same in every game but GTA VI (Gamefa F272, #1808, #1798, #1786, #1768, #1720: "what is said while playing is not translated,
/// in the films it is"): their area is as tall as every place the game writes at, and a line said while walking about is up in it, not
/// at its foot (The Witcher 3's at 0.76 to 0.784 of an area that ends at 0.895). By [bottom_stack] it counted only with letters read a
/// pixel or two taller: read well every time, it was dropped every other time. Here the lowest line of words from `top` down (the
/// area's own top, in the crop's pixels) is line 1.
pub fn stack_in(words: &[Word], top: f64) -> Vec<Word> {
    stack_over(words, |_| top, true)
}

/// The lines stacked up from the lowest one, whose middle is no higher than `base` says for their height.
/// `left`: lines that begin where the lowest one begins are its too (F286, #1852: Battlefield 6 writes from the left, and of five lines over a short
/// last one, "her together.", only that one was read, translated and said).
fn stack_over(words: &[Word], base: impl Fn(f64) -> f64, left: bool) -> Vec<Word> {
    if words.is_empty() {
        return Vec::new();
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let lh = hs[(hs.len() * 9 / 10).min(hs.len() - 1)].max(6) as f64;
    // visual lines: words whose middles are within half a line height of the line's, bottom first
    let cy = |w: &Word| w.rect.1 as f64 + w.rect.3 as f64 / 2.0;
    let mut order: Vec<usize> = (0..words.len()).collect();
    order.sort_by(|&a, &b| cy(&words[b]).total_cmp(&cy(&words[a])));
    struct Line {
        mid: f64,
        n: f64,
        x0: f64,
        x1: f64,
        idx: Vec<usize>,
    }
    let mut lines: Vec<Line> = Vec::new();
    for i in order {
        let w = &words[i];
        let (x0, x1) = (w.rect.0 as f64, (w.rect.0 + w.rect.2) as f64);
        match lines.last_mut() {
            Some(l) if (l.mid - cy(w)).abs() < 0.5 * lh => {
                l.mid = (l.mid * l.n + cy(w)) / (l.n + 1.0);
                l.n += 1.0;
                l.x0 = l.x0.min(x0);
                l.x1 = l.x1.max(x1);
                l.idx.push(i);
            }
            _ => lines.push(Line { mid: cy(w), n: 1.0, x0, x1, idx: vec![i] }),
        }
    }
    // (a line of no words: a plate "LS5252", a stray mark)
    let text_of = |l: &Line| {
        let mut idx = l.idx.clone();
        idx.sort_by_key(|&i| words[i].rect.0);
        idx.iter().map(|&i| words[i].text.as_str()).collect::<Vec<_>>().join(" ")
    };
    let wordy = |t: &str| {
        let letters = |w: &str| w.trim_matches(|c: char| !c.is_alphabetic()).chars().filter(|c| c.is_alphabetic()).count();
        t.split_whitespace().any(|w| letters(w) >= 2 && w.chars().filter(|c| c.is_ascii_digit()).count() == 0) && looks_like_words(t)
    };
    lines.retain(|l| wordy(&text_of(l)));
    let Some(first) = lines.first() else { return Vec::new() };
    if first.mid < base(lh) {
        return Vec::new();
    }
    let centre = |l: &Line| (l.x0 + l.x1) / 2.0;
    let mut kept: Vec<Vec<usize>> = vec![first.idx.clone()];
    let (mut below, c) = (first.mid, centre(first));
    let first_x = (first.x0, first.x1);
    for l in &lines[1..] {
        let pitch = below - l.mid;
        // (closer than a line: a piece of the same line the OCR read a little higher, a tall misread
        // letter pulling it up; "Local: Just-just" next to "fuckin' get outta here")
        if pitch < 0.9 * lh {
            kept.last_mut().expect("one").extend(l.idx.iter().copied());
            continue;
        }
        // (one speaker's wrapped lines are 34 px apart at 1080p, two speakers' blocks 44: a plate or a
        // sign as close is no words, left out above)
        // (from 0.9 line heights, where "the same line" above ends: the OCR's line boxes are taller than
        // the letters, 32 px for a line of the game's Small subtitles 35 px over the next — between 0.9
        // and 1.15 line heights the line above was neither joined nor taken, and a wrapped line's top
        // half went, now and then or for good: "He'll be alright." under "Jason: Hey, Cal's my guy…")
        // (centred like it: its centre near the line under it, or the one of them inside the other's width
        // — the OCR missing a few words of a line pulls its centre off: "get around it." of "I know
        // you'll get around it." 100 px right of the long line above it, which was dropped)
        let (lx0, lx1) = (first_x.0.max(l.x0), first_x.1.min(l.x1));
        // (a quarter of the other's width at least: a shop sign's "COLLECTION" over a long line isn't one)
        let (narrow, wide) = ((l.x1 - l.x0).min(first_x.1 - first_x.0), (l.x1 - l.x0).max(first_x.1 - first_x.0));
        let nested = lx1 - lx0 >= narrow - lh && narrow >= wide / 4.0 && (centre(l) - c).abs() <= wide / 4.0;
        // (F298, #1939: Cyberpunk writes the second line under the first one's words, not under the speaker's name: "Kirk: This ain't no setup ... a
        // few" over "eddies.", and only "eddies." was read)
        let said_from = |l: &Line| {
            let mut idx = l.idx.clone();
            idx.sort_by_key(|&i| words[i].rect.0);
            let name = idx.iter().take(4).position(|&i| words[i].text.trim_end().ends_with(':'))?;
            idx.get(name + 1).map(|&i| words[i].rect.0 as f64)
        };
        let beside = left && ((l.x0 - first_x.0).abs() <= 0.8 * lh || said_from(l).is_some_and(|x| (x - first_x.0).abs() <= 0.8 * lh));
        if !(0.9 * lh..=2.4 * lh).contains(&pitch) || ((centre(l) - c).abs() > 3.0 * lh && !nested && !beside) {
            break;
        }
        below = l.mid;
        kept.push(l.idx.clone());
    }
    // Top to bottom, each line left to right and numbered as seen: the OCR can read a pale coloured
    // name as a line of its own ("Coca's:" after "…C'mon!"), and `clean` takes the words in order.
    let mut out = Vec::new();
    // (a stray mark the OCR read before a speaker's name — "- Local:", "9 . Driver:", "S Tourist:" — made
    // the same line a new one, translated and shown again: what's before a name on its line goes when
    // it's no word)
    let stray = |w: &Word| w.text.chars().filter(|c| c.is_alphabetic()).count() <= 1 && !matches!(w.text.as_str(), "I" | "A" | "a");
    for (n, l) in kept.iter().rev().enumerate() {
        let mut idx = l.clone();
        idx.sort_by_key(|&i| words[i].rect.0);
        if let Some(j) = idx.iter().position(|&i| speaker_name(&words[i].text).is_some()) {
            if j > 0 && idx[..j].iter().all(|&i| stray(&words[i])) {
                idx.drain(..j);
            }
        }
        out.extend(idx.into_iter().map(|i| Word { line: n as u32, ..words[i].clone() }));
    }
    out
}

/// Stacked lines on their way up (GTA VI slides its lines up as a new one comes): for a moment no line
/// is where line 1 is, the lines above it a line's place up. Not the end of the lines: the reading keeps
/// what's up until line 1 is back (else the translation went for a moment, and came back).
pub fn stack_moving(words: &[Word], crop_h: f64) -> bool {
    if words.is_empty() {
        return false;
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let lh = hs[(hs.len() * 9 / 10).min(hs.len() - 1)].max(6) as f64;
    let base = crop_h - 2.0 * lh;
    let lowest = words.iter().map(|w| w.rect.1 as f64 + w.rect.3 as f64 / 2.0).fold(f64::MIN, f64::max);
    lowest < base && lowest >= base - 2.6 * lh && looks_like_words(&clean(words))
}

/// A block up to a line's place over line 1, with nothing where line 1 is, read as if line 1 were
/// there: GTA VI's subtitle box can keep an empty line under the text, two lines tall for a one-line
/// subtitle ("Mia: of little dogs, and snakes, and shit." over an empty second line), and the line stays
/// up for as long as it's shown; lines sliding up for a new one are there too for a moment. Empty when
/// `bottom_stack` reads the area (a line at line 1) or nothing is that low.
pub fn lifted_stack(words: &[Word], crop_h: f64) -> Vec<Word> {
    if words.is_empty() || !bottom_stack(words, crop_h).is_empty() {
        return Vec::new();
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let lh = hs[(hs.len() * 9 / 10).min(hs.len() - 1)].max(6) as f64;
    // (a line's place up: GTA VI's lines are 1.9 line heights apart; with bottom_stack's own two line
    // heights, a bottom line up to four over the area's bottom — a car's lettering 4.5 up isn't one)
    bottom_stack(words, crop_h - 2.0 * lh)
}

/// GTA VI stacks subtitle lines: two people's, the one speaking now in white and the other in grey
/// ("Do not move." / "Idiot."), or two white ones, the second coming and going under the first.
/// Each is split off as its own part — lines that differ clearly in brightness, or a line that ends
/// a sentence — so each is translated (and remembered) on its own: (text, brightness relative to the
/// brightest part, 0..1]. A line that only wrapped stays one part. Fewer than two parts: empty.
pub fn speaker_lines(c: &Crop, words: &[Word]) -> Vec<(String, f64)> {
    if words.len() < 2 {
        return Vec::new();
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let mh = hs[hs.len() / 2].max(4) as f64;
    // the OCR's lines, top to bottom (pieces of one visual line at the same height go together)
    let mut by_line: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, w) in words.iter().enumerate() {
        by_line.entry(w.line).or_default().push(i);
    }
    let cy = |i: usize| words[i].rect.1 as f64 + words[i].rect.3 as f64 / 2.0;
    let mut lines: Vec<(f64, Vec<usize>)> = by_line
        .into_values()
        .map(|idx| {
            let mut ys: Vec<f64> = idx.iter().map(|&i| cy(i)).collect();
            ys.sort_by(|a, b| a.total_cmp(b));
            (ys[ys.len() / 2], idx)
        })
        .collect();
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut joined: Vec<(f64, Vec<usize>)> = Vec::new();
    for (y, idx) in lines {
        match joined.last_mut() {
            Some(last) if (y - last.0).abs() < 0.5 * mh => last.1.extend(idx),
            _ => joined.push((y, idx)),
        }
    }
    if joined.len() < 2 {
        return Vec::new();
    }
    // A word's brightness: its bright letter pixels (the 90th percentile; the rest of its box is
    // the scene behind it). A line's: the median of its words'.
    let word_lum = |r: (u32, u32, u32, u32)| -> f64 {
        let (x1, y1) = ((r.0 + r.2).min(c.w), (r.1 + r.3).min(c.h));
        let mut v: Vec<u8> = Vec::new();
        for y in r.1..y1 {
            for x in r.0..x1 {
                let i = ((y * c.w + x) * 4) as usize;
                v.push(c.rgba[i].max(c.rgba[i + 1]).max(c.rgba[i + 2]));
            }
        }
        if v.is_empty() {
            return 0.0;
        }
        v.sort_unstable();
        v[(v.len() * 9 / 10).min(v.len() - 1)] as f64
    };
    let line_lum = |idx: &[usize]| {
        let mut v: Vec<f64> = idx.iter().map(|&i| word_lum(words[i].rect)).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    // A line that ends a sentence ("Sit tight. We're gonna check on a couple things.") is a line of
    // its own: GTA VI stacks the next one under it ("What's he doing with the bag?") and takes it
    // away again, both white. A line that ends mid-sentence only wrapped.
    let ends_sentence = |idx: &[usize]| {
        let last = idx.iter().max_by_key(|&&i| (words[i].line, words[i].rect.0)).map(|&i| words[i].text.trim_end_matches(['"', '\'', '”', '’', ')']));
        last.is_some_and(|t| t.ends_with(['.', '?', '!', '…']))
    };
    let starts_lower = |idx: &[usize]| {
        let first = idx.iter().min_by_key(|&&i| (words[i].line, words[i].rect.0)).map(|&i| words[i].text.as_str());
        first.and_then(|t| t.chars().find(|c| c.is_alphabetic())).is_some_and(|c| c.is_lowercase())
    };
    // consecutive lines of about the same brightness, the upper one not ending a sentence, are one line
    let mut parts: Vec<(Vec<usize>, f64)> = Vec::new();
    for (_, mut idx) in joined {
        let l = line_lum(&idx);
        match parts.last_mut() {
            // (a line going on in lower case only wrapped, even after "not..." : "…which is not… / much.")
            Some((pidx, pl)) if l.min(*pl) >= 0.82 * l.max(*pl) && (!ends_sentence(pidx) || starts_lower(&idx)) => {
                pidx.append(&mut idx);
                *pl = pl.max(l);
            }
            _ => parts.push((idx, l)),
        }
    }
    if parts.len() < 2 {
        return Vec::new();
    }
    let top = parts.iter().map(|p| p.1).fold(1.0f64, f64::max);
    let out: Vec<(String, f64)> = parts
        .into_iter()
        .map(|(idx, l)| {
            // (each part's words are already top to bottom, left to right within a line)
            let text = idx.iter().map(|&i| words[i].text.as_str()).collect::<Vec<_>>().join(" ");
            (fix_contractions(&text.split_whitespace().collect::<Vec<_>>().join(" ")), l / top)
        })
        .filter(|(t, _)| t.chars().any(|ch| ch.is_alphabetic()))
        .collect();
    if out.len() < 2 { Vec::new() } else { out }
}

/// Could this be real English, or is it the OCR spelling out something that isn't English letters
/// at all — text in another script (the console's Arabic menu "وسائط" read as "bjlwg"), icons, a map?
/// False only when the line has words made of letters and none of them could be a word: no vowel
/// ("bjlwg"), six consonants in a row, or a capital in the middle of lowercase ("ulnJiJl").
/// Acronyms ("LSPD", "FIB") and the usual vowel-less words ("Mr", "hmm", "shh") are fine.
pub fn looks_like_words(text: &str) -> bool {
    let fixes = FIXES_EXTRA.read().unwrap();
    const NO_VOWEL_OK: [&str; 23] = ["mr", "mrs", "ms", "dr", "st", "jr", "hmm", "hm", "mm", "shh", "sh", "psst", "pst", "brr", "grr", "pfft", "psh", "pssh", "tsk", "hmph", "pff", "mhm", "zzz"];
    let plausible = |w: &str| {
        let lower = w.to_lowercase();
        // (the game's layout update can name its own words, and junk it knows the OCR makes)
        if fixes.junk.contains(&lower) {
            return false;
        }
        if fixes.ok.contains(&lower) {
            return true;
        }
        if NO_VOWEL_OK.contains(&lower.as_str()) || (w.chars().count() <= 5 && w.chars().all(|c| c.is_uppercase())) {
            return true; // "Hmm", "LSPD"
        }
        // accented letters ("ö", "é") count as vowels: "Röckstar" is a word
        let vowel = |c: char| "aeiouy".contains(c) || !c.is_ascii();
        let has_vowel = lower.chars().any(vowel);
        let mut run = 0;
        let long_run = lower.chars().any(|c| {
            run = if vowel(c) { 0 } else { run + 1 };
            run >= 6
        });
        // "ulnJiJl": lowercase then a capital inside the word ("McKay" and "iPhone" are rare in games)
        let chars: Vec<char> = w.chars().collect();
        let odd_caps = chars.windows(2).skip(1).any(|p| p[0].is_lowercase() && p[1].is_uppercase());
        has_vowel && !long_run && !odd_caps
    };
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || ".,!?;:\"()[]…-–—".contains(c))
        .map(|w| w.trim_matches('\''))
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_alphabetic() || c == '\''))
        .collect();
    words.is_empty() || words.iter().any(|w| plausible(w))
}

/// Gamefa (owner 2026-11-25, picture F038: "the buttons, the circles, SCROLL, R2 … need no translation"; their
/// read "SCROLL ⓡ BACK ○" was translated as letters of nonsense over the phone's messages): a text that is only the
/// game's button prompts: each word a prompt's label (SCROLL, BACK, SELECT …), a button's name (R2, L1 …) or an icon
/// (⟦1⟧, {1}, [1], a lone sign or letter where the circle was), with at least one label or button name.
pub fn only_buttons(text: &str) -> bool {
    const LABELS: &[&str] = &[
        "SCROLL", "BACK", "SELECT", "ZOOM", "NAVIGATE", "CONFIRM", "CANCEL", "CLOSE", "OPEN", "EXIT", "CONTINUE", "ACCEPT",
        "DECLINE", "REPLY", "CALL", "VIEW", "MORE", "SKIP", "HOLD", "PRESS", "MAP", "MENU", "OPTIONS", "QUIT", "RETURN",
        "TOGGLE", "SWITCH", "TAB", "TABS", "PAGE", "MOVE", "CAMERA", "INFO", "DETAILS", "SEND", "DELETE",
        "CLEAR", "FILTER", "SORT", "RECENTER", "LEGEND", "WAYPOINT", "HIDE", "SHOW", "APPLY", "RESET", "DEFAULT", "USE",
        "UP", "DOWN", "LEFT", "RIGHT", "PREV", "NEXT", "PREVIOUS", "CHANGE", "EDIT", "SAVE", "LOAD", "PLAY", "PAUSE",
    ];
    const BUTTONS: &[&str] = &["R1", "R2", "R3", "L1", "L2", "L3", "RB", "RT", "LB", "LT", "RS", "LS", "OPTIONS", "SHARE", "TOUCHPAD", "PS"];
    let mut named = 0;
    for tok in text.split_whitespace() {
        let core: String = tok.chars().filter(|c| c.is_alphanumeric()).collect();
        let up = core.to_uppercase();
        if core.is_empty() || core.chars().count() == 1 || tok.starts_with('\u{27e6}') || (tok.starts_with('{') && tok.ends_with('}')) || (tok.starts_with('[') && tok.ends_with(']')) {
            continue; // (an icon, or the letter or sign OCR made of it)
        }
        // (a label is the game's own capitals: "Back" in a sentence is a word)
        if core == up && (LABELS.contains(&up.as_str()) || BUTTONS.contains(&up.as_str())) {
            named += 1;
            continue;
        }
        return false;
    }
    named > 0
}

/// Gamefa (owner 2026-11-27, video F040: "the unreadable lines"): a line the OCR made of something that is no English,
/// often the app's own Persian read back: "0941-4.3 j.i$lg Ülohö go åjLö-o", "&.ög-o u.bl.ö g a.1.LJü.LD lA? Jg.?-iæl 9J".
/// Two or more accented Latin letters (the game's English has hardly any: "café" has one), or two or more words
/// broken by dots between letters ("j.i", "u.bl.ö"; "U.S." and "Mr." are one each at most).
pub fn garbled(text: &str) -> bool {
    let accented = text.chars().filter(|c| matches!(*c as u32, 0xC0..=0x24F) && c.is_alphabetic()).count();
    if accented >= 2 {
        return true;
    }
    let dotted = text
        .split_whitespace()
        .filter(|w| {
            let c: Vec<char> = w.chars().collect();
            c.windows(3).any(|t| t[0].is_alphanumeric() && t[1] == '.' && t[2].is_alphabetic() && t[2].is_lowercase())
        })
        .count();
    dotted >= 2
}

/// Gamefa PC 0.1.46 (owner 2026-11-24, pictures F025/F026: the phone's messages translated "all together, on top of each
/// other; in order and on the left would be much better"): a phone screen's text split into its bubbles, top to bottom: a
/// new part where the gap above a line is clearly more than between a bubble's lines, or the line starts far from the
/// one above (the other side's bubble). Each part is translated on its own and shown on its own line. Fewer than two:
/// empty (the text as one).
pub fn bubbles(words: &[Word]) -> Vec<(String, f64)> {
    if words.len() < 2 {
        return Vec::new();
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let mh = hs[hs.len() / 2].max(4) as f64;
    // the OCR's lines, top to bottom: (top, bottom, left, words in reading order)
    let mut by_line: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, w) in words.iter().enumerate() {
        by_line.entry(w.line).or_default().push(i);
    }
    let mut lines: Vec<(f64, f64, f64, Vec<usize>)> = by_line
        .into_values()
        .map(|mut idx| {
            idx.sort_by_key(|&i| words[i].rect.0);
            let top = idx.iter().map(|&i| words[i].rect.1).min().unwrap_or(0) as f64;
            let bottom = idx.iter().map(|&i| words[i].rect.1 + words[i].rect.3).max().unwrap_or(0) as f64;
            let left = idx.iter().map(|&i| words[i].rect.0).min().unwrap_or(0) as f64;
            (top, bottom, left, idx)
        })
        .collect();
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut parts: Vec<(f64, f64, Vec<usize>)> = Vec::new(); // (bottom, left, words)
    for (top, bottom, left, idx) in lines {
        match parts.last_mut() {
            Some((pb, pl, pidx)) if top - *pb < 0.75 * mh && (left - *pl).abs() < 2.5 * mh => {
                pidx.extend(idx);
                *pb = pb.max(bottom);
            }
            _ => parts.push((bottom, left, idx)),
        }
    }
    if parts.len() < 2 {
        return Vec::new();
    }
    parts
        .into_iter()
        .map(|(_, _, idx)| {
            let ws: Vec<Word> = idx.iter().map(|&i| words[i].clone()).collect();
            (clean(&ws), 1.0)
        })
        .filter(|(t, _)| !t.is_empty())
        .collect()
}

#[cfg(test)]
mod garbled_tests {
    use super::garbled;

    #[test]
    fn ocr_nonsense_is_not_a_line() {
        for g in ["0941-4.3 j.i$lg Ülohö go åjLö-o", "&.ög-o u.bl.ö g a.1.LJü.LD lA? Jg.?-iæl 9J"] {
            assert!(garbled(g), "{g}");
        }
        for w in ["this is mo's shop: Watkins Auto Parts, 9 & Calvary St.", "Meet me at the café.", "Mr. Smith lives in the U.S.", "Wait... what?", "No not yet."] {
            assert!(!garbled(w), "{w}");
        }
    }
}

/// Gamefa PC 0.1.43 (owner 2026-11-24, picture F020: a car's number plate "D1D LRR" shown as a subtitle): a short line of
/// capitals and digits only, one or two pieces, with a digit or a piece of 2+ letters and no vowel ("LRR"), is a plate
/// or a sign, not something said. ("NO!", "HEY YOU", "Hmm" are words.)
pub fn looks_like_plate(text: &str) -> bool {
    let t = text.trim();
    let parts: Vec<&str> = t.split_whitespace().collect();
    if parts.is_empty() || parts.len() > 2 || t.chars().filter(|c| !c.is_whitespace()).count() > 9 {
        return false;
    }
    if !parts.iter().all(|p| p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())) {
        return false;
    }
    let no_vowel = |p: &&str| p.chars().filter(|c| c.is_ascii_uppercase()).count() >= 2 && !p.chars().any(|c| "AEIOUY".contains(c));
    t.chars().any(|c| c.is_ascii_digit()) || parts.iter().any(no_vowel)
}

#[cfg(test)]
mod plate_tests {
    use super::looks_like_plate;

    #[test]
    fn a_number_plate_is_not_a_subtitle() {
        for p in ["DID LRR", "D1D LRR", "6ABC123", "LRR"] {
            assert!(looks_like_plate(p), "{p}");
        }
        for w in ["NO!", "HEY YOU", "WHAT", "Hmm", "Jason: Go.", "OK", "Let's go", "COME ON NOW"] {
            assert!(!looks_like_plate(w), "{w}");
        }
    }
}

#[cfg(test)]
mod speaker_tests {
    use super::*;

    /// A dark picture with "letters" (filled boxes) of the given brightness where the words are.
    fn picture(words: &[(&str, (u32, u32, u32, u32), u32, u8)]) -> (Crop, Vec<Word>) {
        let (w, h) = (400u32, 100u32);
        let mut rgba = vec![30u8; (w * h * 4) as usize];
        for &(_, r, _, lum) in words {
            for y in r.1..r.1 + r.3 {
                for x in r.0..r.0 + r.2 {
                    let i = ((y * w + x) * 4) as usize;
                    rgba[i..i + 3].copy_from_slice(&[lum, lum, lum]);
                }
            }
        }
        let ws = words.iter().map(|&(t, rect, line, _)| Word { text: t.into(), rect, line }).collect();
        (Crop { w, h, rgba }, ws)
    }

    #[test]
    fn a_dim_icon_is_cut_out_visible() {
        // a grey (185) square on a dark (40) background, with a dark symbol inside; the line's
        // threshold (220) is above the icon's brightness
        let (w, h) = (20u32, 20u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = if (4..16).contains(&x) && (4..16).contains(&y) && !((8..12).contains(&x) && (8..12).contains(&y)) { 185 } else { 40 };
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let c = Crop { rgba, w, h };
        let url = icon_png(&c, (4, 4, 12, 12), 220).expect("an icon");
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD.decode(url.trim_start_matches("data:image/png;base64,")).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let solid = img.pixels().filter(|p| p[3] == 255).count();
        assert!(solid >= 12 * 12, "the icon must stay visible, {solid} solid pixels");
    }

    #[test]
    fn an_icon_told_by_its_colour_is_cut_to_its_shape() {
        // a greyed-out button: a grey (104) disc with a black ring, on a dark blue menu; cut by colour (`thr` 0), it
        // comes out round, its corners transparent, not as a square of the menu
        let (w, h) = (40u32, 40u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let d = (((x as f32 - 19.5).powi(2) + (y as f32 - 19.5).powi(2)) as f32).sqrt();
                let p: [u8; 3] = if d < 12.0 { [104, 104, 104] } else if d < 14.0 { [0, 0, 0] } else { [20, 22, 38] };
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        let c = Crop { rgba, w, h };
        let url = icon_png(&c, (4, 4, 32, 32), 0).expect("an icon");
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD.decode(url.trim_start_matches("data:image/png;base64,")).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let (iw, ih) = img.dimensions();
        assert_eq!(img.get_pixel(iw / 2, ih / 2)[3], 255, "the disc is there");
        for (x, y) in [(0, 0), (iw - 1, 0), (0, ih - 1), (iw - 1, ih - 1), (3, 3)] {
            assert_eq!(img.get_pixel(x, y)[3], 0, "corner {x},{y} left out");
        }
    }

    #[test]
    fn a_white_and_a_grey_line_are_two_speakers() {
        let (c, w) = picture(&[("Do", (100, 10, 30, 20), 0, 210), ("not", (140, 10, 40, 20), 0, 215), ("move.", (190, 10, 60, 20), 0, 205), ("Idiot.", (150, 50, 60, 20), 1, 122)]);
        let parts = speaker_lines(&c, &w);
        assert_eq!(parts.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["Do not move.", "Idiot."]);
        assert_eq!(parts[0].1, 1.0);
        assert!((0.5..0.65).contains(&parts[1].1), "{}", parts[1].1);
    }

    #[test]
    fn stacked_white_lines_are_two_subtitles() {
        let (c, w) = picture(&[
            ("Sit", (60, 10, 30, 20), 0, 210), ("tight.", (100, 10, 50, 20), 0, 212), ("We're", (160, 10, 50, 20), 0, 208), ("off.", (220, 10, 40, 20), 0, 210),
            ("What's", (100, 50, 60, 20), 1, 209), ("that?", (170, 50, 50, 20), 1, 211),
        ]);
        let parts = speaker_lines(&c, &w);
        assert_eq!(parts.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["Sit tight. We're off.", "What's that?"]);
        assert!(parts.iter().all(|p| p.1 > 0.95), "both white: neither drawn grey");
    }

    #[test]
    fn readings_that_agree() {
        assert!(agree("Do not move. Idiot.", "Do not move."), "the grey line missed");
        assert!(agree("It's your fault.", "It's your fault"));
        assert!(agree("", ""));
        assert!(!agree("", "to aim uold"), "one read nothing");
        assert!(!agree("Press toathreaten.the teller", "Press to threaten the tene"));
    }

    #[test]
    fn a_wrapped_line_is_one_speaker() {
        let (c, w) = picture(&[("You", (100, 10, 40, 20), 0, 210), ("never", (150, 10, 60, 20), 0, 200), ("listen.", (120, 50, 70, 20), 1, 205)]);
        assert!(speaker_lines(&c, &w).is_empty());
        // one line: nothing to split
        let (c, w) = picture(&[("Okay,", (100, 10, 60, 20), 0, 210), ("pull", (170, 10, 40, 20), 0, 120)]);
        assert!(speaker_lines(&c, &w).is_empty());
    }
}

#[cfg(test)]
mod word_tests {
    use super::looks_like_words as ok;
    #[test]
    fn tells_words_from_misread_script() {
        assert!(!ok("bjlwg")); // the PS5's Arabic «وسائط» read by the English OCR
        assert!(!ok("ulnJiJl hjluJ9"));
        assert!(!ok("bjlwg qrtzm"));
        assert!(ok("Go to the guard."));
        assert!(ok("Hmm."));
        assert!(ok("LSPD"));
        assert!(ok("Mr. K"));
        assert!(ok("C'mon mister"));
        assert!(ok("Press {1} to bring up the phone"));
        assert!(ok("Trevor"));
        assert!(ok("Strengths")); // "ngths": a long but real consonant run
        assert!(ok("Röckstar Editör"));
        assert!(ok("$500")); // no words at all: left as it was
    }
}

/// OCR fixes from the game's layout update:
/// `"ocr": {"words": {"cmon": "c'mon"}, "junk": ["bjlwg"], "ok": ["hmm"]}` — whole words, any case
/// (a replacement keeps a leading capital); junk words make a line not text, ok words are real words.
#[derive(Default, Clone, Debug)]
pub struct Fixes {
    pub words: Vec<(String, String)>,
    pub junk: Vec<String>,
    pub ok: Vec<String>,
}

static FIXES_EXTRA: std::sync::RwLock<Fixes> = std::sync::RwLock::new(Fixes { words: Vec::new(), junk: Vec::new(), ok: Vec::new() });

pub fn set_fixes(f: Fixes) {
    *FIXES_EXTRA.write().unwrap() = f;
}

/// Read a layout's `"ocr"` block.
pub fn fixes_from(v: &serde_json::Value) -> Fixes {
    let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(|x| x.to_lowercase()).collect()).unwrap_or_default();
    Fixes {
        words: v["words"].as_object().map(|m| m.iter().filter_map(|(k, x)| Some((k.to_lowercase(), x.as_str()?.to_string()))).collect()).unwrap_or_default(),
        junk: list("junk"),
        ok: list("ok"),
    }
}

/// Windows OCR drops the apostrophe in GTA's subtitle font ("Cmon mister, were giving you ...").
/// Put it back where the word can't be anything else; and "were" + an "-ing" verb at the start of a
/// sentence or after a comma ("mister, were giving") is "we're" ("they were giving" stays).
pub fn fix_contractions(text: &str) -> String {
    const FIXES: [(&str, &str); 34] = [
        ("cmon", "c'mon"), ("im", "i'm"), ("ive", "i've"), ("youre", "you're"), ("youve", "you've"),
        ("youll", "you'll"), ("theyre", "they're"), ("theyve", "they've"), ("theyll", "they'll"),
        ("weve", "we've"), ("dont", "don't"), ("doesnt", "doesn't"), ("didnt", "didn't"), ("cant", "can't"),
        ("wont", "won't"), ("isnt", "isn't"), ("arent", "aren't"), ("wasnt", "wasn't"), ("werent", "weren't"),
        ("wouldnt", "wouldn't"), ("couldnt", "couldn't"), ("shouldnt", "shouldn't"), ("havent", "haven't"),
        ("hasnt", "hasn't"), ("aint", "ain't"), ("thats", "that's"), ("whats", "what's"), ("hes", "he's"),
        ("shes", "she's"), ("theres", "there's"), ("heres", "here's"), ("wheres", "where's"), ("whos", "who's"),
        ("yall", "y'all"),
    ];
    let words: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    for (i, w) in words.iter().enumerate() {
        let start = w.find(|c: char| c.is_alphanumeric()).unwrap_or(w.len());
        // (char boundaries, not bytes: OCR text can hold "ö", "é" ...)
        let end = w.char_indices().rev().find(|(_, c)| c.is_alphanumeric()).map(|(e, c)| e + c.len_utf8()).unwrap_or(start).max(start);
        let (pre, core, post) = (&w[..start], &w[start..end], &w[end..]);
        let lower = core.to_lowercase();
        let mut fixed = FIXES.iter().find(|(k, _)| *k == lower).map(|(_, v)| v.to_string());
        if fixed.is_none() {
            fixed = FIXES_EXTRA.read().unwrap().words.iter().find(|(k, _)| *k == lower).map(|(_, v)| v.clone());
        }
        if fixed.is_none() && lower == "were" {
            let next_ing = words
                .get(i + 1)
                .is_some_and(|n| n.trim_matches(|c: char| !c.is_alphabetic()).to_lowercase().ends_with("ing"));
            // a clause starts here: the line's start, or after , . ! ? ; :
            let clause_start = i == 0 || words[i - 1].ends_with([',', '.', '!', '?', ';', ':']);
            if next_ing && clause_start {
                fixed = Some("we're".into());
            }
        }
        match fixed {
            Some(f) => {
                // keep the capital ("Cmon" -> "C'mon"); "I'm" is always capital
                let f = if core.starts_with(|c: char| c.is_uppercase()) || f.starts_with("i'") {
                    let mut ch = f.chars();
                    ch.next().map(|c| c.to_uppercase().collect::<String>() + ch.as_str()).unwrap_or_default()
                } else {
                    f
                };
                out.push(format!("{pre}{f}{post}"));
            }
            None => out.push(w.to_string()),
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod icon_misread_tests {
    use super::drop_icon_misreads as d;

    #[test]
    fn an_icon_read_as_letters_before_a_line_is_dropped() {
        assert_eq!(d("0000 to do today?"), "to do today?");
        assert_eq!(d("pooo and the smoke of weed is in the air, from corner to corner."), "and the smoke of weed is in the air, from corner to corner.");
        assert_eq!(d("cocoa pooo and the smoke of weed is in the air"), "and the smoke of weed is in the air");
        assert_eq!(d("cocoa poooc nooc and the smoke of weed is in the air"), "and the smoke of weed is in the air");
        assert_eq!(d("poooa poooc goog until a fat, dank-ass joint is citizen"), "until a fat, dank-ass joint is citizen");
        assert_eq!(d("cocoa nooc Especially you. Don't you say anything, okay?"), "Especially you. Don't you say anything, okay?");
    }

    #[test]
    fn real_words_and_clean_lines_stay() {
        for s in [
            "and the smoke of weed is in the air",
            "noon tomorrow, at the docks",
            "cocoa and cookies",
            "Coco, get in the car.",
            "goon squad's here",
            "oo",
            "pooo",
            "too good to be true",
            "on and on",
        ] {
            assert_eq!(d(s), s, "{s}");
        }
    }
}

#[cfg(test)]
mod contraction_tests {
    use super::fix_contractions as f;
    #[test]
    fn puts_lost_apostrophes_back() {
        assert_eq!(f("Cmon mister, were giving you everything you want."), "C'mon mister, we're giving you everything you want.");
        assert_eq!(f("They were giving it away."), "They were giving it away."); // a real "were"
        assert_eq!(f("Dont even think about it. Im serious, youre dead."), "Don't even think about it. I'm serious, you're dead.");
        assert_eq!(f("We were going home."), "We were going home.");
        assert_eq!(f("Were going in!"), "We're going in!"); // line start, no subject
        assert_eq!(f("The cops were waiting."), "The cops were waiting.");
        assert_eq!(f("Go to the guard."), "Go to the guard."); // untouched
        assert_eq!(f("Röckstar Editör, dont stop"), "Röckstar Editör, don't stop"); // non-ASCII letters
    }

    #[test]
    fn layout_fixes() {
        super::set_fixes(super::fixes_from(&serde_json::json!({"words": {"vvanted": "wanted"}, "junk": ["Sogwa"], "ok": ["grrk"]})));
        assert_eq!(f("Vvanted level"), "Wanted level");
        assert!(!super::looks_like_words("sogwa"));
        assert!(super::looks_like_words("Grrk"));
        super::set_fixes(Default::default());
        assert_eq!(f("Vvanted level"), "Vvanted level");
    }
}

/// Similarity 0..1 from edit distance, case-insensitive (used to tell "same line" from "new line").
pub fn similar(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    // (the edit distance is at least the difference in length: too different to be alike, without
    // working it out — the same answer as below, for far less work)
    if a.len().abs_diff(b.len()) * 20 >= a.len().max(b.len()) * 3 {
        return false;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let dist = prev[b.len()] as f64;
    1.0 - dist / a.len().max(b.len()) as f64 > 0.85
}

/// Highlighted phrases: consecutive words drawn in the same non-white colour → (phrase, "#rrggbb").
/// Only pixels right next to the dark text outline count as letter pixels, so a colourful background
/// behind white text is not mistaken for a highlight.
pub fn colored_phrases(crop: &Crop, words: &[Word]) -> Vec<(String, String)> {
    let (w, h) = (crop.w as usize, crop.h as usize);
    let mut maxc = vec![0u8; w * h];
    let mut minc = vec![0u8; w * h];
    for i in 0..w * h {
        let p = &crop.rgba[i * 4..i * 4 + 3];
        maxc[i] = p[0].max(p[1]).max(p[2]);
        minc[i] = p[0].min(p[1]).min(p[2]);
    }
    // "near outline": dilate the dark mask by 3 px (separable max filter).
    let dark: Vec<bool> = maxc.iter().map(|&m| m < 70).collect();
    let mut horiz = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(3), (x + 3).min(w - 1));
            horiz[y * w + x] = (a..=b).any(|xx| dark[y * w + xx]);
        }
    }
    let mut near = vec![false; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(3), (y + 3).min(h - 1));
        for x in 0..w {
            near[y * w + x] = (a..=b).any(|yy| horiz[yy * w + x]);
        }
    }

    let word_color = |rect: (u32, u32, u32, u32)| -> Option<(i32, i32, i32)> {
        let (x0, y0) = (rect.0 as usize, rect.1 as usize);
        let (x1, y1) = ((x0 + rect.2 as usize).min(w), (y0 + rect.3 as usize).min(h));
        // the letters' own pixels: the brightest quarter of the bright ones (by r+g+b), so a bright
        // coloured background inside the word's box (an orange shirt behind white text with no
        // outline, as in GTA VI) isn't taken for the letters' colour: white text outshines it
        let mut bright: Vec<(i32, i32, i32)> = Vec::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let i = y * w + x;
                if near[i] && maxc[i] > 150 {
                    let p = &crop.rgba[i * 4..i * 4 + 3];
                    bright.push((p[0] as i32, p[1] as i32, p[2] as i32));
                }
            }
        }
        if bright.len() < 12 {
            return None;
        }
        bright.sort_by_key(|p| -(p.0 + p.1 + p.2));
        bright.truncate((bright.len() / 4).max(12));
        let letters = bright.len();
        let colored: Vec<(i32, i32, i32)> = bright.into_iter().filter(|p| p.0.max(p.1).max(p.2) - p.0.min(p.1).min(p.2) > 60).collect();
        if (colored.len() as f64) < 0.5 * letters as f64 {
            return None;
        }
        let med = |f: fn(&(i32, i32, i32)) -> i32| {
            let mut v: Vec<i32> = colored.iter().map(f).collect();
            v.sort_unstable();
            v[v.len() / 2]
        };
        let (r, g, b) = (med(|p| p.0), med(|p| p.1), med(|p| p.2));
        let m = r.max(g).max(b).max(1) as f64;
        let k = 255.0 / m; // show it at full brightness
        Some(((r as f64 * k) as i32, (g as f64 * k) as i32, (b as f64 * k) as i32))
    };
    let close = |a: (i32, i32, i32), b: (i32, i32, i32)| {
        let d = (a.0 - b.0).pow(2) + (a.1 - b.1).pow(2) + (a.2 - b.2).pow(2);
        d < 80 * 80
    };
    let hex = |c: (i32, i32, i32)| format!("#{:02x}{:02x}{:02x}", c.0.clamp(0, 255), c.1.clamp(0, 255), c.2.clamp(0, 255));

    let mut phrases = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut cur_c: Option<(i32, i32, i32)> = None;
    for word in words {
        let c = word_color(word.rect);
        match (c, cur_c) {
            (Some(c), Some(cc)) if close(c, cc) => {
                cur.push(&word.text);
                continue;
            }
            _ => {}
        }
        if let Some(cc) = cur_c {
            phrases.push((cur.join(" "), hex(cc)));
        }
        cur.clear();
        cur_c = c;
        if c.is_some() {
            cur.push(&word.text);
        }
    }
    if let Some(cc) = cur_c {
        if !cur.is_empty() {
            phrases.push((cur.join(" "), hex(cc)));
        }
    }
    // a speaker name's pale colour ("Kyle:" pink, "Jason:" yellow) is too soft for the highlight test
    if let Some((name, color)) = name_color(crop, words) {
        if !phrases.iter().any(|(p, _)| p.starts_with(name.as_str())) {
            phrases.insert(0, (name, color));
        }
    }
    // (and drawn vivid: a picture from HDR made SDR — a PS5 in HDR, its Remote Play stream — has the names' colours
    // pale, near the subtitles' white, and the speakers were hard to tell apart on the TV)
    if let Some((_, name, _)) = name_words(words) {
        for p in phrases.iter_mut().filter(|(p, _)| p.starts_with(name.as_str())) {
            p.1 = vivid(&p.1);
        }
    }
    phrases
}

/// A colour ("#rrggbb") at full brightness and at least NAME_SATURATION saturated, its hue kept (more
/// saturated colours as they are). Grey and anything not a colour: as it is.
pub fn vivid(hex: &str) -> String {
    const NAME_SATURATION: f64 = 0.45;
    let h = hex.trim_start_matches('#');
    let ch = |i: usize| h.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).map(f64::from);
    let (Some(r), Some(g), Some(b)) = (ch(0), ch(2), ch(4)) else { return hex.to_string() };
    if h.len() != 6 {
        return hex.to_string();
    }
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max <= 0.0 || max - min < 8.0 {
        return hex.to_string();
    }
    let s = ((max - min) / max).max(NAME_SATURATION);
    // each channel's place between the smallest and the largest, kept: the same hue
    let (lo, hi) = (255.0 * (1.0 - s), 255.0);
    let at = |c: f64| (lo + (c - min) / (max - min) * (hi - lo)).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", at(r), at(g), at(b))
}

/// A speaker name in front of a subtitle ("Kyle: Hey, yeah!") and its colour, when it is drawn in a
/// colour of its own: the brightest letter pixels of the name against those of the words after it.
pub fn name_color(crop: &Crop, words: &[Word]) -> Option<(String, String)> {
    let (n, name_text, name_rect) = name_words(words)?;
    let line = top_line(words);
    let rest: Vec<&Word> = line[n..].iter().take(4).copied().collect();
    let name = name_tint(crop, &[name_rect], &rest.iter().map(|w| w.rect).collect::<Vec<_>>())?;
    Some((name_text, format!("#{:02x}{:02x}{:02x}", name.0, name.1, name.2)))
}

/// A row's first word is one of these and nothing else: said to someone as often as a name ("Man, I hate…").
const CALLED: &[&str] = &["man", "girl", "boy", "ma", "mom", "dad", "mother", "father", "officer", "doctor", "driver", "sir", "lady", "woman", "kid", "dude", "bro", "guy", "everyone", "all", "police", "cop", "cops", "security", "boss", "guard", "guards", "soldier", "stranger", "friend", "neighbor", "nurse", "chef", "host", "model", "radio", "runner", "shooter", "sniper", "robber", "thief", "dog", "cat", "bird", "ghost", "demon", "computer", "robot"];

/// Gamefa (owner 2026-12-16: "Dunk's lines: sometimes the name is taken for a part of the sentence"): the colon the OCR
/// lost or misread after a speaker's name put back in the subtitle's words ("Dunk Later." / "Dunk; Later." / "Dunk :
/// Later." -> "Dunk: Later."), before anything looks at the line: translated without the name, and dubbed (the dub knows
/// its speaker by the colon). `known`: one of the game's speakers. `names_on`: names with their colon were read here
/// lately (the game's Speaker Names on); `lately`: this very name was one of them. A name that is part of the sentence stays: "Dunk, you're good.", "Dunk will pay".
///  - ";" or a colon apart: always (no one writes a name that way);
///  - the name in a colour of its own, the words after it white: yes, but after a comma only before a capital;
///  - no colour seen: only a name read with its colon lately, at the top row, before a capital ("Dunk Later.", "Dunk.
///    Later."), not before another name.
pub fn restore_name_colons(crop: Option<&Crop>, words: Vec<Word>, known: &dyn Fn(&str) -> bool, names_on: bool, lately: &dyn Fn(&str) -> bool) -> Vec<Word> {
    let mut rows: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, w) in words.iter().enumerate() {
        rows.entry(w.line).or_default().push(i);
    }
    let top = rows.keys().next().copied();
    let mut out = words;
    let mut gone: Vec<usize> = Vec::new();
    let mark = |c: char| matches!(c, '.' | ',' | ';' | ':' | '…' | '•');
    for (row, mut idx) in rows {
        idx.sort_by_key(|&i| out[i].rect.0);
        if name_len(&idx.iter().map(|&i| out[i].text.as_str()).collect::<Vec<_>>()).is_some() {
            continue; // (its colon is there)
        }
        for n in (1..=3usize).rev() {
            if idx.len() <= n {
                continue;
            }
            let last = out[idx[n - 1]].text.clone();
            let bare = last.trim_end_matches(mark);
            if bare.is_empty() {
                continue;
            }
            let mut sep = last[bare.len()..].to_string();
            let head = idx[..n - 1].iter().map(|&i| out[i].text.as_str()).chain([bare]).collect::<Vec<_>>().join(" ");
            let name = joined_name(&head);
            if !name.chars().next().is_some_and(|c| c.is_uppercase()) || !known(&name) {
                continue;
            }
            // (the mark read as a word of its own: "Dunk : Later.")
            let mut from = n;
            let lone = &out[idx[n]].text;
            let alone = !lone.is_empty() && lone.chars().all(mark);
            if alone {
                sep.push_str(lone);
                from += 1;
            }
            let rest = &idx[from..];
            let Some(&first) = rest.first() else { break };
            if rest.iter().map(|&i| out[i].text.chars().filter(|c| c.is_alphabetic()).count()).sum::<usize>() < 2 {
                break;
            }
            let next = out[first].text.trim_start_matches(|c: char| !c.is_alphanumeric());
            let capital = next.chars().next().is_some_and(|c| c.is_uppercase());
            let called = n == 1 && CALLED.contains(&name.to_lowercase().as_str());
            let yes = if sep.contains([';', ':']) {
                true
            } else {
                let tint = crop.is_some_and(|c| {
                    let name_rects: Vec<_> = idx[..n].iter().map(|&i| out[i].rect).collect();
                    let rest_rects: Vec<_> = rest.iter().take(4).map(|&i| out[i].rect).collect();
                    name_tint(c, &name_rects, &rest_rects).is_some()
                });
                // (another name after it, or the game's own note about a person: "Dunk Call Ended", "Dunk Bucked You $850")
                let then = rest.iter().take(2).map(|&i| out[i].text.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).collect::<Vec<_>>().join(" ");
                let another = known(next.trim_end_matches(mark)) || ["bucked you", "call ended", "incoming call", "new contact", "new message"].contains(&then.as_str()) || then == "dialing" || then == "call";
                if sep.contains(',') {
                    tint && names_on && capital && !called && !another
                } else if tint && names_on && !called && (capital || Some(row) == top) {
                    true
                } else {
                    lately(&name) && Some(row) == top && capital && !called && !another
                }
            };
            if yes {
                out[idx[n - 1]].text = format!("{bare}:");
                if alone {
                    gone.push(idx[n]);
                }
            }
            break;
        }
    }
    if !gone.is_empty() {
        out = out.into_iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, w)| w).collect();
    }
    out
}

/// The colour of a name drawn in one of its own: the brightest letter pixels of the name against those of the words
/// after it; None for a white one, or a whole line of that colour.
fn name_tint(crop: &Crop, name_rects: &[(u32, u32, u32, u32)], rest_rects: &[(u32, u32, u32, u32)]) -> Option<(i32, i32, i32)> {
    let letters = |rects: &[(u32, u32, u32, u32)]| -> Option<(i32, i32, i32)> {
        let mut px: Vec<(i32, i32, i32)> = Vec::new();
        for &(x0, y0, w, h) in rects {
            for y in y0..(y0 + h).min(crop.h) {
                for x in x0..(x0 + w).min(crop.w) {
                    let p = crop.px(x, y);
                    if p.0.max(p.1).max(p.2) >= 150 {
                        px.push(p);
                    }
                }
            }
        }
        if px.len() < 12 {
            return None;
        }
        // the letters' own colour: the brightest part (edges blend into the background)
        px.sort_by_key(|p| -(p.0 + p.1 + p.2));
        px.truncate((px.len() * 2 / 5).max(12));
        let med = |f: fn(&(i32, i32, i32)) -> i32| {
            let mut v: Vec<i32> = px.iter().map(f).collect();
            v.sort_unstable();
            v[v.len() / 2]
        };
        Some((med(|p| p.0), med(|p| p.1), med(|p| p.2)))
    };
    let name = letters(name_rects)?;
    let chroma = name.0.max(name.1).max(name.2) - name.0.min(name.1).min(name.2);
    if chroma < 22 {
        return None; // white or grey: not a coloured name
    }
    if let Some(other) = letters(rest_rects) {
        // (tinted against the words after it: Peggy's pale green 211,232,201 against 220,220,218)
        let other_chroma = other.0.max(other.1).max(other.2) - other.0.min(other.1).min(other.2);
        let diff = (name.0 - other.0).abs().max((name.1 - other.1).abs()).max((name.2 - other.2).abs());
        if chroma - other_chroma < 15 && diff < 25 {
            return None; // the whole line is that colour: not a name of its own
        }
    }
    Some(name)
}

// ------------------------------------------------------------------------------------- button icons

/// Placeholder for the n-th button icon (1-based) inside English text, e.g. "Press ⟦1⟧ to jump."
pub fn icon_token(n: usize) -> String {
    format!("⟦{n}⟧")
}

/// Cut an icon out of a crop as a PNG data URL. `thr` is the brightness that counts as "icon" (it
/// depends on the background: ~140 on a black page, higher on GTA's see-through grey help box).
/// Inside the icon's outline everything stays solid (the dark "R3" / ✕ drawn inside a white disc is
/// kept); outside it the background becomes fully transparent, with a soft 1-pixel edge.
pub fn icon_png(c: &Crop, r: (u32, u32, u32, u32), thr: u8) -> Option<String> {
    use base64::Engine as _;
    let pad = 2;
    let (x0, y0) = (r.0.saturating_sub(pad), r.1.saturating_sub(pad));
    let (x1, y1) = ((r.0 + r.2 + pad).min(c.w), (r.1 + r.3 + pad).min(c.h));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let lum = |x: u32, y: u32| {
        let i = ((y * c.w + x) * 4) as usize;
        c.rgba[i].max(c.rgba[i + 1]).max(c.rgba[i + 2])
    };
    // A dimmer icon than the line's text (a video's compression greys GTA VI's L2 to ~185): the cut-out
    // line goes halfway between the icon's brightest and the background around it, or nothing at all
    // would count as icon and it would come out fully transparent.
    let brightest = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| lum(x, y)).max().unwrap_or(0);
    // The cut-out line is halfway between the icon's brightest and the background around it, or the
    // line's own threshold if that is lower: a thin ring (✕ ⓧ) a video's compression dims to ~200 would
    // otherwise come out as a few dots, and a dim icon (a grey L2 ~185) fully transparent.
    let mut edge: Vec<u8> = (x0..x1).flat_map(|x| [lum(x, y0), lum(x, y1 - 1)]).chain((y0..y1).flat_map(|y| [lum(x0, y), lum(x1 - 1, y)])).collect();
    edge.sort_unstable();
    let bg = edge[edge.len() / 2];
    // (`thr` 0: the icon told by its colour, not its brightness: a grey disc on a bright purple, a greyed-out
    // button on a dark menu, a coloured picture; see icon_shape)
    if thr == 0 {
        return icon_shape(c, (x0, y0, x1, y1));
    }
    if brightest < bg.saturating_add(40) {
        return None; // no shape that stands out: nothing to cut
    }
    let thr = thr.min(((brightest as u32 + bg as u32) / 2) as u8);
    let mut img = image::RgbaImage::new(x1 - x0, y1 - y0);
    for y in y0..y1 {
        let first = (x0..x1).find(|&x| lum(x, y) > thr);
        let last = (x0..x1).rev().find(|&x| lum(x, y) > thr);
        for x in x0..x1 {
            let i = ((y * c.w + x) * 4) as usize;
            let (rr, g, b) = (c.rgba[i], c.rgba[i + 1], c.rgba[i + 2]);
            let a = match (first, last) {
                (Some(f), Some(l)) if x >= f && x <= l => 255,
                (Some(f), Some(l)) if x + 1 == f || x == l + 1 => 110, // anti-aliased rim
                _ => 0,
            };
            img.put_pixel(x - x0, y - y0, image::Rgba([rr, g, b, a]));
        }
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

/// An icon cut out by its colour: the pixels unlike the background around it (the crop's border, its median colour)
/// and what lies between them on each row, the rest transparent; so a disc comes out round, a picture that fills its
/// square stays square. Nothing unlike the background: the square as it is.
fn icon_shape(c: &Crop, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> Option<String> {
    use base64::Engine as _;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let px = |x: u32, y: u32| {
        let i = ((y * c.w + x) * 4) as usize;
        [c.rgba[i] as i32, c.rgba[i + 1] as i32, c.rgba[i + 2] as i32]
    };
    let border: Vec<[i32; 3]> = (x0..x1).flat_map(|x| [px(x, y0), px(x, y1 - 1)]).chain((y0..y1).flat_map(|y| [px(x0, y), px(x1 - 1, y)])).collect();
    let median = |k: usize| {
        let mut v: Vec<i32> = border.iter().map(|p| p[k]).collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    let bg = [median(0), median(1), median(2)];
    let far = |p: [i32; 3]| (0..3).map(|k| (p[k] - bg[k]).abs()).max().unwrap_or(0) > 36;
    if !(y0..y1).any(|y| (x0..x1).any(|x| far(px(x, y)))) {
        return icon_png_plain(c, (x0, y0, x1 - x0, y1 - y0));
    }
    let mut img = image::RgbaImage::new(x1 - x0, y1 - y0);
    for y in y0..y1 {
        let first = (x0..x1).find(|&x| far(px(x, y)));
        let last = (x0..x1).rev().find(|&x| far(px(x, y)));
        for x in x0..x1 {
            let p = px(x, y);
            let a = match (first, last) {
                (Some(f), Some(l)) if x >= f && x <= l => 255,
                (Some(f), Some(l)) if x + 1 == f || x == l + 1 => 110, // anti-aliased rim
                _ => 0,
            };
            img.put_pixel(x - x0, y - y0, image::Rgba([p[0] as u8, p[1] as u8, p[2] as u8, a]));
        }
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

/// A button found by the space it leaves between words: cut out by its colour (see icon_shape).
fn icon_png_shaped(c: &Crop, (x0, y0, w, h): (u32, u32, u32, u32)) -> Option<String> {
    if w == 0 || h == 0 || x0 + w > c.w || y0 + h > c.h {
        return None;
    }
    icon_shape(c, (x0, y0, x0 + w, y0 + h))
}

/// A square cut out as it is (opaque): what icon_shape falls back to.
fn icon_png_plain(c: &Crop, r: (u32, u32, u32, u32)) -> Option<String> {
    use base64::Engine as _;
    let (x0, y0, w, h) = r;
    if w == 0 || h == 0 || x0 + w > c.w || y0 + h > c.h {
        return None;
    }
    let mut img = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = (((y0 + y) * c.w + x0 + x) * 4) as usize;
            img.put_pixel(x, y, image::Rgba([c.rgba[i], c.rgba[i + 1], c.rgba[i + 2], 255]));
        }
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

/// Find controller button icons inside text and rebuild the line with placeholders where they sit:
/// "Press ⟦1⟧ to enter the vehicle." plus the icons cut from the picture (PNG data URLs).
///
/// Icons are found two ways: square-ish bright shapes in the gaps OCR left between words, and
/// "words" OCR made out of an icon (e.g. "@", "©", "8") that are square and taller than the text.
/// Also returns the box (crop pixels: x, y, w, h) the whole text block occupies, words and icons
/// together: GTA's instructions box hugs this block, so the Arabic box can line up with it.
pub fn text_with_icons(c: &Crop, words: &[Word]) -> (String, Vec<String>, Option<(u32, u32, u32, u32)>) {
    if words.is_empty() {
        return (String::new(), Vec::new(), None);
    }
    let mut hs: Vec<u32> = words.iter().map(|w| w.rect.3).collect();
    hs.sort_unstable();
    let mh = hs[hs.len() / 2].max(4) as f64; // typical text height

    let square = |w: u32, h: u32| {
        let r = w as f64 / h.max(1) as f64;
        (0.6..=1.8).contains(&r) // round icons ~1:1, shoulder buttons (L2/R2) up to ~1.7:1
    };
    // Is there a solid bright shape at this OCR box (an icon), rather than letters? Measured on the
    // tight box of near-white pixels around it: an icon fills ~0.7 of it, letters ≤ ~0.45 (thin
    // strokes), and an icon is about as tall as capitals.
    let solid_shape = |r: (u32, u32, u32, u32)| {
        let (x0, y0) = (r.0.saturating_sub(4), r.1.saturating_sub(4));
        let (x1, y1) = ((r.0 + r.2 + 4).min(c.w), (r.1 + r.3 + 4).min(c.h));
        let (mut tx0, mut ty0, mut tx1, mut ty1, mut n) = (u32::MAX, u32::MAX, 0u32, 0u32, 0u32);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * c.w + x) * 4) as usize;
                if c.rgba[i].max(c.rgba[i + 1]).max(c.rgba[i + 2]) > 200 {
                    (tx0, ty0, tx1, ty1, n) = (tx0.min(x), ty0.min(y), tx1.max(x), ty1.max(y), n + 1);
                }
            }
        }
        if n == 0 {
            return false;
        }
        let (w, h) = (tx1 - tx0 + 1, ty1 - ty0 + 1);
        square(w, h) && h as f64 >= 0.6 * mh && n as f64 / (w * h) as f64 >= 0.6
    };
    // OCR "words" that are really icons
    let misread = |w: &Word| {
        let t = w.text.trim();
        // shoulder/stick buttons OCR reads as text: "L1", "R2", "R3", "LB", "RT" ...
        let label = t.len() == 2
            && matches!(t.as_bytes()[0], b'L' | b'R')
            && matches!(t.as_bytes()[1], b'1' | b'2' | b'3' | b'B' | b'T' | b'I' | b'l' | b'|'); // OCR often reads 1 as I or l
        let letters = t.chars().filter(|ch| ch.is_alphanumeric()).count();
        // an icon OCR read as a letter or two ("e" for L2 at 1080p): the box is a solid bright shape
        let solid = t.chars().count() <= 2 && solid_shape(w.rect);
        label
            || solid
            || (t.chars().count() <= 2
                && square(w.rect.2, w.rect.3)
                && w.rect.3 as f64 >= 1.1 * mh
                && (letters == 0 || matches!(t, "O" | "o" | "0" | "X" | "x" | "8" | "Q" | "R" | "L" | "®" | "©")))
    };

    // Items of each line, left to right: Ok(word index) or Err(icon box)
    let mut lines: Vec<(f64, Vec<(u32, Result<usize, (u32, u32, u32, u32)>)>)> = Vec::new();
    // Use the OCR's own lines: grouping by height would split a line whose words have tall
    // ("called") and low ("you") letters, scrambling the word order.
    let mut by_line: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, w) in words.iter().enumerate() {
        by_line.entry(w.line).or_default().push(i);
    }
    for idxs in by_line.into_values() {
        let mut cys: Vec<f64> = idxs.iter().map(|&i| words[i].rect.1 as f64 + words[i].rect.3 as f64 / 2.0).collect();
        cys.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let cy = cys[cys.len() / 2];
        let items = idxs.iter().map(|&i| (words[i].rect.0, if misread(&words[i]) { Err(words[i].rect) } else { Ok(i) })).collect();
        lines.push((cy, items));
    }
    // Windows OCR sometimes splits one visual line in two around an icon ("Press" | "to zoom in…"):
    // put pieces at the same height, side by side, back together (otherwise both pieces would find
    // the same icon between them).
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let x_range = |items: &Vec<(u32, Result<usize, (u32, u32, u32, u32)>)>| {
        let ends = items.iter().map(|(_, it)| match it {
            Ok(i) => (words[*i].rect.0, words[*i].rect.0 + words[*i].rect.2),
            Err(r) => (r.0, r.0 + r.2),
        });
        ends.fold((u32::MAX, 0), |acc, (a, b)| (acc.0.min(a), acc.1.max(b)))
    };
    let mut joined: Vec<(f64, Vec<(u32, Result<usize, (u32, u32, u32, u32)>)>)> = Vec::new();
    for (cy, items) in lines {
        if let Some(last) = joined.last_mut() {
            let (a, b) = (x_range(&last.1), x_range(&items));
            if (cy - last.0).abs() < 0.5 * mh && (a.1 <= b.0 || b.1 <= a.0) {
                last.1.extend(items);
                continue;
            }
        }
        joined.push((cy, items));
    }
    let mut lines = joined;

    // Bright shapes in the gaps between words on each line. "Bright" is relative to the line's own
    // background: GTA's help box is see-through grey, often over lamps or sky.
    // (a word box can reach past the picture's edge: off the picture reads as black)
    let lum = |x: u32, y: u32| {
        let i = (y as usize * c.w as usize + x as usize) * 4;
        match (x < c.w, c.rgba.get(i..i + 3)) {
            (true, Some(p)) => p[0].max(p[1]).max(p[2]),
            _ => 0,
        }
    };
    let mut thr_used: u8 = 150;
    let text_boxes: Vec<(u32, u32, u32, u32)> = words.iter().filter(|w| !misread(w)).map(|w| w.rect).collect();
    let in_text = |x: u32, y: u32| {
        text_boxes.iter().any(|&(bx, by, bw, bh)| x + 2 >= bx && x <= bx + bw + 2 && y + 2 >= by && y <= by + bh + 2)
    };
    let mut found_icons: Vec<(u32, u32, u32, u32)> = Vec::new(); // x0, y0, x1, y1 of accepted icons
    let mut plain_icons: Vec<(u32, u32, u32, u32)> = Vec::new(); // buttons found by their gap: cut as they are
    for (cy, items) in lines.iter_mut() {
        // icons are about as tall as the text; a taller band would reach past GTA's help box
        let y0 = (*cy - 0.85 * mh).max(0.0) as u32;
        let y1 = ((*cy + 0.85 * mh) as u32).min(c.h - 1);
        // only look near this line's words (icons sit between or right next to them)
        let word_x: Vec<(u32, u32)> =
            items.iter().filter_map(|(_, it)| it.as_ref().ok().map(|&i| (words[i].rect.0, words[i].rect.0 + words[i].rect.2))).collect();
        let lx0 = word_x.iter().map(|w| w.0).min().unwrap_or(0).saturating_sub((3.0 * mh) as u32);
        let lx1 = (word_x.iter().map(|w| w.1).max().unwrap_or(c.w) + (3.0 * mh) as u32).min(c.w - 1);
        // background level of the line (text is a small part of it) -> what counts as icon-bright
        let mut samples: Vec<u8> = (y0..=y1).step_by(2).flat_map(|y| (lx0..=lx1).step_by(3).map(move |x| (x, y))).map(|(x, y)| lum(x, y)).collect();
        samples.sort_unstable();
        let bg = samples.get(samples.len() / 2).copied().unwrap_or(0) as u32;
        // icons and text are near-white; lamps or sky behind the see-through box are dimmer
        let thr = (bg + 80).clamp(220, 245) as u8;
        thr_used = thr;
        let bright = |x: u32, y: u32| lum(x, y) > thr;
        // Connected groups of near-white pixels that aren't part of a word. (Grouping by columns
        // instead would glue an icon to a lamp right under GTA's see-through box.)
        let on = |x: u32, y: u32| bright(x, y) && !in_text(x, y);
        let (bw, bh) = (lx1 - lx0 + 1, y1 - y0 + 1);
        let at = |x: u32, y: u32| ((y - y0) * bw + (x - lx0)) as usize;
        let mut seen = vec![false; (bw * bh) as usize];
        let mut comps: Vec<(u32, u32, u32, u32, u32)> = Vec::new(); // x0, y0, x1, y1, pixel count
        for y in y0..=y1 {
            for x in lx0..=lx1 {
                if seen[at(x, y)] || !on(x, y) {
                    continue;
                }
                seen[at(x, y)] = true;
                let mut stack = vec![(x, y)];
                let mut cc = (x, y, x, y, 0u32);
                while let Some((cx, cy)) = stack.pop() {
                    cc = (cc.0.min(cx), cc.1.min(cy), cc.2.max(cx), cc.3.max(cy), cc.4 + 1);
                    let mut push = |nx: u32, ny: u32| {
                        if nx >= lx0 && nx <= lx1 && ny >= y0 && ny <= y1 && !seen[at(nx, ny)] && on(nx, ny) {
                            seen[at(nx, ny)] = true;
                            stack.push((nx, ny));
                        }
                    };
                    if cx > 0 {
                        push(cx - 1, cy);
                    }
                    push(cx + 1, cy);
                    if cy > 0 {
                        push(cx, cy - 1);
                    }
                    push(cx, cy + 1);
                }
                comps.push(cc);
            }
        }
        // An icon's white parts can be split by its dark symbol (e.g. ✕): merge small groups that
        // touch. Big groups (a lamp, the sky) never merge, or they would swallow a nearby icon.
        let small = |c: &(u32, u32, u32, u32, u32)| ((c.2 - c.0 + 1) as f64) <= 2.5 * mh && ((c.3 - c.1 + 1) as f64) <= 2.5 * mh;
        let mut merged = true;
        while merged {
            merged = false;
            'outer: for i in 0..comps.len() {
                for j in i + 1..comps.len() {
                    let (a, b) = (comps[i], comps[j]);
                    if small(&a) && small(&b) && a.0 <= b.2 + 2 && b.0 <= a.2 + 2 && a.1 <= b.3 + 2 && b.1 <= a.3 + 2 {
                        comps[i] = (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3), a.4 + b.4);
                        comps.remove(j);
                        merged = true;
                        break 'outer;
                    }
                }
            }
        }
        for (s, ty, e, by, count) in comps {
            let (w, h) = (e - s + 1, by - ty + 1);
            if count < 6 {
                continue;
            }
            if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                eprintln!("[icons] line bg {bg} thr {thr} mh {mh:.0}: blob x {s}-{e} y {ty}-{by} ({w}x{h})");
            }
            if (h as f64) < 0.55 * mh || (h as f64) > 2.5 * mh || !square(w, h) {
                continue;
            }
            // an icon sits inside the line; something spanning the whole band is letters/scenery
            if ty == y0 && by == y1 {
                continue;
            }
            let fill = count as f64 / (w * h) as f64;
            if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                eprintln!("[icons] line bg {bg} thr {thr} mh {mh:.0}: candidate x {s}-{e} y {ty}-{by} ({w}x{h}) fill {fill:.2}");
            }
            // icons are solid shapes (≥ ~0.45, e.g. R2's white box with dark letters); stray letter strokes ~0.3
            if !(0.42..=0.95).contains(&fill) {
                continue;
            }
            // ...with a dark symbol inside (✕ △ "R3" "L2"); a plain bright patch of scenery has none
            let (ix0, ix1) = (s + w / 5, e - w / 5);
            let (iy0, iy1) = (ty + h / 5, by - h / 5);
            let inner = ((ix1 - ix0 + 1) * (iy1 - iy0 + 1)).max(1) as f64;
            let dark = (iy0..=iy1).flat_map(|y| (ix0..=ix1).map(move |x| (x, y))).filter(|&(x, y)| lum(x, y) < 110).count();
            if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                eprintln!("[icons]    dark symbol share {:.2}", dark as f64 / inner);
            }
            // (inside GTA's solid black box a bright solid shape can only be an icon — e.g. the touchpad,
            // a light bar with faint lines; over see-through scenery it could be a lamp)
            if (dark as f64) < 0.04 * inner && !(bg < 60 && fill >= 0.7) {
                continue;
            }
            // a real icon has a space on both sides; a stroke OCR left outside a word ("w?nna") touches it
            let line_words: Vec<(u32, u32)> = items
                .iter()
                .filter_map(|(_, it)| it.as_ref().ok().map(|&i| (words[i].rect.0, words[i].rect.0 + words[i].rect.2)))
                .collect();
            let min_gap = (0.2 * mh) as u32;
            let left_gap = line_words.iter().filter(|w| w.1 <= s).map(|w| s - w.1).min().unwrap_or(u32::MAX);
            let right_gap = line_words.iter().filter(|w| w.0 >= e).map(|w| w.0 - e).min().unwrap_or(u32::MAX);
            let overlaps_word = line_words.iter().any(|w| w.0 < e && w.1 > s);
            if std::env::var_os("VI_TRANSLATOR_DEBUG").is_some() {
                eprintln!("[icons]    gaps left {left_gap} right {right_gap} (need {min_gap}), overlaps word {overlaps_word}");
            }
            if overlaps_word || left_gap < min_gap || right_gap < min_gap {
                continue;
            }
            // skip if it overlaps an icon already found as a misread word
            if items.iter().any(|(_, it)| matches!(it, Err(r) if s < r.0 + r.2 && e > r.0)) {
                continue;
            }
            // ...or one another line already took
            if found_icons.iter().any(|f| s <= f.2 && e >= f.0 && ty <= f.3 && by >= f.1) {
                continue;
            }
            found_icons.push((s, ty, e, by));
            items.push((s, Err((s, ty, w, h))));
        }
        items.sort_by_key(|(x, _)| *x);
        // A button the shape test missed (a grey ✕ disc on a bright, glowing floor): a gap between two
        // words about one button wide (normal spaces are ~0.3 of the text height, a menu's columns far
        // wider) with something drawn in its middle. Its picture is cut as it is, background and all.
        let mut gaps = Vec::new();
        for pair in items.windows(2) {
            let (Ok(a), Ok(b)) = (&pair[0].1, &pair[1].1) else { continue };
            let (ra, rb) = (words[*a].rect, words[*b].rect);
            let (ge0, gs1) = (ra.0 + ra.2, rb.0);
            if gs1 <= ge0 {
                continue;
            }
            let gap = (gs1 - ge0) as f64;
            if !(1.1 * mh..=3.2 * mh).contains(&gap) {
                continue;
            }
            // the button's square, centred in the gap on the line
            let side = (1.1 * mh) as u32;
            let gx = ge0 + ((gs1 - ge0).saturating_sub(side)) / 2;
            let gy = ((*cy - side as f64 / 2.0).max(0.0) as u32).min(c.h.saturating_sub(side));
            if gx + side > c.w || side < 6 {
                continue;
            }
            let vals: Vec<f64> = (gy..gy + side).flat_map(|y| (gx..gx + side).map(move |x| (x, y))).map(|(x, y)| lum(x, y) as f64).collect();
            let mean = vals.iter().sum::<f64>() / vals.len() as f64;
            let sd = (vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64).sqrt();
            if sd < 30.0 {
                continue; // nothing drawn there: just a wide space
            }
            gaps.push((gx, Err((gx, gy, side, side))));
            plain_icons.push((gx, gy, side, side));
        }
        items.extend(gaps);
        items.sort_by_key(|(x, _)| *x);
    }
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());

    let mut parts: Vec<String> = Vec::new();
    let mut icons = Vec::new();
    let mut ext: Option<(u32, u32, u32, u32)> = None; // x0, y0, x1, y1
    let mut grow = |r: (u32, u32, u32, u32)| {
        let (x1, y1) = (r.0 + r.2, r.1 + r.3);
        ext = Some(match ext {
            None => (r.0, r.1, x1, y1),
            Some(e) => (e.0.min(r.0), e.1.min(r.1), e.2.max(x1), e.3.max(y1)),
        });
    };
    for (_, items) in &lines {
        for (_, it) in items {
            match it {
                Ok(i) => {
                    grow(words[*i].rect);
                    parts.push(words[*i].text.clone())
                }
                Err(r) => {
                    grow(*r);
                    // one of the game's own icons, recognised: the clean one the app carries; else cut from the line
                    let known = crate::game_icons::identify(&c.into(), *r).and_then(crate::game_icons::data_url).map(String::from);
                    let png = known.or_else(|| if plain_icons.contains(r) { icon_png_shaped(c, *r) } else { icon_png(c, *r, thr_used) });
                    if let Some(png) = png {
                        // "<height relative to the text>|<png>": the Arabic draws it at the same proportion
                        // (GTA's L2/R2 are smaller than the text, ✕/△ discs a bit larger)
                        // (+4: the cut-out has a 2 px transparent margin above and below the icon)
                        icons.push(format!("{:.3}|{png}", (r.3 + 4) as f64 / mh));
                        parts.push(icon_token(icons.len()));
                    }
                }
            }
        }
    }
    (fix_contractions(&parts.join(" ")), icons, ext.map(|e| (e.0, e.1, e.2 - e.0, e.3 - e.1)))
}


// ------------------------------------------------------------------------------------- OCR passes

/// Two readings of the same picture agree: alike, or one is the other with a line missing (the
/// white-only reading drops a grey speaker's line). Nothing read by both agrees too.
fn agree(a: &str, b: &str) -> bool {
    if a.trim().is_empty() && b.trim().is_empty() {
        return true;
    }
    if a.trim().is_empty() || b.trim().is_empty() {
        return false;
    }
    if similar(a, b) {
        return true;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    long.contains(short)
}

/// Words of one line that the OCR gave right to left ("to aim uold" for "Hold LT to aim"): a reading
/// of scenery, not of the text.
fn words_out_of_order(words: &[Word]) -> bool {
    // (also across the OCR's lines when they are at the same height: "uold" put on a line of its own)
    words.windows(2).any(|p| {
        let same_row = (p[0].rect.1 as i64 - p[1].rect.1 as i64).abs() < (p[0].rect.3.max(p[1].rect.3) as i64) / 2;
        (p[0].line == p[1].line || same_row) && p[1].rect.0 + p[1].rect.2 < p[0].rect.0
    })
}

/// Letters drawn with a dark outline (GTA VI's instructions): the bright pixels that have the outline
/// close on both sides, across or up and down — inside a letter's stroke. A bright floor or wall
/// behind the text has the outline on one side only, so it drops out.
fn outlined_letters(c: &Crop) -> Vec<bool> {
    let (w, h) = (c.w as usize, c.h as usize);
    let lum: Vec<i32> = (0..w * h).map(|i| { let (r, g, b) = c.px((i % w) as u32, (i / w) as u32); r.max(g).max(b) }).collect();
    // (the outline is dark grey, lighter where video compression smeared it)
    let dark = |i: usize| lum[i] < 130;
    // a stroke is a small part of the text's height; the area holds about one line
    let reach = (h / 9).clamp(3, 12);
    let mut m = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if lum[i] < 170 {
                continue;
            }
            let side = |dx: isize, dy: isize| {
                (1..=reach as isize).any(|k| {
                    let (nx, ny) = (x as isize + dx * k, y as isize + dy * k);
                    nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && dark(ny as usize * w + nx as usize)
                })
            };
            m[i] = (side(-1, 0) && side(1, 0)) || (side(0, -1) && side(0, 1));
        }
    }
    // specks that pass too (gravel, glints, the smeared outline between two letters) make the OCR
    // lose whole words, so only pieces the size of a letter part stay
    drop_specks(&mut m, w, h, (h / 16).max(5), 12);
    // one pixel thicker: the strokes come out thin, and the OCR reads solid letters best
    let mut thick = m.clone();
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let i = y * w + x;
            if !m[i] && (m[i - 1] || m[i + 1] || m[i - w] || m[i + w]) && lum[i] >= 150 {
                thick[i] = true;
            }
        }
    }
    thick
}

/// `best` with the clean words (plain letters, two or more) of other readings put in where `best` has
/// nothing: on one of its lines (overlapping it up and down) and not touching any word already there.
/// Unchanged when `best` is empty: a word from another pass alone is too little to go on.
fn fill_gaps(best: &[Word], others: &[&[Word]]) -> Vec<Word> {
    let mut out: Vec<Word> = best.to_vec();
    if best.is_empty() {
        return out;
    }
    let overlaps = |a: (u32, u32), b: (u32, u32)| a.0 < b.1 && b.0 < a.1;
    for other in others {
        for w in other.iter() {
            let (g, b) = quality(std::slice::from_ref(w));
            if b > 0 || g < 2 {
                continue;
            }
            let (x0, x1) = (w.rect.0, w.rect.0 + w.rect.2);
            let (y0, y1) = (w.rect.1, w.rect.1 + w.rect.3);
            // the line it belongs to: a word taken whose height overlaps most of this one's
            let Some(host) = out.iter().find(|o| {
                let (oy0, oy1) = (o.rect.1, o.rect.1 + o.rect.3);
                oy0.max(y0) + (y1 - y0) / 2 <= oy1.min(y1)
            }) else {
                continue;
            };
            let line = host.line;
            if out.iter().any(|o| overlaps((o.rect.0, o.rect.0 + o.rect.2), (x0, x1))) {
                continue;
            }
            out.push(Word { text: w.text.clone(), rect: w.rect, line });
        }
    }
    // in reading order: by line, then left to right
    out.sort_by_key(|w| (w.line, w.rect.0));
    out
}

/// Clear the pieces of a mask (8-connected) smaller than `min_px` pixels or shorter than `min_h` rows.
fn drop_specks(m: &mut [bool], w: usize, h: usize, min_h: usize, min_px: usize) {
    let mut seen = vec![false; w * h];
    let mut stack = Vec::new();
    let mut piece = Vec::new();
    for start in 0..w * h {
        if !m[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        piece.clear();
        let (mut y0, mut y1) = (start / w, start / w);
        while let Some(i) = stack.pop() {
            piece.push(i);
            let (x, y) = (i % w, i / w);
            (y0, y1) = (y0.min(y), y1.max(y));
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx < 0 || ny < 0 || nx as usize >= w || ny as usize >= h {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if m[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if piece.len() < min_px || y1 - y0 + 1 < min_h {
            for &i in &piece {
                m[i] = false;
            }
        }
    }
}

/// How pixels are turned into the black-on-white picture the OCR reads.
#[derive(Clone, Copy)]
pub enum Prep {
    /// Brightest colour channel (white AND coloured text stay bright). Best for outlined subtitles.
    Brightest,
    /// Only near-white or strongly coloured pixels, stretched: drops a lamp or sky showing through
    /// GTA's grey see-through box, and dull red/brown scenery, while keeping white and highlight text.
    WhiteOrColour,
    /// Only the bright pixels inside a dark outline (see `outlined_letters`).
    Outlined,
    /// Darkest colour channel: white letters on a bright blue (GTA VI's phone, the character's own
    /// messages), whose brightest channel is as bright as the letters.
    Darkest,
}

fn prep_value(mode: Prep, r: i32, g: i32, b: i32) -> u8 {
    match mode {
        Prep::Brightest => r.max(g).max(b) as u8,
        Prep::WhiteOrColour => {
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            let v = if mx - mn > 80 { mx } else { mn }; // coloured: its brightness; grey/white: its whiteness
            (((v - 150).max(0) * 255) / 105).min(255) as u8
        }
        Prep::Outlined => r.max(g).max(b) as u8, // (prepared as a whole picture in preprocess)
        Prep::Darkest => r.min(g).min(b) as u8,
    }
}

/// (good, bad) characters in an OCR reading: words made of plain letters with sane capitals are
/// good; accented letters in English, stray symbols, punctuation inside words, "shoZOith"-style
/// capitals are bad. Lone symbols (often a misread button icon) count as neither.
pub fn quality(words: &[Word]) -> (i32, i32) {
    let (mut good, mut bad) = (0, 0);
    for w in words {
        let t = w.text.trim_matches(|c: char| ".,!?;:\"'()".contains(c));
        let n = t.chars().count() as i32;
        if n == 0 {
            continue;
        }
        if n == 1 && !t.chars().all(|c| c.is_ascii_alphanumeric()) {
            continue; // "@", "©": an icon, judged elsewhere
        }
        let letters_ok = t.chars().all(|c| c.is_ascii_alphabetic() || c == '\'');
        let rest: String = t.chars().skip(1).filter(|c| c.is_ascii_alphabetic()).collect();
        let case_ok = rest.chars().all(|c| c.is_ascii_lowercase()) || t.chars().all(|c| !c.is_ascii_lowercase());
        let number = t.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '$');
        if (letters_ok && case_ok) || number {
            good += n;
        } else {
            bad += n;
        }
    }
    (good, bad)
}


/// Remove scenery read as text: tiny fragments carrying quote marks or bullets (`"c'`, `Y'"`, `•`).
fn drop_junk(words: Vec<Word>) -> Vec<Word> {
    words
        .into_iter()
        .filter(|w| {
            let t = w.text.trim();
            let letters = t.chars().filter(|c| c.is_alphabetic()).count();
            let junky = t.chars().any(|c| "\"“”•|=~_^`".contains(c))
                || ((t.starts_with('\'') || t.ends_with('\'')) && letters <= 2);
            !(junky && letters <= 2)
        })
        .collect()
}

#[cfg(test)]
mod vivid_tests {
    use super::vivid;

    #[test]
    fn pale_name_colours_are_drawn_vivid() {
        // Peggy's pale green from an HDR picture, a washed-out pink: their hue, saturated, at full brightness
        assert_eq!(vivid("#d3e8c9"), "#b1ff8c");
        assert_eq!(vivid("#f0d0dc"), "#ff8cb7");
        // vivid already (GTA VI's highlight pink): as it is
        assert_eq!(vivid("#ff7da7"), "#ff7da7");
        // white, grey, and not a colour: as they are
        for c in ["#f2f2f2", "#b9b9b9", "dim", "#fff", ""] {
            assert_eq!(vivid(c), c);
        }
    }
}

#[cfg(test)]
mod centered_tests {
    use super::*;

    fn w(text: &str, x: u32, y: u32, width: u32) -> Word {
        Word { text: text.into(), rect: (x, y, width, 24), line: 0 }
    }
    fn texts(ws: &[Word]) -> String {
        ws.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn the_help_box_is_told_by_where_its_lines_are() {
        // GTA VI's help box in the help area's crop: left 15, top 94, at most 445 wide; its lines 24 px
        // tall, 33 apart, starting 14 px in
        let anchor = (15, 94, 445);
        let w = |t: &str, x: u32, y: u32, wd: u32| Word { text: t.into(), rect: (x, y, wd, 24), line: 0 };
        let help = vec![
            w("Getting", 29, 108, 90), w("a", 125, 108, 12), w("wanted", 143, 108, 80), w("level", 229, 108, 55), w("doesn't", 290, 108, 85),
            w("affect", 29, 141, 70), w("your", 105, 141, 50), w("criminal", 161, 141, 90), w("profile,", 257, 141, 85), w("but", 348, 141, 40),
            w("cops", 29, 174, 55), w("will.", 90, 174, 45),
        ];
        let (b, kept) = in_anchored_box(&help, anchor).unwrap();
        assert_eq!(texts(&kept), "Getting a wanted level doesn't affect your criminal profile, but cops will.");
        assert_eq!((b.0, b.1), (15, 94));
        assert!(b.2 <= 445 && b.3 >= 174 + 24 - 94);
        // a shop's name above it and a sign under it: left out
        let mut busy = help.clone();
        busy.push(w("SUPERMARKET", 0, 40, 150));
        busy.push(w("786-555-0109", 10, 300, 160));
        assert_eq!(texts(&in_anchored_box(&busy, anchor).unwrap().1), texts(&kept));
        // a sign's words elsewhere in the area: none of it
        let sign = vec![w("Visitor", 200, 30, 80), w("Center", 290, 30, 80)];
        assert!(in_anchored_box(&sign, anchor).is_none());
        // a line too wide for the box (a billboard right where the box is): not the box
        let wide = vec![w("BOAT", 29, 108, 300), w("STORAGE", 340, 108, 300)];
        assert!(in_anchored_box(&wide, anchor).is_none());
    }

    #[test]
    fn help_reads_as_sentences_and_a_menu_item_does_not() {
        assert!(reads_as_sentences("Hold to interact."));
        assert!(reads_as_sentences("Cops will recognize you faster in areas with heat if you haven't changed your appearance"));
        assert!(!reads_as_sentences("Tactical Rifles"));
        assert!(!reads_as_sentences("Curated Liveries"));
    }

    #[test]
    fn a_billboard_in_capitals_is_not_help() {
        assert!(mostly_capitals("BOAT STORAG HURRICANE SAFE 786-555-0109 BOAT SERVICING STORAGE PARTS"));
        assert!(!mostly_capitals("Use the GPS to find the LSPD station."));
        assert!(mostly_capitals("NORTH WEST"));
        assert!(!mostly_capitals("OK")); // (too short to tell)
    }

    /// F272 (#1808 and five more: "said while playing it is not translated, in the films it is"): a line high in an area that holds
    /// every place the game writes at is read whatever its letters' boxes measure; nothing over the area's own top is.
    #[test]
    fn f272_a_line_said_while_walking_about_is_read_every_time() {
        // (The Witcher 3 at 1080p, the crop as read: the area begins at 324 of its 497 pixels; the boxes as they came, 28 to 36 high)
        let said = |h: u32, y: u32| ["Footprints.", "Fresh", "ones."].iter().enumerate().map(|(i, t)| Word { text: (*t).into(), rect: (760 + 130 * i as u32, y, 120, h), line: 0 }).collect::<Vec<_>>();
        for h in 24..=38 {
            assert_eq!(texts(&stack_in(&said(h, 362 - h / 2), 324.0)), "Footprints. Fresh ones.", "{h} high");
        }
        // (what it was: read or not by a few pixels)
        let old = |h: u32| { let w = said(h, 362 - h / 2); !bottom_stack(&w, 497.0).is_empty() || !lifted_stack(&w, 497.0).is_empty() };
        assert!(old(36) && !old(30));
        assert!(stack_in(&said(30, 200), 324.0).is_empty(), "over the area: no line of its own");
        // (two rows, and one at the foot with another over it, as before)
        let two = [said(30, 440), said(30, 400)].concat();
        assert_eq!(texts(&stack_in(&two, 324.0)), texts(&bottom_stack(&two, 497.0)));
    }

    #[test]
    fn a_line_in_a_box_with_an_empty_line_under_it_is_read() {
        // GTA VI at 1080p, Windows OCR, in the stacked reading's crop (389 px, from y 602): a one-line
        // subtitle whose box keeps an empty second line under it sits a line's place up and stays there
        // (debug frames 2026-11-29 22:59, frame 95), where the line before it sat at line 1 (frame 85)
        let ws = |line: &[(&str, u32, u32, u32, u32)]| line.iter().map(|&(t, x, y, w, h)| Word { text: t.into(), rect: (x, y - 602, w, h), line: 0 }).collect::<Vec<_>>();
        let up = ws(&[("Mia:", 741, 931, 39, 18), ("of", 789, 931, 24, 18), ("little", 822, 931, 50, 18), ("dogs,", 881, 931, 59, 23), ("and", 950, 931, 39, 18), ("snakes,", 998, 931, 80, 20), ("and", 1087, 931, 39, 18), ("shit.", 1135, 931, 45, 18)]);
        let line1 = ws(&[("Mia:", 734, 966, 40, 17), ("He's", 783, 966, 45, 17), ("gonna", 836, 970, 68, 18), ("save", 914, 970, 48, 13), ("lives,", 971, 966, 52, 19), ("you", 1031, 970, 39, 18), ("know,", 1080, 966, 61, 19), ("like", 1150, 966, 37, 17)]);
        assert_eq!(texts(&bottom_stack(&line1, 389.0)), "Mia: He's gonna save lives, you know, like");
        assert!(bottom_stack(&up, 389.0).is_empty() && stack_moving(&up, 389.0));
        assert_eq!(texts(&lifted_stack(&up, 389.0)), "Mia: of little dogs, and snakes, and shit.");
        // the app's own OCR of it (crop 497 px): words 19 px tall with their middles at 446, "dogs," 24 with
        // its middle at 449 — right at the edge of both line 1 and a line's place up
        let app: Vec<Word> = ["Mia:", "of", "little", "dogs,", "and", "snakes,", "and", "shit."]
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let h = if *t == "dogs," { 24 } else { 19 };
                let mid = if *t == "dogs," { 449 } else { 446 };
                Word { text: (*t).into(), rect: (741 + 50 * i as u32, mid - h / 2, 45, h), line: 0 }
            })
            .collect();
        assert!(bottom_stack(&app, 497.0).is_empty());
        assert_eq!(texts(&lifted_stack(&app, 497.0)), "Mia: of little dogs, and snakes, and shit.");
    }

    #[test]
    fn stacked_lines_count_from_the_bottom_line_up() {
        // GTA VI at 1080p, in a crop ending at the area's bottom (991): lines 24 px tall, 44 apart (in
        // the crop: line 1's middle at 976 - 602), with short words a third smaller ("on", "re")
        let at = |t: &str, x: u32, mid: u32, h: u32| Word { text: t.into(), rect: (x, mid - h / 2, 10 * t.len() as u32, h), line: 0 };
        // a line centred in the picture (x 960), its words 10 px a letter and a space apart
        let line = |ws: &[(&str, u32)], mid: u32| {
            let width: u32 = ws.iter().map(|(t, _)| 10 * t.len() as u32 + 10).sum::<u32>() - 10;
            let mut x = 960 - width / 2;
            ws.iter()
                .map(|(t, h)| {
                    let w = at(t, x, mid + (24 - h) / 2, *h);
                    x += 10 * t.len() as u32 + 10;
                    w
                })
                .collect::<Vec<_>>()
        };
        let three: Vec<Word> = [
            line(&[("Locals:", 24), ("Fuck", 24), ("you!", 22)], 286),
            line(&[("Cops:", 24), ("Show", 24), ("us", 16), ("your", 22), ("hands!", 24)], 330),
            line(&[("Locals:", 24), ("You", 24), ("won't", 24), ("see", 16), ("us", 16), ("again!", 24)], 374),
        ]
        .concat();
        let all = texts(&bottom_stack(&three, 389.0));
        assert_eq!(all, three.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "));
        // a car's lettering up in the picture, a plate right above line 1: not subtitles
        let mut busy = three[8..].to_vec(); // (line 1)
        busy.push(at("KEY", 700, 200, 20));
        busy.push(at("LENTO", 760, 200, 20));
        busy.push(at("POLICE", 860, 200, 20));
        busy.push(at("LS5252", 880, 340, 22));
        assert_eq!(texts(&bottom_stack(&busy, 389.0)), "Locals: You won't see us again!");
        // only the car's lettering, low in the area but not where line 1 is: nothing
        let car = vec![at("KEY", 700, 289, 22), at("LENTO", 760, 289, 22), at("POLICE", 860, 289, 22)];
        assert!(bottom_stack(&car, 389.0).is_empty());
        // one line read as two pieces 9 px apart (a tall misread letter): still one line, in order
        let mut split = line(&[("Local:", 24), ("Just-just", 24), ("fuckin'", 24), ("get", 24), ("outta", 24), ("here,", 24), ("okay?", 24)], 374);
        for w in &mut split[..2] {
            w.rect.1 -= 9;
        }
        assert_eq!(texts(&bottom_stack(&split, 389.0)), "Local: Just-just fuckin' get outta here, okay?");
        // one speaker's wrapped lines, 34 px apart (closer than two speakers' 44): all of them
        let wrapped = [
            line(&[("Local:", 24), ("How", 24), ("'bout", 24), ("you,", 24), ("uh,", 24)], 306),
            line(&[("just", 24), ("leave", 24), ("me", 24), ("alone", 24)], 340),
            line(&[("Sounds", 24), ("nice,", 24), ("huh?", 24)], 374),
        ]
        .concat();
        assert_eq!(texts(&bottom_stack(&wrapped, 389.0)), "Local: How 'bout you, uh, just leave me alone Sounds nice, huh?");
        // the lines sliding up as a new one comes: nothing at line 1 for a moment, the rest a place up
        let sliding = [line(&[("Local:", 24), ("Go", 24), ("away.", 24)], 286), line(&[("Cops:", 24), ("Stop!", 24)], 330)].concat();
        assert!(bottom_stack(&sliding, 389.0).is_empty() && stack_moving(&sliding, 389.0));
        assert!(!stack_moving(&three, 389.0)); // (line 1 there: not moving)
        // …and read as if line 1 were there (a box keeping an empty line under the text: the line stays up)
        assert_eq!(texts(&lifted_stack(&sliding, 389.0)), "Local: Go away. Cops: Stop!");
        assert!(lifted_stack(&three, 389.0).is_empty() && lifted_stack(&car, 389.0).is_empty());
        // a stray mark before a name goes
        let marked = line(&[("-", 10), ("Local:", 24), ("What", 24), ("the", 24), ("hell?", 24)], 374);
        assert_eq!(texts(&bottom_stack(&marked, 389.0)), "Local: What the hell?");
        // a line off to the side above line 1 isn't joined to it
        let side = [line(&[("Locals:", 24), ("again!", 24)], 374), vec![at("Garage", 100, 330, 24), at("menu", 180, 330, 24)]].concat();
        assert_eq!(texts(&bottom_stack(&side, 389.0)), "Locals: again!");
    }

    #[test]
    fn a_wrapped_line_keeps_its_top_half_with_tall_ocr_boxes() {
        // GTA VI's Small subtitles over a PS5 Remote Play stream (1080p), in the subtitles area's crop (128 px
        // tall, from y 864): macOS Vision gives every word its line's box, 32 px tall for the top line (a name,
        // capitals and descenders) and 28 for the bottom one, their middles 35 px apart — a pitch of 1.09 line
        // heights. The top line was dropped and only "He'll be alright." was translated.
        let word = |t: &str, x: u32, y: u32, h: u32| Word { text: t.into(), rect: (x, y, 10 * t.len() as u32, h), line: 0 };
        let mut x = 449;
        let mut top = Vec::new();
        for t in ["Jason:", "Hey,", "Cal's", "my", "guy.", "He's", "just-", "he's", "a", "little", "dramatic."] {
            top.push(word(t, x, 62, 32));
            x += 10 * t.len() as u32 + 8;
        }
        let bottom = vec![word("He'll", 683, 99, 28), word("be", 740, 99, 28), word("alright.", 770, 99, 28)];
        let both = [top, bottom].concat();
        assert_eq!(
            texts(&bottom_stack(&both, 128.0)),
            "Jason: Hey, Cal's my guy. He's just- he's a little dramatic. He'll be alright."
        );
    }

    #[test]
    fn a_stack_keeps_its_top_line_when_the_ocr_misses_words_of_the_bottom_one() {
        // GTA VI at 1080p, Windows OCR, in the stacked reading's crop (389 px, from y 602): the bottom line
        // "I know you'll get around it." read as "get around it.", its centre 100 px right of the long line
        // above it (3 line heights and a pixel): the top line was dropped.
        let b = |t: &str, x: u32, y: u32, w: u32, h: u32| Word { text: t.into(), rect: (x, y, w, h), line: 0 };
        let ws = vec![
            b("Oh,", 308, 306, 51, 28),
            b("Jason,", 371, 306, 97, 28),
            b("it'sjuytailittle", 481, 305, 221, 34),
            b("favor", 714, 306, 82, 25),
            b("for", 807, 306, 47, 25),
            b("your", 867, 312, 67, 26),
            b("fqvorite", 944, 306, 125, 33),
            b("neighbor.", 1082, 306, 148, 32),
            b("get", 738, 355, 54, 31),
            b("around", 805, 354, 108, 25),
            b("it.", 972, 350, 27, 29),
        ];
        assert_eq!(texts(&bottom_stack(&ws, 389.0)), "Oh, Jason, it'sjuytailittle favor for your fqvorite neighbor. get around it.");
        // (a shop sign over the long line, inside its width: not a line of it — GTA VI's "COLLECTION", 2.3
        // line heights over "Fucked up my chance at ORCA school. Failed the eye exam.", 136 px right of its centre)
        let mut sign = vec![b("COLLECTION", 855, 406, 101, 20)];
        for (t, x, w) in [("Fucked", 289, 113), ("up", 416, 38), ("my", 467, 45), ("chance", 524, 114), ("at", 650, 31), ("ORCA", 693, 96), ("school.", 800, 110), ("Failed", 923, 90), ("the", 1025, 53), ("eye", 1090, 56), ("exam.", 1158, 91)] {
            sign.push(b(t, x, 462, w, 26));
        }
        assert_eq!(texts(&bottom_stack(&sign, 497.0)), "Fucked up my chance at ORCA school. Failed the eye exam.");
        // (a short line off to one side above it is still left out)
        let side = vec![b("Garage", 100, 306, 90, 25), b("menu", 200, 306, 60, 25), b("get", 738, 355, 54, 31), b("around", 805, 354, 108, 25), b("it.", 972, 350, 27, 29)];
        assert_eq!(texts(&bottom_stack(&side, 389.0)), "get around it.");
    }

    #[test]
    fn a_short_sound_at_the_bottom_is_the_stack_s_line_1() {
        // "psh..." under a long line (Windows OCR, 1080p, crop 389 px from y 602): no vowel, so not words,
        // and the line above it, too high to be line 1, was nothing: the whole stack went untranslated.
        let b = |t: &str, x: u32, y: u32, w: u32, h: u32| Word { text: t.into(), rect: (x, y, w, h), line: 0 };
        let mut ws: Vec<Word> = [("Something", 262, 171), ("you", 445, 56), ("may", 514, 64), ("not", 590, 53), ("know,", 655, 88), ("Andy", 754, 81), ("was", 845, 59), ("an", 915, 35), ("early", 963, 75), ("bad", 1050, 58), ("influence.", 1121, 154)]
            .iter()
            .map(|&(t, x, w)| b(t, x, 306, w, 28))
            .collect();
        ws.push(b("psh...", 731, 354, 75, 25));
        assert_eq!(texts(&bottom_stack(&ws, 389.0)), "Something you may not know, Andy was an early bad influence. psh...");
    }

    #[test]
    fn a_panel_at_the_side_is_left_out_of_the_subtitle() {
        // GTA VI's garage: the area (from x 192 of a 1920 frame) has the subtitle in the middle and the car's
        // stats panel on the right; the OCR missed the middle words of the line
        let ws = vec![w("STRENGTH", 1291, 10, 110), w("Joey:", 490, 95, 58), w("to", 900, 95, 20), w("the", 925, 95, 36), w("action", 966, 95, 80), w("RATING", 1291, 70, 76)];
        assert_eq!(texts(&centered_words(&ws, 192.0, 1920.0)), "Joey: to the action");
    }

    #[test]
    fn panels_on_both_sides_are_not_a_subtitle() {
        // the upgrade's name on the left and the car's stats on the right: together they're centred
        let ws = vec![w("ADE", 3, 41, 45), w("STAGE", 57, 41, 74), w("2", 140, 41, 14), w("STRENGTH", 1292, 28, 90), w("RATING", 1292, 93, 64), w("350", 1481, 93, 33)];
        assert!(centered_words(&ws, 192.0, 1920.0).is_empty());
    }

    #[test]
    fn a_centred_line_is_kept_whole() {
        let ws = vec![w("Come", 700, 10, 60), w("on,", 768, 10, 40), w("let's", 816, 10, 60), w("go.", 884, 10, 40)];
        assert_eq!(centered_words(&ws, 192.0, 1920.0).len(), 4);
    }

    #[test]
    fn text_only_at_the_side_is_not_a_subtitle() {
        let ws = vec![w("Browse", 1400, 10, 90)];
        assert!(centered_words(&ws, 192.0, 1920.0).is_empty());
    }

    /// Rows of words as the OCR gives them, the first `tinted` words of each row drawn yellow, the rest white.
    fn colon_case(rows: &[&str], tinted: usize, names_on: bool, lately: &[&str]) -> String {
        let (w0, h0) = (1200u32, 200u32);
        let mut crop = Crop { w: w0, h: h0, rgba: vec![20; (w0 * h0 * 4) as usize] };
        let mut ws = Vec::new();
        for (l, row) in rows.iter().enumerate() {
            let mut x = 20;
            for (i, t) in row.split(' ').enumerate() {
                let (wd, y) = (t.chars().count() as u32 * 12, 20 + l as u32 * 50);
                let c: [u8; 3] = if i < tinted { [240, 200, 90] } else { [235, 235, 235] };
                for yy in y..y + 20 {
                    for xx in (x..x + wd).filter(|v| v % 3 == 0) {
                        let at = ((yy * w0 + xx) * 4) as usize;
                        crop.rgba[at..at + 3].copy_from_slice(&c);
                    }
                }
                ws.push(Word { text: t.into(), rect: (x, y, wd, 20), line: l as u32 });
                x += wd + 10;
            }
        }
        let got = restore_name_colons(Some(&crop), ws, &|n| crate::speaker::is_known(n), names_on, &|n| lately.contains(&n));
        clean(&got)
    }

    #[test]
    fn a_lost_colon_comes_back_after_a_speaker() {
        let d = &["Dunk", "Lucia", "Dre'Quan"][..];
        // no colour seen: the name read with its colon lately, a capital after it
        for (read, want) in [
            ("Dunk Later.", "Dunk: Later."),
            ("Dunk Whoa.", "Dunk: Whoa."),
            ("Dunk. But, the good news is,", "Dunk: But, the good news is,"),
            ("Dunk; Later.", "Dunk: Later."),
            ("Dunk : Later.", "Dunk: Later."),
            ("Dunk When the homies saw the seals those boxes, yo.", "Dunk: When the homies saw the seals those boxes, yo."),
            ("Dunk: Later.", "Dunk: Later."),
        ] {
            assert_eq!(colon_case(&[read], 0, true, d), want);
        }
        // the name in its colour: before a small letter too, and never read before
        assert_eq!(colon_case(&["Dunk drop the trailer and l get you paid."], 1, true, &[]), "Dunk: drop the trailer and l get you paid.");
        assert_eq!(colon_case(&["Dunk, That's how I do it"], 1, true, &[]), "Dunk: That's how I do it");
        // ";" : also with nothing read before
        assert_eq!(colon_case(&["Lucia; What?"], 0, false, &[]), "Lucia: What?");
    }

    #[test]
    fn a_name_in_the_sentence_stays_one() {
        let d = &["Dunk", "Lucia", "Jason"][..];
        for read in [
            "Dunk, you're good. You've helped me enough.",
            "Dunk, if you go back in there, those Kolts will kill you,",
            "Dunk! Let's go!",
            "Dunk will pay what little he can",
            "Dunk's trailer is over there",
            "Lucia and Jason check out an antique store",
            "Jason Lucia",
            "Lucia Jason, wait!",
            "Follow Dunk",
            "Everyone Down on the floor!",
            "Man I hate this job",
            "Dunk?",
            "Dunk Call Ended",
            "Dunk Bucked You $850",
            "Dunk Incoming Call...",
        ] {
            assert_eq!(colon_case(&[read], 0, true, d), read);
        }
        // not read with its colon lately (Speaker Names off): nothing changes
        assert_eq!(colon_case(&["Dunk Later."], 0, false, &[]), "Dunk Later.");
        // the second row of a line, a name starting it
        assert_eq!(colon_case(&["Lucia: I told you about", "Dunk He's a good guy"], 0, true, d), "Lucia: I told you about Dunk He's a good guy");
        // in its colour but said to: "Dunk, you're good." keeps its comma
        assert_eq!(colon_case(&["Dunk, you're good."], 1, true, d), "Dunk, you're good.");
    }
}

/// F214: the places are the ones measured on players' videos, 2026-12-23 (parts of the picture; the reader's boxes).
#[cfg(test)]
mod named_rows_tests {
    use super::*;

    /// Pieces of text at (x0, x1, y): their words side by side over the piece's width, in the area's crop of a 1920x1080 picture.
    fn at(area: (f64, f64), pieces: &[(f64, f64, f64, &str)]) -> Vec<Word> {
        let mut out = Vec::new();
        for (n, &(x0, x1, y, text)) in pieces.iter().enumerate() {
            let per = (x1 - x0) * 1920.0 / text.chars().count() as f64;
            let mut c = 0;
            for w in text.split(' ') {
                let len = w.chars().count();
                let (x, wd) = ((x0 - area.0) * 1920.0 + c as f64 * per, len as f64 * per);
                if !w.is_empty() {
                    out.push(Word { text: w.into(), rect: (x as u32, ((y - area.1) * 1080.0) as u32, wd as u32, 24), line: n as u32 });
                }
                c += len + 1;
            }
        }
        out
    }
    const MW4: (f64, f64) = (0.24, 0.765);
    fn mw4(pieces: &[(f64, f64, f64, &str)]) -> (String, Vec<String>) {
        let w = named_rows(&at(MW4, pieces), MW4.0 * 1920.0, 1920.0);
        (clean(&w), named_parts(&w).into_iter().map(|p| p.0).collect())
    }

    #[test]
    fn f214_modern_warfare_4s_rows() {
        // in play: the name's column, no colon; each row its own line
        let (t, p) = mw4(&[(0.351, 0.383, 0.799, "Valeria"), (0.392, 0.529, 0.798, "Luca, we're on foot. Keep driving."), (0.351, 0.383, 0.839, "Valeria"), (0.393, 0.485, 0.839, "We'll find a way to you.")]);
        assert_eq!(t, "Valeria: Luca, we're on foot. Keep driving. Valeria: We'll find a way to you.");
        assert_eq!(p, ["Valeria: Luca, we're on foot. Keep driving.", "Valeria: We'll find a way to you."]);
        // three people, one row with its name and words read as one piece
        let (_, p) = mw4(&[(0.359, 0.383, 0.800, "Jae"), (0.391, 0.501, 0.800, "Dunn... Dunn, grab his tags."), (0.359, 0.383, 0.838, "Dunn"), (0.393, 0.640, 0.839, "What are you talking about? We gotta get him outta here, man!"), (0.364, 0.506, 0.878, "Cho  Huh? No! We can't leave him.")]);
        assert_eq!(p, ["Jae: Dunn... Dunn, grab his tags.", "Dunn: What are you talking about? We gotta get him outta here, man!", "Cho: Huh? No! We can't leave him."]);
        // the first ends with no full stop, the second is another's; the gun's counter beside them
        let (_, p) = mw4(&[(0.358, 0.383, 0.799, "DUNN"), (0.393, 0.709, 0.800, "Well I'm just gonna get myself a drink so I can wash this 'hwe' down... (chuckles)"), (0.361, 0.383, 0.838, "Park"), (0.393, 0.531, 0.840, "(chuckles) [You're a fucking idiot.]"), (0.752, 0.760, 0.838, "16")]);
        assert_eq!(p, ["Dunn: Well I'm just gonna get myself a drink so I can wash this 'hwe' down... (chuckles)", "Park: (chuckles) [You're a fucking idiot.]"]);
        for (name, words, want) in [("LT. WEST", "A-firm. Echo platoon is pinned down.", "Lt. West: A-firm. Echo platoon is pinned down."), ("SK Marine", "Delta's in contact!", "SK Marine: Delta's in contact!"), ("Marine 2", "Move up!", "Marine: Move up!")] {
            assert_eq!(mw4(&[(0.383 - 0.005 * name.len() as f64, 0.383, 0.80, name), (0.392, 0.392 + 0.0045 * words.len() as f64, 0.80, words)]).0, want);
        }
        // a row too long goes on under itself
        assert_eq!(mw4(&[(0.359, 0.384, 0.808, "Price"), (0.392, 0.741, 0.808, "Do you even remember which side"), (0.392, 0.45, 0.847, "you're on?!")]).0, "Price: Do you even remember which side you're on?!");
        // films: the colon is there, the line in the middle
        assert_eq!(mw4(&[(0.405, 0.593, 0.844, "Park: [He called me 'sir'. We're the same rank.]")]).0, "Park: [He called me 'sir'. We're the same rank.]");
        assert_eq!(mw4(&[(0.359, 0.640, 0.782, "News Reporter: the son of the recently deceased leader, Ri Seung-Ho.")]).0, "News Reporter: the son of the recently deceased leader, Ri Seung-Ho.");
        // no line at all: the counter, a button's words at the side
        assert_eq!(mw4(&[(0.70, 0.76, 0.85, "TOGGLE ZOOM"), (0.25, 0.33, 0.88, "Take Cover")]).0, "");
    }

    /// Words drawn as strokes, each in its colour, on a scene of one colour: what U6's games show.
    fn drawn(scene: [u8; 3], rows: &[&[(&str, [u8; 3])]]) -> (Crop, Vec<Word>) {
        let (w, h) = (900u32, 40 * rows.len() as u32 + 10);
        let mut rgba: Vec<u8> = (0..w * h).flat_map(|_| [scene[0], scene[1], scene[2], 255]).collect();
        let mut words = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            let (mut x, y) = (40u32, 10 + 40 * r as u32);
            for &(text, c) in row.iter() {
                let wd = 10 * text.chars().count() as u32;
                for (dx, dy) in (0..wd).flat_map(|dx| (0..20u32).map(move |dy| (dx, dy))).filter(|(dx, _)| dx % 10 < 3) {
                    let at = (((y + dy) * w + x + dx) * 4) as usize;
                    rgba[at..at + 3].copy_from_slice(&c);
                }
                words.push(Word { text: text.into(), rect: (x, y, wd, 20), line: r as u32 });
                x += wd + 10;
            }
        }
        (Crop { w, h, rgba }, words)
    }
    const WHITE: [u8; 3] = [240, 241, 238];
    const CREAM: [u8; 3] = [230, 215, 195];
    const ORANGE: [u8; 3] = [200, 110, 62];
    const BLUE: [u8; 3] = [92, 146, 205];

    #[test]
    fn u6_crimson_deserts_names_by_their_colour() {
        let read = |scene, rows: &[&[(&str, [u8; 3])]]| {
            let (c, mut w) = drawn(scene, rows);
            let got = tinted_names("crimson", Some(&c), &mut w);
            (got, clean(&w), named_parts(&w).into_iter().map(|p| p.0).collect::<Vec<_>>())
        };
        let dark = [20, 18, 22];
        let one = |row: &[(&str, [u8; 3])]| read(dark, &[row]).1;
        assert_eq!(one(&[("Barden", CREAM), ("Middler", CREAM), ("The", WHITE), ("Marquis", WHITE), ("insisted.", WHITE)]), "Barden Middler: The Marquis insisted.");
        assert_eq!(one(&[("Kliff", ORANGE), ("but", WHITE), ("our", WHITE), ("fight", WHITE), ("is", WHITE), ("not", WHITE), ("over.", WHITE)]), "Kliff: but our fight is not over.");
        // a name longer than the app knows, and one not told yet
        assert_eq!(one(&[("Tristan,", CREAM), ("the", CREAM), ("Flame", CREAM), ("Knight", CREAM), ("You've", WHITE), ("got", WHITE), ("guts!", WHITE)]), "Tristan: You've got guts!");
        assert_eq!(one(&[("???", CREAM), ("What're", WHITE), ("you", WHITE), ("gawking", WHITE), ("at?", WHITE)]), "What're you gawking at?");
        // two people, a row each
        let (got, _, parts) = read(dark, &[&[("Williem", CREAM), ("Middler", CREAM), ("People...", WHITE), ("soldiers...", WHITE)], &[("Kliff", ORANGE), ("I'll", WHITE), ("handle", WHITE), ("it.", WHITE)]]);
        assert_eq!((got, parts), (true, vec!["Williem Middler: People... soldiers...".to_string(), "Kliff: I'll handle it.".into()]));
        // hardly lit yet, and pale: the same name; one only greyer than its line
        let dim = |c: [u8; 3]| c.map(|v| (v as f64 * 0.45) as u8);
        assert_eq!(one(&[("Yann", dim(CREAM)), ("There", dim(WHITE)), ("you", dim(WHITE)), ("are!", dim(WHITE))]), "Yann: There you are!");
        assert_eq!(one(&[("Jian", [236, 232, 222]), ("You'll", WHITE), ("struggle.", WHITE)]), "Jian: You'll struggle.");
        assert_eq!(one(&[("Noble", [168, 168, 166]), ("Punter", [168, 168, 166]), ("Who", WHITE), ("will", WHITE), ("be?", WHITE)]), "Noble Punter: Who will be?");
        // no name: a row going on, a line all in one colour, a coloured word inside
        for row in [
            &[("Marius", WHITE), ("is", WHITE), ("gone.", WHITE)][..],
            &[("Everything", CREAM), ("is", CREAM), ("gold.", CREAM)][..],
            &[("The", WHITE), ("Demenissian", CREAM), ("nobles.", WHITE)][..],
        ] {
            let (got, text, _) = read(dark, &[row]);
            assert_eq!((got, text), (false, row.iter().map(|w| w.0).collect::<Vec<_>>().join(" ")));
        }
        // no picture: nothing is guessed
        let (_, mut w) = drawn(dark, &[&[("Kliff", ORANGE), ("Hmm.", WHITE)]]);
        assert!(!tinted_names("crimson", None, &mut w));
    }

    #[test]
    fn u6_kingdom_comes_name_over_the_line() {
        let read = |rows: &[&[(&str, [u8; 3])]]| {
            let (c, mut w) = drawn([0, 0, 0], rows);
            tinted_names("kcd2", Some(&c), &mut w);
            (clean(&w), named_parts(&w).len())
        };
        let line: &[(&str, [u8; 3])] = &[("It's", WHITE), ("pure", WHITE), ("skill!", WHITE)];
        for (row, name) in [
            (&[("Henry:", BLUE)][..], "Henry:"),
            (&[("Henry", BLUE)][..], "Henry:"),
            (&[("Innkeeper", CREAM), ("Betty:", CREAM)][..], "Innkeeper Betty:"),
            (&[("Widow", CREAM), ("Johanka", CREAM), ("of", CREAM), ("Zhernov", CREAM)][..], "Widow Johanka:"),
            (&[("Master", CREAM), ("Nicholas", CREAM), ("of", CREAM), ("Prague:", CREAM)][..], "Master Nicholas:"),
            (&[("Merchant", CREAM), ("Jorg", CREAM), ("Thimel:", CREAM)][..], "Jorg Thimel:"),
        ] {
            assert_eq!(read(&[row, line]), (format!("{name} It's pure skill!"), 0));
        }
        // a line of two rows, a short one of one: nobody's name
        let two: &[(&str, [u8; 3])] = &[("Look", WHITE), ("Here", WHITE)];
        assert_eq!(read(&[two, line]).0, "Look Here It's pure skill!");
        assert_eq!(read(&[&[("Henry!", WHITE)]]).0, "Henry!");
    }

    #[test]
    fn f214_battlefield_6s_buttons_are_no_line() {
        const A: (f64, f64) = (0.26, 0.715);
        let read = |p: &[(f64, f64, f64, &str)]| {
            let w = centered_words(&without_prompts(&at(A, p)), A.0 * 1920.0, 1920.0);
            (clean(&w), named_parts(&w).len())
        };
        let buttons = [(0.408, 0.441, 0.883, "ZOOM"), (0.544, 0.651, 0.883, "SWITCH WEAPON"), (0.399, 0.458, 0.858, "BOOST")];
        assert_eq!(read(&buttons).0, "");
        let mut tank = vec![(0.307, 0.689, 0.732, "Al-Khatib: Vortex 2-1, keep up the pressure. I'll advance to take down"), (0.307, 0.383, 0.763, "that overpass.")];
        tank.extend(buttons);
        assert_eq!(read(&tank), ("Al-Khatib: Vortex 2-1, keep up the pressure. I'll advance to take down that overpass.".into(), 0));
        // two lines, the second starting at the left with the first
        assert_eq!(read(&[(0.306, 0.691, 0.861, "Mills: Every person who has believed they were smarter than I am is no"), (0.306, 0.562, 0.892, "longer alive. And I've never had to pull a trigger.")]).0, "Mills: Every person who has believed they were smarter than I am is no longer alive. And I've never had to pull a trigger.");
        assert_eq!(read(&[(0.44, 0.56, 0.891, "Carter: GO! GO!")]).0, "Carter: GO! GO!");
    }
    /// F285 (#1850, #1851): the hints wider than the area, their rows cut at its edge, are no lines; a line over them still is, and the longest too.
    #[test]
    fn f285_battlefield_6s_hints_cut_at_the_edge_are_no_line() {
        const A: (f64, f64) = (0.26, 0.715);
        let read = |p: &[(f64, f64, f64, &str)]| clean(&centered_words(&without_cut_rows(&without_prompts(&at(A, p)), 1920.0), A.0 * 1920.0, 1920.0));
        let hint = [(0.2605, 0.42, 0.80, "JAD ORDERS: DESTROY your"), (0.26, 0.738, 0.83, "squad order 'Destroy' will command your Engineer squadmate to use a"), (0.262, 0.34, 0.86, "ket launcher.")];
        assert_eq!(read(&hint), "");
        let mut both = vec![(0.40, 0.60, 0.74, "Murphy: Hemlock, move!")];
        both.extend(hint);
        assert_eq!(read(&both), "Murphy: Hemlock, move!");
        assert_eq!(read(&[(0.302, 0.694, 0.861, "Mills: Every person who has believed they were smarter than I am is no")]), "Mills: Every person who has believed they were smarter than I am is no");
    }
    /// F286 (#1852): five lines written from the left over a short last one are one subtitle; what begins elsewhere, or is far above, is not in it.
    #[test]
    fn f286_battlefield_6s_lines_from_the_left_are_all_read() {
        const A: (f64, f64) = (0.26, 0.715);
        let read = |p: &[(f64, f64, f64, &str)]| clean(&stack_in(&centered_words(&without_cut_rows(&without_prompts(&at(A, p)), 1920.0), A.0 * 1920.0, 1920.0), 0.0));
        let all = [(0.305, 0.665, 0.767, "Mills: You think I built Pax alone? It's been building for a generation."), (0.305, 0.68, 0.797, "Thanks to entrenched political powers, the military industrial complex"),
            (0.305, 0.677, 0.827, "and more, their interests came together. I'm a part of it, but still"), (0.305, 0.69, 0.857, "only a part. This country thrives with a common enemy. It's what holds"), (0.305, 0.372, 0.887, "her together.")];
        assert_eq!(read(&all), all.iter().map(|x| x.3).collect::<Vec<_>>().join(" "));
        // F298 (#1939): a line begun under the words of the one above, not under its speaker's name (Cyberpunk 2077)
        let kirk = [(0.215, 0.249, 0.835, "Kirk:"), (0.256, 0.76, 0.835, "This ain't no setup, V. Heard you got a good head. Maybe we help each other make a few"), (0.256, 0.299, 0.862, "eddies.")];
        assert_eq!(clean(&stack_in(&at(A, &kirk), 0.0)), "Kirk: This ain't no setup, V. Heard you got a good head. Maybe we help each other make a few eddies.");
        let three = [(0.215, 0.249, 0.808, "Kirk:"), (0.256, 0.76, 0.808, "This ain't no setup, V. Heard you got a good head. Maybe we help each other make a few"), (0.256, 0.74, 0.835, "eddies, and nobody asks where any of it came from, or who it is that we have to"), (0.256, 0.299, 0.862, "thank.")];
        assert!(clean(&stack_in(&at(A, &three), 0.0)).starts_with("Kirk: This") && clean(&stack_in(&at(A, &three), 0.0)).ends_with("to thank."));
        // a centred word over a short line of its own place: as before
        assert_eq!(clean(&stack_in(&at(A, &[(0.57, 0.70, 0.857, "COLLECTION of the shop"), (0.44, 0.56, 0.887, "Carter: Go now.")]), 0.0)), "Carter: Go now.");
    }
}

/// Gamefa F244 (the owner's film F222, God of War: "the subtitle comes late, or not at all").
#[cfg(test)]
mod f244_scenery_above_the_line {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A reader that says what it is told, one answer for each look (the last again after that).
    struct Script(Arc<Mutex<(usize, Vec<&'static str>)>>);
    impl TextEngine for Script {
        fn read(&self, _: &[u8], w: u32, h: u32) -> Result<Vec<RawWord>> {
            let mut s = self.0.lock().unwrap();
            let t = s.1.get(s.0).copied().unwrap_or("");
            s.0 += 1;
            let (w, h) = (w as f64, h as f64);
            let mut x = w * 0.3;
            Ok(t.split_whitespace()
                .map(|t| {
                    let ww = t.chars().count() as f64 * w * 0.012;
                    x += ww + w * 0.01;
                    RawWord { line: 0, text: t.into(), x: x - ww - w * 0.01, y: h * 0.45, w: ww, h: h * 0.22 }
                })
                .collect())
        }
    }
    fn read(quick: bool, looks: &[&'static str]) -> (String, bool, usize) {
        let said = Arc::new(Mutex::new((0, looks.to_vec())));
        let ocr = Ocr::with_engine(Box::new(Script(said.clone())));
        let (fw, fh) = (640u32, 360u32);
        let base = crate::config::builtin_profile("gowr").unwrap().areas.remove(0);
        let grown = crate::config::stack_grown(&base, true);
        let (_, words, sure) = crate::engine::read_stacked(&ocr, &vec![90u8; (fw * fh * 4) as usize], fw, fh, &base, &grown, quick);
        let n = said.lock().unwrap().0;
        (words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "), sure, n)
    }

    #[test]
    fn a_clean_line_is_sure_whatever_the_wall_above_reads_as() {
        // (F308: a clean line is read once, then one look at the runes above it is enough)
        let (text, sure, looks) = read(true, &["Atreus: You watching?", "1 X 4"]);
        assert_eq!((text.as_str(), sure, looks), ("Atreus: You watching?", true, 2));
    }

    #[test]
    fn an_unclean_reading_still_waits() {
        // no name in front, and the two passes do not agree
        let (_, sure, _) = read(true, &["tix myeleg wold", "Hold to aim", ""]);
        assert!(!sure);
        // GTA VI's own reading as it was: the second pass counts there
        let (_, sure, _) = read(false, &["Atreus: You watching?", "Atreus: Youwatc!", ""]);
        assert!(!sure);
    }

    /// F308 (#2015 #2016 #2022 #2023 #2125: lines of a quarrel left out): every look takes a phone 100 to 400 ms.
    #[test]
    fn a_line_read_cleanly_is_read_once() {
        for line in ["Dina: Behind the red door.", "Close the door behind you.", "It can wait until we are home!"] {
            let (text, sure, looks) = read(true, &[line, "", ""]);
            assert_eq!((text.as_str(), sure, looks), (line, true, 2), "its own look and one above it");
        }
        // no end yet (fading in, or cut by something bright), a small first letter, a word spoilt: the other looks as before
        for line in ["Close the door behind", "lose the door behind you.", "Close the d0orX behind you."] {
            let (_, _, looks) = read(true, &[line, line, line, line, line, line]);
            assert!(looks > 2, "{line}: {looks}");
        }
        // GTA VI as it was
        let (_, _, looks) = read(false, &["Lucia: Close the door behind you.", "Lucia: Close the door behind you.", "", ""]);
        assert!(looks > 2, "{looks}");
    }

    #[test]
    fn a_line_really_above_is_still_read() {
        let (text, _, _) = read(true, &["and then we go home.", "and then we go home.", "Mimir: Wait for the boy", "Mimir: Wait for the boy", "Mimir: Wait for the boy"]);
        assert!(text.contains("home.") && text.contains("Mimir:"), "{text}");
    }
}
