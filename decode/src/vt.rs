//! macOS: VideoToolbox's decoder on the graphics chip (VTDecompressionSession), H.264 and, where the
//! Mac has its decoder, H.265. The system's frameworks are called directly (a few functions each:
//! no bindings crate, no FFmpeg).
//!
//! The stream arrives as Annex B (start codes); VideoToolbox takes the parameter sets as a format
//! description and each picture's other NAL units length-prefixed (AVCC / HVCC), so they're
//! rewritten on the way in. Pictures come out in decoding order (no reordering asked for: a game
//! stream has none) as soon as each is decoded, NV12, and are read back as [`I420`].

use std::ffi::c_void;
use std::sync::Mutex;

use super::{Decoded, I420, VideoDecoder, nv12_planes_to_i420};

type OSStatus = i32;
type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CMFormatDescriptionRef = *const c_void;
type CMBlockBufferRef = *const c_void;
type CMSampleBufferRef = *const c_void;
type CVPixelBufferRef = *const c_void;
type VTDecompressionSessionRef = *const c_void;

const CODEC_H264: u32 = u32::from_be_bytes(*b"avc1");
const CODEC_HEVC: u32 = u32::from_be_bytes(*b"hvc1");
// NV12: studio range, or full range when the stream says so (the samples are then left as they are,
// as OpenH264 leaves them)
const NV12_VIDEO: u32 = u32::from_be_bytes(*b"420v");
const NV12_FULL: u32 = u32::from_be_bytes(*b"420f");
const CF_NUMBER_SINT32: isize = 3;
const BLOCK_BUFFER_ASSURE_MEMORY_NOW: u32 = 1;
const DECODE_1X_REAL_TIME: u32 = 1 << 2;
const INFO_FRAME_DROPPED: u32 = 1 << 1;
const LOCK_READ_ONLY: u64 = 1;
const INVALID_SESSION: OSStatus = -12903;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

#[repr(C)]
struct CMVideoDimensions {
    width: i32,
    height: i32,
}

type OutputCallback = extern "C" fn(*mut c_void, *mut c_void, OSStatus, u32, CVPixelBufferRef, CMTime, CMTime);

#[repr(C)]
struct OutputCallbackRecord {
    callback: OutputCallback,
    refcon: *mut c_void,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
    static kCFTypeArrayCallBacks: u8;
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFDictionaryCreate(allocator: CFAllocatorRef, keys: *const CFTypeRef, values: *const CFTypeRef, count: isize, key_cb: *const u8, value_cb: *const u8) -> CFDictionaryRef;
    fn CFArrayCreate(allocator: CFAllocatorRef, values: *const CFTypeRef, count: isize, cb: *const u8) -> CFTypeRef;
    fn CFNumberCreate(allocator: CFAllocatorRef, kind: isize, value: *const c_void) -> CFTypeRef;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(allocator: CFAllocatorRef, count: usize, sets: *const *const u8, sizes: *const usize, nal_len_size: i32, out: *mut CMFormatDescriptionRef) -> OSStatus;
    fn CMVideoFormatDescriptionCreateFromHEVCParameterSets(allocator: CFAllocatorRef, count: usize, sets: *const *const u8, sizes: *const usize, nal_len_size: i32, extensions: CFDictionaryRef, out: *mut CMFormatDescriptionRef) -> OSStatus;
    fn CMVideoFormatDescriptionGetDimensions(desc: CMFormatDescriptionRef) -> CMVideoDimensions;
    fn CMBlockBufferCreateWithMemoryBlock(allocator: CFAllocatorRef, memory: *mut c_void, block_len: usize, block_allocator: CFAllocatorRef, custom_source: *const c_void, offset: usize, data_len: usize, flags: u32, out: *mut CMBlockBufferRef) -> OSStatus;
    fn CMBlockBufferReplaceDataBytes(src: *const c_void, dest: CMBlockBufferRef, offset: usize, len: usize) -> OSStatus;
    fn CMSampleBufferCreateReady(allocator: CFAllocatorRef, data: CMBlockBufferRef, desc: CMFormatDescriptionRef, num_samples: isize, num_timings: isize, timings: *const c_void, num_sizes: isize, sizes: *const usize, out: *mut CMSampleBufferRef) -> OSStatus;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVPixelBufferPixelFormatTypeKey: CFStringRef;
    fn CVPixelBufferLockBaseAddress(pb: CVPixelBufferRef, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(pb: CVPixelBufferRef, flags: u64) -> i32;
    fn CVPixelBufferGetPixelFormatType(pb: CVPixelBufferRef) -> u32;
    fn CVPixelBufferGetWidth(pb: CVPixelBufferRef) -> usize;
    fn CVPixelBufferGetHeight(pb: CVPixelBufferRef) -> usize;
    fn CVPixelBufferGetPlaneCount(pb: CVPixelBufferRef) -> usize;
    fn CVPixelBufferGetBaseAddressOfPlane(pb: CVPixelBufferRef, plane: usize) -> *const u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(pb: CVPixelBufferRef, plane: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(pb: CVPixelBufferRef, plane: usize) -> usize;
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    static kVTDecompressionPropertyKey_RealTime: CFStringRef;
    static kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: CFStringRef;
    static kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: CFStringRef;
    fn VTIsHardwareDecodeSupported(codec: u32) -> u8;
    fn VTDecompressionSessionCreate(allocator: CFAllocatorRef, desc: CMFormatDescriptionRef, decoder_spec: CFDictionaryRef, image_attrs: CFDictionaryRef, callback: *const OutputCallbackRecord, out: *mut VTDecompressionSessionRef) -> OSStatus;
    fn VTDecompressionSessionDecodeFrame(session: VTDecompressionSessionRef, sample: CMSampleBufferRef, flags: u32, frame_refcon: *mut c_void, info_out: *mut u32) -> OSStatus;
    fn VTDecompressionSessionWaitForAsynchronousFrames(session: VTDecompressionSessionRef) -> OSStatus;
    fn VTDecompressionSessionInvalidate(session: VTDecompressionSessionRef);
    fn VTSessionSetProperty(session: VTDecompressionSessionRef, key: CFStringRef, value: CFTypeRef) -> OSStatus;
}

/// Does this Mac's graphics chip decode H.264 / H.265 (HEVC)? (Every Mac since 2011 has H.264; HEVC
/// from the 2017 Intel ones and every Apple silicon one.)
pub fn hardware_decodes(h265: bool) -> bool {
    unsafe { VTIsHardwareDecodeSupported(if h265 { CODEC_HEVC } else { CODEC_H264 }) != 0 }
}

/// A Core Foundation object of ours, released when dropped.
struct Cf(CFTypeRef);

impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

/// What the session's callback hands over (it runs during `DecodeFrame`, on this thread or on one of
/// VideoToolbox's).
#[derive(Default)]
struct Out {
    /// the latest picture (retained), and a failure reported for a picture
    picture: Option<Cf>,
    error: Option<OSStatus>,
}

extern "C" fn on_output(refcon: *mut c_void, _frame: *mut c_void, status: OSStatus, info: u32, image: CVPixelBufferRef, _pts: CMTime, _dur: CMTime) {
    let out = unsafe { &*(refcon as *const Mutex<Out>) };
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    if status != 0 {
        out.error = Some(status);
    } else if !image.is_null() && info & INFO_FRAME_DROPPED == 0 {
        out.picture = Some(Cf(unsafe { CFRetain(image) }));
    }
}

pub struct Vt {
    h265: bool,
    /// the graphics chip's decoder only (else VideoToolbox may decode on the CPU: the tests, where a
    /// virtual Mac has no graphics chip's decoder)
    hardware: bool,
    /// the parameter sets the format was made from (VPS, SPS, PPS as they came), and the format
    sets: Vec<Vec<u8>>,
    format: Option<Cf>,
    session: Option<Cf>,
    // (boxed: the session's callback holds its address)
    out: Box<Mutex<Out>>,
    /// this picture's parameter sets, as they arrive (they replace `sets` when they differ)
    pending: Vec<Vec<u8>>,
}

// (the session and its objects are used by one thread at a time; VideoToolbox's are thread-safe)
unsafe impl Send for Vt {}

/// Parameter sets of a 1280 x 720 stream (one grey picture, x264 / x265): enough for a session to
/// start, so a Mac whose graphics chip can't take the codec is found before the stream starts.
const PROBE_H264: [&[u8]; 2] = [
    &[0x67, 0x4d, 0x40, 0x1f, 0xec, 0xa0, 0x28, 0x02, 0xdd, 0x80, 0x88, 0x00, 0x00, 0x03, 0x00, 0x08, 0x00, 0x00, 0x03, 0x01, 0xe0, 0x78, 0xc1, 0x8c, 0xb0],
    &[0x68, 0xeb, 0xe3, 0xcb, 0x20],
];
const PROBE_HEVC: [&[u8]; 3] = [
    &[0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x5d, 0x95, 0x98, 0x09],
    &[
        0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x5d, 0xa0, 0x02, 0x80, 0x80, 0x2d, 0x16, 0x59, 0x59, 0xa4, 0x93, 0x2b, 0xc0,
        0x5a, 0x02, 0x00, 0x00, 0x03, 0x00, 0x02, 0x00, 0x00, 0x03, 0x00, 0x3c, 0x10,
    ],
    &[0x44, 0x01, 0xc1, 0x72, 0xb4, 0x62, 0x40],
];

impl Vt {
    /// A decoder for H.264 or H.265; with `hardware`, only where the graphics chip decodes it (checked
    /// by starting a session).
    pub fn new(h265: bool, hardware: bool) -> Result<Self, String> {
        if hardware && !hardware_decodes(h265) {
            return Err(if h265 { "this Mac's graphics chip has no HEVC decoder" } else { "this Mac has no hardware H.264 decoder" }.into());
        }
        let mut d = Vt { h265, hardware, sets: Vec::new(), format: None, session: None, out: Box::default(), pending: Vec::new() };
        let probe: Vec<Vec<u8>> = if h265 { PROBE_HEVC.iter().map(|s| s.to_vec()).collect() } else { PROBE_H264.iter().map(|s| s.to_vec()).collect() };
        d.set_format(probe)?;
        // (the stream's own parameter sets replace the probe's)
        d.session = None;
        d.format = None;
        d.sets.clear();
        Ok(d)
    }

    /// A format description from these parameter sets, and a session for it.
    fn set_format(&mut self, sets: Vec<Vec<u8>>) -> Result<(), String> {
        self.session = None;
        self.format = None;
        let ptrs: Vec<*const u8> = sets.iter().map(|s| s.as_ptr()).collect();
        let sizes: Vec<usize> = sets.iter().map(|s| s.len()).collect();
        let mut desc: CMFormatDescriptionRef = std::ptr::null();
        let r = unsafe {
            if self.h265 {
                CMVideoFormatDescriptionCreateFromHEVCParameterSets(std::ptr::null(), sets.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, std::ptr::null(), &mut desc)
            } else {
                CMVideoFormatDescriptionCreateFromH264ParameterSets(std::ptr::null(), sets.len(), ptrs.as_ptr(), sizes.as_ptr(), 4, &mut desc)
            }
        };
        if r != 0 || desc.is_null() {
            return Err(format!("the stream's parameter sets weren't accepted ({r})"));
        }
        let desc = Cf(desc);
        self.sets = sets;
        unsafe {
            // the decoder: the graphics chip's (required, or preferred for the tests)
            let spec_key = if self.hardware { kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder } else { kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder };
            let spec = Cf(CFDictionaryCreate(std::ptr::null(), &spec_key, &kCFBooleanTrue, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks));
            // its pictures: NV12 (whichever range the stream is in, so its samples aren't converted)
            let (v, f) = (NV12_VIDEO as i32, NV12_FULL as i32);
            let nums = [Cf(CFNumberCreate(std::ptr::null(), CF_NUMBER_SINT32, &v as *const i32 as *const c_void)), Cf(CFNumberCreate(std::ptr::null(), CF_NUMBER_SINT32, &f as *const i32 as *const c_void))];
            let refs = [nums[0].0, nums[1].0];
            let formats = Cf(CFArrayCreate(std::ptr::null(), refs.as_ptr(), 2, &kCFTypeArrayCallBacks));
            let attrs = Cf(CFDictionaryCreate(std::ptr::null(), &kCVPixelBufferPixelFormatTypeKey, &formats.0, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks));
            let record = OutputCallbackRecord { callback: on_output, refcon: &*self.out as *const Mutex<Out> as *mut c_void };
            let mut session: VTDecompressionSessionRef = std::ptr::null();
            let r = VTDecompressionSessionCreate(std::ptr::null(), desc.0, spec.0, attrs.0, &record, &mut session);
            if r != 0 || session.is_null() {
                return Err(match (r, self.hardware) {
                    (-12906 | -12911 | -12915, true) => format!("the graphics chip can't decode this stream ({r})"),
                    _ => format!("VideoToolbox didn't start a decoder ({r})"),
                });
            }
            let session = Cf(session);
            // (a picture as soon as it can be: a live stream, not a film to play smoothly)
            let _ = VTSessionSetProperty(session.0, kVTDecompressionPropertyKey_RealTime, kCFBooleanTrue);
            self.session = Some(session);
        }
        self.format = Some(desc);
        Ok(())
    }

    /// The picture's size: the format's (1080 of a frame decoded 1088 high), within the picture's.
    fn size(&self, pb: CVPixelBufferRef) -> (usize, usize) {
        let (pw, ph) = unsafe { (CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb)) };
        match &self.format {
            Some(f) => {
                let d = unsafe { CMVideoFormatDescriptionGetDimensions(f.0) };
                ((d.width.max(0) as usize).min(pw), (d.height.max(0) as usize).min(ph))
            }
            None => (pw, ph),
        }
    }

    /// A picture's NV12 planes, read back as I420.
    fn read(&self, pb: CVPixelBufferRef) -> Result<I420, String> {
        unsafe {
            let fmt = CVPixelBufferGetPixelFormatType(pb);
            if (fmt != NV12_VIDEO && fmt != NV12_FULL) || CVPixelBufferGetPlaneCount(pb) != 2 {
                return Err(format!("picture: unexpected format {:?}", String::from_utf8_lossy(&fmt.to_be_bytes())));
            }
            if CVPixelBufferLockBaseAddress(pb, LOCK_READ_ONLY) != 0 {
                return Err("picture: couldn't read it back".into());
            }
            let (w, h) = self.size(pb);
            let (y, uv) = (CVPixelBufferGetBaseAddressOfPlane(pb, 0), CVPixelBufferGetBaseAddressOfPlane(pb, 1));
            let (yp, uvp) = (CVPixelBufferGetBytesPerRowOfPlane(pb, 0), CVPixelBufferGetBytesPerRowOfPlane(pb, 1));
            let (yh, uvh) = (CVPixelBufferGetHeightOfPlane(pb, 0), CVPixelBufferGetHeightOfPlane(pb, 1));
            let f = if y.is_null() || uv.is_null() || yp < w || uvp < w.div_ceil(2) * 2 || yh < h || uvh < h.div_ceil(2) {
                None
            } else {
                Some(nv12_planes_to_i420(std::slice::from_raw_parts(y, yp * yh), yp, std::slice::from_raw_parts(uv, uvp * uvh), uvp, w, h))
            };
            CVPixelBufferUnlockBaseAddress(pb, LOCK_READ_ONLY);
            f.ok_or_else(|| "picture: unexpected layout".to_string())
        }
    }

    /// One picture's NAL units (not parameter sets), length-prefixed, through the session.
    fn submit(&mut self, avcc: &[u8]) -> Result<Option<Cf>, String> {
        let (Some(session), Some(format)) = (&self.session, &self.format) else { return Ok(None) };
        unsafe {
            let mut block: CMBlockBufferRef = std::ptr::null();
            let r = CMBlockBufferCreateWithMemoryBlock(std::ptr::null(), std::ptr::null_mut(), avcc.len(), std::ptr::null(), std::ptr::null(), 0, avcc.len(), BLOCK_BUFFER_ASSURE_MEMORY_NOW, &mut block);
            if r != 0 || block.is_null() {
                return Err(format!("decoding: no memory for the picture ({r})"));
            }
            let block = Cf(block);
            let r = CMBlockBufferReplaceDataBytes(avcc.as_ptr() as *const c_void, block.0, 0, avcc.len());
            if r != 0 {
                return Err(format!("decoding: {r}"));
            }
            let mut sample: CMSampleBufferRef = std::ptr::null();
            let size = avcc.len();
            let r = CMSampleBufferCreateReady(std::ptr::null(), block.0, format.0, 1, 0, std::ptr::null(), 1, &size, &mut sample);
            if r != 0 || sample.is_null() {
                return Err(format!("decoding: {r}"));
            }
            let sample = Cf(sample);
            *self.out.lock().unwrap_or_else(|e| e.into_inner()) = Out::default();
            let mut info = 0u32;
            let r = VTDecompressionSessionDecodeFrame(session.0, sample.0, DECODE_1X_REAL_TIME, std::ptr::null_mut(), &mut info);
            // (a session that decodes asynchronously after all: its picture before this returns)
            let _ = VTDecompressionSessionWaitForAsynchronousFrames(session.0);
            let out = std::mem::take(&mut *self.out.lock().unwrap_or_else(|e| e.into_inner()));
            if r != 0 || out.error.is_some() {
                let r = if r != 0 { r } else { out.error.unwrap_or_default() };
                if r == INVALID_SESSION {
                    // (the system took the decoder away, e.g. after sleep: a new one from the same
                    // format, from the next key frame the caller asks for)
                    let sets = std::mem::take(&mut self.sets);
                    let _ = self.set_format(sets);
                }
                return Err(format!("decoding: {r}"));
            }
            Ok(out.picture)
        }
    }
}

/// The NAL units of an Annex B access unit (without their start codes, and without the zeros that
/// may follow one).
fn nal_units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    (0..starts.len()).map(move |k| {
        let end = if k + 1 < starts.len() { starts[k + 1] - 3 } else { data.len() };
        let mut nal = &data[starts[k]..end.max(starts[k])];
        while let [rest @ .., 0] = nal {
            nal = rest;
        }
        nal
    }).filter(|n| !n.is_empty())
}

/// What a NAL unit is to VideoToolbox: a parameter set (in the format), dropped, or part of the picture.
#[derive(PartialEq, Debug)]
enum Kind {
    ParameterSet,
    Dropped,
    Picture,
}

fn kind(nal: &[u8], h265: bool) -> Kind {
    if h265 {
        match (nal[0] >> 1) & 0x3f {
            32..=34 => Kind::ParameterSet,
            // access unit delimiter, end of sequence / stream, filler
            35..=38 => Kind::Dropped,
            _ => Kind::Picture,
        }
    } else {
        match nal[0] & 0x1f {
            7 | 8 => Kind::ParameterSet,
            // access unit delimiter, end of sequence / stream, filler, SPS extension
            9..=13 => Kind::Dropped,
            _ => Kind::Picture,
        }
    }
}

/// The NAL unit type of a parameter set (to keep VPS, SPS, PPS in that order).
fn set_type(nal: &[u8], h265: bool) -> u8 {
    if h265 { (nal[0] >> 1) & 0x3f } else { nal[0] & 0x1f }
}

impl VideoDecoder for Vt {
    fn decode(&mut self, data: &[u8], want: bool) -> Result<Decoded, String> {
        let mut avcc = Vec::with_capacity(data.len() + 16);
        self.pending.clear();
        for nal in nal_units(data) {
            match kind(nal, self.h265) {
                Kind::ParameterSet => self.pending.push(nal.to_vec()),
                Kind::Dropped => {}
                Kind::Picture => {
                    avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    avcc.extend_from_slice(nal);
                }
            }
        }
        if !self.pending.is_empty() {
            let mut sets = std::mem::take(&mut self.pending);
            sets.sort_by_key(|s| set_type(s, self.h265));
            // (the same sets again with each key frame: the session stays)
            if sets != self.sets || self.session.is_none() {
                self.set_format(sets)?;
            }
        }
        if avcc.is_empty() {
            return Ok(Decoded::Nothing);
        }
        let Some(picture) = self.submit(&avcc)? else { return Ok(Decoded::Nothing) };
        if !want {
            let (w, h) = self.size(picture.0);
            return Ok(Decoded::Skipped { w: w as u32, h: h as u32 });
        }
        self.read(picture.0).map(Decoded::Picture)
    }
    fn name(&self) -> &'static str {
        if self.hardware { "VideoToolbox (GPU)" } else { "VideoToolbox" }
    }
}

impl Drop for Vt {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            unsafe {
                let _ = VTDecompressionSessionWaitForAsynchronousFrames(s.0);
                VTDecompressionSessionInvalidate(s.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annex_b_becomes_nal_units() {
        let au = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 0, 1, 0x65, 4, 5, 0];
        let n: Vec<&[u8]> = nal_units(&au).collect();
        assert_eq!(n, [&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 4, 5][..]]);
        assert_eq!((kind(n[0], false), kind(n[2], false), kind(&[0x09, 0x10], false)), (Kind::ParameterSet, Kind::Picture, Kind::Dropped));
        assert_eq!((kind(&[0x40, 1], true), kind(&[0x26, 1], true), kind(&[0x46, 1], true)), (Kind::ParameterSet, Kind::Picture, Kind::Dropped));
    }

    /// What this Mac has (`cargo test -p vi-translator-decode -- --nocapture`).
    #[test]
    fn says_what_the_graphics_chip_decodes() {
        eprintln!("VideoToolbox hardware decoding: H.264 {}, HEVC {}", hardware_decodes(false), hardware_decodes(true));
        for h265 in [false, true] {
            match Vt::new(h265, true) {
                Ok(_) => eprintln!("hardware {} session: started", if h265 { "HEVC" } else { "H.264" }),
                Err(e) => eprintln!("hardware {} session: {e}", if h265 { "HEVC" } else { "H.264" }),
            }
            // (VideoToolbox's own decoders, on the CPU where there's no graphics chip's)
            Vt::new(h265, false).unwrap();
        }
    }
}
