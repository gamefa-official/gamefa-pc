//! src-tauri/src/gamefa_meter.rs on a real Windows: the numbers make sense, this program's work is seen as its own, and the measuring is cheap.
#[path = "../../../src-tauri/src/gamefa_meter.rs"]
#[allow(dead_code)]
mod gamefa_meter;

fn main() {
    let quiet = gamefa_meter::some(3);
    println!("quiet {quiet:#?}");
    let own = quiet.iter().map(|s| s.cpu_app).fold(0.0, f32::max);
    std::thread::spawn(|| loop {
        std::hint::black_box(0);
    });
    let busy = gamefa_meter::some(3);
    println!("busy {busy:#?}\n{}", gamefa_meter::status());
    let cpus = std::thread::available_parallelism().unwrap().get() as f32;
    let b = busy.last().unwrap();
    assert!(own < 5.0, "measuring costs {own} %");
    assert!(b.cpu_app > 60.0 / cpus && b.cpu_app < 130.0 / cpus, "one thread of {cpus}: {} %", b.cpu_app);
    assert!(b.cpu + 5.0 >= b.cpu_app && b.ram > 500 && b.ram < b.ram_all && b.ram_app > 1);
    println!("OK (graphics: {:?}, its memory {:?})", b.gpu, b.vram);
}
