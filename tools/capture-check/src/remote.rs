#[path = "../../../src-tauri/src/remote_frame.rs"]
#[allow(dead_code)]
mod remote_frame;

/// How long a 1080p and a 720p picture take to turn into what the window shows.
fn main() {
    for (w, h) in [(1920u32, 1080u32), (1280, 720)] {
        let p = remote_frame::Picture { w, h, mode: 2, colour: 0, nv12: vec![90; (w * h * 3 / 2) as usize] };
        let t = std::time::Instant::now();
        for _ in 0..50 {
            std::hint::black_box(p.rgba(1920, 1080));
        }
        println!("{w}x{h}: {:.1} ms a picture", t.elapsed().as_secs_f64() * 20.0);
    }
}
