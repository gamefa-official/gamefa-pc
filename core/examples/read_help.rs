//! `cargo run --release --features paddle --example read_help -- <frames folder> <models folder> <det> <rec> <dict>`:
//! GTA VI's help box on each frame (helpbox.rs): where it is, its English with its icons as slots, its pitch.

use std::path::PathBuf;

use vi_translator_core::ocr::Ocr;
use vi_translator_core::ocr_paddle::{Engine, Models, Reader};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (frames, dir) = (PathBuf::from(&a[1]), PathBuf::from(&a[2]));
    let file = |i: usize| -> (&'static str, u64, &'static str) {
        let size = std::fs::metadata(dir.join(&a[i])).map(|m| m.len()).unwrap_or(0);
        (Box::leak(a[i].clone().into_boxed_str()), size, "")
    };
    let models: &'static Models = Box::leak(Box::new(Models { name: "local", base_url: "", files: [file(3), file(4), file(5)] }));
    let reader = Reader::new(models, dir.clone(), 4);
    reader.start(|m| eprintln!("{m}"));
    anyhow::ensure!(reader.wait(), "PaddleOCR isn't available");
    let ocr = Ocr::with_engine(Box::new(Engine(reader)));
    let mut names: Vec<_> = std::fs::read_dir(&frames)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "png")).collect();
    names.sort();
    for p in names {
        let img = image::open(&p)?.into_rgba8();
        let (w, h) = img.dimensions();
        let rgba = img.into_raw();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        match vi_translator_core::helpbox::find(&rgba, w, h) {
            None => println!("{name}: no box"),
            Some(z) => match vi_translator_core::helpbox::read(&ocr, &rgba, w, h, z) {
                None => println!("{name}: box looked, nothing read"),
                Some(b) => println!("{name}: rect {:?} pitch {} icons {:?}\n    {}", b.rect, b.pitch, b.icons, b.en),
            },
        }
    }
    Ok(())
}
