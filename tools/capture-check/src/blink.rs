//! Owner 2026-12-17 (F171: "the Persian still blinks"): in the recording everything over the game is missing for one frame,
//! a few times a second, at the rhythm of the app's own reading of the picture. A full-screen window drawn by the graphics
//! card, an always-on-top one over it, and the screen's composed frames looked at (Desktop Duplication, else GetPixel)
//! while the picture is read in each way: on how many of them is the window on top gone?
#[path = "../../../src-tauri/src/print_window.rs"]
#[allow(dead_code)]
mod print_window;

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};
use std::time::{Duration, Instant};
use windows::core::{Interface, w};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::{Common::*, *}, Gdi::*};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

static GAME: AtomicIsize = AtomicIsize::new(0);
static OVER: AtomicIsize = AtomicIsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn proc(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, a, b) }
}
fn pump() {
    unsafe {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
fn device() -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut d, mut c) = (None, None);
    unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)) }
        .or_else(|_| unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)) })?;
    Ok((d.unwrap(), c.unwrap()))
}

/// The game: its own thread, a flip swap chain, 60 pictures a second.
fn game() -> windows::core::Result<()> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("game"), ..Default::default() });
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("game"), w!("game"), WS_POPUP | WS_VISIBLE, 0, 0, sw, sh, None, None, Some(inst), None)?;
        let (dev, ctx) = device()?;
        let f: IDXGIFactory2 = dev.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
        let sc = f.CreateSwapChainForHwnd(&dev, h, &DXGI_SWAP_CHAIN_DESC1 { Width: sw as u32, Height: sh as u32, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2, SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD, ..Default::default() }, None, None)?;
        GAME.store(h.0 as isize, SeqCst);
        let mut i = 0u32;
        while !STOP.load(SeqCst) {
            let buf: ID3D11Texture2D = sc.GetBuffer(0)?;
            let mut v = None;
            dev.CreateRenderTargetView(&buf.cast::<ID3D11Resource>()?, None, Some(&mut v))?;
            ctx.ClearRenderTargetView(v.as_ref().unwrap(), &[(i % 60) as f32 / 120.0, 0.2, 0.3, 1.0]);
            let _ = sc.Present(1, DXGI_PRESENT(0));
            pump();
            std::thread::sleep(Duration::from_millis(12));
            i += 1;
        }
    }
    Ok(())
}

/// The window on top, see-through as the app's are (DirectComposition surfaces: here a layered one, white).
fn over() -> windows::core::Result<()> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("over"), hbrBackground: CreateSolidBrush(COLORREF(0x00FFFFFF)), ..Default::default() });
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("over"), w!("over"), WS_POPUP, sw / 4, sh / 2 - 60, sw / 2, 120, None, None, Some(inst), None)?;
        SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA)?;
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        OVER.store(h.0 as isize, SeqCst);
        while !STOP.load(SeqCst) {
            pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}

/// Frames with the window on top gone, of how many, for `secs`: the screen's composed frames.
fn watch(secs: u64) -> (u32, u32, &'static str) {
    let dup = || -> windows::core::Result<(u32, u32)> {
        unsafe {
            let (dev, ctx) = device()?;
            let out: IDXGIOutput1 = dev.cast::<IDXGIDevice>()?.GetAdapter()?.EnumOutputs(0)?.cast()?;
            let d = out.DuplicateOutput(&dev)?;
            let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32);
            let mut st = None;
            dev.CreateTexture2D(&D3D11_TEXTURE2D_DESC { Width: 1, Height: 1, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_STAGING, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..Default::default() }, None, Some(&mut st))?;
            let st = st.unwrap();
            let (mut gone, mut all) = (0, 0);
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(secs) {
                let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
                if d.AcquireNextFrame(200, &mut info, &mut res).is_err() { continue; }
                if let Some(tex) = res.and_then(|r: IDXGIResource| r.cast::<ID3D11Texture2D>().ok()) {
                    let (x, y) = (sw / 2, sh / 2);
                    ctx.CopySubresourceRegion(&st, 0, 0, 0, 0, &tex, 0, Some(&D3D11_BOX { left: x, top: y, front: 0, right: x + 1, bottom: y + 1, back: 1 }));
                    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                    ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                    let p = *(m.pData as *const [u8; 4]);
                    ctx.Unmap(&st, 0);
                    all += 1;
                    if p[1] < 200 { gone += 1; }
                }
                let _ = d.ReleaseFrame();
            }
            Ok((gone, all))
        }
    };
    if let Ok((g, a)) = dup() {
        if a > 0 { return (g, a, "duplication"); }
    }
    let (mut gone, mut all) = (0, 0);
    let t = Instant::now();
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_CXSCREEN) / 2, GetSystemMetrics(SM_CYSCREEN) / 2);
        while t.elapsed() < Duration::from_secs(secs) {
            let dc = GetDC(None);
            let c = GetPixel(dc, x, y).0;
            ReleaseDC(None, dc);
            all += 1;
            if (c >> 8) & 255 < 200 { gone += 1; }
        }
    }
    (gone, all, "GetPixel")
}

/// The screen's picture copied (as the app does where nothing else works).
fn copy_screen() -> [u8; 4] {
    unsafe {
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let s = GetDC(None);
        let m = CreateCompatibleDC(Some(s));
        let b = CreateCompatibleBitmap(s, w, h);
        let o = SelectObject(m, b.into());
        let _ = BitBlt(m, 0, 0, w, h, Some(s), 0, 0, SRCCOPY);
        let c = GetPixel(m, w / 2, h / 2).0;
        SelectObject(m, o);
        let _ = DeleteObject(b.into());
        let _ = DeleteDC(m);
        ReleaseDC(None, s);
        c.to_le_bytes()
    }
}

fn main() {
    std::thread::spawn(|| println!("game: {:?}", game()));
    while GAME.load(SeqCst) == 0 { std::thread::sleep(Duration::from_millis(20)); }
    std::thread::spawn(|| println!("over: {:?}", over()));
    std::thread::sleep(Duration::from_secs(2));
    let run = |name: &str, each: Box<dyn FnMut() + Send>| {
        let go = std::sync::Arc::new(AtomicBool::new(true));
        let g2 = go.clone();
        let mut each = each;
        let t = std::thread::spawn(move || { let mut n = 0; while g2.load(SeqCst) { each(); n += 1; std::thread::sleep(Duration::from_millis(70)); } n });
        let (gone, all, how) = watch(8);
        go.store(false, SeqCst);
        println!("{name}: the window on top gone on {gone} of {all} frames ({how}); read {} times", t.join().unwrap());
        gone
    };
    run("nothing read", Box::new(|| {}));
    let mut own = print_window::Reader::new(GAME.load(SeqCst));
    run("PrintWindow", Box::new(move || { own.read(); }));
    run("the screen copied", Box::new(|| { copy_screen(); }));
    let over = HWND(OVER.load(SeqCst) as *mut _);
    println!("hidden from captures: {:?}", unsafe { SetWindowDisplayAffinity(over, WDA_EXCLUDEFROMCAPTURE) });
    std::thread::sleep(Duration::from_millis(500));
    println!("the copied screen's middle then: {:?}", copy_screen());
    let _ = unsafe { SetWindowDisplayAffinity(over, WDA_NONE) };
    STOP.store(true, SeqCst);
    std::thread::sleep(Duration::from_millis(300));
}
