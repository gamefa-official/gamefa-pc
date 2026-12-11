//! `cargo run --release --features paddle --example show_help -- <frames folder> <models folder> <det> <rec> <dict> <reviewed.jsonl> [pick]`:
//! GTA VI's help box on each frame, as the app draws it: one JSON line per frame with a box — the frame's name,
//! the English read and the "help" overlay the engine sends ({rect, ar, fg, pitch, icons}), its Arabic from the
//! reviewed translations (null when they don't have the line). With `pick`, only whether each frame has a box.

use std::path::PathBuf;

use vi_translator_core::memory::{self, Entry, Memory};
use vi_translator_core::ocr::Ocr;
use vi_translator_core::ocr_paddle::{Engine, Models, Reader};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (frames, dir) = (PathBuf::from(&a[1]), PathBuf::from(&a[2]));
    let pick = a.get(7).is_some_and(|s| s == "pick");
    let mut names: Vec<_> = std::fs::read_dir(&frames)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "png" || e == "jpg"))
        .collect();
    names.sort();
    if pick {
        for p in names {
            let img = image::open(&p)?.into_rgba8();
            let (w, h) = img.dimensions();
            if vi_translator_core::helpbox::find(img.as_raw(), w, h).is_some() {
                println!("{}", p.file_name().unwrap().to_string_lossy());
            }
        }
        return Ok(());
    }
    let file = |i: usize| -> (&'static str, u64, &'static str) {
        let size = std::fs::metadata(dir.join(&a[i])).map(|m| m.len()).unwrap_or(0);
        (Box::leak(a[i].clone().into_boxed_str()), size, "")
    };
    let models: &'static Models = Box::leak(Box::new(Models { name: "local", base_url: "", files: [file(3), file(4), file(5)] }));
    let reader = Reader::new(models, dir.clone(), 4);
    reader.start(|m| eprintln!("{m}"));
    anyhow::ensure!(reader.wait(), "PaddleOCR isn't available");
    let ocr = Ocr::with_engine(Box::new(Engine(reader)));
    // (the reviewed translations, as the downloaded pack is used)
    let empty = std::env::temp_dir().join("vt-show-help-memory");
    std::fs::create_dir_all(&empty)?;
    let mut m = Memory::load(empty, "ar");
    m.use_shared(true);
    let entries: Vec<Entry> = std::fs::read_to_string(&a[6])?
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| Some(Entry { en: memory::key_of(v["en"].as_str()?), ar: v["ar"].as_str()?.to_string(), source: "reviewed".into(), ..Default::default() }))
        .filter(|e| !e.en.is_empty())
        .collect();
    m.set_shared("ar", entries);
    for p in names {
        let img = image::open(&p)?.into_rgba8();
        let (w, h) = img.dimensions();
        let rgba = img.into_raw();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let Some(z) = vi_translator_core::helpbox::find(&rgba, w, h) else { continue };
        let Some(hb) = vi_translator_core::helpbox::read(&ocr, &rgba, w, h, z) else {
            println!("{}", serde_json::json!({ "file": name, "en": null }));
            continue;
        };
        // (as engine.rs; what the memory doesn't have is listed in "ask", for the translator)
        let mut ask: Vec<String> = Vec::new();
        let ar = vi_translator_core::helpbox::translate(&hb, |en, n| {
            let got = m.get(en, &memory::slots(n), &[]).map(|(segs, _)| memory::slot_text(&segs));
            if got.is_none() && n == 0 {
                ask.push(en.to_string());
            }
            got
        });
        let icons: Vec<String> = hb
            .icons
            .iter()
            .filter_map(|e| vi_translator_core::phone::part_png(&rgba, w, h, *e, (0, 0, e.2, e.3), 40))
            .map(|png| {
                use base64::Engine as _;
                format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
            })
            .collect();
        let (fw, fh) = (w as f64, h as f64);
        println!(
            "{}",
            serde_json::json!({
                "file": name,
                "en": hb.en,
                "ask": ask,
                "help": {
                    "rect": [hb.rect.0 as f64 / fw, hb.rect.1 as f64 / fh, hb.rect.2 as f64 / fw, hb.rect.3 as f64 / fh],
                    "ar": ar,
                    "fg": format!("#{:02x}{:02x}{:02x}", hb.fg[0], hb.fg[1], hb.fg[2]),
                    "pitch": hb.pitch as f64 / fh,
                    "icons": icons,
                }
            })
        );
    }
    Ok(())
}
