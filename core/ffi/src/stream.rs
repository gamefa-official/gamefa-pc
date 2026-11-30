//! Remote Play's stream numbers for the phone apps (Streaming → "Show stream statistics"), counted
//! and worded as the desktop does (the core's stream.rs): the app's stream code tells a
//! `StreamMeter` what happens, takes a `snapshot` about once a second and shows its `line`.

use vi_translator_core::stream;

/// The stream over the last stretch of time (rates) and since it started (totals).
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct StreamStats {
    /// pictures per second as they arrived, as the decoder made them, as they went to the preview
    pub fps_received: f64,
    pub fps_decoded: f64,
    pub fps_shown: f64,
    /// the decoder's average time per picture (ms)
    pub decode_ms: f64,
    /// pictures lost on the way and pictures the decoder couldn't read, since the start
    pub lost: u64,
    pub bad: u64,
    /// what arrived, in kbit/s
    pub kbps: f64,
    pub width: u32,
    pub height: u32,
    /// "H.264" | "H.265"
    pub codec: String,
    /// the decoder in use ("MediaCodec", "VideoToolbox" …)
    pub decoder: String,
}

impl From<stream::StreamStats> for StreamStats {
    fn from(s: stream::StreamStats) -> Self {
        StreamStats {
            fps_received: s.fps_received,
            fps_decoded: s.fps_decoded,
            fps_shown: s.fps_shown,
            decode_ms: s.decode_ms,
            lost: s.lost,
            bad: s.bad,
            kbps: s.kbps,
            width: s.width,
            height: s.height,
            codec: s.codec,
            decoder: s.decoder,
        }
    }
}

impl From<StreamStats> for stream::StreamStats {
    fn from(s: StreamStats) -> Self {
        stream::StreamStats {
            fps_received: s.fps_received,
            fps_decoded: s.fps_decoded,
            fps_shown: s.fps_shown,
            decode_ms: s.decode_ms,
            lost: s.lost,
            bad: s.bad,
            kbps: s.kbps,
            width: s.width,
            height: s.height,
            codec: s.codec,
            decoder: s.decoder,
        }
    }
}

/// The line over the preview, the same in every app and language
/// ("60/60/30 fps · decode 4.1 ms · lost 0 · bad 0 · 14800 kbps · 1920×1080 H.264 MediaCodec").
#[uniffi::export]
pub fn stream_stats_line(stats: StreamStats) -> String {
    stream::StreamStats::from(stats).line()
}

/// The counts behind `StreamStats`, told by the app's stream code as it goes (any thread; each call
/// is a few atomic adds).
#[derive(uniffi::Object, Default)]
pub struct StreamMeter(stream::StreamMeter);

#[uniffi::export]
impl StreamMeter {
    #[uniffi::constructor]
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self::default())
    }
    /// An encoded picture of `bytes` arrived.
    pub fn received(&self, bytes: u64) {
        self.0.received(bytes as usize);
    }
    /// The decoder made a `width` × `height` picture in `micros`.
    pub fn decoded(&self, micros: u64, width: u32, height: u32) {
        self.0.decoded(micros, width, height);
    }
    /// A picture went on to the preview.
    pub fn shown(&self) {
        self.0.shown();
    }
    /// `count` pictures were lost on the way.
    pub fn lost(&self, count: u64) {
        self.0.lost(count);
    }
    /// The decoder couldn't read a picture.
    pub fn bad(&self) {
        self.0.bad();
    }
    /// The codec ("H.264", "H.265") and the decoder in use, as the line names them.
    pub fn set_names(&self, codec: String, decoder: String) {
        self.0.set_names(&codec, &decoder);
    }
    /// The rates since the last snapshot and the totals (take one about once a second).
    pub fn snapshot(&self) -> StreamStats {
        self.0.snapshot().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_and_the_line_are_the_cores() {
        let m = StreamMeter::new();
        m.received(10_000);
        m.decoded(3000, 1280, 720);
        m.set_names("H.264".into(), "MediaCodec".into());
        let s = m.snapshot();
        assert_eq!((s.width, s.height, s.codec.as_str()), (1280, 720, "H.264"));
        assert!(stream_stats_line(s).ends_with("1280×720 H.264 MediaCodec"));
    }
}
