//! A full-screen window drawn by the graphics card (a D3D11 flip swap chain, its colour changing every frame) with a see-through
//! always-on-top window over it, as the app's Persian lies over the game. Read the app's way, the one over it must not be
//! in the picture and the picture must be the live one; copied from the screen, it is in it.
#[path = "../../../src-tauri/src/print_window.rs"]
mod print_window;

use std::time::{Duration, Instant};
use windows::core::{Interface, w};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::{Common::*, *}, Gdi::*};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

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

fn screen_px(x: i32, y: i32) -> [u8; 3] {
    unsafe {
        let dc = GetDC(None);
        let c = GetPixel(dc, x, y).0;
        ReleaseDC(None, dc);
        [c as u8, (c >> 8) as u8, (c >> 16) as u8]
    }
}

fn main() -> windows::core::Result<()> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = |name, brush| {
            let c = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: name, hbrBackground: brush, ..Default::default() };
            RegisterClassW(&c);
        };
        class(w!("game"), HBRUSH::default());
        class(w!("over"), CreateSolidBrush(COLORREF(0x00FFFFFF)));
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let game = CreateWindowExW(WINDOW_EX_STYLE(0), w!("game"), w!("game"), WS_POPUP | WS_VISIBLE, 0, 0, sw, sh, None, None, Some(inst), None)?;
        let (mut sc, mut dev, mut ctx) = (None, None, None);
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC { Width: sw as u32, Height: sh as u32, Format: DXGI_FORMAT_B8G8R8A8_UNORM, ..Default::default() },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            OutputWindow: game,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        D3D11CreateDeviceAndSwapChain(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_FLAG(0), None, D3D11_SDK_VERSION, Some(&desc), Some(&mut sc), Some(&mut dev), None, Some(&mut ctx))?;
        let (sc, dev, ctx): (IDXGISwapChain, ID3D11Device, ID3D11DeviceContext) = (sc.unwrap(), dev.unwrap(), ctx.unwrap());
        let present = |r: f32| -> windows::core::Result<()> {
            let buf: ID3D11Texture2D = sc.GetBuffer(0)?;
            let mut view = None;
            dev.CreateRenderTargetView(&buf.cast::<ID3D11Resource>()?, None, Some(&mut view))?;
            ctx.ClearRenderTargetView(view.as_ref().unwrap(), &[r, 0.2, 0.4, 1.0]);
            sc.Present(1, DXGI_PRESENT(0)).ok()
        };
        let over = CreateWindowExW(WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("over"), w!("over"), WS_POPUP, sw / 4, sh / 2 - 60, sw / 2, 120, None, None, Some(inst), None)?;
        SetLayeredWindowAttributes(over, COLORREF(0), 255, LWA_ALPHA)?;
        let _ = ShowWindow(over, SW_SHOWNOACTIVATE);
        let mut reader = print_window::Reader::new(game.0 as isize);
        let (cx, cy) = (sw / 2, sh / 2);
        let mut seen = Vec::new();
        let (mut spent, mut n) = (Duration::ZERO, 0u32);
        for i in 0..60 {
            let r = (i % 30) as f32 / 30.0;
            for _ in 0..3 {
                present(r)?;
                pump();
            }
            std::thread::sleep(Duration::from_millis(40));
            let t = Instant::now();
            let Some((w, h, px)) = reader.read() else { println!("read {i}: nothing"); continue };
            spent += t.elapsed();
            n += 1;
            let o = (cy as usize * w as usize + cx as usize) * 4;
            let own = [px[o], px[o + 1], px[o + 2]];
            if i % 12 == 0 {
                println!("frame {i}: game red {:.0}, the window's own picture {own:?} ({w}x{h}), the screen there {:?}", r * 255.0, screen_px(cx, cy));
            }
            seen.push(((r * 255.0) as i32 - own[0] as i32, own));
        }
        println!("{n} reads, {:.1} ms each, {sw}x{sh}", spent.as_secs_f64() * 1000.0 / n.max(1) as f64);
        let live = seen.iter().filter(|(d, _)| d.abs() <= 20).count();
        let over_in = seen.iter().filter(|(_, p)| p[1] > 200 && p[2] > 200).count();
        println!("live {live} of {}, with the window over it in the picture: {over_in}", seen.len());
        // what Windows says to hiding the see-through window from screen captures
        println!("hide from captures: {:?}", SetWindowDisplayAffinity(over, WDA_EXCLUDEFROMCAPTURE));
        for _ in 0..10 { present(0.5)?; pump(); std::thread::sleep(Duration::from_millis(30)); }
        println!("the screen there once hidden: {:?}", screen_px(cx, cy));
        if over_in > 0 || live * 10 < seen.len() * 9 || seen.len() < 50 {
            std::process::exit(1);
        }
    }
    Ok(())
}
