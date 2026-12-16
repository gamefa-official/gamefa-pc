//! An accurate reader for the game's pages (feature `paddle`): PaddleOCR's models (text found by its
//! detector, read by its recognizer) on ONNX Runtime, through oar-ocr. Much better than the platform's
//! reader on GTA VI's menus, map, settings and buttons, but slower, so the subtitles keep the platform's
//! reader (every frame) and this one reads a page when one is read (`Ocr::with_pages`).
//!
//! The models aren't in the app: they're downloaded once, in the background, the first time they're
//! wanted, into the app's data folder, and checked against their known SHA-256. Until they're ready
//! (or while the player has it off) the pages are read with the platform's reader.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context as _, Result, anyhow};
use oar_ocr::prelude::*;
use sha2::{Digest, Sha256};

use crate::ocr::{RawWord, TextEngine, TextLine};

/// A set of models: its folder's name, where its files come from, and each file's name, size and SHA-256
/// (detector, recognizer, the recognizer's characters).
pub struct Models {
    pub name: &'static str,
    pub base_url: &'static str,
    pub files: [(&'static str, u64, &'static str); 3],
}

/// The phones': PP-OCRv6 small, about 31 MB (on GTA VI's pages it reads as the desktop's PP-OCRv6 medium
/// does, at under half its time; PP-OCRv5 mobile, 13 MB, left stray boxes and split "JASON & LUCIA").
pub const PHONE: Models = Models {
    name: "pp-ocrv6-small",
    base_url: "https://github.com/GreatV/oar-ocr/releases/download/v0.7.0/",
    files: [
        ("pp-ocrv6_small_det.onnx", 9_880_512, "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e"),
        ("pp-ocrv6_small_rec.onnx", 21_159_378, "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634"),
        ("ppocrv6_dict.txt", 74_947, "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d"),
    ],
};

/// The reader, once its models are loaded; whether getting it ready failed; whether it's wanted.
pub struct Reader {
    ocr: OnceLock<Mutex<OAROCR>>,
    /// its recognizer alone, for lines whose places are known (`read_rows`): made the first time it's wanted
    rec: OnceLock<Option<Mutex<oar_ocr::predictors::TextRecognitionPredictor>>>,
    started: AtomicBool,
    failed: AtomicBool,
    on: AtomicBool,
    models: &'static Models,
    dir: PathBuf,
    threads: usize,
    /// itself (its loading thread keeps it)
    me: std::sync::Weak<Reader>,
}

impl Reader {
    /// A reader of `models`, kept in `dir`, running on `threads` CPU threads (a phone: few, so the
    /// stream's decoding and drawing keep theirs). Nothing is downloaded or loaded until `start`.
    pub fn new(models: &'static Models, dir: PathBuf, threads: usize) -> Arc<Reader> {
        Arc::new_cyclic(|me| Reader { ocr: OnceLock::new(), rec: OnceLock::new(), started: AtomicBool::new(false), failed: AtomicBool::new(false), on: AtomicBool::new(true), models, dir, threads, me: me.clone() })
    }

    /// Wanted or not (the player's switch): off, the pages are read with the platform's reader.
    pub fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
    }

    /// Get it ready in the background (once): download what's missing, then load it. `status` gets
    /// what it's doing for the activity log.
    pub fn start(self: &Arc<Self>, status: impl Fn(String) + Send + 'static) {
        self.start_with(Box::new(status));
    }

    fn start_with(&self, status: Box<dyn Fn(String) + Send>) {
        if self.started.swap(true, Ordering::Relaxed) {
            return;
        }
        let me = self.me.upgrade().expect("a reader made by Reader::new");
        let _ = std::thread::Builder::new().name("vit-paddle-load".into()).spawn(move || match me.load(&status) {
            Ok(r) => {
                let _ = me.ocr.set(Mutex::new(r));
                status("Game pages' reader ready.".into());
            }
            Err(e) => {
                me.failed.store(true, Ordering::Relaxed);
                status(format!("Game pages' reader unavailable: {e:#}"))
            }
        });
    }

    /// Wait for the reader `start` began (tools): ready or not.
    pub fn wait(&self) -> bool {
        while self.ocr.get().is_none() && !self.failed.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        self.ocr.get().is_some()
    }

    fn load(&self, status: &dyn Fn(String)) -> Result<OAROCR> {
        let dir = &self.dir;
        std::fs::create_dir_all(dir)?;
        let http = crate::net::http_client().timeout(std::time::Duration::from_secs(600)).build()?;
        for (name, size, sum) in self.models.files {
            let path = dir.join(name);
            if path.metadata().is_ok_and(|m| m.len() == size) {
                continue;
            }
            status(format!("Downloading the game pages' reader: {name} ..."));
            let bytes = http
                .get(format!("{}{name}", self.models.base_url))
                .send()
                .and_then(|r| r.error_for_status())
                .and_then(|r| r.bytes())
                .with_context(|| format!("downloading {name}"))?;
            let got = format!("{:x}", Sha256::digest(&bytes));
            if got != sum {
                return Err(anyhow!("{name} isn't the expected file (SHA-256 {got})"));
            }
            // (written under another name first: a download cut short is never taken for the model)
            let part = dir.join(format!("{name}.part"));
            std::fs::write(&part, &bytes)?;
            std::fs::rename(&part, &path)?;
        }
        // (one ONNX Runtime environment per process: the offline translator's, shared)
        let env = crate::translate::ort_env()?;
        let _ = oar_ocr::core::inference::set_ort_environment(env.clone());
        let config = oar_ocr::domain::tasks::TextDetectionConfig { score_threshold: 0.2, box_threshold: 0.45, unclip_ratio: 1.4, max_candidates: 3000, ..Default::default() };
        let session = session_config(self.threads);
        let [det, rec, dict] = self.models.files.map(|f| dir.join(f.0));
        OAROCRBuilder::new(det, rec, dict).text_detection_config(config).ort_session(session).return_word_box(true).build().map_err(|e| anyhow!("{e}"))
    }

    /// Its recognizer alone, made once (from the same model files), when the reader is ready.
    fn recognizer(&self) -> Option<&Mutex<oar_ocr::predictors::TextRecognitionPredictor>> {
        self.ocr.get()?;
        self.rec
            .get_or_init(|| {
                let [_, rec, dict] = self.models.files.map(|f| self.dir.join(f.0));
                let session = session_config(self.threads);
                oar_ocr::predictors::TextRecognitionPredictor::builder().dict_path(dict).with_ort_config(session).build(rec).ok().map(Mutex::new)
            })
            .as_ref()
    }

    /// The text PaddleOCR finds in the picture (its points in the padded picture: take PAD off).
    fn regions(&self, bgra: &[u8], w: u32, h: u32) -> Result<Vec<oar_ocr::oarocr::TextRegion>> {
        let reader = self.ocr.get().ok_or_else(|| anyhow!("the game pages' reader isn't ready"))?;
        let bg = [bgra[2], bgra[1], bgra[0]];
        let (pw, ph) = (w + 2 * PAD, h + 2 * PAD);
        let mut rgb = Vec::with_capacity((pw * ph * 3) as usize);
        for y in 0..ph {
            for x in 0..pw {
                let p = if x >= PAD && y >= PAD && x < PAD + w && y < PAD + h {
                    let i = (((y - PAD) * w + (x - PAD)) * 4) as usize;
                    [bgra[i + 2], bgra[i + 1], bgra[i]]
                } else {
                    bg
                };
                rgb.extend_from_slice(&p);
            }
        }
        let img = image::RgbImage::from_raw(pw, ph, rgb).ok_or_else(|| anyhow!("bad picture size"))?;
        let res = reader.lock().unwrap_or_else(|e| e.into_inner()).predict(vec![img]).map_err(|e| anyhow!("{e}"))?;
        Ok(res.into_iter().next().map(|r| r.text_regions).unwrap_or_default())
    }
}

/// PaddleOCR's ONNX Runtime sessions. On Apple's systems, on the CPU alone: left to choose, ONNX Runtime put them on
/// CoreML, which made a plan of its own for each new size of picture (each subtitle row its own width) and kept
/// them all — the iPhone app ran out of memory and was closed after five to ten minutes of subtitles (TestFlight
/// builds 126 to 129). Elsewhere as before (Android: NNAPI, from the environment).
fn session_config(threads: usize) -> oar_ocr::core::config::OrtSessionConfig {
    let c = oar_ocr::core::config::OrtSessionConfig::new().with_intra_threads(threads).with_inter_threads(1);
    #[cfg(target_vendor = "apple")]
    let c = c
        .with_execution_providers(vec![oar_ocr::core::config::OrtExecutionProvider::CPU])
        // (no memory planned per picture size either: the sizes keep changing)
        .with_memory_pattern(false);
    c
}

impl crate::ocr::PagesSwitch for Reader {
    fn set(&self, on: bool, status: Box<dyn Fn(String) + Send>) {
        self.set_on(on);
        if on {
            self.start_with(status);
        }
    }
}

/// The folder a set of models is kept in, under the app's data folder.
pub fn models_dir(data_dir: &Path, models: &Models) -> PathBuf {
    data_dir.join("ocr-models").join(models.name)
}

/// A margin of the picture's own background round it: text at the very edge of a small crop (a button's
/// "BACK" cut out by itself) isn't found by the detector without some room round it.
const PAD: u32 = 16;

/// The reader as a text engine (for `Ocr::with_pages`): ready once the models are loaded, and while
/// it's on.
pub struct Engine(pub Arc<Reader>);

impl TextEngine for Engine {
    /// Each row read by the recognizer alone, in one batch: its words one after another along it, each as wide as
    /// its share of the row's letters.
    fn read_rows(&self, bgra: &[u8], w: u32, h: u32, rows: &[(u32, u32, u32, u32)]) -> Option<Result<Vec<RawWord>>> {
        if !self.ready() {
            return None;
        }
        let rec = self.0.recognizer()?;
        let imgs: Vec<image::RgbImage> = rows
            .iter()
            .map(|&(x0, y0, rw, rh)| {
                image::RgbImage::from_fn(rw.max(1), rh.max(1), |x, y| {
                    let (fx, fy) = ((x0 + x).min(w - 1), (y0 + y).min(h - 1));
                    let i = ((fy * w + fx) * 4) as usize;
                    image::Rgb([bgra[i + 2], bgra[i + 1], bgra[i]])
                })
            })
            .collect();
        if imgs.is_empty() {
            return Some(Ok(Vec::new()));
        }
        let got = match rec.lock().unwrap_or_else(|e| e.into_inner()).predict(imgs) {
            Ok(g) => g,
            Err(e) => return Some(Err(anyhow!("{e}"))),
        };
        let mut out = Vec::new();
        for (n, (&(x0, y0, rw, rh), (text, score))) in rows.iter().zip(got.texts.iter().zip(&got.scores)).enumerate() {
            let text = text.trim();
            if text.is_empty() || *score < 0.5 {
                continue;
            }
            let total = text.chars().count().max(1) as f64;
            let mut at = 0usize;
            for word in text.split_whitespace() {
                let start = text[at..].find(word).map(|i| at + i).unwrap_or(at);
                let c0 = text[..start].chars().count() as f64;
                let cn = word.chars().count() as f64;
                at = start + word.len();
                out.push(RawWord {
                    line: n as u32,
                    text: word.to_string(),
                    x: x0 as f64 + rw as f64 * c0 / total,
                    y: y0 as f64,
                    w: rw as f64 * cn / total,
                    h: rh as f64,
                });
            }
        }
        Some(Ok(out))
    }
    fn ready(&self) -> bool {
        self.0.on.load(Ordering::Relaxed) && self.0.ocr.get().is_some()
    }
    fn max_dim(&self) -> u32 {
        4096
    }
    /// Its own lines, as they lie: each piece of text it found, by its box's four corners (a phone held
    /// tilted: lines rebuilt from words' boxes ran into each other).
    fn read_lines(&self, bgra: &[u8], w: u32, h: u32) -> Result<Vec<TextLine>> {
        let mut out = Vec::new();
        for reg in self.0.regions(bgra, w, h)? {
            let Some(text) = reg.text.as_deref().filter(|t| !t.trim().is_empty()) else { continue };
            let mut pts: Vec<[f64; 2]> = reg.bounding_box.points.iter().map(|p| [p.x as f64 - PAD as f64, p.y as f64 - PAD as f64]).collect();
            if pts.len() < 4 {
                continue;
            }
            // (the left two corners and the right two: the line runs from the middle of one side to the other's)
            pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let (l0, l1, r0, r1) = (pts[0], pts[1], pts[pts.len() - 2], pts[pts.len() - 1]);
            let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            let tall = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
            out.push(TextLine { t: text.to_string(), l: mid(l0, l1), r: mid(r0, r1), h: (tall(l0, l1) + tall(r0, r1)) / 2.0 });
        }
        Ok(out)
    }
    fn read(&self, bgra: &[u8], w: u32, h: u32) -> Result<Vec<RawWord>> {
        let t0 = std::time::Instant::now();
        let regions = self.0.regions(bgra, w, h)?;
        let bx = |pts: &[oar_ocr::processors::Point]| {
            let (x0, x1) = pts.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.x as f64), a.1.max(p.x as f64)));
            let (y0, y1) = pts.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.y as f64), a.1.max(p.y as f64)));
            (x0 - PAD as f64, y0 - PAD as f64, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
        };
        // each piece of text found: its box and its words
        let mut pieces: Vec<((f64, f64, f64, f64), Vec<(String, f64, f64, f64, f64)>)> = Vec::new();
        for reg in regions {
            let Some(text) = reg.text.as_deref().filter(|t| !t.trim().is_empty()) else { continue };
            let (lx, ly, lw, lh) = bx(&reg.bounding_box.points);
            let chars: Vec<char> = text.chars().collect();
            // each character's box (oar-ocr's word boxes are per character), when they match the text;
            // else the piece's box shared out by characters
            let char_boxes: Option<Vec<(f64, f64, f64, f64)>> = reg.word_boxes.as_ref().filter(|b| b.len() == chars.len()).map(|b| b.iter().map(|b| bx(&b.points)).collect());
            // (the characters' boxes touch: where the reader saw nothing — an icon between two words, read with no
            // space, "profile😈and", or after a line's last word — the character before it got a box two or three
            // times as wide. Such a box is cut to a character's width, and its word ends there)
            let mut wide = vec![false; chars.len()];
            let char_boxes = char_boxes.map(|mut cb| {
                let mut ws: Vec<f64> = cb.iter().zip(&chars).filter(|(_, c)| !c.is_whitespace()).map(|(b, _)| b.2).collect();
                ws.sort_by(f64::total_cmp);
                let med = ws.get(ws.len() / 2).copied().unwrap_or(lh * 0.5).max(1.0);
                for (j, b) in cb.iter_mut().enumerate() {
                    if chars[j].is_whitespace() || b.2 <= med * 2.0 || b.2 - med <= lh * 0.5 {
                        continue;
                    }
                    let before = j > 0 && !chars[j - 1].is_whitespace();
                    let after = j + 1 < chars.len() && !chars[j + 1].is_whitespace();
                    match (before, after) {
                        // (a word's first character: the room was before it)
                        (false, true) => {
                            b.0 += b.2 - med * 1.2;
                            b.2 = med * 1.2;
                        }
                        // (one inside a word — an icon read with no space: which side the room is on isn't told; the word
                        // stays whole, the help box's reader cuts it where the icon is)
                        (true, true) => {}
                        // (its last: the room after it)
                        _ => {
                            b.2 = med * 1.2;
                            wide[j] = true;
                        }
                    }
                }
                cb
            });
            let mut words = Vec::new();
            let mut i = 0;
            for word in text.split(' ') {
                let n = word.chars().count();
                if n > 0 {
                    match &char_boxes {
                        Some(cb) => {
                            // (a word with a gap inside it — an icon between two words the reader didn't see, read
                            // with no space, "Crouchand": two words, the gap between them kept for the icon)
                            let wc: Vec<char> = word.chars().collect();
                            let mut start = 0;
                            for j in 1..=n {
                                let gap = j < n && (wide[i + j - 1] || cb[i + j].0 - (cb[i + j - 1].0 + cb[i + j - 1].2) > lh * 0.3);
                                if j == n || gap {
                                    let (a, b) = (cb[i + start], cb[i + j - 1]);
                                    let part: String = wc[start..j].iter().collect();
                                    words.push((part, a.0, a.1.min(b.1), b.0 + b.2 - a.0, (a.1 + a.3).max(b.1 + b.3) - a.1.min(b.1)));
                                    start = j;
                                }
                            }
                        }
                        None => words.push((word.to_string(), lx + lw * i as f64 / chars.len() as f64, ly, lw * n as f64 / chars.len() as f64, lh)),
                    }
                }
                i += n + 1;
            }
            pieces.push(((lx, ly, lw, lh), words));
        }
        // Lines as the platforms' readers give them: pieces side by side on one row (a page's tabs, a
        // label and its value) are one line, left to right, the lines top to bottom.
        pieces.sort_by(|a, b| (a.0.1 + a.0.3 / 2.0).total_cmp(&(b.0.1 + b.0.3 / 2.0)));
        let mut rows: Vec<(f64, f64, Vec<usize>)> = Vec::new(); // (top, bottom, pieces)
        for (k, p) in pieces.iter().enumerate() {
            let (top, bottom) = (p.0.1, p.0.1 + p.0.3);
            let mid = (top + bottom) / 2.0;
            match rows.iter_mut().find(|r| mid > r.0 && mid < r.1) {
                Some(r) => r.2.push(k),
                None => rows.push((top, bottom, vec![k])),
            }
        }
        let mut out = Vec::new();
        for (line, row) in rows.iter_mut().enumerate() {
            row.2.sort_by(|&a, &b| pieces[a].0.0.total_cmp(&pieces[b].0.0));
            for &k in &row.2 {
                for (text, x, y, w, h) in &pieces[k].1 {
                    out.push(RawWord { line: line as u32, text: text.clone(), x: x.max(0.0), y: y.max(0.0), w: *w, h: *h });
                }
            }
        }
        if std::env::var_os("VI_TRANSLATOR_TIMING").is_some() {
            eprintln!("[paddle] {w}x{h}: {} words in {} ms", out.len(), t0.elapsed().as_millis());
        }
        Ok(out)
    }
}
