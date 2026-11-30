//! Playing the Xbox on this computer: the console's stream ([`crate::transport`]) with its picture
//! decoded (OpenH264, on the CPU, into planes whose layout is known) and handed to the app through
//! [`Screen`], its sound on the speakers and this computer's controllers sent to it (both through
//! SDL, as for the PS5).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::auth::Account;
use crate::input::{self, Gamepad, buttons};
pub use crate::messages::*;
use crate::transport::{Handle, Sink, Stream};
pub use crate::transport::{Stats, Status, has_idr};

/// One decoded picture, 4:2:0: a full-size luma plane and quarter-size chroma planes, each with its
/// own row length.
pub struct I420 {
    pub w: u32,
    pub h: u32,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub y_stride: usize,
    pub uv_stride: usize,
}

/// Where the stream's pictures go (on the decoder's thread).
pub trait Screen: Send + Sync {
    fn frame(&self, f: I420);
    fn log(&self, _level: i32, _text: &str) {}
}

/// What a decoder made of an access unit.
pub enum Decoded {
    /// no picture yet (the decoder waits for more)
    Nothing,
    /// a picture, decoded but not wanted (nothing due: its planes weren't copied out)
    Skipped,
    Picture(I420),
}

/// The picture's decoder: OpenH264 on the CPU by default ([`OpenH264`]), or the app's own (the
/// graphics chip's). Runs on the player's decoder thread.
pub trait Decoder: Send {
    /// One access unit (Annex B). `want`: a picture from it would be used (else it may be left in
    /// the decoder: [`Decoded::Skipped`]).
    fn decode(&mut self, au: &[u8], want: bool) -> Result<Decoded, String>;
}

/// Cisco's OpenH264 on the CPU, into planes whose layout is known.
pub struct OpenH264(openh264::decoder::Decoder);

impl OpenH264 {
    pub fn new() -> Result<Self, String> {
        openh264::decoder::Decoder::new().map(OpenH264).map_err(|e| e.to_string())
    }
}

impl Decoder for OpenH264 {
    fn decode(&mut self, au: &[u8], want: bool) -> Result<Decoded, String> {
        use openh264::formats::YUVSource;
        match self.0.decode(au) {
            Ok(Some(_)) if !want => Ok(Decoded::Skipped),
            Ok(Some(yuv)) => {
                let (w, h) = yuv.dimensions();
                let (ys, us, _) = yuv.strides();
                Ok(Decoded::Picture(I420 {
                    w: w as u32,
                    h: h as u32,
                    y: yuv.y()[..ys * h].to_vec(),
                    u: yuv.u()[..us * h.div_ceil(2)].to_vec(),
                    v: yuv.v()[..us * h.div_ceil(2)].to_vec(),
                    y_stride: ys,
                    uv_stride: us,
                }))
            }
            Ok(None) => Ok(Decoded::Nothing),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// How the player decodes and recovers (Streaming). The default is the player as it always was.
#[derive(Default)]
pub struct Options {
    /// the app's decoder (None: OpenH264)
    pub decoder: Option<Box<dyn Decoder>>,
    /// is a picture wanted now (None: always)? Asked before each decoded picture is copied out.
    pub wanted: Option<Box<dyn Fn() -> bool + Send>>,
    /// after a loss, a whole picture is asked for at once ([`Handle::set_fast_recovery`])
    pub fast_recovery: bool,
}

/// What the player chose, read while it plays.
pub struct Settings {
    pub sound: AtomicBool,
    /// 0–100
    pub volume: AtomicU32,
    /// this computer's controllers play on the console
    pub controllers: AtomicBool,
}

impl Settings {
    pub fn new(sound: bool, volume: u32, controllers: bool) -> Self {
        Settings { sound: AtomicBool::new(sound), volume: AtomicU32::new(volume.min(100)), controllers: AtomicBool::new(controllers) }
    }

    /// The factor samples are multiplied by: the volume on a curve the ear hears as even steps.
    pub fn gain(&self) -> f32 {
        if !self.sound.load(Ordering::Relaxed) {
            return 0.0;
        }
        let v = self.volume.load(Ordering::Relaxed).min(100) as f32 / 100.0;
        v * v
    }
}

/// The stream from the console with its sound and controllers, while it lives.
pub struct Player {
    stream: Option<Stream>,
    sink: Arc<Desk>,
    stop: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
    pub stats: Arc<Stats>,
}

/// What the SDL thread is told.
enum ToSdl {
    Pcm(Vec<i16>),
    Rumble(input::Rumble),
}

/// The stream's media into this computer's decoder and speakers.
struct Desk {
    settings: Arc<Settings>,
    screen: Arc<dyn Screen>,
    to_decoder: Mutex<Option<Sender<Bytes>>>,
    to_sdl: Mutex<Sender<ToSdl>>,
    /// (made with the first packet heard)
    opus: Mutex<Option<opus::Decoder>>,
    pcm: Mutex<Vec<i16>>,
}

impl Sink for Desk {
    fn video(&self, au: Bytes) {
        let tx = self.to_decoder.lock().unwrap().clone();
        if let Some(tx) = tx {
            let _ = tx.send(au);
        }
    }

    /// The console's sound (Opus, 48 kHz stereo), decoded for the SDL thread.
    fn audio(&self, packet: &[u8]) {
        if self.settings.gain() == 0.0 {
            return;
        }
        let mut dec = self.opus.lock().unwrap();
        if dec.is_none() {
            match opus::Decoder::new(48000, opus::Channels::Stereo) {
                Ok(d) => *dec = Some(d),
                Err(e) => return self.log(1, &format!("sound: {e}")),
            }
        }
        let mut pcm = self.pcm.lock().unwrap();
        if let Some(Ok(n)) = dec.as_mut().map(|d| d.decode(packet, &mut pcm, false)) {
            let _ = self.to_sdl.lock().unwrap().send(ToSdl::Pcm(pcm[..n * 2].to_vec()));
        }
    }

    fn rumble(&self, r: input::Rumble) {
        let _ = self.to_sdl.lock().unwrap().send(ToSdl::Rumble(r));
    }

    fn log(&self, level: i32, text: &str) {
        self.screen.log(level, text);
    }
}

impl Player {
    /// Starts streaming from the console `console` (its server id) at `resolution` (1080 or 720):
    /// pictures to `screen`, sound and controllers as `settings` say.
    pub fn start(account: Arc<Account>, console: &str, resolution: u32, tz_minutes: i32, settings: Arc<Settings>, screen: Arc<dyn Screen>) -> Player {
        Self::start_with(account, console, resolution, tz_minutes, settings, screen, Options::default())
    }

    /// [`Player::start`] with the app's decoder and recovery ([`Options`]).
    pub fn start_with(account: Arc<Account>, console: &str, resolution: u32, tz_minutes: i32, settings: Arc<Settings>, screen: Arc<dyn Screen>, options: Options) -> Player {
        let (to_sdl, from_stream) = channel();
        let (to_decoder, frames) = channel::<Bytes>();
        let sink = Arc::new(Desk {
            settings: settings.clone(),
            screen: screen.clone(),
            to_decoder: Mutex::new(Some(to_decoder)),
            to_sdl: Mutex::new(to_sdl),
            opus: Mutex::new(None),
            pcm: Mutex::new(vec![0i16; 5760 * 2]),
        });
        let stream = Stream::start(account, console, resolution, tz_minutes, sink.clone());
        let stats = stream.stats.clone();
        stream.handle().set_fast_recovery(options.fast_recovery);
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        let (h, sc) = (stream.handle(), screen.clone());
        threads.extend(std::thread::Builder::new().name("xbox-video".into()).spawn(move || decoder_thread(h, sc, frames, options.decoder, options.wanted)).ok());
        let (h, st) = (stream.handle(), stop.clone());
        threads.extend(std::thread::Builder::new().name("xbox-sdl".into()).spawn(move || sdl_thread(h, settings, screen, st, from_stream)).ok());
        Player { stream: Some(stream), sink, stop, threads, stats }
    }

    pub fn status(&self) -> Status {
        self.stream.as_ref().map(Stream::status).unwrap_or(Status::Starting)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // the stream first (its session closed on Microsoft's side), then the decoder's queue ends
        // and its thread with it, and SDL's
        drop(self.stream.take());
        self.sink.to_decoder.lock().unwrap().take();
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// H.264 to pictures on a thread of its own (a 1080p frame takes a few ms on the CPU).
fn decoder_thread(stream: Handle, screen: Arc<dyn Screen>, frames: Receiver<Bytes>, decoder: Option<Box<dyn Decoder>>, wanted: Option<Box<dyn Fn() -> bool + Send>>) {
    let mut dec: Box<dyn Decoder> = match decoder {
        Some(d) => d,
        None => match OpenH264::new() {
            Ok(d) => Box::new(d),
            Err(e) => return stream.fail(format!("video decoder: {e}")),
        },
    };
    while let Ok(first) = frames.recv() {
        // (behind: every frame is decoded, as the decoder needs them all since the last whole
        // picture, but only the newest is shown)
        let mut batch = vec![first];
        batch.extend(frames.try_iter());
        let last = batch.len() - 1;
        for (i, data) in batch.iter().enumerate() {
            let want = i == last && wanted.as_ref().is_none_or(|w| w());
            match dec.decode(data, want) {
                Ok(Decoded::Picture(f)) if i == last => {
                    stream.picture();
                    screen.frame(f);
                }
                // (a picture all the same: the stream is playing)
                Ok(Decoded::Skipped) if i == last => stream.picture(),
                Ok(_) => {}
                Err(e) => {
                    stream.bad_picture();
                    screen.log(3, &format!("video: {e}"));
                }
            }
        }
    }
}

/// Controllers in and sound out, on SDL's own thread (SDL's objects stay on the thread that made
/// them). Controllers work whichever window is in front: the player plays in the app's window.
fn sdl_thread(h: Handle, settings: Arc<Settings>, screen: Arc<dyn Screen>, stop: Arc<AtomicBool>, rx: Receiver<ToSdl>) {
    let log = |level: i32, text: &str| screen.log(level, text);
    sdl2::hint::set("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
    let sdl = match sdl2::init() {
        Ok(s) => s,
        Err(e) => return log(1, &format!("SDL: {e}")),
    };
    let gc = sdl.game_controller().map_err(|e| log(1, &format!("controllers: {e}"))).ok();
    let audio = sdl.audio().map_err(|e| log(1, &format!("sound: {e}"))).ok();
    let mut events = match sdl.event_pump() {
        Ok(e) => e,
        Err(e) => return log(1, &format!("SDL events: {e}")),
    };
    let queue = audio.as_ref().and_then(|a| {
        let want = sdl2::audio::AudioSpecDesired { freq: Some(48000), channels: Some(2), samples: Some(512) };
        a.open_queue::<i16, _>(None, &want).map_err(|e| log(1, &format!("sound: {e}"))).ok()
    });
    if let Some(q) = &queue {
        q.resume();
    }
    let mut pads: Vec<sdl2::controller::GameController> = Vec::new();
    let mut last = Gamepad::default();
    let mut last_sent = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        for ev in events.poll_iter() {
            match ev {
                sdl2::event::Event::ControllerDeviceAdded { which, .. } => {
                    if let Some(p) = gc.as_ref().and_then(|g| g.open(which).ok()) {
                        log(4, &format!("controller: {}", p.name()));
                        pads.push(p);
                    }
                }
                sdl2::event::Event::ControllerDeviceRemoved { which, .. } => pads.retain(|p| p.instance_id() != which),
                _ => {}
            }
        }
        h.stats().controllers.store(pads.len() as u64, Ordering::Relaxed);
        // every controller's buttons and sticks, together, as controller 0
        let g = merge(pads.iter().map(pad_state));
        // (sent when it changes, and every 100 ms while a controller is there; only while the
        // controllers play on the console)
        if g != last || (!pads.is_empty() && last_sent.elapsed() > Duration::from_millis(100)) {
            if settings.controllers.load(Ordering::Relaxed) {
                h.gamepad(g);
            }
            last = g;
            last_sent = Instant::now();
        }
        while let Ok(m) = rx.try_recv() {
            match m {
                ToSdl::Pcm(mut pcm) => {
                    let Some(q) = &queue else { continue };
                    let gain = settings.gain();
                    if gain == 0.0 {
                        // (off: what is waiting goes too, so turning it on is heard at once)
                        q.clear();
                        continue;
                    }
                    scale(&mut pcm, gain);
                    // (more than ~150 ms waiting: drop it, so the sound never lags the picture)
                    if q.size() as usize > 48000 * 2 * 2 * 150 / 1000 {
                        q.clear();
                    }
                    let _ = q.queue_audio(&pcm);
                }
                ToSdl::Rumble(r) => {
                    if settings.controllers.load(Ordering::Relaxed) {
                        let (l, rr) = ((r.left as u32 * 65535 / 100) as u16, (r.right as u32 * 65535 / 100) as u16);
                        for p in pads.iter_mut() {
                            let _ = p.set_rumble(l, rr, r.duration_ms.max(1) as u32);
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

/// Several controllers as one: buttons together, the furthest stick and trigger.
pub fn merge(states: impl Iterator<Item = Gamepad>) -> Gamepad {
    let mut g = Gamepad::default();
    for s in states {
        g.buttons |= s.buttons;
        g.lt = g.lt.max(s.lt);
        g.rt = g.rt.max(s.rt);
        for (a, b) in [(&mut g.lx, s.lx), (&mut g.ly, s.ly), (&mut g.rx, s.rx), (&mut g.ry, s.ry)] {
            if b.unsigned_abs() > a.unsigned_abs() {
                *a = b;
            }
        }
    }
    g
}

/// An SDL axis (−32768…32767, down positive for Y) as the console's (−32767…32767, up positive).
pub fn axis(v: i16, flip: bool) -> i16 {
    let v = v.max(-32767);
    if flip { -v } else { v }
}

/// An SDL trigger (0…32767) as the console's (0…65535).
pub fn trigger(v: i16) -> u16 {
    (v.max(0) as u32 * 65535 / 32767) as u16
}

/// A controller's buttons and sticks (SDL's names are the Xbox layout's).
fn pad_state(p: &sdl2::controller::GameController) -> Gamepad {
    use sdl2::controller::{Axis, Button};
    let map = [
        (Button::A, buttons::A),
        (Button::B, buttons::B),
        (Button::X, buttons::X),
        (Button::Y, buttons::Y),
        (Button::DPadUp, buttons::UP),
        (Button::DPadDown, buttons::DOWN),
        (Button::DPadLeft, buttons::LEFT),
        (Button::DPadRight, buttons::RIGHT),
        (Button::LeftShoulder, buttons::LB),
        (Button::RightShoulder, buttons::RB),
        (Button::LeftStick, buttons::LS),
        (Button::RightStick, buttons::RS),
        (Button::Start, buttons::MENU),
        (Button::Back, buttons::VIEW),
        (Button::Guide, buttons::NEXUS),
    ];
    let b = map.iter().filter(|(sb, _)| p.button(*sb)).fold(0, |b, (_, x)| b | x);
    Gamepad {
        buttons: b,
        lx: axis(p.axis(Axis::LeftX), false),
        ly: axis(p.axis(Axis::LeftY), true),
        rx: axis(p.axis(Axis::RightX), false),
        ry: axis(p.axis(Axis::RightY), true),
        lt: trigger(p.axis(Axis::TriggerLeft)),
        rt: trigger(p.axis(Axis::TriggerRight)),
    }
}

/// Samples at `gain` (1.0: as they are).
pub fn scale(pcm: &mut [i16], gain: f32) {
    if (gain - 1.0).abs() < f32::EPSILON {
        return;
    }
    for s in pcm {
        *s = (*s as f32 * gain).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controllers_become_one() {
        let a = Gamepad { buttons: buttons::A, lx: 100, lt: 10, ..Default::default() };
        let b = Gamepad { buttons: buttons::B, lx: -2000, rt: 5, ..Default::default() };
        let g = merge([a, b].into_iter());
        assert_eq!(g.buttons, buttons::A | buttons::B);
        assert_eq!((g.lx, g.lt, g.rt), (-2000, 10, 5));
        assert_eq!(merge(std::iter::empty()), Gamepad::default());
    }

    #[test]
    fn sdl_axes_become_the_console_s() {
        assert_eq!(axis(-32768, true), 32767, "stick fully up");
        assert_eq!(axis(32767, true), -32767);
        assert_eq!(axis(1000, false), 1000);
        assert_eq!(trigger(32767), 65535);
        assert_eq!(trigger(-5), 0);
    }

    #[test]
    fn the_volume_scales_the_sound() {
        let s = Settings::new(true, 50, true);
        assert!((s.gain() - 0.25).abs() < 1e-6);
        let mut pcm = [1000i16, -1000];
        scale(&mut pcm, s.gain());
        assert_eq!(pcm, [250, -250]);
        s.sound.store(false, Ordering::Relaxed);
        assert_eq!(s.gain(), 0.0);
    }
}
