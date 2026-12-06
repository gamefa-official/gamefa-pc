//! Intel Macs: ONNX Runtime has no build for them (ort-sys), so there is no PaddleOCR there. This stands in
//! for ocr_paddle.rs: never ready, so the game's pages, subtitles and boxes are read with Apple's reader,
//! as before PaddleOCR.

use std::path::PathBuf;

use anyhow::{Result, bail};
use vi_translator_core::ocr::{RawWord, TextEngine};

/// Nothing to get ready: says so for the activity log.
pub fn start(_dir: PathBuf, status: impl Fn(String) + Send + 'static) {
    status("Game pages' reader: not on Intel Macs (the system's reader reads them).".into());
}

/// Never ready.
pub fn wait() -> bool {
    false
}

/// A text engine that is never ready (`Ocr::with_pages_where_asked` then uses the system's reader).
pub struct Engine;

impl TextEngine for Engine {
    fn ready(&self) -> bool {
        false
    }
    fn read(&self, _bgra: &[u8], _w: u32, _h: u32) -> Result<Vec<RawWord>> {
        bail!("no PaddleOCR on Intel Macs")
    }
}
