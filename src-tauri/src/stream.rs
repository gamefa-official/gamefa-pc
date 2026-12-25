//! Remote Play's picture into the app, the same for the PS5 (ps5.rs) and the Xbox (xbox_native.rs),
//! as the Streaming settings say: which decoder (`decoder`), where the conversions for the preview
//! and the reading happen (`Out`: on the decoder's thread as always, or on a worker of their own),
//! how often a picture becomes a frame for reading (`Shared::stream_full_due`), and the stream's
//! numbers over the preview (`Metered`, `Ticker`). Every setting's default is the stream as it was.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use vi_translator_core::config::Config;
use vi_translator_core::stream::StreamMeter;
use vi_translator_ps as ps;
use ps::decode::{Decoded, VideoDecoder};
use ps::play::I420;

use crate::capture::{Shared, YuvColor, YuvFrame};

/// The Streaming settings as the stream uses them (from config.json: `Config::stream_*`).
#[derive(Clone, Debug, PartialEq)]
pub struct StreamOpts {
    pub stats: bool,
    pub threaded: bool,
    pub read_fps: u32,
    pub hardware: bool,
    pub h265: bool,
    pub fps: u32,
    /// kbit/s as asked of the console (`Config::stream_bitrate`)
    pub bitrate: u32,
    /// each console's stream height (`Config::ps5_resolution`, `Config::xbox_resolution`)
    pub ps5_resolution: u32,
    pub xbox_resolution: u32,
    pub fast_recovery: bool,
}

impl Default for StreamOpts {
    fn default() -> Self {
        let mut c = Config::default();
        c.normalize();
        StreamOpts::from(&c)
    }
}

impl StreamOpts {
    pub fn from(c: &Config) -> Self {
        StreamOpts {
            stats: c.stream_stats,
            threaded: c.stream_threaded,
            read_fps: c.stream_read_fps,
            hardware: c.stream_decoder == "hardware",
            h265: c.stream_codec == "h265",
            fps: if c.stream_fps == 0 { c.default_stream_fps() } else { c.stream_fps },
            bitrate: c.stream_bitrate(),
            ps5_resolution: c.ps5_resolution(),
            xbox_resolution: c.xbox_resolution(),
            fast_recovery: c.stream_fast_recovery,
        }
    }

    /// The settings a stream is started with: changing one starts it again (the numbers and the
    /// reading rate apply while it plays).
    /// (`xbox`: the Xbox's stream, which has its own resolution and none of the PS5's network settings)
    pub fn restart_key(&self, xbox: bool) -> (bool, bool, bool, u32, u32, u32, bool) {
        if xbox {
            (self.threaded, self.hardware, false, 0, 0, self.xbox_resolution, self.fast_recovery)
        } else {
            (self.threaded, self.hardware, self.h265, self.fps, self.bitrate, self.ps5_resolution, self.fast_recovery)
        }
    }

    /// The console's stream height.
    pub fn resolution(&self, xbox: bool) -> u32 {
        if xbox { self.xbox_resolution } else { self.ps5_resolution }
    }

    /// (width, height) of the console's stream
    pub fn size(&self, xbox: bool) -> (u32, u32) {
        if self.resolution(xbox) == 720 { (1280, 720) } else { (1920, 1080) }
    }
}

/// The decoder for the settings, counted by `meter`, and whether the stream is H.265: the graphics
/// chip's when chosen and there (else OpenH264, saying why), and H.265 only with the graphics chip's
/// decoder for it (OpenH264 has none: else H.264, saying why). `h265`: the console can send H.265 (the PS5; the Xbox sends H.264).
pub fn decoder(opts: &StreamOpts, h265: bool, meter: Arc<StreamMeter>, log: &dyn Fn(&str)) -> Result<(Box<dyn VideoDecoder>, bool), String> {
    let (w, h) = opts.size(!h265);
    let mut use_h265 = h265 && opts.h265;
    if use_h265 && !opts.hardware {
        log("the software decoder (OpenH264) has no H.265: the stream is H.264 (H.265 needs Video decoder: Hardware)");
        use_h265 = false;
    }
    let opened = if use_h265 {
        match ps::decode::open(true, true, w, h) {
            Ok(d) => Ok(d),
            Err(why) => {
                log(&format!("H.265 needs the graphics chip's decoder ({why}): the stream is H.264"));
                use_h265 = false;
                ps::decode::open(opts.hardware, false, w, h)
            }
        }
    } else {
        ps::decode::open(opts.hardware, false, w, h)
    };
    let (dec, why) = opened?;
    if let Some(why) = why {
        log(&why);
    }
    meter.set_names(if use_h265 { "H.265" } else { "H.264" }, dec.name());
    Ok((Box::new(Metered { inner: dec, meter }), use_h265))
}

/// A decoder whose pictures are counted (Streaming → stream statistics): what arrived, what came
/// out and how long it took, what it couldn't read.
pub struct Metered {
    inner: Box<dyn VideoDecoder>,
    meter: Arc<StreamMeter>,
}

impl VideoDecoder for Metered {
    fn decode(&mut self, data: &[u8], want: bool) -> Result<Decoded, String> {
        self.meter.received(data.len());
        let t = Instant::now();
        let r = self.inner.decode(data, want);
        let us = t.elapsed().as_micros() as u64;
        match &r {
            Ok(Decoded::Picture(f)) => self.meter.decoded(us, f.w, f.h),
            Ok(Decoded::Skipped { w, h }) => self.meter.decoded(us, *w, *h),
            Ok(Decoded::Nothing) => {}
            Err(_) => self.meter.bad(),
        }
        r
    }
    fn name(&self) -> &'static str {
        self.inner.name()
    }
}

/// The conversions of a stream picture: YUY2 for the preview (at the preview rate) and RGBA for the
/// reading (at the stream's reading rate).
struct Conv {
    shared: Arc<Shared>,
    color: YuvColor,
    /// the PS5's picture is studio range twice over (play::i420_to_yuy2)
    stretch: bool,
    times: Mutex<(Instant, Instant)>,
    meter: Arc<StreamMeter>,
}

impl Conv {
    /// Is a full frame or a preview frame due now?
    fn due(&self) -> bool {
        let t = self.times.lock().unwrap();
        self.shared.stream_full_due(t.0) || self.shared.preview_due(t.1)
    }

    fn convert(&self, f: I420) {
        let (full, preview) = {
            let t = self.times.lock().unwrap();
            (self.shared.stream_full_due(t.0), self.shared.preview_due(t.1))
        };
        if !full && !preview {
            return;
        }
        let yuy2 = ps::play::i420_to_yuy2(&f, self.stretch);
        let w = f.w & !1;
        let mut t = self.times.lock().unwrap();
        if full {
            t.0 = Instant::now();
            self.shared.put_full(w, f.h, crate::capture::yuy2_to_rgba(&yuy2, w, f.h, self.color));
        }
        if preview {
            t.1 = Instant::now();
            self.shared.put_preview_yuv(YuvFrame { w, h: f.h, color: self.color, data: yuy2 });
            self.meter.shown();
        }
    }
}

/// The newest picture waiting for the worker (an older one still waiting is dropped).
#[derive(Default)]
struct Slot {
    pic: Mutex<Option<I420>>,
    ready: Condvar,
    stop: AtomicBool,
}

/// Where a stream's decoded pictures go: converted on the decoder's thread (as always), or — with
/// `stream_threaded` — handed to a worker that converts the newest one, so a slow conversion never
/// holds up the thread that receives the stream.
pub struct Out {
    conv: Arc<Conv>,
    worker: Option<(Arc<Slot>, std::thread::JoinHandle<()>)>,
}

impl Out {
    pub fn new(shared: Arc<Shared>, color: YuvColor, stretch: bool, threaded: bool, meter: Arc<StreamMeter>) -> Self {
        let then = Instant::now() - Duration::from_secs(1);
        let conv = Arc::new(Conv { shared, color, stretch, times: Mutex::new((then, then)), meter });
        let worker = threaded.then(|| {
            let slot = Arc::new(Slot::default());
            let (s, c) = (slot.clone(), conv.clone());
            let t = std::thread::Builder::new().name("stream-convert".into()).spawn(move || worker(s, c)).expect("thread");
            (slot, t)
        });
        Out { conv, worker }
    }

    /// Would a picture be used now? With the worker: asked before a decoded picture is copied out
    /// of the decoder, which then skips the copy when nothing is due. Without it the decoder copies
    /// every picture, as it always did.
    pub fn wanted(&self) -> Option<Box<dyn Fn() -> bool + Send + Sync>> {
        self.worker.as_ref()?;
        let c = self.conv.clone();
        Some(Box::new(move || c.due()))
    }

    pub fn frame(&self, f: I420) {
        match &self.worker {
            None => self.conv.convert(f),
            Some((slot, _)) => {
                *slot.pic.lock().unwrap() = Some(f);
                slot.ready.notify_one();
            }
        }
    }
}

fn worker(slot: Arc<Slot>, conv: Arc<Conv>) {
    loop {
        let pic = {
            let mut p = slot.pic.lock().unwrap();
            while p.is_none() && !slot.stop.load(Ordering::Relaxed) {
                p = slot.ready.wait(p).unwrap();
            }
            if slot.stop.load(Ordering::Relaxed) {
                return;
            }
            p.take()
        };
        if let Some(f) = pic {
            conv.convert(f);
        }
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        if let Some((slot, t)) = self.worker.take() {
            slot.stop.store(true, Ordering::Relaxed);
            slot.ready.notify_all();
            let _ = t.join();
        }
    }
}

/// The stream's numbers for the line over the preview, about once a second while
/// `stream_stats` is on (the losses the stream itself counted, `lost_total`, added in).
pub struct Ticker {
    last: Instant,
    lost: u64,
}

impl Ticker {
    pub fn new() -> Self {
        Ticker { last: Instant::now(), lost: 0 }
    }
    pub fn tick(&mut self, shared: &Shared, meter: &StreamMeter, lost_total: u64) {
        if self.last.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last = Instant::now();
        meter.lost(lost_total.saturating_sub(self.lost));
        self.lost = lost_total;
        let line = meter.snapshot().line();
        *shared.stream_stats.lock().unwrap() = if shared.stream_opts.lock().unwrap().stats { line } else { String::new() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> I420 {
        let (w2, h2) = (w as usize / 2, h as usize / 2);
        I420 { w, h, y: vec![128; (w * h) as usize], u: vec![128; w2 * h2], v: vec![128; w2 * h2], y_stride: w as usize, uv_stride: w2 }
    }

    #[test]
    fn the_defaults_are_gamefas_stream() {
        // (owner 2026-12-06: the graphics card, 30 frames; H.265 1080p as in the core's own test)
        let o = StreamOpts::default();
        assert_eq!(o, StreamOpts { stats: false, threaded: false, read_fps: 0, hardware: true, h265: true, fps: 30, bitrate: 15000, ps5_resolution: 1080, xbox_resolution: 1080, fast_recovery: false });
        assert_eq!((o.size(false), o.size(true)), ((1920, 1080), (1920, 1080)));
        let mut c = Config { ps5_resolution: 720, stream_bitrate_kbps: 0, stream_stats: true, ..Config::default() };
        c.normalize();
        let o2 = StreamOpts::from(&c);
        assert_eq!((o2.size(false), o2.size(true), o2.bitrate), ((1280, 720), (1920, 1080), 10000));
        // (the numbers don't start a stream again; its own resolution does, the other console's doesn't)
        assert_ne!(o.restart_key(false), o2.restart_key(false));
        assert_eq!(o.restart_key(true), o2.restart_key(true));
        assert_eq!(StreamOpts { stats: true, read_fps: 12, ..o.clone() }.restart_key(false), o.restart_key(false));
        // (the PS5's frame rate and bitrate are nothing to the Xbox's stream)
        assert_eq!(StreamOpts { fps: 60, bitrate: 5000, ..o.clone() }.restart_key(true), o.restart_key(true));
    }

    #[test]
    fn the_worker_converts_the_newest_picture() {
        let shared = Arc::new(Shared::default());
        let meter = Arc::new(StreamMeter::new());
        let out = Out::new(shared.clone(), YuvColor { bt709: true, full_range: false }, false, true, meter);
        assert!(out.wanted().is_some_and(|w| w()), "a full frame is due at once");
        out.frame(picture(64, 32));
        let t = Instant::now();
        while shared.latest().is_none() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let f = shared.latest().expect("converted on the worker");
        assert_eq!((f.w, f.h), (64, 32));
        drop(out); // (the worker ends)
        // without the worker: converted at once, and every picture is copied out (no `wanted`)
        let inline = Out::new(shared.clone(), YuvColor { bt709: true, full_range: false }, false, false, Arc::new(StreamMeter::new()));
        assert!(inline.wanted().is_none());
    }

    #[test]
    fn the_reading_rate_is_the_streams_own_when_set() {
        let s = Shared::default();
        s.capture_ms.store(1000 / 60, Ordering::Relaxed);
        let ago = Instant::now() - Duration::from_millis(40);
        assert!(s.stream_full_due(ago), "the capture rate: 60 a second");
        s.stream_read_ms.store(1000 / 12, Ordering::Relaxed);
        assert!(!s.stream_full_due(ago), "12 a second");
    }
}
