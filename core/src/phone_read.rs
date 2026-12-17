//! GTA VI's phone read whole, once its screen has stopped moving: its picture, enlarged, is read in one go,
//! its lines are put together as the chat's messages, and each is translated as a line of the game's is
//! (engine.rs's `phone_whole`). The overlay draws them in a second phone put beside the game's once and left
//! there (ui/common.js's `renderPhoneRead`).
//! Read every frame, piece by piece, and drawn through its screen's corners (phone.rs), a long message in
//! small text came out as a word or two on a capture card's 720p picture, the second phone swayed with the
//! hand, and a white phone by day or a screen under a street lamp wasn't found at all.
//! Here: when to read (the screen still, never in the middle of a scroll), the picture to read, and its lines
//! put together.

use std::time::{Duration, Instant};

use crate::frame::FrameData;
use crate::ocr::Crop;

/// The screen's rows in this many bands.
const BANDS: usize = 96;
/// Two signatures a sixth of a second apart this far from each other: the screen moved. On 720p recordings: a
/// scroll's frames 20 to 44 apart; a still phone's 2 to 19, in a sunset's light too; walking with the phone up,
/// 10 to 18. VI_TRANSLATOR_PHONE_MOVED sets another, to tune it on another picture.
fn moved_from() -> f64 {
    std::env::var("VI_TRANSLATOR_PHONE_MOVED").ok().and_then(|v| v.parse().ok()).unwrap_or(20.0)
}
/// A screen with less detail than this is blurred (behind the pause menu: 0.00) or has no text (0.01): not
/// read. A chat's is 0.05 and up, 0.024 at the least in a scroll's frames.
pub const DETAIL_MIN: f64 = 0.018;

/// The screen's signature — how much of each band of its rows is dark (its text, its bubbles' edges), by
/// its own light — and its detail (the share of neighbouring pixels far apart: text is, a blur isn't).
/// Read between the screen's four corners (top left, top right, bottom right, bottom left; frame pixels:
/// its box's, `corners` — phone.rs's `screen_quad` finds a white phone's in one frame and not the next).
pub fn sig(rgba: &[u8], fw: u32, fh: u32, q: [(f64, f64); 4]) -> (Vec<u8>, f64) {
    const SUB: usize = 4;
    let wide = ((q[1].0 - q[0].0).hypot(q[1].1 - q[0].1) * 0.8) as usize;
    if wide < 16 || fw == 0 || fh == 0 {
        return (Vec::new(), 0.0);
    }
    let lum = |u: f64, v: f64| {
        let (tx, ty) = (q[0].0 + (q[1].0 - q[0].0) * u, q[0].1 + (q[1].1 - q[0].1) * u);
        let (bx, by) = (q[3].0 + (q[2].0 - q[3].0) * u, q[3].1 + (q[2].1 - q[3].1) * u);
        let (x, y) = ((tx + (bx - tx) * v).clamp(0.0, fw as f64 - 1.0) as u32, (ty + (by - ty) * v).clamp(0.0, fh as f64 - 1.0) as u32);
        let i = ((y * fw + x) * 4) as usize;
        ((rgba[i] as u32 * 3 + rgba[i + 1] as u32 * 6 + rgba[i + 2] as u32) / 10) as u8
    };
    // (the screen's middle: its edges are where the corners are a pixel or two off)
    let mut px = Vec::with_capacity(BANDS * SUB * wide);
    for r in 0..BANDS * SUB {
        let v = 0.04 + 0.92 * (r as f64 + 0.5) / (BANDS * SUB) as f64;
        px.extend((0..wide).map(|i| lum(0.1 + 0.8 * (i as f64 + 0.5) / wide as f64, v)));
    }
    // (dark: well under the bubbles' white — the lighter quarter of the screen — not under its mean. A chat's
    // patterned background, under some light (a sunset), sat right at four fifths of the mean: from one frame to
    // the next, a still phone's background went dark and light, and it was taken for one scrolling)
    let light = {
        let mut hist = [0usize; 256];
        px.iter().for_each(|&l| hist[l as usize] += 1);
        let (mut seen, want) = (0usize, px.len() / 4);
        (0..256usize).rev().find(|&l| {
            seen += hist[l];
            seen >= want
        }).unwrap_or(255) as u32
    };
    // (half of it: the text alone. VI_TRANSLATOR_PHONE_INK sets another share, in hundredths)
    let frac: u32 = std::env::var("VI_TRANSLATOR_PHONE_INK").ok().and_then(|v| v.parse().ok()).unwrap_or(50);
    let dark = light * frac / 100;
    // (far apart by the screen's own light too, a sixth of it — 40 by day: at night the same text's pixels are
    // half as far apart, and a dim phone was taken for a blurred one, with nothing shown for it)
    let far = (light / 6).max(8) as u8;
    let mut edges = 0usize;
    let sig = px
        .chunks_exact(SUB * wide)
        .map(|band| {
            edges += band.chunks_exact(wide).map(|row| row.windows(2).filter(|w| w[0].abs_diff(w[1]) > far).count()).sum::<usize>();
            let ink = band.iter().filter(|&&l| (l as u32) < dark).count();
            (ink * 255 * 3 / band.len()).min(255) as u8
        })
        .collect();
    (sig, edges as f64 / px.len() as f64)
}

/// A screen's box as its corners.
pub fn corners(b: (u32, u32, u32, u32)) -> [(f64, f64); 4] {
    let (x0, y0, x1, y1) = (b.0 as f64, b.1 as f64, (b.0 + b.2) as f64, (b.1 + b.3) as f64);
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

/// How far two signatures are apart: the mean difference of their bands, at the best of a band's shift
/// either way (the hand moves the phone a few pixels up and down).
pub fn apart(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return f64::MAX;
    }
    (-1i32..=1)
        .map(|s| {
            let (mut sum, mut n) = (0u32, 0u32);
            for i in 0..a.len() as i32 {
                if let Some(v) = b.get((i + s) as usize).filter(|_| i + s >= 0) {
                    sum += a[i as usize].abs_diff(*v) as u32;
                    n += 1;
                }
            }
            sum as f64 / n.max(1) as f64
        })
        .fold(f64::MAX, f64::min)
}

/// When to read the phone: once the screen has been still for half a second — never in the middle of a
/// scroll — and then
/// - at once the first time, and after it moved (a scroll: what's shown is the screen before it), no sooner
///   than a second after the last reading;
/// - else again after a wait, to catch a change that went unseen: 2.5 s, twice as long each time the reading
///   is the same screen's, 10 s at most.
/// (Told apart by the picture alone, a scroll and the hand's sway were too alike to rely on: the white
/// phone's body runs into its screen, and the screen's box moves with every frame.)
pub struct Watch {
    seen: Vec<u8>,
    seen_at: Option<Instant>,
    still_from: Option<Instant>,
    asked_at: Option<Instant>,
    wait: Duration,
    moved: bool,
    /// (Gamefa, F171) the screen's detail as it usually is
    usual: f64,
}

const WAIT: Duration = Duration::from_millis(2500);

impl Default for Watch {
    fn default() -> Self {
        Watch { seen: Vec::new(), seen_at: None, still_from: None, asked_at: None, wait: WAIT, moved: false, usual: 0.0 }
    }
}

impl Watch {
    /// A frame's signature: is the phone to be read now? (`asked` then says it was.)
    pub fn due(&mut self, sig: Vec<u8>, now: Instant) -> bool {
        // (against the frame of a sixth of a second ago: from one frame to the next of sixty a second, a
        // scroll is a pixel or two)
        if self.seen_at.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(150)) {
            if self.seen_at.is_some() && apart(&sig, &self.seen) >= moved_from() {
                self.still_from = Some(now);
                self.moved = true;
            }
            self.still_from.get_or_insert(now);
            (self.seen, self.seen_at) = (sig, Some(now));
        }
        let since = |t: Option<Instant>| t.map(|t| now.saturating_duration_since(t));
        let still = since(self.still_from).is_some_and(|d| d >= Duration::from_millis(500));
        still && since(self.asked_at).is_none_or(|d| d >= if self.moved { Duration::from_millis(1000) } else { self.wait })
    }
    /// Gamefa (owner 2026-12-17, F171: a message sent or come was up in Persian five to ten seconds later): a chat that
    /// changes fades its messages in — for a moment its detail is half of what it is (0.042, then 0.017 to 0.026) — while
    /// the rest of its picture moves less than the hand that holds it. Called with each frame's detail: read again soon.
    pub fn detail(&mut self, d: f64, now: Instant) {
        if self.usual > 0.0 && d < self.usual * 0.7 {
            self.still_from = Some(now);
            self.moved = true;
            // (a screen that stays so — another page, with less on it — is what's usual before long)
            self.usual -= (self.usual - d) * 0.04;
        } else {
            self.usual = if self.usual == 0.0 { d } else { self.usual + (d - self.usual) * 0.2 };
        }
    }
    /// The screen moved since it was read: what's shown may be the screen before (drawn faded).
    pub fn moved(&self) -> bool {
        self.moved
    }
    pub fn asked(&mut self, now: Instant) {
        self.asked_at = Some(now);
        self.moved = false;
    }
    /// The reading came: the same screen as the one shown, or another.
    pub fn answered(&mut self, same: bool) {
        self.wait = if same { (self.wait * 2).min(Duration::from_secs(10)) } else { WAIT };
    }
}

/// The phone's picture for the reader: the phone's box and a good deal round it (the box found is often the
/// screen's lower half, below its header bar: three quarters more above), two or three times as big when it's
/// small (a 720p picture's phone text is some 7 px tall: read far better enlarged); and what places its lines
/// when they come back.
pub struct Shot {
    /// the picture to read
    pub crop: Crop,
    /// where in the frame the picture starts (its left and its top)
    x0: u32,
    y0: u32,
    /// the part of the frame it shows, as it was (RGB, `w` wide), and how many times bigger the picture is
    rgb: Vec<u8>,
    w: u32,
    k: u32,
    /// in the picture's pixels: the phone's box's sides, and how far down its text can be
    pub col: (f64, f64),
    pub bottom: f64,
    /// (Gamefa, F171) where the screen starts: what's over it, behind the phone — a shelf, a street's lights — was taken for
    /// a photo of the chat's. 0 for a screen found in part only (a post's caption: its photo is over it).
    top: f64,
}

impl Shot {
    /// A height in the picture as read (its pixels) as the frame's (its pixels).
    pub fn frame_y(&self, v: f64) -> f64 {
        self.y0 as f64 + v / self.k as f64
    }
    /// A width in the picture as read as the frame's.
    pub fn frame_x(&self, v: f64) -> f64 {
        self.x0 as f64 + v / self.k as f64
    }

    /// How blue a line's bubble is (blue less red): the player's own messages are on light blue, the others' on
    /// white — whatever the light's colour. Measured between the line's letters — along it, the lighter third of
    /// what's there: beside the line is the bubble's edge, blue round the message picked.
    pub fn tint(&self, l: &Line) -> f64 {
        let h = (self.rgb.len() as u32 / 3 / self.w.max(1)) as i64;
        let k = self.k as f64;
        let mut v: Vec<(i32, i32)> = Vec::new();
        for i in 0..=24 {
            let t = i as f64 / 24.0;
            let (x, y) = (l.l[0] + (l.r[0] - l.l[0]) * t, l.l[1] + (l.r[1] - l.l[1]) * t);
            for off in [-0.3, 0.0, 0.3] {
                let (px, py) = (((x / k) as i64).clamp(0, self.w as i64 - 1), (((y + off * l.h) / k) as i64).clamp(0, h - 1));
                let p = &self.rgb[((py * self.w as i64 + px) * 3) as usize..][..3];
                v.push((p[0] as i32 * 3 + p[1] as i32 * 6 + p[2] as i32, p[2] as i32 - p[0] as i32));
            }
        }
        v.sort_unstable_by_key(|p| std::cmp::Reverse(p.0));
        let mut light: Vec<i32> = v[..v.len() / 3].iter().map(|p| p.1).collect();
        light.sort_unstable();
        light[light.len() / 2] as f64
    }

    /// The emojis on the phone's screen: colourful pictures about as big as its letters — warm colours (yellow faces,
    /// hands, red hearts, fire, beer), not a bubble's blue or the phone's buttons — each cut out of the frame (a PNG
    /// "data:" URL) and told by the game's own emojis when it's one of them. `lh`: the screen's letters' height (the
    /// picture as read). Where they are: the picture as read, like its lines.
    pub fn emojis(&self, lh: f64) -> Vec<EmojiAt> {
        use base64::Engine as _;
        let fh = (self.rgb.len() as u32 / 3 / self.w.max(1)) as usize;
        let fw = self.w as usize;
        let k = self.k as f64;
        let lh = lh / k;
        let (x0, x1) = (((self.col.0 / k) as usize).min(fw), ((self.col.1 / k) as usize).min(fw));
        let y1 = ((self.bottom / k) as usize).min(fh);
        if x1 <= x0 + 4 || y1 < 8 || lh < 4.0 {
            return Vec::new();
        }
        let at = |x: usize, y: usize| {
            let p = &self.rgb[(y * fw + x) * 3..][..3];
            (p[0] as i32, p[1] as i32, p[2] as i32)
        };
        let warm = |x: usize, y: usize| {
            let (r, g, b) = at(x, y);
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            hi - lo > 40 && (hi - lo) * 100 > 40 * hi && b < hi
        };
        let (bw, bh) = (x1 - x0, y1);
        let mut seen = vec![false; bw * bh];
        // the warm pieces: (left, top, right, bottom, pixels, colour sum)
        let mut pieces: Vec<(usize, usize, usize, usize, usize, f64)> = Vec::new();
        for sy in 0..bh {
            for sx in 0..bw {
                if seen[sy * bw + sx] || !warm(x0 + sx, sy) {
                    continue;
                }
                // (one piece: its warm pixels joined — a face's dark eyes and mouth are inside its yellow; emojis side by
                // side, a pixel or two apart, stay apart)
                let (mut ax, mut ay, mut bx, mut by, mut n, mut sat) = (sx, sy, sx, sy, 0usize, 0f64);
                let mut stack = vec![(sx, sy)];
                seen[sy * bw + sx] = true;
                while let Some((x, y)) = stack.pop() {
                    (ax, ay, bx, by) = (ax.min(x), ay.min(y), bx.max(x), by.max(y));
                    n += 1;
                    let (r, g, b) = at(x0 + x, y);
                    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
                    sat += (hi - lo) as f64 / hi.max(1) as f64;
                    for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if nx < 0 || ny < 0 || nx >= bw as i64 || ny >= bh as i64 {
                            continue;
                        }
                        let (nx, ny) = (nx as usize, ny as usize);
                        if !seen[ny * bw + nx] && warm(x0 + nx, ny) {
                            seen[ny * bw + nx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
                if n >= 6 {
                    pieces.push((ax, ay, bx, by, n, sat));
                }
            }
        }
        // (a face cut across by something dark — 😎's glasses — comes in two pieces, one over the other: one picture)
        let mut joined = true;
        while joined {
            joined = false;
            'outer: for i in 0..pieces.len() {
                for j in i + 1..pieces.len() {
                    let (a, b) = (pieces[i], pieces[j]);
                    let over = a.2.min(b.2) as f64 - a.0.max(b.0) as f64;
                    let narrow = (a.2 - a.0).min(b.2 - b.0) as f64 + 1.0;
                    let gap = a.1.max(b.1) as f64 - a.3.min(b.3) as f64;
                    if over >= 0.5 * narrow && gap <= 0.3 * lh {
                        pieces[i] = (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3), a.4 + b.4, a.5 + b.5);
                        pieces.remove(j);
                        joined = true;
                        break 'outer;
                    }
                }
            }
        }
        let lum = |x: usize, y: usize| {
            let (r, g, b) = at(x, y);
            (r * 3 + g * 6 + b) as f64 / 10.0
        };
        let mut out = Vec::new();
        for (ax, ay, bx, by, n, sat) in pieces {
            let (ax, bx) = (ax, bx);
            {
                let (w, h) = ((bx - ax + 1) as f64, (by - ay + 1) as f64);
                if std::env::var_os("VI_TRANSLATOR_EMOJI_DEBUG").is_some() && n > 30 {
                    eprintln!("[emoji] at {} {} size {w}x{h} (letters {lh:.0}) filled {:.2} colour {:.2}", x0 + ax, ay, n as f64 / (w * h), sat / n as f64);
                }
                // (as tall as a line's letters and a little more, about square, mostly filled: not a coloured name's
                // letter, a contact's picture or the hand round the phone)
                if h < 0.75 * lh || h > 1.6 * lh || w < 0.5 * lh || w > 1.9 * lh || w > 2.0 * h || h > 2.0 * w || (n as f64) < 0.3 * w * h {
                    continue;
                }
                let m = 2;
                let (cx0, cy0) = ((x0 + ax).saturating_sub(m), ay.saturating_sub(m));
                let (cx1, cy1) = ((x0 + bx + m).min(fw - 1), (by + m).min(fh - 1));
                let (cw, ch) = ((cx1 - cx0 + 1) as u32, (cy1 - cy0 + 1) as u32);
                let mut img = image::RgbImage::new(cw, ch);
                for y in 0..ch {
                    for x in 0..cw {
                        let (r, g, b) = at(cx0 + x as usize, cy0 + y as usize);
                        img.put_pixel(x, y, image::Rgb([r as u8, g as u8, b as u8]));
                    }
                }
                let ch_ = which_emoji(&img);
                // (one the app doesn't know: only when it's as bright in colour as an emoji — a hand's skin is duller —
                // and on a plain bubble: a piece of a photo has the photo round it)
                if ch_.is_none() {
                    if sat / (n as f64) < 0.55 {
                        continue;
                    }
                    let ring: Vec<f64> = (0..4)
                        .flat_map(|d| {
                            let (l, t) = ((x0 + ax).saturating_sub(3 + d), ay.saturating_sub(3 + d));
                            let (r, b) = ((x0 + bx + 3 + d).min(fw - 1), (by + 3 + d).min(fh - 1));
                            (l..=r).flat_map(move |x| [(x, t), (x, b)]).chain((t..=b).flat_map(move |y| [(l, y), (r, y)])).collect::<Vec<_>>()
                        })
                        .map(|(x, y)| lum(x, y))
                        .collect();
                    let mean = ring.iter().sum::<f64>() / ring.len().max(1) as f64;
                    let sd = (ring.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / ring.len().max(1) as f64).sqrt();
                    if sd > 0.12 * mean + 6.0 {
                        continue;
                    }
                }
                let mut png = Vec::new();
                if img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_err() {
                    continue;
                }
                if std::env::var_os("VI_TRANSLATOR_EMOJI_DEBUG").is_some() {
                    eprintln!("[emoji]   kept at {} {} as {:?}", x0 + ax, ay, ch_);
                }
                if let (None, Some(dir)) = (ch_, std::env::var_os("VI_TRANSLATOR_EMOJI_DUMP")) {
                    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = img.save(std::path::Path::new(&dir).join(format!("unknown_{n:03}.png")));
                }
                out.push(EmojiAt {
                    x: (x0 + ax) as f64 * k,
                    y: ay as f64 * k,
                    w: w * k,
                    h: h * k,
                    img: format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png)),
                    ch: ch_,
                });
            }
        }
        out
    }

    /// The screen's emojis (`emojis`) and its photos: big pictures, busy — many changes of light — where no line of text
    /// is (`bands`: the lines' tops and bottoms, the picture as read). A photo's box, the picture as read.
    pub fn art(&self, lh: f64, bands: &[(f64, f64)]) -> (Vec<EmojiAt>, Vec<[f64; 4]>) {
        (self.emojis(lh), self.photos(lh, bands))
    }

    fn photos(&self, lh: f64, bands: &[(f64, f64)]) -> Vec<[f64; 4]> {
        let fh = (self.rgb.len() as u32 / 3 / self.w.max(1)) as usize;
        let fw = self.w as usize;
        let k = self.k as f64;
        let cell = ((0.8 * lh / k) as usize).max(6);
        let (x0, x1) = (((self.col.0 / k) as usize).min(fw), ((self.col.1 / k) as usize).min(fw));
        let y1 = ((self.bottom / k) as usize).min(fh);
        if x1 <= x0 + 3 * cell || y1 < 3 * cell {
            return Vec::new();
        }
        let (cw, ch) = ((x1 - x0) / cell, y1 / cell);
        let lum = |x: usize, y: usize| {
            let p = &self.rgb[(y * fw + x) * 3..][..3];
            (p[0] as f64 * 3.0 + p[1] as f64 * 6.0 + p[2] as f64) / 10.0
        };
        // (no line of text on it: a row of text is its words, not a photo)
        let text = |cy: usize| {
            let (a, b) = ((cy * cell) as f64 * k, ((cy + 1) * cell) as f64 * k);
            bands.iter().any(|t| a < t.0.max(t.1) && b > t.0.min(t.1) && b - a > 0.0 && (t.1 - t.0) < 4.0 * lh)
        };
        let mut busy = vec![false; cw * ch];
        for cy in 0..ch {
            for cx in 0..cw {
                let mut v = Vec::with_capacity(cell * cell / 4);
                for y in (cy * cell..(cy + 1) * cell).step_by(2) {
                    for x in (x0 + cx * cell..x0 + (cx + 1) * cell).step_by(2) {
                        v.push(lum(x, y));
                    }
                }
                let mean = v.iter().sum::<f64>() / v.len() as f64;
                let sd = (v.iter().map(|a| (a - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
                // (a photo is shades of all kinds: text is mostly one — its bubble's, white, light or dark blue — with its
                // letters)
                let (lo, hi) = (v.iter().cloned().fold(f64::MAX, f64::min), v.iter().cloned().fold(f64::MIN, f64::max));
                let mut bins = [0usize; 12];
                for a in &v {
                    bins[(((a - lo) / (hi - lo + 1e-6)) * 12.0).min(11.0) as usize] += 1;
                }
                let mode = *bins.iter().max().unwrap() as f64 / v.len() as f64;
                busy[cy * cw + cx] = (cy * cell) as f64 * k >= self.top && sd > 0.12 * mean + 6.0 && mode < 0.35;
            }
        }
        // (busy cells joined: a photo is three cells across and down at least, mostly busy)
        let mut seen = vec![false; cw * ch];
        let mut out = Vec::new();
        for start in 0..busy.len() {
            if !busy[start] || seen[start] {
                continue;
            }
            let (mut a, mut b, mut c, mut d, mut n) = (cw, ch, 0, 0, 0);
            let mut stack = vec![start];
            seen[start] = true;
            while let Some(i) = stack.pop() {
                let (x, y) = (i % cw, i / cw);
                (a, b, c, d) = (a.min(x), b.min(y), c.max(x), d.max(y));
                n += 1;
                // (a cell's gap bridged: a photo's calm patches — a sky, a wall — are in it)
                for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1), (-2, 0), (2, 0), (0, -2), (0, 2)] {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= cw as i64 || ny >= ch as i64 {
                        continue;
                    }
                    let j = ny as usize * cw + nx as usize;
                    if busy[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
            let (w, hh) = (c - a + 1, d - b + 1);
            // (big enough, thick with shades, and mostly no rows of text: a block of text is shady too, but it's rows of words)
            let text_rows = (b..=d).filter(|&y| text(y)).count();
            if w >= 5 && hh >= 4 && n * 10 >= w * hh * 3 && text_rows * 10 < hh * 6 {
                out.push([(x0 + a * cell) as f64 * k, (b * cell) as f64 * k, (w * cell) as f64 * k, (hh * cell) as f64 * k]);
            }
        }
        // (one photo cut by a row of text on it — a poster's lettering: its pieces, one over the other, as wide, one photo)
        let c = cell as f64 * k;
        let mut joined = true;
        while joined {
            joined = false;
            'outer: for i in 0..out.len() {
                for j in 0..out.len() {
                    if i == j {
                        continue;
                    }
                    let (a, b) = (out[i], out[j]);
                    let gap = b[1] - (a[1] + a[3]);
                    if gap >= -c && gap <= 4.0 * c && (a[0] - b[0]).abs() <= 1.5 * c && ((a[0] + a[2]) - (b[0] + b[2])).abs() <= 1.5 * c {
                        let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
                        out[i] = [x, y, (a[0] + a[2]).max(b[0] + b[2]) - x, (a[1] + a[3]).max(b[1] + b[3]) - y];
                        out.remove(j);
                        joined = true;
                        break 'outer;
                    }
                }
            }
        }
        // (a photo is three cells down at least, once joined)
        out.retain(|p| p[3] >= 3.0 * c);
        out
    }

    /// White letters on a dark blue bubble (a reply to pick): the line's letters much lighter than the bubble just
    /// above and below them, and that bubble blue. As against each other, not as numbers: at night a white bubble
    /// is as dark as a blue one by day.
    pub fn white_on_blue(&self, l: &Line) -> bool {
        let h = (self.rgb.len() as u32 / 3 / self.w.max(1)) as i64;
        let k = self.k as f64;
        let at = |x: f64, y: f64| {
            let (px, py) = (((x / k) as i64).clamp(0, self.w as i64 - 1), ((y / k) as i64).clamp(0, h - 1));
            let p = &self.rgb[((py * self.w as i64 + px) * 3) as usize..][..3];
            (p[0] as i32 * 3 + p[1] as i32 * 6 + p[2] as i32) as f64 / 10.0
        };
        let (mut text, mut pad, mut blue) = (Vec::new(), Vec::new(), Vec::new());
        for i in 2..=22 {
            let t = i as f64 / 24.0;
            let (x, y) = (l.l[0] + (l.r[0] - l.l[0]) * t, l.l[1] + (l.r[1] - l.l[1]) * t);
            for off in [-0.2, 0.0, 0.2] {
                text.push(at(x, y + off * l.h));
            }
            for off in [-0.68, 0.68] {
                let yy = y + off * l.h;
                pad.push(at(x, yy));
                let (px, py) = (((x / k) as i64).clamp(0, self.w as i64 - 1), ((yy / k) as i64).clamp(0, h - 1));
                let p = &self.rgb[((py * self.w as i64 + px) * 3) as usize..][..3];
                blue.push(p[2] as f64 - p[0] as f64);
            }
        }
        let med = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        text.sort_by(|a, b| b.total_cmp(a));
        let lit = text[..text.len() / 4].iter().sum::<f64>() / (text.len() / 4).max(1) as f64;
        let (bg, bl) = (med(&mut pad), med(&mut blue));
        lit > bg * 1.5 + 12.0 && bl > (0.3 * bg).max(12.0)
    }

    /// The colour a line is written in ("#rrggbb"): a sender's name has its own — Moses purple, Jason green. Of
    /// the line's pixels, the tenth furthest from what it's written on (its lighter third), as they'd be on white:
    /// the light where the phone is held colours both (a street lamp's yellow), and letters this small are half
    /// their background.
    pub fn ink(&self, l: &Line) -> String {
        let h = (self.rgb.len() as u32 / 3 / self.w.max(1)) as i64;
        let k = self.k as f64;
        let n = (((l.r[0] - l.l[0]).hypot(l.r[1] - l.l[1]) / k) as usize).max(2);
        let rows = ((0.7 * l.h / k) as i64).max(1);
        let mut px: Vec<[i32; 3]> = Vec::new();
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let (x, y) = ((l.l[0] + (l.r[0] - l.l[0]) * t) / k, (l.l[1] + (l.r[1] - l.l[1]) * t) / k);
            for dy in -rows / 2..=rows / 2 {
                let (px_, py) = ((x as i64).clamp(0, self.w as i64 - 1), (y as i64 + dy).clamp(0, h - 1));
                let p = &self.rgb[((py * self.w as i64 + px_) * 3) as usize..][..3];
                px.push([p[0] as i32, p[1] as i32, p[2] as i32]);
            }
        }
        let mean = |v: &[[i32; 3]]| [0, 1, 2].map(|c| v.iter().map(|p| p[c]).sum::<i32>() / v.len().max(1) as i32);
        px.sort_unstable_by_key(|p| std::cmp::Reverse(p[0] * 3 + p[1] * 6 + p[2]));
        let bg = mean(&px[..(px.len() / 3).max(1)]);
        px.sort_unstable_by_key(|p| std::cmp::Reverse((0..3).map(|c| (p[c] - bg[c]).abs()).sum::<i32>()));
        let ink = mean(&px[..(px.len() / 10).max(1)]);
        // (as on white: each colour by how much of its background's it is; then a little further from white — the
        // letters' edges are part background. VI_TRANSLATOR_NAME_INK sets how much, to tune it on another picture)
        let far = std::env::var("VI_TRANSLATOR_NAME_INK").ok().and_then(|v| v.parse().ok()).unwrap_or(1.25);
        let c = [0, 1, 2].map(|c| {
            let on_white = ink[c] as f64 / bg[c].max(1) as f64;
            ((1.0 - far * (1.0 - on_white)).clamp(0.0, 1.0) * 255.0) as u8
        });
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    }
}

pub fn shot(f: &FrameData, scr: (u32, u32, u32, u32)) -> Option<Shot> {
    let (x0, y0) = (scr.0.saturating_sub(scr.2 * 20 / 100), scr.1.saturating_sub(scr.3 * 75 / 100));
    let (x1, y1) = ((scr.0 + scr.2 * 120 / 100).min(f.w), (scr.1 + scr.3 * 115 / 100).min(f.h));
    let (w, h) = (x1.checked_sub(x0)?, y1.checked_sub(y0)?);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in y0..y1 {
        let row = &f.rgba[((y * f.w + x0) * 4) as usize..((y * f.w + x1) * 4) as usize];
        rgb.extend(row.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
    }
    let img = image::RgbImage::from_raw(w, h, rgb.clone())?;
    let k = ((1600 + h / 2) / h.max(1)).clamp(1, 3);
    let img = if k > 1 { image::imageops::resize(&img, w * k, h * k, image::imageops::FilterType::CatmullRom) } else { img };
    let at = |v: u32, from: u32| (v.saturating_sub(from) * k) as f64;
    Some(Shot {
        crop: Crop { w: w * k, h: h * k, rgba: img.pixels().flat_map(|p| [p[0], p[1], p[2], 255]).collect() },
        x0,
        y0,
        rgb,
        w,
        k,
        col: (at(scr.0, x0), at(scr.0 + scr.2, x0)),
        bottom: at(scr.1 + scr.3, y0) + 0.03 * (scr.3 * k) as f64,
        top: if scr.3 * 10 >= scr.2 * 14 { at(scr.1, y0) } else { 0.0 },
    })
}

/// A line of text read on the phone's picture, as it lies there (tilted as the phone is): its words, the
/// middle of its left and right ends and its text's height — the picture's pixels, from its top left.
pub use crate::ocr::TextLine as Line;

/// A piece of the phone's screen, as the overlay draws it (ui/common.js's renderPhoneRead): a message
/// ("msg", the player's own "me"), an attachment's name ("card"), a centred note ("label"); who it's from,
/// when its name is over it, and the colour the name is written in; its English.
#[derive(Debug, PartialEq)]
pub struct Item {
    pub k: &'static str,
    pub from: String,
    pub color: String,
    pub en: String,
    /// the message's emojis, in reading order (the reader reads no emoji): each as it is on the phone (a PNG "data:"
    /// URL) and which emoji it is when it's one of the game's the app knows (drawn then with the emoji font)
    pub emojis: Vec<(String, Option<&'static str>)>,
    /// where its top is: the picture's pixels as read (the host turns it into the frame's) — the translation drawn
    /// level with it
    pub top: f64,
    /// and where that top line starts (its left end): with the phone's tilt, the two say how far down the
    /// phone it is
    pub left: f64,
}

/// The phone's screen from a reading's lines: its title (the chat's name, in the bar at its top) and its pieces,
/// top to bottom. `col`, `bottom`: where the phone is on the picture (lines beside or below it are the game's own:
/// a subtitle); `tint`: how blue a line's bubble is (`Shot::tint`); `ink`: the colour a line is written in
/// (`Shot::ink`).
/// The chat's own notices, known by their words: "Messages encrypted", "New message(s)", "<name> started a group
/// chat" — the person's name, when there is one.
pub fn notice(t: &str) -> Option<Option<String>> {
    let t = t.trim().trim_start_matches(['•', '@', '&', '(', ')', ' ']).trim().trim_end_matches('.');
    let low = t.to_lowercase();
    if encrypted_note(t) {
        return Some(None);
    }
    if ["messages encrypted", "message encrypted", "new message", "new messages", "you have been added to the group chat", "you have been added to the group", "you were added to the group", "you were added to the group chat"]
        .contains(&low.as_str())
    {
        return Some(None);
    }
    // ("<name> started a group chat", "<name> was added to the group", "<name> left the group")
    let name = [" started a group chat", " was added to the group chat", " was added to the group", " left the group chat", " left the group"]
        .iter()
        .find_map(|end| t.strip_suffix(end))?;
    (!name.trim().is_empty() && name.split_whitespace().count() <= 3).then(|| Some(name.trim().to_string()))
}

/// "Messages encrypted", the note at the top of every chat of the game's phone, with its lock before it: also as the OCR
/// reads the lock ("6 Messages encrypted", "G Messages encrypted", "6Messages encrypted") and the words ("(vfessagcs encrypted").
pub fn encrypted_note(t: &str) -> bool {
    let sq: String = t.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect();
    if !(15..=20).contains(&sq.chars().count()) || t.split_whitespace().count() > 3 {
        return false;
    }
    let Some(head) = sq.strip_suffix("encrypted") else { return false };
    head.contains("essag") || head.contains("ssages")
}

/// Gamefa (owner 2026-12-16: "what is this encrypted message that comes?"): that note taken off the words read in the
/// phone's area (read with the messages under it as one text, it went to the translator in front of them, and alone it
/// stayed in English): its lock too, when it is alone in front.
pub fn drop_encrypted_note(words: Vec<crate::ocr::Word>) -> Vec<crate::ocr::Word> {
    let mut gone = vec![false; words.len()];
    for i in 1..words.len() {
        let (a, b) = (&words[i - 1], &words[i]);
        if a.line == b.line && encrypted_note(&format!("{} {}", a.text, b.text)) {
            gone[i - 1] = true;
            gone[i] = true;
            if i >= 2 && words[i - 2].line == a.line && words[i - 2].text.chars().count() <= 2 {
                gone[i - 2] = true;
            }
        }
    }
    words.into_iter().zip(gone).filter(|(_, g)| !g).map(|(w, _)| w).collect()
}

/// The three dots of somebody writing, "Typing...", read with its icon ("©ee Typing..."): not a message (Gamefa, F171: each of
/// its readings was another one, and a new Persian).
pub fn typing(t: &str) -> bool {
    let w: Vec<&str> = t.split_whitespace().collect();
    w.len() <= 3 && w.last().is_some_and(|w| w.trim_end_matches(['.', '…']).eq_ignore_ascii_case("typing") && w.ends_with(['.', '…']))
}

/// An emoji's picture as compared: its coloured part, 12 × 12, each colour as a share of its overall light (a night's
/// dim emoji and a day's bright one alike).
fn emoji_key(img: &image::RgbImage) -> Option<Vec<f32>> {
    let (w, h) = img.dimensions();
    let warm = |p: &image::Rgb<u8>| {
        let (hi, lo) = (p.0.iter().copied().max().unwrap() as i32, p.0.iter().copied().min().unwrap() as i32);
        hi - lo > 40 && (hi - lo) * 100 > 40 * hi
    };
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if warm(p) {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    if x1 < x0 + 4 || y1 < y0 + 4 {
        return None;
    }
    // (the emoji as it is, the bubble's colour round it too: the game's emojis on each kind of bubble are in the library)
    let part = image::imageops::crop_imm(img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image();
    let small = image::imageops::resize(&part, 12, 12, image::imageops::FilterType::Triangle);
    let px: Vec<f32> = small.pixels().flat_map(|p| p.0.map(|c| c as f32)).collect();
    let mean = px.iter().sum::<f32>() / px.len() as f32;
    (mean > 1.0).then(|| px.iter().map(|v| v / mean).collect())
}

/// How far apart two emoji pictures are (0: alike).
fn emoji_apart(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
}

/// The game's emojis, as compared (from emoji_refs.rs).
fn emoji_refs() -> &'static [(&'static str, Vec<f32>)] {
    static REFS: std::sync::OnceLock<Vec<(&'static str, Vec<f32>)>> = std::sync::OnceLock::new();
    REFS.get_or_init(|| {
        crate::emoji_refs::REFS
            .iter()
            .filter_map(|(e, png)| image::load_from_memory(png).ok().and_then(|i| emoji_key(&i.into_rgb8())).map(|k| (*e, k)))
            .collect()
    })
}

/// How near a picture must be to one of the game's emojis to be taken for it — and how much nearer than to any
/// other kind (smiling faces are alike at this size: 😉 is near 😯, 😏 near 😘).
const EMOJI_NEAR: f32 = 0.3;
const EMOJI_CLEARLY: f32 = 0.7;

/// Which emoji a picture cut off the phone is: the nearest of the game's own, when it's near enough (and clearly
/// nearer than any other kind). None: not one the app knows — its picture is drawn as it is.
pub fn which_emoji(img: &image::RgbImage) -> Option<&'static str> {
    let k = emoji_key(img)?;
    let mut by: Vec<(f32, &'static str)> = emoji_refs().iter().map(|(e, r)| (emoji_apart(&k, r), *e)).collect();
    by.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (best, e) = *by.first()?;
    let other = by.iter().find(|(_, o)| o != &e).map_or(f32::MAX, |b| b.0);
    (best <= EMOJI_NEAR && best <= EMOJI_CLEARLY * other).then_some(e)
}

/// An emoji found on the phone's screen (`Shot::emojis`): where (the picture as read), its picture, which it is.
pub struct EmojiAt {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub img: String,
    pub ch: Option<&'static str>,
}

pub fn page(mut lines: Vec<Line>, col: (f64, f64), bottom: f64, tint: &dyn Fn(&Line) -> f64, ink: &dyn Fn(&Line) -> String, white_on_blue: &dyn Fn(&Line) -> bool, art_in: &dyn Fn(f64, &[(f64, f64)]) -> (Vec<EmojiAt>, Vec<[f64; 4]>)) -> (String, Vec<Item>) {
    let slack = 0.12 * (col.1 - col.0);
    lines.retain(|l| l.t.trim().chars().count() >= 2 && l.l[0] >= col.0 - slack && l.r[0] <= col.1 + slack && l.l[1] <= bottom);
    lines.sort_by(|a, b| a.l[1].total_cmp(&b.l[1]));
    // (a picture before a line — a sender's, an attachment's icon — is read as a mark with it, "• Moses": one
    // mark for them all, "•", told from the line's words below)
    for l in lines.iter_mut() {
        if let Some((mark, rest)) = l.t.trim().split_once(' ') {
            if !mark.chars().any(|c| c.is_alphanumeric() || "?!.…".contains(c)) {
                l.t = format!("• {}", rest.trim());
            }
        }
    }
    let bare = |t: &str| t.trim().trim_start_matches('•').trim().to_string();
    if lines.is_empty() {
        return (String::new(), Vec::new());
    }
    let mut hs: Vec<f64> = lines.iter().map(|l| l.h).collect();
    hs.sort_by(f64::total_cmp);
    let h = hs[hs.len() / 2].max(1.0);
    // (one row read in pieces — the reader cuts a line where an emoji is, "It's beautiful" ❤️ "Thank": one line)
    let mut joined: Vec<Line> = Vec::new();
    for l in lines {
        match joined.iter_mut().rev().take(3).find(|o| (o.r[1] - l.l[1]).abs() < 0.45 * h && l.l[0] > o.r[0] - 0.3 * h && l.l[0] - o.r[0] < 3.2 * h) {
            Some(o) => {
                o.t = format!("{} {}", o.t.trim_end(), bare(&l.t));
                o.r = l.r;
                o.h = o.h.max(l.h);
            }
            None => joined.push(l),
        }
    }
    let lines = joined;
    // (every line's band — what's beside a line's words but not in them is a contact's picture, not an emoji alone)
    let all_bands: Vec<(f64, f64)> = lines.iter().map(|l| (l.l[1].min(l.r[1]) - 0.7 * l.h, l.l[1].max(l.r[1]) + 0.7 * l.h)).collect();
    // the screen's emojis — each given to the message it's in, or a bubble of its own (an emoji alone) — and its photos
    let (found_emojis, photos) = art_in(h, &all_bands);
    // (the words on a photo — a poster's, a sign's — are the photo's, not a message)
    let in_photo = |l: &Line| {
        let (cx, cy) = ((l.l[0] + l.r[0]) / 2.0, (l.l[1] + l.r[1]) / 2.0);
        photos.iter().any(|p| cx > p[0] && cx < p[0] + p[2] && cy > p[1] && cy < p[1] + p[3])
    };
    let lines: Vec<Line> = lines.into_iter().filter(|l| !in_photo(l)).collect();
    if lines.is_empty() {
        return (String::new(), Vec::new());
    }
    // (the pitch of a bubble's lines: the usual step from one line to the next close under it — a step clearly bigger is
    // the gap to the next bubble)
    let mut steps: Vec<f64> = lines.windows(2).map(|w| w[1].l[1] - w[0].l[1]).filter(|d| *d > 0.6 * h && *d <= 1.8 * h).collect();
    steps.sort_by(f64::total_cmp);
    let pitch = steps.get(steps.len() / 2).copied().unwrap_or(1.3 * h);
    // (a message's lines are 1.2 to 1.4 of their height apart — a sender's name over it too; the next bubble, 2.3 up)
    let mut paras: Vec<Vec<Line>> = Vec::new();
    for l in lines {
        // (another bubble, close under this one — two replies to pick, "??" over a message — starts clearly elsewhere
        // across the screen: the same bubble's lines start where its first does. Not a sender's name over its message:
        // the name starts further in, after its picture)
        let joins = paras.last().is_some_and(|p| {
            let prev = p.last().unwrap();
            // (a sender's name over its message: a word or three in its colour, starting a little further in — after its
            // picture. A short reply over another bubble is in black or white, and starts anywhere)
            let colour = |c: &str| {
                let v = |i: usize| i64::from_str_radix(c.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
                c.len() == 7 && [v(1), v(3), v(5)].iter().max().unwrap() - [v(1), v(3), v(5)].iter().min().unwrap() > 40
            };
            let name_over = p.len() == 1 && prev.t.split_whitespace().count() <= 3 && prev.l[0] > l.l[0] && prev.l[0] - l.l[0] < 3.5 * h && colour(&ink(prev));
            // (both in the middle: one centred note in two lines — "You have been added to the group / chat")
            let centred = ((prev.l[0] + prev.r[0]) / 2.0 - (l.l[0] + l.r[0]) / 2.0).abs() < 1.0 * h && ((prev.l[0] + prev.r[0]) / 2.0 - (col.0 + col.1) / 2.0).abs() < 0.08 * (col.1 - col.0);
            let near = l.l[1] - prev.l[1] <= (1.35 * pitch).min(1.8 * h);
            // (on another bubble's colour: the player's blue, another's white)
            let same_colour = (tint(prev) - tint(&l)).abs() <= 12.0;
            near && same_colour && ((l.l[0] - prev.l[0]).abs() <= 1.2 * h || name_over || centred)
        });
        if joins {
            paras.last_mut().unwrap().push(l);
        } else {
            paras.push(vec![l]);
        }
    }
    let words = |t: &str| t.split_whitespace().count();
    let bands: Vec<(f64, f64, f64)> = paras.iter().flatten().map(|l| (l.l[1].min(l.r[1]) - 0.7 * l.h, l.l[1].max(l.r[1]) + 0.7 * l.h, l.l[0])).collect();
    let mut emojis: Vec<Option<EmojiAt>> = found_emojis.into_iter().map(Some).collect();
    // (each message's box as read: what a photo under it belongs to)
    let mut boxes: Vec<(usize, f64, f64, f64, f64)> = Vec::new(); // item, left, right, top, bottom
    // (not a sentence's end: no stop — or a name cut short, "Moses Watkins, Ja...", read as ".…." too)
    let cut = |t: &str| t.trim_end().chars().rev().take_while(|c| ['.', '…'].contains(c)).map(|c| if c == '…' { 3 } else { 1 }).sum::<usize>() >= 2;
    let open_end = |t: &str| !t.trim_end().ends_with(['.', '?', '!', ',', ';', ':', '…']) || cut(t);
    let middle = |l: &Line| (l.l[0] + l.r[0]) / 2.0;
    // (the least blue bubble is a white one: the player's own are clearly bluer than it)
    let white = paras.iter().flatten().map(tint).fold(f64::MAX, f64::min);
    let mut title = String::new();
    let mut items: Vec<Item> = Vec::new();
    let mut margin = col.0;
    // (the last message's box: left, right, bottom — what a card or a link under it is inside)
    let mut prev_box: Option<(f64, f64, f64)> = None;
    // the bar at the top: the chat's name, a few words with no sentence's end ("Mia", "Moses Watkins, Jason, L..." —
    // its back arrow read with it, "‹ Moses"); a word or three under its middle ("3 Members"), a note. The rest of
    // what's near it is the first message, scrolled up to the bar.
    let name = paras[0][0].t.trim().trim_start_matches(['‹', '<', '(', '•', ' ']).to_string();
    if words(&name) <= 5 && open_end(&name) && !name.starts_with(|c: char| c.is_ascii_digit()) {
        let bar = paras[0].remove(0);
        title = if cut(&name) { format!("{}…", name.trim_end_matches(['.', '…'])) } else { name };
        // (the lines under it: in its paragraph, or the next one — split off where they start elsewhere than the title)
        let q = if paras[0].is_empty() && paras.len() > 1 { 1 } else { 0 };
        while paras[q].first().is_some_and(|l| words(&l.t) <= 3 && open_end(&l.t) && (middle(l) - middle(&bar)).abs() < 1.5 * h) {
            let t = paras[q].remove(0).t.trim().to_string();
            // (a map pin's card scrolled up under the bar — "Map Pin Unavailable": a card, not the bar's note)
            let pin = bare(&t);
            // (a notice scrolled up under the bar — "Messages encrypted": a notice, not the bar's)
            if notice(&t).is_some() {
                items.push(Item { k: "note", from: String::new(), color: String::new(), en: t.trim_start_matches(['•', '@', '&', ' ']).to_string(), emojis: Vec::new(), top: 0.0, left: 0.0 });
                continue;
            }
            items.push(if pin.starts_with("Map Pin") { Item { k: "card", from: String::new(), color: String::new(), en: pin, emojis: Vec::new(), top: 0.0, left: 0.0 } } else { Item { k: "label", from: String::new(), color: String::new(), en: t, emojis: Vec::new(), top: 0.0, left: 0.0 } });
        }
    }
    // (a line cut by the bar at the screen's top, or by its bottom edge: half of it is there, read as letters that
    // aren't its own — "new account is 10 @ 10v,00v." for "…new account limit is $100,000." — and each reading
    // reads it differently. It's shorter than the others: 18 px to their 28. Left out)
    let cut_off = |l: &Line| l.h < 0.75 * h;
    if let Some(p) = paras.iter_mut().find(|p| !p.is_empty()) {
        if cut_off(&p[0]) {
            p.remove(0);
        }
    }
    if let Some(p) = paras.iter_mut().rev().find(|p| !p.is_empty()) {
        if p.last().is_some_and(cut_off) {
            p.pop();
        }
    }
    let paras: Vec<Vec<Line>> = paras.into_iter().filter(|p| !p.is_empty()).collect();
    let n_paras = paras.len();
    // (photos beside a contact's name are its card's: not photos of their own)
    let mut card_photos: Vec<usize> = Vec::new();
    for (pi, mut p) in paras.into_iter().enumerate() {
        let last_para = pi + 1 == n_paras;
        // (its top, its sender's name over it included: its first line's start, half its letters' height above)
        let (top, left) = (p[0].l[1] - 0.6 * p[0].h, p[0].l[0]);
        // (its sender's name over a message: a word or three, starting further in than the message — its picture
        // before it, or read with it as a mark)
        let first = bare(&p[0].t);
        let (from, color) = if p.len() >= 2 && words(&first) <= 3 && open_end(&first) && (p[0].t.starts_with('•') || (p[0].l[0] - p[1].l[0] > 0.8 * h && p[0].l[0] - p[1].l[0] < 3.5 * h)) {
            let mut name = p.remove(0);
            // (its colour off its letters, not off the picture read with it: past the mark's share of the line)
            if name.t.starts_with('•') {
                let past = 2.0 / name.t.chars().count().max(3) as f64;
                name.l = [name.l[0] + (name.r[0] - name.l[0]) * past, name.l[1] + (name.r[1] - name.l[1]) * past];
            }
            (first, ink(&name))
        } else {
            (String::new(), String::new())
        };
        // (an attachment — a place's pin, a contact: one short line of names, further in than the message over it,
        // or its icon read with it: a mark, or a word in brackets, "(MC) Los Bollos Deli")
        let one = p[0].t.trim();
        let (icon, name) = match one.split_once(' ') {
            Some(("•", b)) => (true, b.trim()),
            Some((a, b)) if a.ends_with([')', ']']) && a.len() <= 4 => (true, b.trim()),
            _ => (false, one),
        };
        // (a card can run on to a second line — "Port Gellhorn Station / Garage")
        let card_text = if p.len() == 2 { format!("{} {}", name, bare(&p[1].t)) } else { name.to_string() };
        let names = p.len() <= 2 && words(&card_text) <= 5 && open_end(&card_text) && card_text.split_whitespace().all(|w| w.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit()));
        // (inside the message over it: starting at its words or further in, not across the screen — a reply on the
        // other side, "It's been a minute...", "Okay...", is no card or link of the message before it)
        let p_left = p.iter().map(|l| l.l[0]).fold(f64::MAX, f64::min);
        // (a contact's card: a name with its picture beside it, to its right, on its row)
        let row = (p[0].l[1].min(p[0].r[1]) - 0.8 * h, p.last().unwrap().l[1].max(p.last().unwrap().r[1]) + 0.8 * h);
        let beside = photos.iter().position(|ph| ph[1] < row.1 && ph[1] + ph[3] > row.0 && ph[0] > p[0].r[0] - 0.5 * h && ph[3] < 5.0 * h);
        let p_top = p[0].l[1] - 0.6 * p[0].h;
        let inside = prev_box.is_some_and(|(pl, _, pb)| p_left >= pl - 0.5 * h && p_left < pl + 4.0 * h && p_top - pb < 3.0 * h);
        // (the chat's own notes — "Messages encrypted", "New message": one short line in the screen's middle, in
        // blue on a little white tag)
        let centre = (col.0 + col.1) / 2.0;
        // (and written in blue: a short message near the middle — "Be smart about it." — is black)
        let blue_ink = || {
            let c = ink(&p[0]);
            let v = |i: usize| i64::from_str_radix(c.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
            c.len() == 7 && v(5) - v(1) > 40
        };
        let note = from.is_empty() && p.len() == 1 && words(one) <= 4 && (middle(&p[0]) - centre).abs() < 0.07 * (col.1 - col.0) && (p[0].r[0] - p[0].l[0]) < 0.6 * (col.1 - col.0) && blue_ink();
        // (a reply to pick: white letters on dark blue — before a note: one in the middle of the screen is a reply too)
        // (a link's preview in the message over it — a news story: its picture first, so its words start further in
        // than the message's, a few lines, its headline cut short)
        let after_msg = items.last().is_some_and(|it| it.k == "msg" || it.k == "me");
        let link = from.is_empty() && after_msg && inside && p.len() <= 4 && p.iter().map(|l| words(&l.t)).sum::<usize>() >= 3 && p[0].l[0] - margin > 0.8 * h && cut(&p[p.len() - 1].t);
        // (a social post's card — "@247Heaven", its picture beside it: a link too)
        let social = from.is_empty() && inside && p.len() == 1 && name.starts_with('@') && words(name) == 1;
        let whole = p.iter().map(|l| bare(&l.t)).collect::<Vec<_>>().join(" ");
        // (a person's name alone at the screen's bottom: the next message's sender, its message under the edge)
        if from.is_empty() && p.len() == 1 && crate::speaker::is_known(name) && last_para {
            continue;
        }
        let k = if from.is_empty() && p.len() <= 2 && notice(&whole).is_some() {
            "note"
        } else if white_on_blue(&p[0]) {
            "choice"
        } else if link || social {
            "link"
        } else if note {
            "note"
        } else if from.is_empty() && p.len() <= 2 && beside.is_some() && words(&card_text) <= 4 {
            if inside { "contact" } else { "contact_alone" }
        } else if from.is_empty() && (card_text.starts_with("Map Pin") || (names && !(p.len() == 1 && crate::speaker::is_known(name)) && (icon || (inside && p_left - prev_box.map_or(p_left, |b| b.0) > 0.8 * h)))) {
            if inside || prev_box.is_none() && items.is_empty() { "card" } else { "card_alone" }
        } else if tint(&p[0]) - white > 14.0 {
            "me"
        } else {
            "msg"
        };
        if k == "msg" || k == "me" {
            margin = p.last().unwrap().l[0];
        }
        let p_right = p.iter().map(|l| l.r[0]).fold(f64::MIN, f64::max);
        let p_bottom = p.iter().map(|l| l.l[1].max(l.r[1]) + 0.6 * l.h).fold(f64::MIN, f64::max);
        if k == "msg" || k == "me" {
            prev_box = Some((p_left, p_right, p_bottom));
            boxes.push((items.len(), p_left, p_right, p_top, p_bottom));
        }
        // (a contact's card: its name, at its left — not the word read off its picture at the right, "Racing")
        let card_text = if k == "card" && p.len() == 2 && (p[0].l[0] - p[1].l[0]).abs() > 3.0 * h {
            bare(&p.iter().min_by(|a, b| a.l[0].total_cmp(&b.l[0])).unwrap().t)
        } else {
            card_text
        };
        if matches!(k, "contact" | "contact_alone") {
            card_photos.extend(beside);
        }
        let en: String = if matches!(k, "card" | "card_alone" | "contact" | "contact_alone") { card_text.clone() } else if k == "link" && social { name.to_string() } else { p.iter().map(|l| bare(&l.t)).collect::<Vec<_>>().join(" ") };
        // (its emojis: the ones on its lines — between its words, side by side, after its last — in reading order)
        let mut mine: Vec<(usize, f64, String, Option<&'static str>)> = Vec::new();
        if matches!(k, "msg" | "me" | "choice") {
            for slot in emojis.iter_mut() {
                let Some(e) = slot else { continue };
                let (cx, cy) = (e.x + e.w / 2.0, e.y + e.h / 2.0);
                // (on one of its lines — between its words, after its last — or on a row of its own under them, in the
                // same bubble: "Help her rise from the flames" over 🔥🔥🔥)
                let top = p.iter().map(|l| l.l[1].min(l.r[1]) - 0.7 * l.h).fold(f64::MAX, f64::min);
                let bottom = p.iter().map(|l| l.l[1].max(l.r[1]) + 1.5 * l.h).fold(f64::MIN, f64::max);
                let (left, right) = (p.iter().map(|l| l.l[0]).fold(f64::MAX, f64::min) - 0.3 * h, p.iter().map(|l| l.r[0]).fold(f64::MIN, f64::max) + 3.0 * h);
                if cy > top && cy < bottom && cx > left && cx < right {
                    let e = slot.take().unwrap();
                    // (reading order: row by row, left to right)
                    mine.push(((cy / h).round() as usize, cx, e.img, e.ch));
                }
            }
        }
        mine.sort_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap());
        // (an emoji the app knows goes into the sentence where it is — between the words it's between, at a line's end
        // — so the translation keeps it in its place; one it doesn't know is drawn after the words)
        let mut en = en;
        let mut emojis_of: Vec<(String, Option<&'static str>)> = Vec::new();
        if matches!(k, "msg" | "me" | "choice") && mine.iter().any(|m| m.3.is_some()) {
            let mut texts: Vec<String> = p.iter().map(|l| bare(&l.t)).collect();
            let mut after: Vec<&'static str> = Vec::new();
            // (from the last on each line, so the places of the ones before it don't move)
            let mut known: Vec<(usize, f64, &'static str)> = Vec::new();
            for (row, cx, img, ch) in mine {
                match ch {
                    Some(c) => {
                        let cy = row as f64 * h;
                        match p.iter().enumerate().min_by(|a, b| ((a.1.l[1] - cy).abs()).total_cmp(&(b.1.l[1] - cy).abs())) {
                            Some((i, l)) if (l.l[1] - cy).abs() < 0.9 * h => known.push((i, cx, c)),
                            _ => after.push(c),
                        }
                    }
                    None => emojis_of.push((img, None)),
                }
            }
            known.sort_by(|a, b| (b.0, b.1).partial_cmp(&(a.0, a.1)).unwrap());
            for (i, cx, c) in known {
                let (l, t) = (&p[i], &mut texts[i]);
                let chars: Vec<char> = t.chars().collect();
                let frac = ((cx - l.l[0]) / (l.r[0] - l.l[0]).max(1.0)).clamp(0.0, 1.0);
                let mut at = (frac * chars.len() as f64).round() as usize;
                // (between words: the nearest gap, or the line's end)
                if at >= chars.len().saturating_sub(1) || frac > 0.97 {
                    at = chars.len();
                } else {
                    let back = (0..=at).rev().find(|&j| j == 0 || chars[j - 1] == ' ').unwrap_or(0);
                    let fwd = (at..=chars.len()).find(|&j| j == chars.len() || chars[j] == ' ').unwrap_or(chars.len());
                    at = if at - back <= fwd - at { back } else { fwd };
                }
                let before: String = chars[..at].iter().collect();
                let rest: String = chars[at..].iter().collect();
                *t = format!("{} {} {}", before.trim_end(), c, rest.trim_start()).trim().to_string();
            }
            en = texts.join(" ");
            for c in after {
                en = format!("{en} {c}");
            }
            en = en.split_whitespace().collect::<Vec<_>>().join(" ");
        } else {
            emojis_of = mine.into_iter().map(|(_, _, img, ch)| (img, ch)).collect();
        }
        items.push(Item { k, from, color, en, emojis: emojis_of, top, left });
    }
    // the photos: in the message right over them (a photo sent with its words), else a bubble of their own
    if std::env::var_os("VI_TRANSLATOR_EMOJI_DEBUG").is_some() {
        eprintln!("[photo] {:?} boxes {:?}", photos.iter().map(|p| p.map(|v| v as i32)).collect::<Vec<_>>(), boxes.iter().map(|b| (b.0, b.1 as i32, b.2 as i32, b.3 as i32, b.4 as i32)).collect::<Vec<_>>());
    }
    for (pi, ph) in photos.into_iter().enumerate() {
        if card_photos.contains(&pi) {
            continue;
        }
        let [x, y, w, hh] = ph;
        let owner = boxes.iter().rev().find(|b| y >= b.3 && y - b.4 < 3.0 * h && x < b.2 + 3.0 * h && x + w > b.1 - 3.0 * h).map(|b| b.0);
        // (its side by where it starts: the others' at the left, the player's well in)
        let k = if owner.is_some() { "photo_in" } else if x > col.0 + 0.3 * (col.1 - col.0) { "photo_me" } else { "photo" };
        let it = Item { k, from: String::new(), color: String::new(), en: String::new(), emojis: Vec::new(), top: y, left: x };
        let at = match owner {
            Some(i) => i + 1 + items[i + 1..].iter().take_while(|o| matches!(o.k, "link" | "card" | "contact" | "photo_in")).count(),
            None => items.iter().position(|o| o.top > y && o.k != "label").unwrap_or(items.len()),
        };
        let _ = hh;
        items.insert(at, it);
    }
    // emojis no message took, on no line's band: a message of emojis alone — each row of them a bubble, on the side
    // it's on (the player's on the right)
    // (and below the chat's header: the contact's picture there, by its name — read or not)
    let header = bands.first().map_or(f64::MIN, |b| b.0) - 0.3 * h;
    if std::env::var_os("VI_TRANSLATOR_EMOJI_DEBUG").is_some() {
        for e in emojis.iter().flatten() {
            eprintln!("[emoji] not in a message: {:.0} {:.0} {:?} header {header:.0} bands {:?}", e.x, e.y, e.ch, bands.iter().map(|b| (b.0 as i32, b.1 as i32)).collect::<Vec<_>>());
        }
    }
    let mut alone: Vec<EmojiAt> = emojis.into_iter().flatten().filter(|e| {
        let cy = e.y + e.h / 2.0;
        cy > header && cy > bands.first().map_or(f64::MIN, |b| b.1 + 0.5 * h) && !bands.iter().any(|b| cy > b.0 && cy < b.1)
    }).collect();
    alone.sort_by(|a, b| a.y.total_cmp(&b.y));
    let centre = (col.0 + col.1) / 2.0;
    let mut rows: Vec<Vec<EmojiAt>> = Vec::new();
    for e in alone {
        match rows.last_mut() {
            Some(r) if (e.y - r[0].y).abs() < 0.8 * h => r.push(e),
            _ => rows.push(vec![e]),
        }
    }
    for mut r in rows {
        r.sort_by(|a, b| a.x.total_cmp(&b.x));
        let (top, left) = (r[0].y - 0.3 * h, r[0].x);
        let mid = (r[0].x + r[r.len() - 1].x + r[r.len() - 1].w) / 2.0;
        let k = if mid > centre { "me" } else { "msg" };
        let it = Item { k, from: String::new(), color: String::new(), en: String::new(), emojis: r.into_iter().map(|e| (e.img, e.ch)).collect(), top, left };
        // (in its place among the pieces, top to bottom)
        let at = items.iter().position(|o| o.top > top && !matches!(o.k, "label")).unwrap_or(items.len());
        items.insert(at, it);
    }
    items.retain(|i| !typing(&i.en));
    (title, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dim_screen_s_text_is_detail_as_a_bright_one_s_is() {
        // (a screen of text: a dark pixel in every eight, on white; its light as by day, and as at night)
        let detail = |white: u8, text: u8| {
            let (w, h) = (200u32, 400u32);
            let rgba: Vec<u8> = (0..w * h).flat_map(|i| [if i % w % 8 == 0 { text } else { white }; 4]).collect();
            sig(&rgba, w, h, corners((0, 0, w, h))).1
        };
        assert!(detail(240, 60) >= DETAIL_MIN && detail(100, 70) >= DETAIL_MIN, "day {} night {}", detail(240, 60), detail(100, 70));
        // (a blur's pixels are a level or two apart, whatever its light)
        assert!(detail(100, 97) < DETAIL_MIN && detail(240, 237) < DETAIL_MIN);
    }

    #[test]
    fn read_once_a_screen_is_still_and_again_only_when_it_changes() {
        let (a, b): (Vec<u8>, Vec<u8>) = ((0..96).map(|i| if i % 3 == 0 { 0 } else { 120 }).collect(), (0..96).map(|i| if i % 4 == 0 { 0 } else { 60 }).collect());
        // (the hand's sway: a few bands a little different)
        let a2: Vec<u8> = a.iter().enumerate().map(|(i, v)| if i % 10 == 0 { v.saturating_add(20) } else { *v }).collect();
        assert!(apart(&a, &a2) < moved_from() && apart(&a, &b) > moved_from());
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        let mut w = Watch::default();
        assert!(!w.due(a.clone(), at(0)), "just seen: not still yet");
        assert!(!w.due(a2.clone(), at(300)), "not still long enough");
        assert!(w.due(a2.clone(), at(600)), "still: read");
        w.asked(at(600));
        w.answered(false);
        assert!(!w.due(a.clone(), at(2000)), "the same screen, swaying: not read again so soon");
        assert!(w.due(a.clone(), at(3200)), "read again after the wait, in case a change went unseen");
        w.asked(at(3200));
        w.answered(true);
        assert!(!w.due(a.clone(), at(6000)), "the same screen's reading: the wait twice as long");
        assert!(!w.due(b.clone(), at(6200)) && w.moved(), "scrolled: not still yet");
        assert!(!w.due(b.clone(), at(6500)));
        assert!(w.due(b.clone(), at(6800)), "the new screen, still: read at once");
        w.asked(at(6800));
        assert!(!w.moved() && !w.due(b, at(7000)));
    }

    /// A reader that gives words, each with its own box (Windows', Tesseract): a tilted message's lines run
    /// from their first word to their last, as tall as their words — and are put together as one message, the
    /// next bubble as another.
    #[test]
    fn words_with_their_own_boxes_give_the_lines_as_they_lie() {
        use crate::ocr::RawWord;
        // (the chat's name in its bar; then each line 60 px under the last and running 6 px down a word; the next
        // bubble 140 px further down)
        let texts = [(-200.0, "Mia"), (0.0, "Hey Mo, it's Lucia and"), (60.0, "Jason here, had to get out"), (120.0, "of PG."), (260.0, "Thanks man, all good.")];
        let words: Vec<RawWord> = texts
            .iter()
            .enumerate()
            .flat_map(|(n, (y, t))| t.split(' ').enumerate().map(move |(i, w)| RawWord { line: n as u32, text: w.into(), x: 300.0 + 90.0 * i as f64, y: 400.0 + y + 6.0 * i as f64, w: 80.0, h: 46.0 }).collect::<Vec<_>>())
            .collect();
        let lines = crate::ocr::lines_of(words);
        assert_eq!(lines.len(), 5);
        assert_eq!((lines[2].l, lines[2].r, lines[2].h), ([300.0, 483.0], [830.0, 513.0], 46.0), "from its first word's middle to its last one's");
        let (title, items) = page(lines, (250.0, 1000.0), 1500.0, &|_| 4.0, &|_| String::new(), &|_| false, &|_, _| (Vec::new(), Vec::new()));
        assert_eq!(title, "Mia");
        let got: Vec<&str> = items.iter().map(|i| i.en.as_str()).collect();
        assert_eq!(got, ["Hey Mo, it's Lucia and Jason here, had to get out of PG.", "Thanks man, all good."]);
    }

    /// A chat as Apple's reader read it on a 720p picture's phone held tilted (its lines run down to the right):
    /// its title, who each message is from, the player's own, an attachment.
    #[test]
    fn a_chat_s_lines_are_its_title_and_messages() {
        let line = |t: &str, l: [f64; 2], r: [f64; 2], h: f64| Line { t: t.into(), l, r, h };
        let lines = vec![
            line("Moses Watkins, Jason, L...", [470.0, -22.0], [900.0, 3.0], 44.0),
            line("3 Members", [594.0, 28.0], [823.0, 45.0], 42.0),
            line("I'm sure you know the rest.", [418.0, 111.0], [969.0, 148.0], 45.0),
            line("Buckskin Swamp", [504.0, 226.0], [857.0, 258.0], 45.0),
            line("Lucia", [451.0, 393.0], [576.0, 402.0], 38.0),
            line("Hey Mo, it's Lucia and", [365.0, 464.0], [804.0, 497.0], 52.0),
            line("Jason here, had to get out", [349.0, 525.0], [892.0, 570.0], 54.0),
            line("of PG. Do you know anyone", [344.0, 579.0], [904.0, 635.0], 50.0),
            line("who can handle cars in", [335.0, 637.0], [795.0, 680.0], 41.0),
            line("Vice?", [324.0, 701.0], [438.0, 711.0], 52.0),
            line("Thanks man.", [620.0, 870.0], [870.0, 890.0], 46.0),
            // (a sender's picture and an attachment's icon read as a mark with their line)
            line("• Moses", [300.0, 1010.0], [470.0, 1022.0], 40.0),
            line("All good.", [296.0, 1068.0], [470.0, 1080.0], 50.0),
            line("@ Map Pin Expired", [300.0, 1190.0], [640.0, 1214.0], 50.0),
            // (the game's own, beside the phone: not the phone's)
            line("SCROLL", [1100.0, 900.0], [1140.0, 900.0], 30.0),
            // (the last line, cut by the screen's bottom edge: half as tall, read as other letters)
            line("Hey ho, wo ane", [300.0, 1290.0], [520.0, 1300.0], 24.0),
        ];
        // (the player's own message on blue, the rest on white)
        let tint = |l: &Line| if l.t.starts_with("Thanks") { 30.0 } else { 4.0 };
        let (title, items) = page(lines, (250.0, 950.0), 1500.0, &tint, &|_| "#5c8259".to_string(), &|_| false, &|_, _| (Vec::new(), Vec::new()));
        assert_eq!(title, "Moses Watkins, Jason, L…");
        let got: Vec<(&str, &str, &str)> = items.iter().map(|i| (i.k, i.from.as_str(), i.en.as_str())).collect();
        assert_eq!(
            got,
            [
                ("label", "", "3 Members"),
                ("msg", "", "I'm sure you know the rest."),
                ("card", "", "Buckskin Swamp"),
                ("msg", "Lucia", "Hey Mo, it's Lucia and Jason here, had to get out of PG. Do you know anyone who can handle cars in Vice?"),
                ("me", "", "Thanks man."),
                ("msg", "Moses", "All good."),
                ("card", "", "Map Pin Expired"),
            ]
        );
        assert_eq!(items[3].color, "#5c8259", "the sender's name in its own colour");
    }

    /// Run on a folder of frames (JPEGs in order) to see what `sig` tells apart, to tune the limits:
    /// VI_PHONE_FRAMES=<folder> cargo test -p vi-translator-core phone_read::tests::frames -- --nocapture
    #[test]
    fn frames() {
        let Ok(dir) = std::env::var("VI_PHONE_FRAMES") else { return };
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "jpg")).collect();
        names.sort();
        let mut prev: Vec<u8> = Vec::new();
        for p in names {
            let img = image::open(&p).unwrap().into_rgba8();
            let f = FrameData { w: img.width(), h: img.height(), rgba: img.into_raw(), seq: 0 };
            match crate::phone::find_phone(&f.rgba, f.w, f.h) {
                Some(scr) => {
                    let (s, detail) = sig(&f.rgba, f.w, f.h, corners(scr));
                    println!("{} scr {:?} detail {:.3} apart {:.1}", p.file_name().unwrap().to_string_lossy(), scr, detail, if prev.is_empty() { 0.0 } else { apart(&s, &prev) });
                    prev = s;
                }
                None => println!("{} no screen", p.file_name().unwrap().to_string_lossy()),
            }
        }
    }
}

#[cfg(test)]
mod emoji_tests {
    use super::*;

    /// Each of the game's emojis, taken out of the library, is still told right by the others of its kind (or left
    /// unknown — never taken for another emoji).
    #[test]
    fn the_games_emojis_are_told_apart() {
        let refs = emoji_refs();
        assert!(refs.len() >= 30, "the library loads");
        let (mut right, mut unknown, mut wrong) = (0, 0, Vec::new());
        for (i, (e, k)) in refs.iter().enumerate() {
            let mut by: Vec<(f32, &str)> = refs.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, (o, r))| (emoji_apart(k, r), *o)).collect();
            by.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (best, got) = by[0];
            let other = by.iter().find(|(_, o)| o != &got).map_or(f32::MAX, |b| b.0);
            if best <= EMOJI_NEAR && best <= EMOJI_CLEARLY * other {
                if got == *e { right += 1 } else { wrong.push((*e, got, best)) }
            } else {
                unknown += 1;
            }
            eprintln!("{e} -> {got} {best:.3} (next kind {other:.3})");
        }
        eprintln!("right {right}, unknown {unknown}, wrong {wrong:?}");
        assert!(wrong.is_empty(), "taken for another emoji: {wrong:?}");
    }

    #[test]
    fn a_message_fading_in_is_read_soon() {
        let (t0, ms) = (Instant::now(), Duration::from_millis);
        let mut w = Watch::default();
        let mut read = Vec::new();
        for i in 0..200u64 {
            let now = t0 + ms(i * 50);
            // (a message comes at six seconds: half the detail for 0.3 s)
            w.detail(if (120..126).contains(&i) { 0.02 } else { 0.042 }, now);
            if w.due(vec![50; 96], now) {
                w.asked(now);
                w.answered(i > 12);
                read.push(i * 50);
            }
        }
        assert_eq!(read, [500, 3000, 6750], "{read:?}");
    }

    #[test]
    fn somebody_typing_is_no_message() {
        assert!(typing("©ee Typing...") && typing("Typing…") && typing("oe Typing..."));
        assert!(!typing("I was typing...  to you") && !typing("Typing"));
    }

    #[test]
    fn the_encrypted_note_is_known_however_its_lock_is_read() {
        for t in ["Messages encrypted", "6 Messages encrypted", "G Messages encrypted", "6Messages encrypted", "Ô Messages encrypted", "(vfessagcs encrypted", "'dessages encrypted"] {
            assert_eq!(notice(t), Some(None), "{t}");
        }
        for t in ["The files are encrypted", "We know it's encrypted.", "Cal encrypted it", "encrypted", "Is this line encrypted?"] {
            assert_eq!(notice(t), None, "{t}");
        }
        let ws = |rows: &[&str]| rows.iter().enumerate().flat_map(|(l, r)| r.split(' ').map(move |t| crate::ocr::Word { text: t.into(), rect: (0, 0, 10, 10), line: l as u32 })).collect::<Vec<_>>();
        let left = |rows: &[&str]| drop_encrypted_note(ws(rows)).iter().map(|w| w.text.clone()).collect::<Vec<_>>().join(" ");
        assert_eq!(left(&["6 Messages encrypted", "Check out the chain."]), "Check out the chain.");
        assert_eq!(left(&["G Messages encrypted"]), "");
        assert_eq!(left(&["The files are encrypted"]), "The files are encrypted");
    }
}
