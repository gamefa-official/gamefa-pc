//! Arabic overlay windows: one transparent, click-through, never-focused window per read area,
//! kept next to that area on top of the captured window.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::capture::{self, Shared};
use crate::config::{Area, Config};

#[derive(Serialize, Clone, PartialEq)]
struct Geom {
    placement: String,
    /// Height of the captured window's client area in physical pixels (font sizes scale with it).
    client_h: i32,
    /// Width of the client area in physical pixels.
    client_w: i32,
    /// This overlay window's top-left inside the client area, in physical pixels.
    win_x: i32,
    win_y: i32,
}

/// Window label of the full-window overlay used by game-profile screens.
pub const SCREEN_LABEL: &str = "ov-screen";
pub const PHONE_LABEL: &str = "ov-phone";
pub const BUTTONS_LABEL: &str = "ov-buttons";

pub fn label_for(id: &str) -> String {
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    format!("ov-{safe}")
}

/// Overlay rectangle (client-relative pixels) for an area. Shared formula with the preview in app.js.
pub fn rect_for(placement: &str, a: (i32, i32, i32, i32), cw: i32, ch: i32) -> (i32, i32, i32, i32) {
    let (ax, ay, aw, ah) = a;
    let band = (ch as f64 * 0.40) as i32;
    let side = (cw as f64 * 0.35) as i32;
    let (x, y, w, h) = match placement {
        "below" => (ax, ay + ah, aw, band),
        "right" => (ax + aw, ay, side, band),
        "left" => (ax - side, ay, side, band),
        "over" => (ax, ay + ah - band, aw, band),
        _ => (ax, ay - band, aw, band), // above
    };
    let w = w.clamp(50, cw);
    let h = h.clamp(50, ch);
    (x.clamp(0, cw - w), y.clamp(0, ch - h), w, h)
}

fn area_px(a: &Area, cw: i32, ch: i32) -> (i32, i32, i32, i32) {
    ((a.x * cw as f64) as i32, (a.y * ch as f64) as i32, (a.w * cw as f64) as i32, (a.h * ch as f64) as i32)
}

/// Overlay rectangle for an area: the user's own region for "custom", else derived from the read area.
fn overlay_rect(a: &Area, cw: i32, ch: i32) -> (i32, i32, i32, i32) {
    if a.placement == "custom" {
        let w = ((a.out_w * cw as f64) as i32).clamp(20, cw);
        let h = ((a.out_h * ch as f64) as i32).clamp(20, ch);
        let x = ((a.out_x * cw as f64) as i32).clamp(0, cw - w);
        let y = ((a.out_y * ch as f64) as i32).clamp(0, ch - h);
        // The region sets where the box sits and how wide lines may be. The window is made taller in
        // the direction the text grows, so long Arabic that wraps onto more lines isn't cut off.
        let tall = h.max((ch as f64 * 0.4) as i32).min(ch);
        let grown_y = match a.out_valign.as_str() {
            "top" => y,                       // grows downward
            "middle" => y + h / 2 - tall / 2, // grows both ways
            _ => y + h - tall,                // bottom: grows upward
        };
        return (x, grown_y.clamp(0, ch - tall), w, tall);
    }
    if a.placement == "under_text" {
        // Covers the read area and room below it; the page puts the Arabic box right under the
        // game's text box, same left edge, at most its width, growing downward.
        let (ax, ay, aw, ah) = area_px(a, cw, ch);
        let h = (ah + (ch as f64 * 0.4) as i32).min(ch);
        let w = aw.clamp(50, cw);
        return (ax.clamp(0, cw - w), ay.clamp(0, ch - h), w, h);
    }
    if a.placement == "above_text" {
        // Covers the read area and room above it; the page puts the Arabic right above the game's
        // text, centred on it.
        let (ax, ay, aw, ah) = area_px(a, cw, ch);
        let h = (ah + (ch as f64 * 0.4) as i32).min(ch);
        let w = aw.clamp(50, cw);
        return (ax.clamp(0, cw - w), (ay + ah - h).clamp(0, ch - h), w, h);
    }
    rect_for(&a.placement, area_px(a, cw, ch), cw, ch)
}

/// F269 (#1371 = #1776: "in full screen a grey page in the middle of the game"): on some PCs Windows draws the subtitles' see-through
/// window as a solid box. Looked at once it is up with nothing in it: where such a PC is found, each overlay window is cut to the
/// text it shows (overlay.html sends where that is), so nothing of the box is left over the game.
#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Glass {
    Clear,
    Solid,
    /// one colour all over with the window gone too (a loading page, a black picture): to be asked again
    Unsure,
}

/// `up`: the screen's colours at some places inside the empty window; `gone`: the same places with it hidden.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn glass(up: &[u32], gone: &[u32]) -> Glass {
    let one = |v: &[u32]| v.windows(2).all(|p| p[0] == p[1]);
    if up.is_empty() || up.len() != gone.len() {
        return Glass::Unsure;
    }
    if !one(up) {
        return Glass::Clear;
    }
    match gone.iter().filter(|c| **c != up[0]).count() {
        0 => Glass::Unsure,
        n if n * 3 >= gone.len() => Glass::Solid,
        _ => Glass::Unsure,
    }
}

static SOLID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Are the overlay windows to be cut to their text on this PC?
#[tauri::command]
pub fn overlay_solid() -> bool {
    SOLID.load(Ordering::Relaxed)
}

/// Where the text of this overlay window is, in its own pixels ([x, y, w, h] each).
#[tauri::command]
pub fn overlay_cut(window: tauri::WebviewWindow, rects: Vec<[i32; 4]>) {
    if window.label().starts_with("ov-") && overlay_solid() {
        win_ops::cut(&window, &rects);
    }
}

fn ensure_window(app: &AppHandle, label: &str, area_id: &str) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window(label) {
        return Some(w);
    }
    let win = WebviewWindowBuilder::new(app, label, WebviewUrl::App("overlay.html".into()))
        .title("VI Translator overlay")
        .initialization_script(format!("window.__AREA__ = {};", serde_json::to_string(area_id).ok()?))
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .shadow(false)
        .resizable(false)
        .visible(false)
        .inner_size(400.0, 200.0)
        .build()
        .ok()?;
    // clicks go straight through to the game (elsewhere it's set once shown: GTK can't before)
    #[cfg(windows)]
    let _ = win.set_ignore_cursor_events(true);
    win_ops::never_focus(&win);
    Some(win)
}

pub fn position_loop(app: AppHandle, cfg: Arc<Mutex<Config>>, shared: Arc<Shared>) {
    let mut shown: HashMap<String, bool> = HashMap::new();
    let mut last_rect: HashMap<String, (i32, i32, i32, i32)> = HashMap::new();
    let mut last_geom: HashMap<String, Geom> = HashMap::new();
    let mut with_text: HashMap<String, std::time::Instant> = HashMap::new();
    let mut tick = 0u32;
    let mut hidden_from_capture = false;
    let mut looks = 0; // F269: the empty window looked at so far
    let mut empty_since: Option<std::time::Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(100));
        tick = tick.wrapping_add(1);
        if tick % 13 == 0 {
            last_geom.clear(); // re-send geometry now and then, in case an overlay page (re)loaded
        }
        let c = cfg.lock().unwrap().clone();
        // Only show the Arabic while the overlay window is the one in front (not over other apps), over
        // the part of it showing the game.
        // (the header's Overlays switch for every output, and this PC's own on the Play screen)
        let client = if c.overlays_enabled && c.device_overlays { capture::overlay_rect(&shared, true) } else { None };
        // (a screen as the source: the overlays don't show up in screen captures, so the app never
        // reads its own Arabic back)
        let hide_from_capture = shared.reading_screen.load(Ordering::Relaxed) || shared.compat_capture.load(Ordering::Relaxed);
        // (Gamefa, F167: looked at again now and then, and Windows' answer kept for support: it was taken for granted)
        if hide_from_capture != hidden_from_capture || (hide_from_capture && tick % 13 == 0) {
            let first = hide_from_capture != hidden_from_capture;
            hidden_from_capture = hide_from_capture;
            for (label, win) in app.webview_windows() {
                if label.starts_with("ov-") && (first || !win_ops::hidden_from_capture(&win)) {
                    let _ = win.set_content_protected(hide_from_capture);
                    if hide_from_capture {
                        *shared.overlay_hide.lock().unwrap_or_else(|e| e.into_inner()) = win_ops::hide_answer(&win);
                    }
                }
            }
        }
        let visible = client.is_some();

        // Every overlay window we want: one per enabled area, plus the full-window "screen" overlay
        // used by game profiles (a menu, a "mission failed" page …). Each gets a target rect when it should show.
        let screen_on = shared.screen_active.load(Ordering::Relaxed);
        let mut wanted: Vec<(String, String, String, Option<(i32, i32, i32, i32)>)> = Vec::new(); // label, id, placement, rect
        // (Gamefa, owner 2026-12-16, "still frame drops on the PC": every area had its see-through window over the game all the time,
        // seven or eight with nothing in them, for Windows to lay over each of the game's frames; the version before had two.
        // Only the subtitles' stays; another comes up with its text and goes a second after it.)
        let now = std::time::Instant::now();
        for id in shared.on_screen.lock().unwrap_or_else(|e| e.into_inner()).keys() {
            with_text.insert(id.clone(), now);
        }
        with_text.retain(|_, at| now.duration_since(*at) < Duration::from_millis(1200));
        for a in c.areas.iter().filter(|a| a.enabled) {
            // While a profile screen is up, the area overlays step aside.
            let has_text = a.centered_only || a.id == "subtitles" || with_text.contains_key(&a.id);
            let rect = match (visible && !screen_on && has_text, client) {
                // (over the game's text, or riding above its stacked lines: the box goes where the game's
                // text is, so the window covers the whole picture)
                (true, Some((_, _, cw, ch))) if c.cover_look() || c.rides(&a.id) => Some((0, 0, cw, ch)),
                (true, Some((_, _, cw, ch))) => Some(overlay_rect(a, cw, ch)),
                _ => None,
            };
            wanted.push((label_for(&a.id), a.id.clone(), a.placement.clone(), rect));
        }
        let screen_rect = match (visible && screen_on, client) {
            (true, Some((_, _, cw, ch))) => Some((0, 0, cw, ch)),
            _ => None,
        };
        wanted.push((SCREEN_LABEL.into(), "__screen".into(), "screen".into(), screen_rect));
        // GTA VI's phone held up: its translations beside it, over the whole picture
        // (and GTA VI's help box, drawn in the same window: its translation right under it)
        let phone_on = shared.phone_active.load(Ordering::Relaxed) || shared.help.lock().unwrap().is_some();
        // (a page up too — the game's button bar with a map pin picked in a chat: the phone's bubbles all the same)
        let phone_rect = match (visible && phone_on, client) {
            (true, Some((_, _, cw, ch))) => Some((0, 0, cw, ch)),
            _ => None,
        };
        wanted.push((PHONE_LABEL.into(), "__phone".into(), "phone".into(), phone_rect));
        // the game's buttons bottom right, translated: beside whatever else is up
        let buttons_rect = match (visible && shared.buttons_active.load(Ordering::Relaxed), client) {
            (true, Some((_, _, cw, ch))) => Some((0, 0, cw, ch)),
            _ => None,
        };
        wanted.push((BUTTONS_LABEL.into(), "__buttons".into(), "buttons".into(), buttons_rect));

        for (label, win) in app.webview_windows() {
            if label.starts_with("ov-") && !wanted.iter().any(|w| w.0 == label) {
                let _ = win.destroy();
                shown.remove(&label);
                last_rect.remove(&label);
                last_geom.remove(&label);
            }
        }

        for (label, id, placement, rect) in &wanted {
            // Don't create the screen window until a screen actually appears.
            if (label == SCREEN_LABEL || label == PHONE_LABEL || label == BUTTONS_LABEL) && rect.is_none() && app.get_webview_window(label).is_none() {
                continue;
            }
            let Some(win) = ensure_window(&app, label, id) else { continue };
            let is_shown = shown.get(label).copied().unwrap_or(false);
            match (rect, client) {
                (Some((x, y, w, hh)), Some((cx, cy, cw, ch))) => {
                    let r = (cx + x, cy + y, *w, *hh);
                    if last_rect.get(label) != Some(&r) || !is_shown {
                        win_ops::place(&win, r);
                        last_rect.insert(label.clone(), r);
                    }
                    let geom = Geom { placement: placement.clone(), client_h: ch, client_w: cw, win_x: *x, win_y: *y };
                    if last_geom.get(label) != Some(&geom) {
                        let _ = app.emit_to(label.as_str(), "geom", geom.clone());
                        last_geom.insert(label.clone(), geom);
                    }
                    if !is_shown {
                        if hidden_from_capture {
                            let _ = win.set_content_protected(true); // (a window made since the source changed)
                        }
                        win_ops::show(&win);
                        shown.insert(label.clone(), true);
                    }
                }
                _ => {
                    if is_shown {
                        win_ops::hide(&win);
                        shown.insert(label.clone(), false);
                    }
                }
            }
        }

        // F269: once the subtitles' window stands empty for a second, is it see-through here?
        #[cfg(windows)]
        if !overlay_solid() && looks < 12 {
            let sub = label_for("subtitles");
            let empty = !with_text.contains_key("subtitles") && shown.get(&sub) == Some(&true);
            let since = *empty_since.get_or_insert(now);
            if !empty {
                empty_since = None;
            } else if now.duration_since(since) > Duration::from_millis(1000 + 4000 * u64::from(looks > 0)) {
                empty_since = None;
                looks += 1;
                if let Some(r) = last_rect.get(&sub).copied() {
                    match look_at_glass(&app, &shared, r) {
                        Glass::Clear => looks = 12,
                        Glass::Solid => {
                            SOLID.store(true, Ordering::Relaxed);
                            let _ = app.emit("overlay-solid", ());
                        }
                        Glass::Unsure => {}
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (&mut looks, &mut empty_since);
    }
}

/// The subtitles' window is up and empty: is it see-through? (`Glass`; "Unsure" is asked again, some times)
#[cfg(windows)]
fn look_at_glass(app: &AppHandle, shared: &Shared, r: (i32, i32, i32, i32)) -> Glass {
    let Some(win) = app.get_webview_window(&label_for("subtitles")) else { return Glass::Unsure };
    let up = win_ops::colours(r);
    // (a picture of the game itself in all these places: nothing to hide it for)
    let same = up.windows(2).all(|p| p[0] == p[1]);
    let found = if same {
        win_ops::hide(&win);
        std::thread::sleep(Duration::from_millis(120));
        let gone = win_ops::colours(r);
        win_ops::show(&win);
        glass(&up, &gone)
    } else {
        Glass::Clear
    };
    *shared.overlay_glass.lock().unwrap_or_else(|e| e.into_inner()) = format!("{found:?} {:06x}", up.first().copied().unwrap_or(0));
    found
}

/// Placing, showing and hiding overlay windows without ever taking focus from the game.
#[cfg(windows)]
mod win_ops {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetWindowLongPtrW,
        SetWindowPos, ShowWindow, WS_EX_NOACTIVATE,
    };

    fn hwnd(win: &tauri::WebviewWindow) -> Option<HWND> {
        win.hwnd().ok().map(|h| HWND(h.0 as *mut _))
    }

    /// Windows keeps this overlay out of screen captures (WDA_EXCLUDEFROMCAPTURE, Windows 10 2004 on).
    pub fn hidden_from_capture(win: &tauri::WebviewWindow) -> bool {
        let Some(h) = hwnd(win) else { return false };
        let mut a = 0u32;
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowDisplayAffinity(h, &mut a) }.is_ok() && a == 0x11
    }
    /// Asked of Windows itself, with its answer.
    pub fn hide_answer(win: &tauri::WebviewWindow) -> String {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
        let Some(h) = hwnd(win) else { return "no window".into() };
        match unsafe { SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) } {
            Ok(()) if hidden_from_capture(win) => "hidden".into(),
            Ok(()) => "said yes, not hidden".into(),
            Err(e) => format!("refused: {e}"),
        }
    }

    /// Never take focus from the game, even when shown or clicked.
    pub fn never_focus(win: &tauri::WebviewWindow) {
        if let Some(h) = hwnd(win) {
            unsafe {
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
            }
        }
    }

    pub fn place(win: &tauri::WebviewWindow, r: (i32, i32, i32, i32)) {
        if let Some(h) = hwnd(win) {
            unsafe {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), r.0, r.1, r.2, r.3, SWP_NOACTIVATE);
            }
        }
    }

    pub fn show(win: &tauri::WebviewWindow) {
        if let Some(h) = hwnd(win) {
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// The screen's colours at 24 places inside this rect.
    pub fn colours(r: (i32, i32, i32, i32)) -> Vec<u32> {
        use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
        let mut out = Vec::with_capacity(24);
        unsafe {
            let dc = GetDC(None);
            if dc.is_invalid() {
                return out;
            }
            for i in 0..24 {
                let (col, row) = (i % 6, i / 6);
                let c = GetPixel(dc, r.0 + r.2 * (2 * col + 1) / 12, r.1 + r.3 * (2 * row + 1) / 8);
                if c.0 != u32::MAX {
                    out.push(c.0);
                }
            }
            ReleaseDC(None, dc);
        }
        out
    }

    /// Only these parts of the window are drawn (none: nothing of it).
    pub fn cut(win: &tauri::WebviewWindow, rects: &[[i32; 4]]) {
        use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn};
        let Some(h) = hwnd(win) else { return };
        unsafe {
            let all = CreateRectRgn(0, 0, 0, 0);
            for r in rects.iter().take(64) {
                let one = CreateRectRgn(r[0], r[1], r[0] + r[2].max(0), r[1] + r[3].max(0));
                CombineRgn(Some(all), Some(all), Some(one), RGN_OR);
                let _ = DeleteObject(one.into());
            }
            // (the region is Windows' from here on)
            if SetWindowRgn(h, Some(all), true) == 0 {
                let _ = DeleteObject(all.into());
            }
        }
    }

    pub fn hide(win: &tauri::WebviewWindow) {
        if let Some(h) = hwnd(win) {
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

/// Linux and macOS: Tauri's own window calls (unfocusable, always on top, click-through once shown).
#[cfg(not(windows))]
mod win_ops {
    pub fn hidden_from_capture(_win: &tauri::WebviewWindow) -> bool {
        true
    }
    pub fn hide_answer(_win: &tauri::WebviewWindow) -> String {
        String::new()
    }

    pub fn cut(_win: &tauri::WebviewWindow, _rects: &[[i32; 4]]) {}

    pub fn never_focus(win: &tauri::WebviewWindow) {
        let _ = win.set_focusable(false);
    }

    /// `r` is in the units the source window's rect comes in: points on macOS (kCGWindowBounds),
    /// so a Retina screen (2 pixels a point) doesn't halve the overlays' place and size; pixels on Linux.
    #[cfg(target_os = "macos")]
    pub fn place(win: &tauri::WebviewWindow, r: (i32, i32, i32, i32)) {
        use tauri::{LogicalPosition, LogicalSize};
        let _ = win.set_position(LogicalPosition::new(r.0 as f64, r.1 as f64));
        let _ = win.set_size(LogicalSize::new(r.2.max(1) as f64, r.3.max(1) as f64));
        let _ = win.set_always_on_top(true);
    }

    #[cfg(not(target_os = "macos"))]
    pub fn place(win: &tauri::WebviewWindow, r: (i32, i32, i32, i32)) {
        use tauri::{PhysicalPosition, PhysicalSize};
        let _ = win.set_position(PhysicalPosition::new(r.0, r.1));
        let _ = win.set_size(PhysicalSize::new(r.2.max(1) as u32, r.3.max(1) as u32));
        let _ = win.set_always_on_top(true);
    }

    pub fn show(win: &tauri::WebviewWindow) {
        let _ = win.show();
        let _ = win.set_ignore_cursor_events(true);
    }

    pub fn hide(win: &tauri::WebviewWindow) {
        let _ = win.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F269: a solid grey box over the game is told from a clear window, and from a picture that is one colour itself.
    #[test]
    fn f269_a_solid_overlay_window_is_noticed() {
        let game: Vec<u32> = (0..24).map(|i| 0x102030 + i * 7).collect();
        let (grey, black) = (vec![0x2b2b2b; 24], vec![0; 24]);
        assert_eq!(glass(&grey, &game), Glass::Solid);
        assert_eq!(glass(&game, &game), Glass::Clear);
        assert_eq!(glass(&black, &black), Glass::Unsure, "a loading page");
        assert_eq!(glass(&grey, &grey), Glass::Unsure);
        assert_eq!(glass(&[], &[]), Glass::Unsure);
        let mut few = grey.clone();
        few[3] = 1;
        assert_eq!(glass(&grey, &few), Glass::Unsure, "one place changed by itself");
    }
}
