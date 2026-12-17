//! Gamefa, owner 2026-12-17 (F171, "it still blinks"): the game's picture from gamefa-chiaki itself. With the window's own
//! picture (print_window) everything over the game was gone for a frame at the rhythm of the reading, a few times a second;
//! from the screen the app read its own Persian. The remote-play window decodes each picture anyway: it puts one in
//! shared memory whenever the app asks (gui/src/gamefaframe.cpp there), and nothing on the screen is touched.
//! (No other file of the app is used: tools/capture-check builds it by itself.)

use std::sync::atomic::{AtomicU32, Ordering, fence};
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::core::PCWSTR;

pub const HEAD: usize = 64;
pub const ROOM: usize = 3840 * 2160 * 3 / 2;
pub const MAGIC: u32 = 0x3146_4647;
// (the head's words, as gamefaframe.cpp has them)
const PID: usize = 1;
const WANT: usize = 2;
const ASKED: usize = 3;
const SEQ: usize = 4;
const W: usize = 5;
const H: usize = 6;
const MODE: usize = 7;
const COLOUR: usize = 8;
const CANT: usize = 9;

pub struct Remote {
    map: HANDLE,
    at: *mut u8,
    last: u32,
}

/// One picture as decoded (NV12), and how the window shows it: 0 fitted in, 1 stretched, 2 filling it.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub mode: u32,
    pub colour: u32,
    pub nv12: Vec<u8>,
}

impl Remote {
    pub fn open() -> Option<Self> {
        Self::open_named("Local\\GamefaRemoteFrame")
    }
    pub fn open_named(name: &str) -> Option<Self> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let size = HEAD + ROOM;
        unsafe {
            // (made here when the window isn't there yet: it opens the same one)
            let map = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size as u32, PCWSTR(name.as_ptr())).ok()?;
            let at = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, size).Value as *mut u8;
            if at.is_null() {
                let _ = CloseHandle(map);
                return None;
            }
            Some(Self { map, at, last: 0 })
        }
    }
    fn word(&self, i: usize) -> &AtomicU32 {
        unsafe { &*(self.at as *const AtomicU32).add(i) }
    }
    /// The window of this process gives its picture.
    pub fn given_by(&self, pid: u32) -> bool {
        self.word(0).load(Ordering::Acquire) == MAGIC && self.word(PID).load(Ordering::Acquire) == pid
    }
    /// It can't give this one (its format, HDR): read another way.
    pub fn cant(&self) -> bool {
        self.word(CANT).load(Ordering::Acquire) != 0
    }
    /// One picture every `ms`, from now; asked again at the least every two seconds.
    pub fn ask(&self, ms: u32) {
        self.word(WANT).store(ms, Ordering::Release);
        self.word(ASKED).store(unsafe { GetTickCount() }, Ordering::Release);
    }
    /// A picture newer than the last one taken.
    pub fn take(&mut self) -> Option<Picture> {
        let seq = self.word(SEQ).load(Ordering::Acquire);
        if seq == self.last || seq & 1 == 1 {
            return None;
        }
        let get = |i| self.word(i).load(Ordering::Acquire);
        let (w, h, mode, colour) = (get(W), get(H), get(MODE), get(COLOUR));
        let n = w as usize * h as usize * 3 / 2;
        if w < 64 || h < 64 || w % 2 == 1 || h % 2 == 1 || w > 8192 || h > 8192 || n > ROOM {
            return None;
        }
        let mut nv12 = vec![0u8; n];
        unsafe { std::ptr::copy_nonoverlapping(self.at.add(HEAD), nv12.as_mut_ptr(), n) };
        fence(Ordering::SeqCst);
        // (written over while it was copied: the next one)
        if self.word(SEQ).load(Ordering::Acquire) != seq {
            return None;
        }
        self.last = seq;
        Some(Picture { w, h, mode, colour, nv12 })
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.at as *mut _ });
            let _ = CloseHandle(self.map);
        }
    }
}
unsafe impl Send for Remote {}

impl Picture {
    /// What of the picture the window shows (a window `cw`x`ch`), in the picture's pixels: left, top, width, height; more than the
    /// picture (a negative left or top) where the window has black bars.
    pub fn shown(&self, cw: u32, ch: u32) -> (i32, i32, u32, u32) {
        let (w, h) = (self.w as f64, self.h as f64);
        let (have, want) = (w / h, cw.max(1) as f64 / ch.max(1) as f64);
        if self.mode == 1 || (have / want - 1.0).abs() < 0.004 {
            return (0, 0, self.w, self.h);
        }
        // (filling the window the picture's longer side is cut; fitted into it the window's is left black)
        let by_height = (want < have) == (self.mode == 2);
        let (nw, nh) = if by_height { (h * want, h) } else { (w, w / want) };
        (((w - nw) / 2.0).round() as i32, ((h - nh) / 2.0).round() as i32, nw.round() as u32, nh.round() as u32)
    }

    /// As the window shows it, RGBA; a picture smaller than the window (720p on a 1080p screen) as large as it is there.
    pub fn rgba(&self, cw: u32, ch: u32) -> (u32, u32, Vec<u8>) {
        let (x0, y0, sw, sh) = self.shown(cw, ch);
        let k = (ch as f64 / sh as f64).clamp(1.0, 3.0);
        let k = if k < 1.05 { 1.0 } else { k };
        let (ow, oh) = ((sw as f64 * k).round() as usize, (sh as f64 * k).round() as usize);
        let (w, h) = (self.w as i32, self.h as i32);
        let (luma, chroma) = self.nv12.split_at((w * h) as usize);
        let full = self.colour & 1 == 1;
        let (rv, gu, gv, bu) = if self.colour & 2 != 0 { (1.402, 0.3441, 0.7141, 1.772) } else if self.colour & 4 != 0 { (1.4746, 0.1646, 0.5714, 1.8814) } else { (1.5748, 0.1873, 0.4681, 1.8556) };
        let (off, ky, kc) = if full { (0, 1.0, 1.0) } else { (16, 255.0 / 219.0, 255.0 / 224.0) };
        let f = |v: f64| (v * 65536.0) as i32;
        let (ky, rv, gu, gv, bu) = (f(ky), f(rv * kc), f(gu * kc), f(gv * kc), f(bu * kc));
        let mut out = vec![0u8; ow * oh * 4];
        // (each column's place in the picture, in 1/256 of a pixel)
        let place = |o: usize, start: i32| if k == 1.0 { (start + o as i32) * 256 } else { (((o as f64 + 0.5) / k - 0.5) * 256.0) as i32 + start * 256 };
        let cols: Vec<i32> = (0..ow).map(|x| place(x, x0)).collect();
        for (oy, line) in out.chunks_exact_mut(ow * 4).enumerate() {
            let py = place(oy, y0);
            let iy = (py + 128) >> 8;
            let inside_y = iy >= 0 && iy < h;
            let (ya, fy) = ((py >> 8).clamp(0, h - 1), py & 255);
            let yb = (ya + 1).min(h - 1);
            let (la, lb) = (&luma[(ya * w) as usize..((ya + 1) * w) as usize], &luma[(yb * w) as usize..((yb + 1) * w) as usize]);
            let cr = ((iy.clamp(0, h - 1) / 2) * w) as usize;
            let uv = &chroma[cr..cr + w as usize];
            for (p, &px) in line.chunks_exact_mut(4).zip(&cols) {
                let ix = (px + 128) >> 8;
                if !inside_y || ix < 0 || ix >= w {
                    p[3] = 255;
                    continue;
                }
                let y = if k == 1.0 {
                    la[ix as usize] as i32
                } else {
                    let (xa, fx) = ((px >> 8).clamp(0, w - 1), px & 255);
                    let xb = (xa + 1).min(w - 1);
                    let mix = |l: &[u8]| l[xa as usize] as i32 * (256 - fx) + l[xb as usize] as i32 * fx;
                    (mix(la) * (256 - fy) + mix(lb) * fy) >> 16
                };
                let c = (ix as usize) & !1;
                let (u, v) = (uv[c] as i32 - 128, uv[c + 1] as i32 - 128);
                let y = (y - off) * ky + 32768;
                let b = |v: i32| (v >> 16).clamp(0, 255) as u8;
                p.copy_from_slice(&[b(y + v * rv), b(y - u * gu - v * gv), b(y + u * bu), 255]);
            }
        }
        (ow as u32, oh as u32, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(w: u32, h: u32, mode: u32) -> Picture {
        let mut nv12 = vec![235u8; (w * h) as usize];
        nv12.extend(vec![128u8; (w * h / 2) as usize]);
        Picture { w, h, mode, colour: 0, nv12 }
    }

    #[test]
    fn as_the_window_shows_it() {
        assert_eq!(grey(1920, 1080, 2).shown(1920, 1080), (0, 0, 1920, 1080));
        // a 16:10 screen: filled, the sides are cut; fitted, black above and below
        assert_eq!(grey(1920, 1080, 2).shown(1920, 1200), (96, 0, 1728, 1080));
        assert_eq!(grey(1920, 1080, 0).shown(1920, 1200), (0, -60, 1920, 1200));
        assert_eq!(grey(1920, 1080, 1).shown(1920, 1200), (0, 0, 1920, 1080));
        // a wide one: filled, top and bottom are cut; fitted, black at the sides
        assert_eq!(grey(1920, 1080, 2).shown(2560, 1080), (0, 135, 1920, 810));
        assert_eq!(grey(1920, 1080, 0).shown(2560, 1080), (-320, 0, 2560, 1080));
    }

    #[test]
    fn colours_and_sizes() {
        let (w, h, p) = grey(1280, 720, 0).rgba(1920, 1080);
        assert_eq!((w, h), (1920, 1080));
        assert!(p.chunks_exact(4).all(|p| p == [255, 255, 255, 255]));
        let (w, h, p) = grey(1920, 1080, 0).rgba(1920, 1200);
        assert_eq!((w, h, &p[..4]), (1920, 1200, &[0u8, 0, 0, 255][..]));
        assert_eq!(p[(600 * 1920 + 5) * 4], 255);
        // BT.709 red: Y 63, U 102, V 240
        let mut r = grey(64, 64, 1);
        r.nv12[..64 * 64].fill(63);
        for c in r.nv12[64 * 64..].chunks_exact_mut(2) {
            c.copy_from_slice(&[102, 240]);
        }
        let (_, _, p) = r.rgba(64, 64);
        assert!(p[0] > 250 && p[1] < 5 && p[2] < 5, "{:?}", &p[..4]);
    }

    #[test]
    fn taken_once_and_never_half_written() {
        let mut r = Remote::open_named("Local\\GamefaRemoteFrameTest").unwrap();
        let set = |r: &Remote, i: usize, v: u32| r.word(i).store(v, Ordering::SeqCst);
        for (i, v) in [(0, MAGIC), (PID, 77), (W, 64), (H, 64), (MODE, 0), (SEQ, 3)] {
            set(&r, i, v);
        }
        assert!(r.given_by(77) && !r.given_by(78) && r.take().is_none());
        set(&r, SEQ, 4);
        assert!(r.take().is_some_and(|p| p.nv12.len() == 64 * 96) && r.take().is_none());
        r.ask(80);
        assert_eq!(r.word(WANT).load(Ordering::SeqCst), 80);
    }
}
