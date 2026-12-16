//! With a screen saver set to one minute: does it come up, with src-tauri/src/awake.rs and without?
#[path = "../../../src-tauri/src/awake.rs"]
mod awake;

use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput};
use windows::Win32::UI::WindowsAndMessaging::*;

fn running() -> bool {
    let mut on = 0i32;
    unsafe { SystemParametersInfoW(SPI_GETSCREENSAVERRUNNING, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok() && on != 0
}

fn touch() {
    for d in [25, -25, 25, -25] {
        let i = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: d, dy: d, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } } };
        unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn wait(awake: &mut awake::Awake, on: bool) -> Option<u64> {
    touch();
    std::thread::sleep(Duration::from_secs(2));
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(150) {
        awake.set(on);
        if running() {
            return Some(t.elapsed().as_secs());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    None
}

fn main() {
    unsafe {
        println!("timeout: {:?}", SystemParametersInfoW(SPI_SETSCREENSAVETIMEOUT, 60, None, SPIF_SENDCHANGE));
        println!("active: {:?}", SystemParametersInfoW(SPI_SETSCREENSAVEACTIVE, 1, None, SPIF_SENDCHANGE));
    }
    let mut a = awake::Awake::default();
    let with = wait(&mut a, true);
    println!("with the game on: screen saver after {with:?} s");
    let requests = std::process::Command::new("powercfg").arg("/requests").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    println!("{requests}");
    let without = wait(&mut a, false);
    println!("without: screen saver after {without:?} s");
    if without.is_none() {
        println!("INCONCLUSIVE: it never comes on this machine");
    }
    if with.is_some() {
        std::process::exit(1);
    }
}
