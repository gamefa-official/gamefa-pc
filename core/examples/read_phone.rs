//! `cargo run --release --features paddle --example read_phone -- <picture> <models folder> <det> <rec> <dict>`:
//! what the phone in the hand reads as (Gamefa, F198): found or not, its buttons, its title and pieces.

use std::path::PathBuf;

use vi_translator_core::frame::FrameData;
use vi_translator_core::ocr::{Ocr, Prep};
use vi_translator_core::ocr_paddle::{Engine, Models, Reader};
use vi_translator_core::{phone, phone_read as pr};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[2]);
    let file = |i: usize| -> (&'static str, u64, &'static str) {
        let size = std::fs::metadata(dir.join(&a[i])).map(|m| m.len()).unwrap_or(0);
        (Box::leak(a[i].clone().into_boxed_str()), size, "")
    };
    let models: &'static Models = Box::leak(Box::new(Models { name: "local", base_url: "", files: [file(3), file(4), file(5)] }));
    let reader = Reader::new(models, dir.clone(), 4);
    reader.start(|m| eprintln!("{m}"));
    anyhow::ensure!(reader.wait(), "PaddleOCR isn't available");
    let ocr = Ocr::with_engine(Box::new(Engine(reader.clone()))).with_pages(Box::new(Engine(reader)));
    let img = image::open(&a[1])?.to_rgba8();
    let f = FrameData { w: img.width(), h: img.height(), rgba: img.into_raw(), seq: 1 };
    let scr = phone::find_phone(&f.rgba, f.w, f.h);
    println!("phone: {scr:?}");
    let b = phone::read_buttons(ocr.pages(), &f.rgba, f.w, f.h);
    println!("buttons: {:?} phone_buttons={}", b.iter().map(|x| &x.1).collect::<Vec<_>>(), phone::phone_buttons(&b));
    let Some(scr) = scr else { return Ok(()) };
    let (_, detail) = pr::sig(&f.rgba, f.w, f.h, pr::corners(scr));
    println!("detail {detail:.3} (min {})", pr::DETAIL_MIN);
    let shot = pr::shot(&f, scr).ok_or_else(|| anyhow::anyhow!("no shot"))?;
    let lines = ocr.pages().lines_with(&shot.crop, Prep::Brightest)?;
    for l in &lines {
        println!("  line: {:?}", l.t);
    }
    let (title, items) = pr::page(lines, shot.col, shot.bottom, &|l| shot.tint(l), &|l| shot.ink(l), &|l| shot.white_on_blue(l), &|h, b| shot.art(h, b));
    println!("title: {title:?}");
    for it in items {
        println!("  {} from={:?} en={:?}", it.k, it.from, it.en);
    }
    Ok(())
}
