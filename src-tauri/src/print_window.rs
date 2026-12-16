//! Gamefa, owner 2026-12-16 (F167, "the subtitles blink, they go and come back"): a window's own picture on Windows 10.
//! gamefa-chiaki's window is not captured with Windows' yellow frame, and Windows 10 has no other way for Windows Graphics
//! Capture; so its place on the SCREEN was copied, the app's own Persian over it and all. The app read its Persian back as
//! more of the game's text, took the translation down, read the English again and put it up, for ever. Windows draws a
//! window alone, with nothing that lies over it, with PrintWindow: that is read here.
//! (No other file of the app is used: tools/capture-check builds it by itself.)

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow};

/// PW_CLIENTONLY | PW_RENDERFULLCONTENT (Windows 8.1 on: what the graphics card drew too)
const FLAGS: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(1 | 2);

pub struct Reader {
    hwnd: isize,
    mem: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    size: (i32, i32),
}

impl Reader {
    pub fn new(hwnd: isize) -> Self {
        Self { hwnd, mem: HDC::default(), bmp: HBITMAP::default(), old: HGDIOBJ::default(), bits: std::ptr::null_mut(), size: (0, 0) }
    }

    fn drop_bitmap(&mut self) {
        unsafe {
            if !self.mem.is_invalid() {
                SelectObject(self.mem, self.old);
                let _ = DeleteObject(self.bmp.into());
                let _ = DeleteDC(self.mem);
            }
        }
        self.mem = HDC::default();
        self.bits = std::ptr::null_mut();
        self.size = (0, 0);
    }

    fn make_bitmap(&mut self, w: i32, h: i32) -> bool {
        self.drop_bitmap();
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            ReleaseDC(None, screen);
            match bmp {
                Ok(b) if !bits.is_null() && !mem.is_invalid() => {
                    self.old = SelectObject(mem, b.into());
                    (self.mem, self.bmp, self.bits, self.size) = (mem, b, bits as *mut u8, (w, h));
                    true
                }
                _ => {
                    let _ = DeleteDC(mem);
                    false
                }
            }
        }
    }

    /// The window's client area as RGBA, nothing of other windows in it; None while it's minimised or can't be read.
    pub fn read(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        let h = HWND(self.hwnd as *mut _);
        unsafe {
            if !IsWindow(Some(h)).as_bool() || IsIconic(h).as_bool() {
                return None;
            }
            let mut rc = RECT::default();
            GetClientRect(h, &mut rc).ok()?;
            let (w, ht) = (rc.right - rc.left, rc.bottom - rc.top);
            if w < 50 || ht < 50 || (self.size != (w, ht) && !self.make_bitmap(w, ht)) {
                return None;
            }
            if !PrintWindow(h, self.mem, FLAGS).as_bool() {
                return None;
            }
            let _ = GdiFlush();
            let px = std::slice::from_raw_parts(self.bits, w as usize * ht as usize * 4);
            let mut out = vec![0u8; px.len()];
            for (o, p) in out.chunks_exact_mut(4).zip(px.chunks_exact(4)) {
                o.copy_from_slice(&[p[2], p[1], p[0], 255]);
            }
            Some((w as u32, ht as u32, out))
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.drop_bitmap();
    }
}

// (made and used on the capture's own thread; moved there once)
unsafe impl Send for Reader {}

/// The rows compared with the screen's (fractions of the height), each one pixel high.
pub const ROWS: [f64; 4] = [0.02, 0.35, 0.6, 0.97];

/// Those rows of a whole RGBA picture.
pub fn rows_of(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let line = w as usize * 4;
    ROWS.iter().flat_map(|r| { let y = ((h as f64 * r) as usize).min(h as usize - 1); rgba[y * line..(y + 1) * line].iter().copied() }).collect()
}

/// Is the window's own picture the live one? On some graphics drivers it could come black, or stay the same one: the screen's
/// own rows tell (looked at every couple of seconds, while the window is in front).
#[derive(Default)]
pub struct Health {
    last: Option<(Vec<u8>, Vec<u8>)>,
    bad: u32,
}

impl Health {
    /// The window's rows and the screen's at the same moment; true: not usable (three looks in a row).
    pub fn look(&mut self, own: Vec<u8>, screen: Vec<u8>) -> bool {
        let mean = |v: &[u8]| v.chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2]) as u64).sum::<u64>() / (v.len() as u64 / 4).max(1);
        let differ = |a: &[u8], b: &[u8]| if a.len() != b.len() { 255 } else { a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum::<u64>() / a.len().max(1) as u64 };
        let black = mean(&own) <= 2 && mean(&screen) > 14;
        let stuck = self.last.as_ref().is_some_and(|(o, s)| *o == own && differ(s, &screen) > 10);
        self.bad = if black || stuck { self.bad + 1 } else { 0 };
        // (stuck is measured from the last different picture: the rows it is compared with stay)
        if !stuck {
            self.last = Some((own, screen));
        }
        self.bad >= 3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_black_or_stuck_picture_is_told() {
        let px = |v: u8| vec![v; 4000];
        let mut h = Health::default();
        assert!(!h.look(px(0), px(90)) && !h.look(px(0), px(95)) && h.look(px(0), px(90)), "black three times");
        let mut h = Health::default();
        assert!(!h.look(px(50), px(50)) && !h.look(px(50), px(90)) && !h.look(px(50), px(91)) && h.look(px(50), px(92)), "stuck while the screen goes on");
        let mut h = Health::default();
        for i in 0..20 {
            assert!(!h.look(px(40 + i), px(42 + i)) && !h.look(px(0), px(3)), "live, and a dark scene");
        }
        let mut h = Health::default();
        for _ in 0..20 {
            assert!(!h.look(px(50), px(52)), "a game page that stands still");
        }
    }
}
