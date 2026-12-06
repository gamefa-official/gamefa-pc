//! `cargo run --release --features paddle --example read_pages -- <frames folder> <models folder> <det> <rec> <dict> [threads]`:
//! what GTA VI's pages script reads on each frame with PaddleOCR models from a folder (both readers
//! PaddleOCR: the phones' page reader without their own), to choose the phones' models and set their
//! reading beside the desktop's (`--read-pages --paddle`).

use std::path::PathBuf;

use vi_translator_core::ocr::Ocr;
use vi_translator_core::ocr_paddle::{Engine, Models, Reader};
use vi_translator_core::pagescript::{Pages, read_folder};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (frames, dir) = (PathBuf::from(&a[1]), PathBuf::from(&a[2]));
    let file = |i: usize| -> (&'static str, u64, &'static str) {
        let size = std::fs::metadata(dir.join(&a[i])).map(|m| m.len()).unwrap_or(0);
        (Box::leak(a[i].clone().into_boxed_str()), size, "")
    };
    let models: &'static Models = Box::leak(Box::new(Models { name: "local", base_url: "", files: [file(3), file(4), file(5)] }));
    let threads = a.get(6).and_then(|t| t.parse().ok()).unwrap_or(4);
    let reader = Reader::new(models, dir.clone(), threads);
    reader.start(|m| eprintln!("{m}"));
    anyhow::ensure!(reader.wait(), "PaddleOCR isn't available");
    vi_translator_core::screens::use_words_for("gta6", "ar");
    let ocr = Ocr::with_engine(Box::new(Engine(reader.clone()))).with_pages(Box::new(Engine(reader)));
    let t = std::time::Instant::now();
    // (`VI_TRANSLATOR_FRESH`: each frame read by a script just loaded, as if it were the first)
    let load = || Pages::for_game("gta6", &std::env::temp_dir());
    print!("{}", read_folder(&load, &frames, &ocr, std::env::var_os("VI_TRANSLATOR_FRESH").is_some())?);
    eprintln!("{} ms", t.elapsed().as_millis());
    Ok(())
}
