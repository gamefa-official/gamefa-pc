//! The accurate reader for the game's pages and snapshots: PaddleOCR's PP-OCRv6 medium models (text
//! found by its detector, read by its recognizer) on ONNX Runtime, through oar-ocr. Much better than
//! the system's reader on phone screens, signs and menus, but slower, so the subtitles keep the
//! system's reader (every frame) and this one reads a page when it's read (see `Ocr::pages`).
//!
//! The models (~133 MB) aren't in the app: they're downloaded once, in the background, the first time
//! the app starts, into the app's data folder, and checked against their known SHA-256. Until they're
//! ready the pages are read with the system's reader.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context as _, Result, anyhow};
use oar_ocr::prelude::*;
use sha2::{Digest, Sha256};
use vi_translator_core::ocr::{RawWord, TextEngine};

/// The models' files: name, where they come from (oar-ocr's release of the PP-OCRv6 ONNX models),
/// size and SHA-256.
const FILES: [(&str, u64, &str); 3] = [
    ("pp-ocrv6_medium_det.onnx", 62_032_837, "eb13b44b25bb36f89528b68720af8a61d9cf381176107f465db1757b65d086e1"),
    ("pp-ocrv6_medium_rec.onnx", 76_554_979, "9c09abf0957f7968c7586464b7397b84ad2387a0497a351af40e9acc71b673ba"),
    ("ppocrv6_dict.txt", 74_947, "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d"),
];
const BASE_URL: &str = "https://github.com/GreatV/oar-ocr/releases/download/v0.7.0/";

/// The reader, once its models are loaded (None before, or if they couldn't be).
static READER: OnceLock<Mutex<OAROCR>> = OnceLock::new();
/// (Gamefa 0.2.30) Its recognizer alone, for rows whose place is known (the subtitles, see core's steady.rs): made once, in the
/// background, after the reader.
static ROWS: OnceLock<Mutex<oar_ocr::predictors::TextRecognitionPredictor>> = OnceLock::new();
static STARTED: OnceLock<()> = OnceLock::new();
/// Getting it ready failed (see `wait`).
static FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Get the reader ready in the background (once): download what's missing, then load it. `status`
/// gets what it's doing for the activity log.
pub fn start(dir: PathBuf, status: impl Fn(String) + Send + 'static) {
    if STARTED.set(()).is_err() {
        return;
    }
    std::thread::spawn(move || match load(&dir, &status) {
        Ok(r) => {
            let _ = READER.set(Mutex::new(r));
            status("Game pages' reader ready.".into());
            match rows_reader(&dir) {
                Ok(r) => {
                    let _ = ROWS.set(Mutex::new(r));
                }
                Err(e) => status(format!("Subtitle rows' reader unavailable: {e:#}")),
            }
        }
        Err(e) => {
            FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
            status(format!("Game pages' reader unavailable: {e:#}"))
        }
    });
}

/// Wait for the reader started by `start` (tools on the command line): ready or not.
pub fn wait() -> bool {
    while READER.get().is_none() && !FAILED.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    READER.get().is_some()
}

fn load(dir: &Path, status: &dyn Fn(String)) -> Result<OAROCR> {
    std::fs::create_dir_all(dir)?;
    let http = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(600)).build()?;
    for (name, size, sum) in FILES {
        let path = dir.join(name);
        if path.metadata().is_ok_and(|m| m.len() == size) {
            continue;
        }
        status(format!("Downloading the game pages' reader: {name} ..."));
        let bytes = http.get(format!("{BASE_URL}{name}")).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()).with_context(|| format!("downloading {name}"))?;
        let got = format!("{:x}", Sha256::digest(&bytes));
        if got != sum {
            return Err(anyhow!("{name} isn't the expected file (SHA-256 {got})"));
        }
        // (written under another name first: a download cut short is never taken for the model)
        let part = dir.join(format!("{name}.part"));
        std::fs::write(&part, &bytes)?;
        std::fs::rename(&part, &path)?;
    }
    // (one ONNX Runtime environment per process: the offline translator's, shared — PaddleOCR making its own made
    // the translator's fail, "only one environment is allowed per process", and messages stayed in English)
    let env = vi_translator_core::translate::ort_env()?;
    let _ = oar_ocr::core::inference::set_ort_environment(env.clone());
    let config = oar_ocr::domain::tasks::TextDetectionConfig { score_threshold: 0.2, box_threshold: 0.45, unclip_ratio: 1.4, max_candidates: 3000, ..Default::default() };
    // (4 CPU threads, not every core: a pool of 23 threads per model, and a page is read in a few hundred ms anyway;
    // no memory planned per picture size: the sizes keep changing)
    let session = oar_ocr::core::config::OrtSessionConfig::new().with_intra_threads(gamefa_threads()).with_inter_threads(1).with_memory_pattern(false);
    OAROCRBuilder::new(dir.join(FILES[0].0), dir.join(FILES[1].0), dir.join(FILES[2].0))
        .text_detection_config(config)
        .ort_session(session)
        .return_word_box(true)
        .build()
        .map_err(|e| anyhow!("{e}"))
}

fn rows_reader(dir: &Path) -> Result<oar_ocr::predictors::TextRecognitionPredictor> {
    let session = oar_ocr::core::config::OrtSessionConfig::new().with_intra_threads(gamefa_threads()).with_inter_threads(1).with_memory_pattern(false);
    let rec = oar_ocr::predictors::TextRecognitionPredictor::builder().dict_path(dir.join(FILES[2].0)).with_ort_config(session).build(dir.join(FILES[1].0)).map_err(|e| anyhow!("{e}"))?;
    // (its first reading is slow: done here, not on a player's first subtitle)
    let _ = rec.predict(vec![image::RgbImage::new(320, 48)]);
    Ok(rec)
}

/// (Gamefa, owner 2026-12-16: "it stutters": the game's stream is decoded and drawn beside it: a quarter of the threads, 4 at most)
fn gamefa_threads() -> usize {
    (std::thread::available_parallelism().map_or(4, |n| n.get()) / 4).clamp(1, 4)
}

/// A margin of the picture's own background round it: text at the very edge of a small crop (a button's
/// "BACK" cut out by itself) isn't found by the detector without some room round it.
const PAD: u32 = 16;

/// The text PaddleOCR finds in the picture (its points in the padded picture: take PAD off).
fn regions(bgra: &[u8], w: u32, h: u32) -> Result<Vec<oar_ocr::oarocr::TextRegion>> {
    let reader = READER.get().ok_or_else(|| anyhow!("the game pages' reader isn't ready"))?;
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
    // (0.2.28: the reading gives way to the game's picture, whichever thread it's on)
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let res = reader.lock().unwrap_or_else(|e| e.into_inner()).predict(vec![img]).map_err(|e| anyhow!("{e}"))?;
    Ok(res.into_iter().next().map(|r| r.text_regions).unwrap_or_default())
}

/// The reader as a text engine (for `Ocr::with_pages`): ready once the models are loaded.
pub struct Engine;

impl TextEngine for Engine {
    fn ready(&self) -> bool {
        READER.get().is_some()
    }
    fn max_dim(&self) -> u32 {
        4096
    }
    // (0.2.28, F170: the phone's chat is read on a thread of its own)
    fn apart(&self) -> Option<Box<dyn TextEngine + Send>> {
        Some(Box::new(Engine))
    }
    /// Each row read by the recognizer alone, in one batch: its words one after another along it, each as wide as its share of
    /// the row's letters.
    fn read_rows(&self, bgra: &[u8], w: u32, h: u32, rows: &[(u32, u32, u32, u32)]) -> Option<Result<Vec<RawWord>>> {
        let rec = ROWS.get()?;
        let imgs: Vec<image::RgbImage> = rows
            .iter()
            .map(|&(x0, y0, rw, rh)| {
                image::RgbImage::from_fn(rw.max(1), rh.max(1), |x, y| {
                    let i = (((y0 + y).min(h - 1) * w + (x0 + x).min(w - 1)) * 4) as usize;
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
                at = start + word.len();
                out.push(RawWord {
                    line: n as u32,
                    text: word.to_string(),
                    x: x0 as f64 + rw as f64 * text[..start].chars().count() as f64 / total,
                    y: y0 as f64,
                    w: rw as f64 * word.chars().count() as f64 / total,
                    h: rh as f64,
                });
            }
        }
        Some(Ok(out))
    }
    /// Its own lines, as they lie: each piece of text it found, by its box's four corners (a phone held
    /// tilted: lines rebuilt from words' boxes ran into each other).
    fn read_lines(&self, bgra: &[u8], w: u32, h: u32) -> Result<Vec<vi_translator_core::ocr::TextLine>> {
        let mut out = Vec::new();
        for reg in regions(bgra, w, h)? {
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
            out.push(vi_translator_core::ocr::TextLine { t: text.to_string(), l: mid(l0, l1), r: mid(r0, r1), h: (tall(l0, l1) + tall(r0, r1)) / 2.0 });
        }
        Ok(out)
    }
    fn read(&self, bgra: &[u8], w: u32, h: u32) -> Result<Vec<RawWord>> {
        let t0 = std::time::Instant::now();
        let regions = regions(bgra, w, h)?;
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
            let mut words = Vec::new();
            let mut i = 0;
            for word in text.split(' ') {
                let n = word.chars().count();
                if n > 0 {
                    let (x, y, ww, wh) = match &char_boxes {
                        Some(cb) => {
                            let (a, b) = (cb[i], cb[i + n - 1]);
                            (a.0, a.1.min(b.1), b.0 + b.2 - a.0, (a.1 + a.3).max(b.1 + b.3) - a.1.min(b.1))
                        }
                        None => (lx + lw * i as f64 / chars.len() as f64, ly, lw * n as f64 / chars.len() as f64, lh),
                    };
                    words.push((word.to_string(), x, y, ww, wh));
                }
                i += n + 1;
            }
            pieces.push(((lx, ly, lw, lh), words));
        }
        // Lines as the system's readers give them: pieces side by side on one row (a page's tabs, a
        // label and its value) are one line, left to right, the lines top to bottom.
        pieces.sort_by(|a, b| (a.0.1 + a.0.3 / 2.0).total_cmp(&(b.0.1 + b.0.3 / 2.0)));
        let mut rows: Vec<(f64, f64, Vec<usize>)> = Vec::new(); // (top, bottom, pieces)
        for (k, p) in pieces.iter().enumerate() {
            let (top, bottom) = (p.0.1, p.0.1 + p.0.3);
            let mid = (top + bottom) / 2.0;
            match rows.iter_mut().find(|r| mid > r.0 && mid < r.1) {
                Some(r) => {
                    r.2.push(k);
                }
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
            if std::env::var_os("VI_TRANSLATOR_PADDLE_WORDS").is_some() {
                for r in &out {
                    eprintln!("    line {} {:?} x {:.0} y {:.0} w {:.0} h {:.0}", r.line, r.text, r.x, r.y, r.w, r.h);
                }
            }
        }
        Ok(out)
    }
}
