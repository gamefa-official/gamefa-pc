//! Debugging: a video file, or a recording the app saved (a folder of debug frames), as the picture
//! source ("video:<path>"). It plays at its own pace into the app's reading as a game would, and is
//! paused, sought and stepped a picture at a time from the Debug tab, so the translations can be seen on
//! any moment of it. Paused, the same picture keeps coming (as a paused game's does), so its text is
//! still read and shown.
//!
//! Video files are decoded by Media Foundation (Windows: MP4, MOV, MKV, WMV … whatever Windows plays);
//! a recording folder's PNG files play on every system.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use serde::Serialize;

use crate::capture::Shared;

pub const PREFIX: &str = "video:";

/// What the Debug tab shows of the player.
#[derive(Serialize, Clone)]
pub struct State {
    /// the file or folder playing ("" = none)
    pub path: String,
    /// "video" (a file) or "frames" (a recording folder)
    pub kind: &'static str,
    pub pos_ms: u64,
    pub dur_ms: u64,
    pub playing: bool,
    pub rate: f64,
    pub w: u32,
    pub h: u32,
    /// why it can't play ("" = fine)
    pub error: String,
}

const NONE: State = State { path: String::new(), kind: "", pos_ms: 0, dur_ms: 0, playing: false, rate: 1.0, w: 0, h: 0, error: String::new() };

/// What the Debug tab asks the player to do.
#[derive(serde::Deserialize, Clone, Copy, Debug)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Cmd {
    Play,
    Pause,
    Toggle,
    /// go to this moment (ms)
    Seek { ms: u64 },
    /// this many pictures on (or back, negative)
    Step { frames: i32 },
    /// play at this speed (1 = as recorded)
    Rate { rate: f64 },
}

struct Ctl {
    state: State,
    cmds: Vec<Cmd>,
}

static CTL: Mutex<Ctl> = Mutex::new(Ctl { state: NONE, cmds: Vec::new() });

pub fn state() -> State {
    CTL.lock().unwrap().state.clone()
}

pub fn control(cmd: Cmd) {
    let mut c = CTL.lock().unwrap();
    // (a slider dragged: only the last place counts)
    if matches!(cmd, Cmd::Seek { .. }) {
        c.cmds.retain(|x| !matches!(x, Cmd::Seek { .. }));
    }
    c.cmds.push(cmd);
}

/// One picture of the clip: when it is (ms from the start) and its RGBA pixels.
struct Frame {
    ts: u64,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

trait Clip {
    fn dur_ms(&self) -> u64;
    /// After this, `next` gives a picture at or before `ms` first (a video: its key picture before it).
    fn seek(&mut self, ms: u64) -> Result<()>;
    /// The next picture (None: the end).
    fn next(&mut self) -> Result<Option<Frame>>;
}

// ------------------------------------------------------------------------------- a recording's frames

/// A folder of frames the app saved ("frame_00012_0001337ms.png"): each at the time in its name.
struct Frames {
    files: Vec<(u64, PathBuf)>,
    at: usize,
}

impl Frames {
    fn open(dir: &Path) -> Result<Self> {
        let mut timed = true;
        let mut files: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
            .map(|p| {
                let ms = p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit('_').next()).and_then(|t| t.strip_suffix("ms")).and_then(|t| t.parse().ok());
                timed &= ms.is_some();
                (ms.unwrap_or(0), p)
            })
            .collect();
        if files.is_empty() {
            return Err(anyhow!("no PNG pictures in {}", dir.display()));
        }
        if timed {
            files.sort();
        } else {
            // other PNG files: one every 100 ms, in name order
            files.sort_by(|a, b| a.1.cmp(&b.1));
            for (i, f) in files.iter_mut().enumerate() {
                f.0 = i as u64 * 100;
            }
        }
        Ok(Self { files, at: 0 })
    }
}

impl Clip for Frames {
    fn dur_ms(&self) -> u64 {
        self.files.last().map_or(0, |f| f.0)
    }
    fn seek(&mut self, ms: u64) -> Result<()> {
        self.at = self.files.partition_point(|f| f.0 <= ms).saturating_sub(1);
        Ok(())
    }
    fn next(&mut self) -> Result<Option<Frame>> {
        let Some((ts, path)) = self.files.get(self.at) else { return Ok(None) };
        self.at += 1;
        let img = image::open(path).with_context(|| path.display().to_string())?.into_rgba8();
        let (w, h) = img.dimensions();
        Ok(Some(Frame { ts: *ts, w, h, rgba: img.into_raw() }))
    }
}

// ------------------------------------------------------------------------------- a video file

#[cfg(windows)]
mod mf {
    use super::*;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows::Win32::System::Variant::VT_I8;
    use windows::core::{GUID, HSTRING, Interface};

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    pub struct Video {
        reader: IMFSourceReader,
        w: u32,
        h: u32,
        stride: i32,
        dur: u64,
    }

    impl Video {
        pub fn open(path: &Path) -> Result<Self> {
            unsafe {
                if !crate::gamefa_start::has_media() {
                    return Err(anyhow!("This Windows has no Media Foundation (a Windows \"N\" edition): add Microsoft's free Media Feature Pack in Settings › Apps › Optional features, then restart"));
                }
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, MFSTARTUP_FULL).context("Media Foundation")?;
                let mut attrs = None;
                MFCreateAttributes(&mut attrs, 1)?;
                let attrs = attrs.ok_or_else(|| anyhow!("no attributes"))?;
                // (turned into RGB by Media Foundation itself, whatever the video's own format)
                attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
                let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)
                    .map_err(|e| anyhow!("Windows can't open this video: {}", e.message()))?;
                reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                reader.SetStreamSelection(VIDEO, true)?;
                let mt = MFCreateMediaType()?;
                mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                reader.SetCurrentMediaType(VIDEO, None, &mt).map_err(|e| anyhow!("no picture in this video: {}", e.message()))?;
                let dur = reader
                    .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                    .map(|pv| pv.Anonymous.Anonymous.Anonymous.uhVal / 10_000)
                    .unwrap_or(0);
                let mut v = Self { reader, w: 0, h: 0, stride: 0, dur };
                v.read_type()?;
                Ok(v)
            }
        }

        fn read_type(&mut self) -> Result<()> {
            unsafe {
                let t = self.reader.GetCurrentMediaType(VIDEO)?;
                let size = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
                self.w = (size >> 32) as u32;
                self.h = size as u32;
                self.stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(self.w as i32 * 4);
            }
            Ok(())
        }

        /// The sample's picture as RGBA, top row first.
        fn picture(&self, sample: &IMFSample) -> Result<Vec<u8>> {
            let (w, h) = (self.w as usize, self.h as usize);
            let mut out = vec![0u8; w * h * 4];
            // rows from `top`, `pitch` bytes apart (negative: the picture is stored bottom-up)
            let copy = |top: *const u8, pitch: isize, out: &mut [u8]| {
                for y in 0..h {
                    let row = unsafe { std::slice::from_raw_parts(top.offset(y as isize * pitch), w * 4) };
                    for (o, p) in out[y * w * 4..(y + 1) * w * 4].chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                        o.copy_from_slice(&[p[2], p[1], p[0], 255]);
                    }
                }
            };
            unsafe {
                let buf = sample.ConvertToContiguousBuffer()?;
                if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                    let (mut p, mut pitch) = (std::ptr::null_mut(), 0i32);
                    b2.Lock2D(&mut p, &mut pitch)?;
                    copy(p, pitch as isize, &mut out);
                    b2.Unlock2D()?;
                } else {
                    let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
                    buf.Lock(&mut p, None, Some(&mut len))?;
                    let pitch = self.stride as isize;
                    if pitch.unsigned_abs() * h <= len as usize {
                        let top = if pitch < 0 { p.offset(-pitch * (h as isize - 1)) } else { p };
                        copy(top, pitch, &mut out);
                    }
                    buf.Unlock()?;
                }
            }
            Ok(out)
        }
    }

    impl Clip for Video {
        fn dur_ms(&self) -> u64 {
            self.dur
        }
        fn seek(&mut self, ms: u64) -> Result<()> {
            unsafe {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt = VT_I8;
                (*pv.Anonymous.Anonymous).Anonymous.hVal = ms as i64 * 10_000;
                self.reader.SetCurrentPosition(&GUID::zeroed(), &pv)?;
            }
            Ok(())
        }
        fn next(&mut self) -> Result<Option<Frame>> {
            loop {
                let (mut flags, mut ts, mut sample) = (0u32, 0i64, None);
                unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))? };
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    self.read_type()?;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(None);
                }
                if let Some(s) = sample {
                    let rgba = self.picture(&s)?;
                    return Ok(Some(Frame { ts: ts.max(0) as u64 / 10_000, w: self.w, h: self.h, rgba }));
                }
            }
        }
    }
}

fn open(path: &str) -> Result<(Box<dyn Clip>, &'static str)> {
    let p = Path::new(path);
    if p.is_dir() {
        return Ok((Box::new(Frames::open(p)?), "frames"));
    }
    if !p.is_file() {
        return Err(anyhow!("not found: {path}"));
    }
    #[cfg(windows)]
    return Ok((Box::new(mf::Video::open(p)?), "video"));
    #[cfg(not(windows))]
    Err(anyhow!("video files play on Windows only; a recording folder (saved frames) plays here too"))
}

// ------------------------------------------------------------------------------- the player

pub struct VideoCapture {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl VideoCapture {
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }
    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.handle.join();
        let mut c = CTL.lock().unwrap();
        c.state = State { rate: c.state.rate, ..NONE };
        c.cmds.clear();
    }
}

/// The picture at `ms`: from the clip's picture at or before it (after a seek), on to the last one not
/// after it. Returns it and the one after it (not due yet).
fn frame_at(clip: &mut dyn Clip, ms: u64) -> Result<(Option<Frame>, Option<Frame>)> {
    clip.seek(ms)?;
    let mut cur = clip.next()?;
    loop {
        match clip.next()? {
            Some(n) if n.ts <= ms => cur = Some(n),
            n => return Ok((cur, n)),
        }
    }
}

pub fn start(path: String, shared: Arc<Shared>) -> VideoCapture {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let handle = std::thread::spawn(move || play(&path, &shared, &s2));
    VideoCapture { stop, handle }
}

fn play(path: &str, shared: &Shared, stop: &AtomicBool) {
    let name = Path::new(path).file_name().map_or(path.to_string(), |n| n.to_string_lossy().into_owned());
    let fail = |e: anyhow::Error| {
        shared.set_status(format!("Can't play \"{name}\": {e:#}"));
        CTL.lock().unwrap().state.error = format!("{e:#}");
    };
    let (mut clip, kind) = match open(path) {
        Ok(c) => c,
        Err(e) => {
            CTL.lock().unwrap().state = State { path: path.to_string(), ..NONE };
            fail(e);
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100));
            }
            return;
        }
    };
    let mut rate = {
        let mut c = CTL.lock().unwrap();
        let rate = if c.state.rate > 0.0 { c.state.rate } else { 1.0 };
        c.state = State { path: path.to_string(), kind, dur_ms: clip.dur_ms(), playing: true, rate, ..NONE };
        c.cmds.clear();
        rate
    };
    shared.set_status(if kind == "frames" { format!("Playing the recording \"{name}\"") } else { format!("Playing the video \"{name}\"") });
    let (mut cur, mut pending) = frame_at(clip.as_mut(), 0).unwrap_or_else(|e| {
        fail(e);
        (None, None)
    });
    let mut playing = true;
    // the clock: the clip's `base_ms` at `base_at`, then on at `rate`
    let at = |cur: &Option<Frame>| cur.as_ref().map_or(0, |f| f.ts);
    let (mut base_ms, mut base_at) = (at(&cur), Instant::now());
    let long_ago = Instant::now() - Duration::from_secs(1);
    let (mut last_full, mut last_preview) = (long_ago, long_ago);
    let mut fresh = true; // a picture not shown in the preview yet
    let mut frame_ms = 33u64; // a picture's length (from the clip's own times)
    while !stop.load(Ordering::Relaxed) {
        let cmds = std::mem::take(&mut CTL.lock().unwrap().cmds);
        for cmd in cmds {
            let mut to = None;
            match cmd {
                Cmd::Play | Cmd::Toggle if !playing => {
                    playing = true;
                    // (at the end: from the start again)
                    if pending.is_none() {
                        to = Some(0);
                    }
                }
                Cmd::Pause | Cmd::Toggle => playing = false,
                Cmd::Play => {}
                Cmd::Seek { ms } => to = Some(ms.min(clip.dur_ms())),
                Cmd::Step { frames } if frames > 0 => {
                    playing = false;
                    // (on: the pictures after this one, as they come)
                    for _ in 0..frames {
                        let Some(n) = pending.take() else { break };
                        frame_ms = n.ts.saturating_sub(at(&cur)).clamp(1, 1000);
                        cur = Some(n);
                        fresh = true;
                        pending = clip.next().unwrap_or_else(|e| {
                            fail(e);
                            None
                        });
                    }
                }
                Cmd::Step { frames } => {
                    playing = false;
                    to = Some(at(&cur).saturating_sub(frame_ms * frames.unsigned_abs() as u64));
                }
                Cmd::Rate { rate: r } => rate = r.clamp(0.05, 16.0),
            }
            if let Some(ms) = to {
                match frame_at(clip.as_mut(), ms) {
                    Ok((c, n)) => {
                        if c.is_some() {
                            cur = c;
                        }
                        pending = n;
                        fresh = true;
                    }
                    Err(e) => fail(e),
                }
            }
            (base_ms, base_at) = (at(&cur), Instant::now());
        }
        // playing: on to the picture due now (pictures the reading can't keep up with are skipped)
        if playing {
            let due = base_ms + (base_at.elapsed().as_secs_f64() * 1000.0 * rate) as u64;
            while pending.as_ref().is_some_and(|n| n.ts <= due) {
                let n = pending.take().unwrap();
                frame_ms = n.ts.saturating_sub(at(&cur)).clamp(1, 1000);
                cur = Some(n);
                fresh = true;
                pending = clip.next().unwrap_or_else(|e| {
                    fail(e);
                    None
                });
            }
            if pending.is_none() {
                playing = false; // the end: it stays on the last picture
            }
        }
        {
            let mut c = CTL.lock().unwrap();
            c.state.playing = playing;
            c.state.rate = rate;
            if let Some(f) = &cur {
                c.state.pos_ms = f.ts;
                (c.state.w, c.state.h) = (f.w, f.h);
            }
        }
        if let Some(f) = &cur {
            // the reading gets the picture at its own rate, paused too (a paused game's picture keeps coming)
            if shared.full_due(last_full) {
                last_full = Instant::now();
                shared.put_full(f.w, f.h, f.rgba.clone());
            }
            if shared.preview_due(last_preview) && (fresh || last_preview.elapsed() > Duration::from_millis(500)) {
                last_preview = Instant::now();
                fresh = false;
                shared.put_preview(crate::capture::shrink(&f.rgba, f.w, f.h, (f.w * 4) as usize, false));
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

/// Debugging: the recordings the app saved, newest first: (name, folder, pictures).
pub fn recordings(dir: &Path) -> Vec<(String, String, usize)> {
    let pngs = |p: &Path| std::fs::read_dir(p).map(|d| d.filter_map(|f| f.ok()).filter(|f| f.path().extension().is_some_and(|x| x == "png")).count()).unwrap_or(0);
    let mut out: Vec<(String, String, usize)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().to_string_lossy().into_owned(), pngs(&e.path())))
        .filter(|r| r.2 > 0)
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}
