//! Remote Play's stream numbers (Streaming → "Show stream statistics"), counted the same way in every
//! app: the stream code counts what happens as it happens (`StreamMeter`, lock-free), and a
//! `snapshot` about once a second turns the counts into rates for the line shown over the preview
//! (`StreamStats::line`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde::Serialize;

/// The stream over the last stretch of time (rates) and since it started (totals).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StreamStats {
    /// pictures per second as they arrived from the network, as the decoder turned them into
    /// pictures, and as they went on to the preview
    pub fps_received: f64,
    pub fps_decoded: f64,
    pub fps_shown: f64,
    /// the decoder's average time per picture (ms)
    pub decode_ms: f64,
    /// pictures lost on the way (the network) and pictures the decoder couldn't read, since the start
    pub lost: u64,
    pub bad: u64,
    /// what arrived, in kbit/s
    pub kbps: f64,
    pub width: u32,
    pub height: u32,
    /// "H.264" | "H.265"
    pub codec: String,
    /// the decoder in use ("OpenH264", "Media Foundation (GPU)", "MediaCodec" …)
    pub decoder: String,
}

impl StreamStats {
    /// The line over the preview: numbers and units, the same in every language
    /// ("60/60/30 fps · decode 4.1 ms · lost 0 · bad 0 · 14800 kbps · 1920×1080 H.264 OpenH264").
    pub fn line(&self) -> String {
        let mut s = format!(
            "{:.0}/{:.0}/{:.0} fps · decode {:.1} ms · lost {} · bad {} · {:.0} kbps",
            self.fps_received,
            self.fps_decoded,
            self.fps_shown,
            self.decode_ms,
            self.lost,
            self.bad,
            self.kbps
        );
        if self.width > 0 && self.height > 0 {
            s.push_str(&format!(" · {}×{}", self.width, self.height));
        }
        for part in [&self.codec, &self.decoder] {
            if !part.is_empty() {
                s.push(' ');
                s.push_str(part);
            }
        }
        s
    }
}

/// The counts behind `StreamStats`, kept by the stream's threads as they go (each call is a few
/// atomic adds: cheap on the threads that receive and decode).
#[derive(Default)]
pub struct StreamMeter {
    received: AtomicU64,
    bytes: AtomicU64,
    decoded: AtomicU64,
    decode_us: AtomicU64,
    shown: AtomicU64,
    lost: AtomicU64,
    bad: AtomicU64,
    /// width << 32 | height
    size: AtomicU64,
    names: Mutex<(String, String)>,
    last: Mutex<Option<(Instant, [u64; 5])>>,
}

impl StreamMeter {
    pub fn new() -> Self {
        Self::default()
    }
    /// An encoded picture of `bytes` arrived.
    pub fn received(&self, bytes: usize) {
        self.received.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }
    /// The decoder made a `width` × `height` picture in `micros`.
    pub fn decoded(&self, micros: u64, width: u32, height: u32) {
        self.decoded.fetch_add(1, Ordering::Relaxed);
        self.decode_us.fetch_add(micros, Ordering::Relaxed);
        self.size.store((width as u64) << 32 | height as u64, Ordering::Relaxed);
    }
    /// A picture went on to the preview.
    pub fn shown(&self) {
        self.shown.fetch_add(1, Ordering::Relaxed);
    }
    /// `n` pictures were lost on the way.
    pub fn lost(&self, n: u64) {
        self.lost.fetch_add(n, Ordering::Relaxed);
    }
    /// The decoder couldn't read a picture.
    pub fn bad(&self) {
        self.bad.fetch_add(1, Ordering::Relaxed);
    }
    /// The codec and the decoder in use, as the line names them.
    pub fn set_names(&self, codec: &str, decoder: &str) {
        *self.names.lock().unwrap_or_else(|e| e.into_inner()) = (codec.to_string(), decoder.to_string());
    }

    /// The rates since the last snapshot (the first: since the meter was made, as zero rates) and the
    /// totals. Meant to be taken about once a second, by one reader.
    pub fn snapshot(&self) -> StreamStats {
        let now = Instant::now();
        let counts = [&self.received, &self.bytes, &self.decoded, &self.decode_us, &self.shown].map(|a| a.load(Ordering::Relaxed));
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let (secs, d) = match *last {
            Some((t, before)) => (now.duration_since(t).as_secs_f64(), std::array::from_fn::<u64, 5, _>(|i| counts[i].saturating_sub(before[i]))),
            None => (0.0, [0; 5]),
        };
        *last = Some((now, counts));
        let rate = |n: u64| if secs > 0.0 { n as f64 / secs } else { 0.0 };
        let size = self.size.load(Ordering::Relaxed);
        let (codec, decoder) = self.names.lock().unwrap_or_else(|e| e.into_inner()).clone();
        StreamStats {
            fps_received: rate(d[0]),
            fps_decoded: rate(d[2]),
            fps_shown: rate(d[4]),
            decode_ms: if d[2] > 0 { d[3] as f64 / d[2] as f64 / 1000.0 } else { 0.0 },
            lost: self.lost.load(Ordering::Relaxed),
            bad: self.bad.load(Ordering::Relaxed),
            kbps: rate(d[1] * 8) / 1000.0,
            width: (size >> 32) as u32,
            height: size as u32,
            codec,
            decoder,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_turns_counts_into_rates() {
        let m = StreamMeter::new();
        let first = m.snapshot();
        assert_eq!((first.fps_received, first.kbps), (0.0, 0.0), "nothing to measure yet");
        for _ in 0..30 {
            m.received(12_500);
            m.decoded(4000, 1920, 1080);
        }
        m.shown();
        m.lost(2);
        m.bad();
        m.set_names("H.264", "OpenH264");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let s = m.snapshot();
        assert!(s.fps_received > 30.0 && s.fps_received <= 150.0, "{}", s.fps_received);
        assert_eq!(s.fps_received, s.fps_decoded);
        assert!((s.decode_ms - 4.0).abs() < 1e-9);
        assert!(s.kbps > 0.0);
        assert_eq!((s.lost, s.bad, s.width, s.height), (2, 1, 1920, 1080));
        // (the next stretch starts from here: no new pictures, no rate; the totals stay)
        let again = m.snapshot();
        assert_eq!((again.fps_received, again.decode_ms, again.lost), (0.0, 0.0, 2));
    }

    #[test]
    fn the_line_is_numbers_and_units() {
        let s = StreamStats {
            fps_received: 59.6,
            fps_decoded: 59.6,
            fps_shown: 30.0,
            decode_ms: 4.14,
            lost: 3,
            bad: 1,
            kbps: 14_800.0,
            width: 1920,
            height: 1080,
            codec: "H.264".into(),
            decoder: "OpenH264".into(),
        };
        assert_eq!(s.line(), "60/60/30 fps · decode 4.1 ms · lost 3 · bad 1 · 14800 kbps · 1920×1080 H.264 OpenH264");
        assert_eq!(StreamStats::default().line(), "0/0/0 fps · decode 0.0 ms · lost 0 · bad 0 · 0 kbps");
    }
}
