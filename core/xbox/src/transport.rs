//! The console's stream over WebRTC (webrtc-rs), after the session's steps ([`crate::session`]):
//! the peer and its four data channels, the console's greetings, keep-alives and signs of life, and
//! what arrives: whole H.264 access units and Opus packets, handed to the app's [`Sink`] (which
//! decodes and plays them its own way), and the console's rumbles. Controllers go the other way
//! ([`Handle::gamepad`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use webrtc::api::APIBuilder;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::MediaEngine;
use webrtc::data_channel::RTCDataChannel;
use webrtc::data_channel::data_channel_init::RTCDataChannelInit;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::data_channel_state::RTCDataChannelState;
use webrtc::ice_transport::ice_candidate::{RTCIceCandidate, RTCIceCandidateInit};
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::media::io::sample_builder::SampleBuilder;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use webrtc::rtp::codecs::h264::H264Packet;
use webrtc::rtp_transceiver::RTCRtpTransceiverInit;
use webrtc::rtp_transceiver::rtp_codec::RTPCodecType;
use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection;
use webrtc::track::track_remote::TrackRemote;

use crate::auth::Account;
use crate::home::{Candidate, Home};
use crate::input::{self, Gamepad, Rumble};
use crate::messages::{ENDED, NAT_FAILED, NO_PICTURE};
use crate::session::{self, Step, Steps};
use crate::{Error, Result};

/// Where the stream's media goes (called on the stream's runtime: hand heavy work to a thread).
pub trait Sink: Send + Sync {
    /// One whole H.264 access unit (Annex B). After a loss nothing comes until the next IDR picture.
    fn video(&self, au: Bytes);
    /// One Opus packet (48 kHz, stereo).
    fn audio(&self, packet: &[u8]);
    /// The console asks the controllers to rumble.
    fn rumble(&self, _r: Rumble) {}
    /// 1 error, 2 warning, 3 info, 4 debug
    fn log(&self, _level: i32, _text: &str) {}
}

/// Where the stream is.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Starting,
    /// the console was asleep: woken, waiting for it
    Waking,
    /// the session started: waiting for the console to get ready
    Waiting,
    /// WebRTC: offer, answer, network
    Connecting,
    Playing,
    /// over, and why (English; the app translates it)
    Ended(String),
    Failed(String),
}

impl Status {
    pub fn over(&self) -> bool {
        matches!(self, Status::Ended(_) | Status::Failed(_))
    }
}

/// What the player has done so far (for the app's status line). `frames` is counted by the app, one
/// per picture it decoded ([`Handle::picture`]): the stream is "playing" from the first.
#[derive(Default)]
pub struct Stats {
    pub frames: AtomicU64,
    pub bad_frames: AtomicU64,
    pub controllers: AtomicU64,
    /// access units handed to the app, and their bytes (for the stream's numbers)
    pub received: AtomicU64,
    pub bytes: AtomicU64,
    /// access units dropped on the way: a gap in the packets, or waiting for a whole picture after one
    pub lost: AtomicU64,
}

const STUN: [&str; 3] = ["stun:worldaz.relay.teams.microsoft.com:3478", "stun:stun.l.google.com:19302", "stun:stun1.l.google.com:19302"];

/// The stream from the console while it lives (dropping it ends it, and the session on Microsoft's
/// side).
pub struct Stream {
    ctx: Arc<Ctx>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub stats: Arc<Stats>,
}

/// What the app tells a stream while it plays (a cheap clone).
#[derive(Clone)]
pub struct Handle(Arc<Ctx>);

struct Ctx {
    account: Arc<Account>,
    console: String,
    resolution: u32,
    tz_minutes: i32,
    sink: Arc<dyn Sink>,
    stats: Arc<Stats>,
    status: Mutex<Status>,
    stop: AtomicBool,
    wake: Notify,
    started: Instant,
    seq: AtomicU32,
    cv: AtomicU32,
    channels: Mutex<HashMap<&'static str, Arc<RTCDataChannel>>>,
    local: Mutex<Vec<Candidate>>,
    pads: UnboundedSender<Gamepad>,
    /// the app's decoder lost its way: a whole picture is needed
    keyframe_wanted: AtomicBool,
    /// after a loss, ask for a whole picture at once and often (Streaming → fast recovery)
    fast_recovery: AtomicBool,
}

impl Ctx {
    fn set(&self, s: Status) {
        let mut st = self.status.lock().unwrap();
        // (the first end stays: what ended the stream, not what followed)
        if !st.over() {
            *st = s;
        }
    }
    fn ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }
    fn next_seq(&self) -> u32 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }
    fn next_cv(&self) -> String {
        (self.cv.fetch_add(1, Ordering::Relaxed) + 1).to_string()
    }
    fn channel(&self, label: &str) -> Option<Arc<RTCDataChannel>> {
        self.channels.lock().unwrap().get(label).cloned().filter(|c| c.ready_state() == RTCDataChannelState::Open)
    }
    async fn text(&self, label: &str, s: String) {
        if let Some(c) = self.channel(label) {
            let _ = c.send_text(s).await;
        }
    }
    async fn input(&self, p: Vec<u8>) {
        if let Some(c) = self.channel("input") {
            let _ = c.send(&Bytes::from(p)).await;
        }
    }
    fn log(&self, level: i32, text: &str) {
        self.sink.log(level, text);
    }
}

impl Steps for Ctx {
    fn step(&self, s: Step) {
        self.set(match s {
            Step::Waking => Status::Waking,
            Step::Waiting => Status::Waiting,
        });
    }
    fn log(&self, level: i32, text: &str) {
        self.sink.log(level, text);
    }
}

impl Stream {
    /// Starts streaming from the console `console` (its server id) at `resolution` (1080 or 720),
    /// on a thread and runtime of its own: media to `sink`.
    pub fn start(account: Arc<Account>, console: &str, resolution: u32, tz_minutes: i32, sink: Arc<dyn Sink>) -> Stream {
        let (pads, pads_rx) = unbounded_channel();
        let stats = Arc::new(Stats::default());
        let ctx = Arc::new(Ctx {
            account,
            console: console.to_string(),
            resolution,
            tz_minutes,
            sink,
            stats: stats.clone(),
            status: Mutex::new(Status::Starting),
            stop: AtomicBool::new(false),
            wake: Notify::new(),
            started: Instant::now(),
            seq: AtomicU32::new(0),
            cv: AtomicU32::new(0),
            channels: Mutex::new(HashMap::new()),
            local: Mutex::new(Vec::new()),
            pads,
            keyframe_wanted: AtomicBool::new(false),
            fast_recovery: AtomicBool::new(false),
        });
        let c = ctx.clone();
        let thread = std::thread::Builder::new().name("xbox-stream".into()).spawn(move || stream_thread(c, pads_rx)).ok();
        Stream { ctx, thread, stats }
    }

    pub fn status(&self) -> Status {
        self.ctx.status.lock().unwrap().clone()
    }

    pub fn handle(&self) -> Handle {
        Handle(self.ctx.clone())
    }
}

impl Handle {
    /// The controller's state (sent as controller 0).
    pub fn gamepad(&self, g: Gamepad) {
        let _ = self.0.pads.send(g);
    }

    /// The app showed a picture.
    pub fn picture(&self) {
        self.0.stats.frames.fetch_add(1, Ordering::Relaxed);
    }

    /// The app's decoder failed on an access unit: frames wait for the next whole picture, which is
    /// asked for.
    pub fn bad_picture(&self) {
        self.0.stats.bad_frames.fetch_add(1, Ordering::Relaxed);
        self.0.keyframe_wanted.store(true, Ordering::Relaxed);
    }

    /// After a loss, ask the console for a whole picture right away, by PLI and on the control
    /// channel, and again every 100 ms until it comes (off: a PLI at most twice a second, as before).
    pub fn set_fast_recovery(&self, on: bool) {
        self.0.fast_recovery.store(on, Ordering::Relaxed);
    }

    /// The stream can't go on (the app's decoder couldn't start, say): why.
    pub fn fail(&self, why: String) {
        self.0.set(Status::Failed(why));
    }

    pub fn stats(&self) -> &Stats {
        &self.0.stats
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.ctx.stop.store(true, Ordering::Relaxed);
        self.ctx.wake.notify_waiters();
        self.ctx.wake.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn webrtc_err(e: webrtc::Error) -> Error {
    Error::Other(format!("WebRTC: {e}"))
}

/// The session and the peer on a runtime of their own; at the end the session is closed on
/// Microsoft's side too.
fn stream_thread(ctx: Arc<Ctx>, pads: UnboundedReceiver<Gamepad>) {
    let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("xbox-rt").enable_all().build() {
        Ok(r) => r,
        Err(e) => return ctx.set(Status::Failed(format!("{e}"))),
    };
    rt.block_on(async {
        let mut home: Option<Home> = None;
        let mut pc: Option<Arc<RTCPeerConnection>> = None;
        let r = tokio::select! {
            r = run(&ctx, &mut home, &mut pc, pads) => r,
            _ = stopped(&ctx) => Ok(()),
        };
        if let Err(e) = r {
            ctx.log(1, &format!("{e}"));
            ctx.set(Status::Failed(e.describe()));
        }
        if let Some(pc) = pc {
            let _ = tokio::time::timeout(Duration::from_secs(3), pc.close()).await;
        }
        // (the channels' handlers hold the context: let both go)
        ctx.channels.lock().unwrap().clear();
        if let Some(mut h) = home {
            let _ = tokio::time::timeout(Duration::from_secs(5), h.stop()).await;
        }
    });
    rt.shutdown_timeout(Duration::from_secs(2));
}

async fn stopped(ctx: &Ctx) {
    while !ctx.stop.load(Ordering::Relaxed) {
        let _ = tokio::time::timeout(Duration::from_millis(500), ctx.wake.notified()).await;
    }
}

async fn run(ctx: &Arc<Ctx>, home_slot: &mut Option<Home>, pc_slot: &mut Option<Arc<RTCPeerConnection>>, mut pads: UnboundedReceiver<Gamepad>) -> Result<()> {
    let keep_alive = session::prepare(&ctx.account, home_slot, &ctx.console, ctx.resolution, ctx.tz_minutes, ctx.as_ref()).await?;
    let home = home_slot.as_ref().ok_or(Error::Cancelled)?;

    ctx.set(Status::Connecting);
    let pc = pc_slot.insert(peer(ctx).await?).clone();
    let offer = pc.create_offer(None).await.map_err(webrtc_err)?;
    let offer_sdp = offer.sdp.clone();
    let mut gathered = pc.gathering_complete_promise().await;
    pc.set_local_description(offer).await.map_err(webrtc_err)?;
    let answer = home.exchange_sdp(&input::stereo(&offer_sdp)).await?;
    pc.set_remote_description(RTCSessionDescription::answer(answer).map_err(webrtc_err)?).await.map_err(webrtc_err)?;
    // (this computer's candidates: all of them, gathered within 5 s)
    let _ = tokio::time::timeout(Duration::from_secs(5), gathered.recv()).await;
    let mine: Vec<Candidate> = ctx.local.lock().unwrap().clone();
    for c in session::swap_candidates(home, &mine).await? {
        let init = RTCIceCandidateInit { candidate: c.line().to_string(), sdp_mid: Some(c.mid.clone()), sdp_mline_index: Some(c.mline), username_fragment: None };
        if let Err(e) = pc.add_ice_candidate(init).await {
            ctx.log(3, &format!("candidate {}: {e}", c.candidate));
        }
    }

    // keep-alive, signs of life on the input channel, controllers, and the end
    let mut alive = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_secs(keep_alive), Duration::from_secs(keep_alive));
    let mut life = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_secs(2), Duration::from_secs(10));
    let mut check = tokio::time::interval(Duration::from_millis(500));
    let connecting = Instant::now();
    let mut frames_at_life = 0;
    loop {
        tokio::select! {
            _ = alive.tick() => {
                if let Err(e) = home.keep_alive().await {
                    ctx.log(2, &format!("keep-alive: {e}"));
                }
            }
            _ = life.tick() => {
                let epoch = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u32).unwrap_or(0);
                ctx.input(input::metadata(ctx.next_seq(), ctx.ms(), epoch)).await;
                let frames = ctx.stats.frames.load(Ordering::Relaxed);
                if frames == frames_at_life {
                    ctx.text("control", input::keyframe_request()).await;
                }
                frames_at_life = frames;
            }
            Some(g) = pads.recv() => {
                ctx.input(input::gamepad(ctx.next_seq(), ctx.ms(), 0, &g)).await;
            }
            _ = check.tick() => {
                if ctx.status.lock().unwrap().over() {
                    return Ok(());
                }
                if ctx.stats.frames.load(Ordering::Relaxed) > 0 {
                    ctx.set(Status::Playing);
                } else if connecting.elapsed() > Duration::from_secs(30) {
                    return Err(Error::Other(NO_PICTURE.into()));
                }
            }
        }
    }
}

/// The peer: video received, sound both ways (as the web player has it; nothing is sent), the four
/// data channels, and what each does.
async fn peer(ctx: &Arc<Ctx>) -> Result<Arc<RTCPeerConnection>> {
    // Gamefa F278: the handshake's crypto, the one the downloads already use (an earlier choice stays)
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut media = MediaEngine::default();
    media.register_default_codecs().map_err(webrtc_err)?;
    let registry = register_default_interceptors(Registry::new(), &mut media).map_err(webrtc_err)?;
    let api = APIBuilder::new().with_media_engine(media).with_interceptor_registry(registry).build();
    let config = RTCConfiguration {
        ice_servers: vec![RTCIceServer { urls: STUN.iter().map(|s| s.to_string()).collect(), ..Default::default() }],
        ..Default::default()
    };
    let pc = Arc::new(api.new_peer_connection(config).await.map_err(webrtc_err)?);
    for (kind, direction) in [(RTPCodecType::Video, RTCRtpTransceiverDirection::Recvonly), (RTPCodecType::Audio, RTCRtpTransceiverDirection::Sendrecv)] {
        pc.add_transceiver_from_kind(kind, Some(RTCRtpTransceiverInit { direction, send_encodings: Vec::new() })).await.map_err(webrtc_err)?;
    }

    for (label, protocol, ordered) in [("input", "1.0", true), ("chat", "chatV1", false), ("control", "controlV1", false), ("message", "messageV1", false)] {
        let init = RTCDataChannelInit { ordered: Some(ordered), protocol: Some(protocol.into()), ..Default::default() };
        let dc = pc.create_data_channel(label, Some(init)).await.map_err(webrtc_err)?;
        ctx.channels.lock().unwrap().insert(label, dc.clone());
        let (c, d) = (ctx.clone(), dc.clone());
        dc.on_open(Box::new(move || {
            Box::pin(async move {
                c.log(4, &format!("channel {label} open"));
                match label {
                    "message" => {
                        let _ = d.send_text(input::handshake(&c.next_cv())).await;
                    }
                    // (who this client is: no touch screen)
                    "input" => {
                        let _ = d.send(&Bytes::from(input::client_metadata(c.next_seq(), c.ms()))).await;
                    }
                    _ => {}
                }
            })
        }));
        let c = ctx.clone();
        dc.on_message(Box::new(move |m: DataChannelMessage| {
            let c = c.clone();
            Box::pin(async move {
                match label {
                    "message" if m.is_string => {
                        if input::is_handshake_ack(&String::from_utf8_lossy(&m.data)) {
                            tokio::spawn(greet(c));
                        }
                    }
                    "input" if !m.is_string => {
                        if let Some(r) = input::rumble_in(&m.data) {
                            c.sink.rumble(r);
                        }
                    }
                    _ => {}
                }
            })
        }));
    }

    let c = ctx.clone();
    let p = Arc::downgrade(&pc);
    pc.on_track(Box::new(move |track: Arc<TrackRemote>, _, _| {
        let (c, p) = (c.clone(), p.clone());
        Box::pin(async move {
            c.log(4, &format!("track {} {}", track.kind(), track.codec().capability.mime_type));
            match track.kind() {
                RTPCodecType::Video => {
                    tokio::spawn(video(c, p, track));
                }
                RTPCodecType::Audio => {
                    tokio::spawn(audio(c, track));
                }
                _ => {}
            }
        })
    }));

    let c = ctx.clone();
    pc.on_ice_candidate(Box::new(move |cand: Option<RTCIceCandidate>| {
        let c = c.clone();
        Box::pin(async move {
            if let Some(init) = cand.and_then(|x| x.to_json().ok()) {
                c.local.lock().unwrap().push(Candidate {
                    candidate: init.candidate,
                    // (webrtc-rs leaves the mid empty: the first m-line's, as a browser names it)
                    mid: init.sdp_mid.filter(|m| !m.is_empty()).unwrap_or_else(|| "0".into()),
                    mline: init.sdp_mline_index.unwrap_or(0),
                });
            }
        })
    }));

    let c = ctx.clone();
    pc.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        let c = c.clone();
        Box::pin(async move {
            c.log(4, &format!("peer {s}"));
            match s {
                RTCPeerConnectionState::Failed => c.set(Status::Failed(NAT_FAILED.into())),
                // (a short loss of the network, "disconnected", comes back on its own: only a closed peer ends it)
                RTCPeerConnectionState::Closed if !c.stop.load(Ordering::Relaxed) => c.set(Status::Ended(ENDED.into())),
                _ => {}
            }
        })
    }));
    Ok(pc)
}

/// After the console's HandshakeAck: allowed in, a controller slot, the six greetings, a picture.
async fn greet(c: Arc<Ctx>) {
    c.text("control", input::authorization_request()).await;
    c.text("control", input::gamepad_changed(0, false)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    c.text("control", input::gamepad_changed(0, true)).await;
    let install = uuid::Uuid::new_v4().to_string();
    for m in input::greetings(&install, || c.next_cv()) {
        c.text("message", m).await;
    }
    c.text("control", input::keyframe_request()).await;
}

/// Is there an IDR slice (a whole picture) in this Annex B access unit?
pub fn has_idr(d: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            if d[i + 3] & 0x1f == 5 {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

/// The picture's RTP packets made into whole access units for the app. After a loss, they wait for
/// the next whole picture (asked for with a PLI, at most twice a second).
async fn video(c: Arc<Ctx>, pc: std::sync::Weak<RTCPeerConnection>, track: Arc<TrackRemote>) {
    let ssrc = track.ssrc();
    let mut sb = SampleBuilder::new(512, H264Packet::default(), track.codec().capability.clock_rate.max(1)).with_max_time_delay(Duration::from_millis(220));
    let mut clean = false;
    let mut last_pli: Option<Instant> = None;
    let pli = |last: &mut Option<Instant>| {
        let pc = pc.clone();
        let fast = c.fast_recovery.load(Ordering::Relaxed);
        let due = last.is_none_or(|t| t.elapsed() > Duration::from_millis(if fast { 100 } else { 500 }));
        if due {
            *last = Some(Instant::now());
        }
        let c = c.clone();
        async move {
            if let (true, Some(pc)) = (due, pc.upgrade()) {
                let _ = pc.write_rtcp(&[Box::new(PictureLossIndication { sender_ssrc: 0, media_ssrc: ssrc })]).await;
                // (the web player's own request too: the console answers it sooner than a PLI alone)
                if fast {
                    c.text("control", input::keyframe_request()).await;
                }
            }
        }
    };
    while let Ok((packet, _)) = track.read_rtp().await {
        sb.push(packet);
        while let Some(s) = sb.pop() {
            if s.data.is_empty() {
                continue;
            }
            if c.keyframe_wanted.swap(false, Ordering::Relaxed) {
                clean = false;
            }
            let idr = has_idr(&s.data);
            if s.prev_dropped_packets.saturating_sub(s.prev_padding_packets) > 0 && !idr {
                clean = false;
            }
            if !clean && !idr {
                c.stats.lost.fetch_add(1, Ordering::Relaxed);
                pli(&mut last_pli).await;
                continue;
            }
            clean = true;
            c.stats.received.fetch_add(1, Ordering::Relaxed);
            c.stats.bytes.fetch_add(s.data.len() as u64, Ordering::Relaxed);
            c.sink.video(s.data);
        }
    }
}

/// The console's sound: its Opus packets, as they come.
async fn audio(c: Arc<Ctx>, track: Arc<TrackRemote>) {
    while let Ok((packet, _)) = track.read_rtp().await {
        if !packet.payload.is_empty() {
            c.sink.audio(&packet.payload);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idr_slices_are_found() {
        assert!(has_idr(&[0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 9]));
        assert!(!has_idr(&[0, 0, 0, 1, 0x41, 1, 2, 3]));
        assert!(!has_idr(&[]));
    }

    struct Nothing;
    impl Sink for Nothing {
        fn video(&self, _: Bytes) {}
        fn audio(&self, _: &[u8]) {}
    }

    fn test_ctx() -> Arc<Ctx> {
        let (pads, _) = unbounded_channel();
        Arc::new(Ctx {
            account: Arc::new(Account::new("", |_| {})),
            console: "X".into(),
            resolution: 1080,
            tz_minutes: 0,
            sink: Arc::new(Nothing),
            stats: Arc::new(Stats::default()),
            status: Mutex::new(Status::Starting),
            stop: AtomicBool::new(false),
            wake: Notify::new(),
            started: Instant::now(),
            seq: AtomicU32::new(0),
            cv: AtomicU32::new(0),
            channels: Mutex::new(HashMap::new()),
            local: Mutex::new(Vec::new()),
            pads,
            keyframe_wanted: AtomicBool::new(false),
            fast_recovery: AtomicBool::new(false),
        })
    }

    /// The offer the console gets, made by the real peer (no network needed): H.264 video received,
    /// Opus sound both ways in stereo, and the data channels' m-line.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_offer_has_video_sound_and_the_channels() {
        let ctx = test_ctx();
        let pc = peer(&ctx).await.unwrap();
        let offer = pc.create_offer(None).await.unwrap();
        let sdp = input::stereo(&offer.sdp);
        let video = sdp.find("m=video").expect("video");
        let audio = sdp.find("m=audio").expect("audio");
        assert!(video < audio, "video first: mid 0");
        assert!(sdp.contains("m=application"), "data channels");
        assert!(sdp.contains("H264/90000"));
        assert!(sdp[video..audio].contains("a=recvonly"));
        assert!(sdp[audio..].contains("a=sendrecv"));
        assert!(sdp.contains("opus/48000/2"));
        assert!(sdp.contains("stereo=1"));
        assert_eq!(ctx.channels.lock().unwrap().len(), 4);
        pc.close().await.unwrap();
        ctx.channels.lock().unwrap().clear();
    }

    /// Gamefa F278 (support #1828): the secure handshake with the console. With both of rustls' crypto libraries built in
    /// (webrtc-rs brings one, the downloads the other) and none chosen, the handshake's task died on the desktop and every
    /// stream ended in "The Xbox sent no picture". A console of our own beside it: the channels must open.
    #[test]
    fn f278_the_console_is_reached_through_the_secure_handshake() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let ctx = test_ctx();
            let ours = peer(&ctx).await.unwrap();
            let mut media = MediaEngine::default();
            media.register_default_codecs().unwrap();
            let console = APIBuilder::new().with_media_engine(media).build().new_peer_connection(RTCConfiguration::default()).await.unwrap();
            let offer = ours.create_offer(None).await.unwrap();
            let mut gathered = ours.gathering_complete_promise().await;
            ours.set_local_description(offer).await.unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(8), gathered.recv()).await;
            console.set_remote_description(ours.local_description().await.unwrap()).await.unwrap();
            let answer = console.create_answer(None).await.unwrap();
            let mut gathered = console.gathering_complete_promise().await;
            console.set_local_description(answer).await.unwrap();
            let _ = tokio::time::timeout(Duration::from_secs(8), gathered.recv()).await;
            ours.set_remote_description(console.local_description().await.unwrap()).await.unwrap();
            let t = Instant::now();
            let open = |c: &Arc<Ctx>| c.channels.lock().unwrap().values().all(|d| d.ready_state() == RTCDataChannelState::Open);
            while !open(&ctx) && t.elapsed() < Duration::from_secs(15) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(open(&ctx), "the channels never opened: {:?}", ours.connection_state());
            let _ = ours.close().await;
            let _ = console.close().await;
            ctx.channels.lock().unwrap().clear();
        });
    }

    /// Without a sign-in the stream fails at once, saying so, and ends cleanly.
    #[test]
    fn a_stream_without_a_sign_in_fails_saying_so() {
        let s = Stream::start(Arc::new(Account::new("", |_| {})), "X", 1080, 0, Arc::new(Nothing));
        let t = Instant::now();
        while !s.status().over() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(s.status(), Status::Failed(crate::messages::SIGNED_OUT.into()));
    }
}
