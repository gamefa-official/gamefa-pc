//! The stream's picture decoders (Streaming → Video decoder), for the PS5's stream and the Xbox's:
//! OpenH264 on the CPU (the default, as it always was), or the graphics chip's: Media Foundation on
//! Windows, VideoToolbox on macOS (`vt`), VA-API on Linux (`vaapi`), each H.264 and, where the
//! chip has it, H.265. Each hands back 4:2:0 planes ([`I420`]) whose layout is known, so
//! everything after the decoder is the same.
//!
//! When the graphics chip's decoder can't start (no decoder for the codec, no driver, no libva…)
//! asking for it gives the CPU's, with the reason logged ([`open`]).

#[cfg(all(target_os = "linux", feature = "vaapi"))]
mod vaapi;
#[cfg(target_os = "macos")]
mod vt;

/// One decoded picture, 4:2:0: a full-size luma plane and quarter-size chroma planes, each with
/// its own row length. Studio range (16–235), BT.709, as the PS5 sends it.
pub struct I420 {
    pub w: u32,
    pub h: u32,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    /// bytes per row of y, and of u and v
    pub y_stride: usize,
    pub uv_stride: usize,
}

/// What a decoder made of one encoded picture.
pub enum Decoded {
    /// no picture yet (the decoder waits for more)
    Nothing,
    /// a picture, decoded but not wanted (nothing due: its planes weren't copied out)
    Skipped { w: u32, h: u32 },
    Picture(I420),
}

/// A picture decoder, used from one thread at a time.
pub trait VideoDecoder: Send {
    /// One encoded picture (Annex B). `want`: a picture from it would be used now (else its planes
    /// may be left where they are: [`Decoded::Skipped`]).
    fn decode(&mut self, data: &[u8], want: bool) -> Result<Decoded, String>;
    /// Its name in the stream's numbers ("OpenH264", "Media Foundation (GPU)", "VideoToolbox (GPU)",
    /// "VA-API (GPU)").
    fn name(&self) -> &'static str;
}

/// Cisco's OpenH264 on the CPU (H.264 only).
pub struct OpenH264(openh264::decoder::Decoder);

impl OpenH264 {
    pub fn new() -> Result<Self, String> {
        openh264::decoder::Decoder::new().map(OpenH264).map_err(|e| format!("video decoder: {e}"))
    }
}

impl VideoDecoder for OpenH264 {
    fn decode(&mut self, data: &[u8], want: bool) -> Result<Decoded, String> {
        use openh264::formats::YUVSource;
        match self.0.decode(data) {
            Ok(Some(yuv)) => {
                let (w, h) = yuv.dimensions();
                if !want {
                    return Ok(Decoded::Skipped { w: w as u32, h: h as u32 });
                }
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
    fn name(&self) -> &'static str {
        "OpenH264"
    }
}

/// The decoder for the player's choice: the graphics chip's when `hardware` and the system has one
/// for the codec, else OpenH264 (which has no H.265: `h265` then needs the graphics chip's). The
/// decoder, and why the choice wasn't followed (to log) if it wasn't.
pub fn open(hardware: bool, h265: bool, width: u32, height: u32) -> Result<(Box<dyn VideoDecoder>, Option<String>), String> {
    if hardware || h265 {
        match open_hardware(h265, width, height) {
            Ok(d) => return Ok((d, None)),
            Err(why) if h265 => return Err(why),
            Err(why) => return Ok((Box::new(OpenH264::new()?), Some(format!("hardware decoding unavailable ({why}): decoding on the CPU")))),
        }
    }
    Ok((Box::new(OpenH264::new()?), None))
}

#[cfg(windows)]
fn open_hardware(h265: bool, width: u32, height: u32) -> Result<Box<dyn VideoDecoder>, String> {
    mf::Mf::new(h265, width, height).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
}

#[cfg(target_os = "macos")]
fn open_hardware(h265: bool, _width: u32, _height: u32) -> Result<Box<dyn VideoDecoder>, String> {
    vt::Vt::new(h265, true).map(|d| Box::new(d) as Box<dyn VideoDecoder>)
}

#[cfg(all(target_os = "linux", feature = "vaapi"))]
fn open_hardware(h265: bool, _width: u32, _height: u32) -> Result<Box<dyn VideoDecoder>, String> {
    vaapi::open(h265)
}

#[cfg(not(any(windows, target_os = "macos", all(target_os = "linux", feature = "vaapi"))))]
fn open_hardware(_h265: bool, _width: u32, _height: u32) -> Result<Box<dyn VideoDecoder>, String> {
    Err("not on this system".into())
}

/// NV12 rows (a luma plane, then one plane of U V pairs) as `I420`'s three planes: the chroma pairs
/// split while they're copied out anyway.
pub fn nv12_to_i420(src: &[u8], pitch: usize, plane_h: usize, w: usize, h: usize) -> I420 {
    nv12_planes_to_i420(src, pitch, &src[pitch * plane_h..], pitch, w, h)
}

/// [`nv12_to_i420`] for planes that aren't one after the other, each with its own row length (as
/// VideoToolbox's and VA-API's pictures have them).
pub fn nv12_planes_to_i420(luma: &[u8], y_pitch: usize, uv: &[u8], uv_pitch: usize, w: usize, h: usize) -> I420 {
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut y = vec![0u8; w * h];
    for r in 0..h {
        y[r * w..(r + 1) * w].copy_from_slice(&luma[r * y_pitch..r * y_pitch + w]);
    }
    let (mut u, mut v) = (vec![0u8; cw * ch], vec![0u8; cw * ch]);
    for r in 0..ch {
        let row = &uv[r * uv_pitch..r * uv_pitch + cw * 2];
        for (x, p) in row.chunks_exact(2).enumerate() {
            u[r * cw + x] = p[0];
            v[r * cw + x] = p[1];
        }
    }
    I420 { w: w as u32, h: h as u32, y, u, v, y_stride: w, uv_stride: cw }
}

/// Windows' Media Foundation decoder on the graphics chip (DXVA through a D3D11 device): the
/// system's own H.264 decoder, or the HEVC one (Windows' "HEVC Video Extensions"). Only a decoder
/// that takes the D3D11 device counts: one that would decode on the CPU anyway isn't used.
#[cfg(windows)]
mod mf {
    use std::mem::ManuallyDrop;

    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::core::Interface;

    use super::{Decoded, VideoDecoder, nv12_to_i420};

    pub struct Mf {
        mft: IMFTransform,
        // (kept for as long as the decoder uses them)
        _device: ID3D11Device,
        _manager: IMFDXGIDeviceManager,
        /// the decoder hands out its own samples (on the graphics chip); else ours, this big
        provides: bool,
        out_size: u32,
        /// the picture's visible size, and the planes' height in the decoder's frames
        size: (u32, u32),
        plane_h: u32,
        time: i64,
    }

    // (its COM objects are used by one thread at a time; Media Foundation's are free-threaded)
    unsafe impl Send for Mf {}

    fn e(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
        move |err| format!("{what}: {err}")
    }

    fn startup() -> Result<(), String> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LoadLibraryA(name: *const u8) -> *mut std::ffi::c_void;
        }
        static STARTED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
        // (Gamefa 0.2.16: loaded when first used, and not there on Windows' "N" editions: then the processor decodes)
        if unsafe { LoadLibraryA(b"mfplat.dll\0".as_ptr()) }.is_null() {
            return Err("no Media Foundation on this Windows".into());
        }
        STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(e("MFStartup")) }).clone()
    }

    impl Mf {
        pub fn new(h265: bool, width: u32, height: u32) -> Result<Self, String> {
            startup()?;
            unsafe {
                let mut device = None;
                D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)
                    .map_err(e("no D3D11 device with video"))?;
                let device = device.ok_or("no D3D11 device")?;
                // (the decoder and our reading of its frames use the device from different threads)
                if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                    let _ = mt.SetMultithreadProtected(true);
                }
                let mut token = 0;
                let mut manager = None;
                MFCreateDXGIDeviceManager(&mut token, &mut manager).map_err(e("DXGI device manager"))?;
                let manager = manager.ok_or("no DXGI device manager")?;
                manager.ResetDevice(&device, token).map_err(e("DXGI device manager"))?;

                let subtype = if h265 { MFVideoFormat_HEVC } else { MFVideoFormat_H264 };
                let mft = find_decoder(subtype, h265)?;
                let attrs = mft.GetAttributes().map_err(e("decoder attributes"))?;
                if attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                    return Err("the system's decoder can't use the graphics chip".into());
                }
                // (a picture out for each picture in: no frames held back for reordering)
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize).map_err(e("the graphics chip refused the decoder"))?;

                let input = MFCreateMediaType().map_err(e("media type"))?;
                input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e("media type"))?;
                input.SetGUID(&MF_MT_SUBTYPE, &subtype).map_err(e("media type"))?;
                input.SetUINT64(&MF_MT_FRAME_SIZE, (width as u64) << 32 | height as u64).map_err(e("media type"))?;
                mft.SetInputType(0, &input, 0).map_err(e(if h265 { "the decoder doesn't take H.265" } else { "the decoder doesn't take H.264" }))?;
                let mut d = Mf { mft, _device: device, _manager: manager, provides: false, out_size: 0, size: (width, height), plane_h: height, time: 0 };
                d.set_output()?;
                d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(e("decoder start"))?;
                d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(e("decoder start"))?;
                Ok(d)
            }
        }

        /// NV12 out (at the start, and when the stream's size changes), and what that means for the
        /// frames read back.
        fn set_output(&mut self) -> Result<(), String> {
            unsafe {
                let mut i = 0;
                loop {
                    let t = self.mft.GetOutputAvailableType(0, i).map_err(|_| "the decoder has no NV12 output".to_string())?;
                    if t.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                        self.mft.SetOutputType(0, &t, 0).map_err(e("decoder output"))?;
                        break;
                    }
                    i += 1;
                }
                let t = self.mft.GetOutputCurrentType(0).map_err(e("decoder output"))?;
                if let Ok(fs) = t.GetUINT64(&MF_MT_FRAME_SIZE) {
                    let (w, h) = ((fs >> 32) as u32, fs as u32);
                    self.plane_h = h;
                    self.size = (w, h);
                    // (the visible part: 1080 of a frame 1088 high)
                    let mut area = MFVideoArea::default();
                    let bytes = std::slice::from_raw_parts_mut(&mut area as *mut MFVideoArea as *mut u8, std::mem::size_of::<MFVideoArea>());
                    if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None).is_ok() && area.Area.cx > 0 && area.Area.cy > 0 {
                        self.size = ((area.Area.cx as u32).min(w), (area.Area.cy as u32).min(h));
                    }
                }
                let info = self.mft.GetOutputStreamInfo(0).map_err(e("decoder output"))?;
                self.provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
                self.out_size = info.cbSize;
                Ok(())
            }
        }

        /// The decoder's next picture, if it has one (None: it needs more input).
        fn output(&mut self) -> Result<Option<IMFSample>, String> {
            unsafe {
                loop {
                    let ours = if self.provides {
                        None
                    } else {
                        let s = MFCreateSample().map_err(e("sample"))?;
                        let b = MFCreateMemoryBuffer(self.out_size.max(1)).map_err(e("sample"))?;
                        s.AddBuffer(&b).map_err(e("sample"))?;
                        Some(s)
                    };
                    let mut out = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(ours), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
                    let mut status = 0;
                    let r = self.mft.ProcessOutput(0, &mut out, &mut status);
                    let sample = ManuallyDrop::take(&mut out[0].pSample);
                    drop(ManuallyDrop::take(&mut out[0].pEvents));
                    match r {
                        Ok(()) => return Ok(sample),
                        Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                        Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.set_output()?,
                        Err(err) => return Err(format!("decoding: {err}")),
                    }
                }
            }
        }

        /// A picture's NV12 planes read back (from the graphics chip) as I420.
        fn read(&self, sample: &IMFSample) -> Result<crate::I420, String> {
            unsafe {
                let buf = sample.GetBufferByIndex(0).map_err(e("picture"))?;
                // (on the graphics chip the frame is a texture: its planes are as high as the texture)
                let mut plane_h = self.plane_h as usize;
                if let Ok(dxgi) = buf.cast::<IMFDXGIBuffer>() {
                    let mut tex: *mut core::ffi::c_void = std::ptr::null_mut();
                    if dxgi.GetResource(&ID3D11Texture2D::IID, &mut tex).is_ok() && !tex.is_null() {
                        let tex = ID3D11Texture2D::from_raw(tex);
                        let mut desc = D3D11_TEXTURE2D_DESC::default();
                        tex.GetDesc(&mut desc);
                        plane_h = desc.Height as usize;
                    }
                }
                let (w, h) = (self.size.0 as usize, self.size.1 as usize);
                let b2 = buf.cast::<IMF2DBuffer>().map_err(e("picture"))?;
                let (mut p, mut pitch) = (std::ptr::null_mut(), 0i32);
                b2.Lock2D(&mut p, &mut pitch).map_err(e("reading the picture back"))?;
                let pitch = pitch.unsigned_abs() as usize;
                let len = pitch * plane_h + pitch * h.div_ceil(2);
                let f = if p.is_null() || pitch < w || plane_h < h { None } else { Some(nv12_to_i420(std::slice::from_raw_parts(p, len), pitch, plane_h, w, h)) };
                let _ = b2.Unlock2D();
                f.ok_or_else(|| "picture: unexpected layout".to_string())
            }
        }
    }

    /// The system's synchronous decoder for `subtype` (the H.264 one comes with Windows; HEVC's with
    /// the HEVC Video Extensions).
    unsafe fn find_decoder(subtype: windows::core::GUID, h265: bool) -> Result<IMFTransform, String> {
        unsafe {
            let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
            let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
            let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), Some(&output), &mut list, &mut count)
                .map_err(e("looking for a decoder"))?;
            let mut found = None;
            if !list.is_null() {
                let items = std::slice::from_raw_parts_mut(list, count as usize);
                for a in items.iter_mut() {
                    if found.is_none() {
                        found = a.as_ref().and_then(|a| a.ActivateObject::<IMFTransform>().ok());
                    }
                    drop(a.take());
                }
                CoTaskMemFree(Some(list as *const _));
            }
            found.ok_or_else(|| if h265 { "Windows has no H.265 decoder (the HEVC Video Extensions from the Microsoft Store add one)".to_string() } else { "Windows has no H.264 decoder".to_string() })
        }
    }

    impl VideoDecoder for Mf {
        fn decode(&mut self, data: &[u8], want: bool) -> Result<Decoded, String> {
            unsafe {
                let sample = MFCreateSample().map_err(e("sample"))?;
                let buf = MFCreateMemoryBuffer(data.len() as u32).map_err(e("sample"))?;
                let mut p = std::ptr::null_mut();
                buf.Lock(&mut p, None, None).map_err(e("sample"))?;
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = buf.Unlock();
                buf.SetCurrentLength(data.len() as u32).map_err(e("sample"))?;
                sample.AddBuffer(&buf).map_err(e("sample"))?;
                // (100 ns units; only their order matters to the decoder)
                self.time += 166_667;
                let _ = sample.SetSampleTime(self.time);
                let mut last = None;
                if let Err(err) = self.mft.ProcessInput(0, &sample, 0) {
                    if err.code() != MF_E_NOTACCEPTING {
                        return Err(format!("decoding: {err}"));
                    }
                    // (it has pictures waiting first)
                    while let Some(s) = self.output()? {
                        last = Some(s);
                    }
                    self.mft.ProcessInput(0, &sample, 0).map_err(|err| format!("decoding: {err}"))?;
                }
                while let Some(s) = self.output()? {
                    last = Some(s);
                }
                match last {
                    None => Ok(Decoded::Nothing),
                    Some(_) if !want => Ok(Decoded::Skipped { w: self.size.0, h: self.size.1 }),
                    Some(s) => self.read(&s).map(Decoded::Picture),
                }
            }
        }
        fn name(&self) -> &'static str {
            "Media Foundation (GPU)"
        }
    }

    impl Drop for Mf {
        fn drop(&mut self) {
            unsafe {
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_rows_become_three_planes() {
        // 4 x 2 with a pitch of 6 and planes 2 rows high: luma, then U V pairs
        let mut src = vec![0u8; 6 * 2 + 6];
        src[..4].copy_from_slice(&[1, 2, 3, 4]);
        src[6..10].copy_from_slice(&[5, 6, 7, 8]);
        src[12..16].copy_from_slice(&[100, 200, 110, 210]);
        let f = nv12_to_i420(&src, 6, 2, 4, 2);
        assert_eq!(f.y, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!((f.u.as_slice(), f.v.as_slice()), (&[100, 110][..], &[200, 210][..]));
        assert_eq!((f.y_stride, f.uv_stride), (4, 2));
    }

    #[test]
    fn h265_needs_the_graphics_chip() {
        // (without a graphics chip's H.265 decoder there is no H.265: the caller asks for H.264)
        if let Err(why) = open(false, true, 1920, 1080) {
            assert!(!why.is_empty());
        }
        let (d, why) = open(false, false, 1920, 1080).unwrap();
        assert_eq!((d.name(), why), ("OpenH264", None));
    }

    /// One picture of the test streams (a gradient with a square moving across it): I420 planes.
    fn test_picture(w: usize, h: usize, i: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let y: Vec<u8> = (0..w * h).map(|p| {
            let (x, r) = (p % w, p / w);
            if (x / 40) == i && (r / 40) == 2 { 235 } else { (16 + (x * 200 / w)) as u8 }
        }).collect();
        let u: Vec<u8> = (0..w * h / 4).map(|p| (64 + (p % (w / 2)) * 128 / (w / 2)) as u8).collect();
        (y, u, vec![128u8; w * h / 4])
    }

    /// A short stream made with OpenH264's encoder, as encoded pictures.
    fn test_stream(w: usize, h: usize, n: usize) -> Vec<Vec<u8>> {
        use openh264::formats::YUVSlices;
        let mut enc = openh264::encoder::Encoder::new().unwrap();
        (0..n)
            .map(|i| {
                let (y, u, v) = test_picture(w, h, i);
                enc.encode(&YUVSlices::new((&y, &u, &v), (w, h), (w, w / 2, w / 2))).unwrap().to_vec()
            })
            .collect()
    }

    /// The same pictures as an H.265 stream (8 of 640 x 360, x265 at QP 10: next to lossless), split
    /// into access units as the consoles send them.
    fn test_stream_h265() -> Vec<Vec<u8>> {
        let data = include_bytes!("../testdata/gradient-640x360.h265");
        let mut nals = Vec::new();
        let mut i = 0;
        while i + 3 <= data.len() {
            if data[i..i + 3] == [0, 0, 1] {
                nals.push(i + 3);
                i += 3;
            } else {
                i += 1;
            }
        }
        let mut aus: Vec<Vec<u8>> = Vec::new();
        let mut au = Vec::new();
        let mut has_slice = false;
        for (k, &s) in nals.iter().enumerate() {
            let end = nals.get(k + 1).map_or(data.len(), |&e| e - 3);
            let nal = &data[s..end];
            let nal = &nal[..nal.iter().rposition(|&b| b != 0).map_or(0, |p| p + 1)];
            let t = (nal[0] >> 1) & 0x3f;
            // (a picture's first slice, or a parameter set after a slice, starts the next unit)
            let starts = if t < 32 { nal[2] & 0x80 != 0 } else { true };
            if starts && has_slice {
                aus.push(std::mem::take(&mut au));
                has_slice = false;
            }
            au.extend_from_slice(&[0, 0, 0, 1]);
            au.extend_from_slice(nal);
            has_slice |= t < 32;
        }
        aus.push(au);
        aus
    }

    /// The mean difference of two planes.
    fn diff(pa: &[u8], sa: usize, pb: &[u8], sb: usize, pw: usize, ph: usize) -> f64 {
        let mut t = 0u64;
        for r in 0..ph {
            for x in 0..pw {
                t += (pa[r * sa + x] as i32 - pb[r * sb + x] as i32).unsigned_abs() as u64;
            }
        }
        t as f64 / (pw * ph) as f64
    }

    /// `hw` makes the same pictures as OpenH264, one for each encoded picture, as it arrives.
    fn decodes_as_the_cpu_does(hw: &mut dyn VideoDecoder) {
        let (w, h) = (1280usize, 720usize);
        let mut sw = OpenH264::new().unwrap();
        let mut n = 0;
        for (i, au) in test_stream(w, h, 12).iter().enumerate() {
            let (Decoded::Picture(a), Decoded::Picture(b)) = (hw.decode(au, true).unwrap(), sw.decode(au, true).unwrap()) else {
                panic!("picture {i}: no picture from one of them (each comes out as it's decoded)");
            };
            assert_eq!((a.w, a.h), (b.w, b.h));
            let dy = diff(&a.y, a.y_stride, &b.y, b.y_stride, w, h);
            let du = diff(&a.u, a.uv_stride, &b.u, b.uv_stride, w / 2, h / 2);
            let dv = diff(&a.v, a.uv_stride, &b.v, b.uv_stride, w / 2, h / 2);
            assert!(dy < 1.0 && du < 1.0 && dv < 1.0, "picture {i}: luma {dy}, chroma {du} {dv}");
            n += 1;
        }
        eprintln!("{}: {n} pictures as OpenH264's", hw.name());
        // (not wanted: decoded, not read back)
        assert!(matches!(hw.decode(&test_stream(w, h, 1)[0], false).unwrap(), Decoded::Skipped { .. } | Decoded::Nothing));
    }

    /// `hw` decodes the H.265 stream to the pictures it was made from.
    fn decodes_h265(hw: &mut dyn VideoDecoder) {
        let (w, h) = (640usize, 360usize);
        let mut n = 0;
        for au in test_stream_h265() {
            let Decoded::Picture(a) = hw.decode(&au, true).unwrap() else { continue };
            assert_eq!((a.w, a.h), (w as u32, h as u32));
            let (y, u, v) = test_picture(w, h, n);
            let (dy, du, dv) = (diff(&a.y, a.y_stride, &y, w, w, h), diff(&a.u, a.uv_stride, &u, w / 2, w / 2, h / 2), diff(&a.v, a.uv_stride, &v, w / 2, w / 2, h / 2));
            assert!(dy < 1.0 && du < 1.0 && dv < 1.0, "picture {n}: luma {dy}, chroma {du} {dv}");
            n += 1;
        }
        eprintln!("{}: {n} H.265 pictures as they were made", hw.name());
        assert_eq!(n, 8, "a picture for each one in the stream");
    }

    /// The graphics chip's decoder makes the same pictures as OpenH264 (where the system has one).
    #[test]
    fn the_graphics_chip_decodes_as_the_cpu_does() {
        match open(true, false, 1280, 720) {
            Ok((mut hw, None)) => decodes_as_the_cpu_does(hw.as_mut()),
            _ => eprintln!("no hardware decoder here: skipped"),
        }
    }

    /// The graphics chip's H.265 decoder (where the system has one) decodes the stream right.
    #[test]
    fn the_graphics_chip_decodes_h265() {
        match open(true, true, 640, 360) {
            Ok((mut hw, None)) => decodes_h265(hw.as_mut()),
            _ => eprintln!("no hardware H.265 decoder here: skipped"),
        }
    }

    /// macOS: VideoToolbox, on the graphics chip where the Mac has its decoder, else (a virtual Mac,
    /// as on CI) its own decoders on the CPU: the same session, format and reading back either way.
    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_decodes_h264_and_h265() {
        for h265 in [false, true] {
            let mut d = vt::Vt::new(h265, true)
                .or_else(|why| {
                    eprintln!("hardware {}: {why}: VideoToolbox's own decoder instead", if h265 { "H.265" } else { "H.264" });
                    vt::Vt::new(h265, false)
                })
                .unwrap();
            if h265 { decodes_h265(&mut d) } else { decodes_as_the_cpu_does(&mut d) }
        }
    }

    /// Where the system has no graphics chip's decoder (CI's runners: `VT_EXPECT_NO_GPU`), choosing
    /// it gives OpenH264 and says why.
    #[test]
    fn without_the_graphics_chip_the_cpu_decodes() {
        let (d, why) = open(true, false, 1920, 1080).unwrap();
        eprintln!("hardware chosen: {} ({why:?})", d.name());
        if std::env::var("VT_EXPECT_NO_GPU").is_ok_and(|v| !v.is_empty()) {
            assert_eq!(d.name(), "OpenH264");
            assert!(why.is_some_and(|w| w.len() > "hardware decoding unavailable".len()));
            // (and H.265, which only the graphics chip has: an error, for the caller to ask for H.264)
            assert!(open(true, true, 1920, 1080).is_err());
        }
    }

    /// Where the system has the decoder and a graphics chip: it starts and takes a stream (prints what
    /// it found; `cargo test -p vi-translator-decode -- --nocapture`).
    #[test]
    fn the_graphics_chip_decoder_starts_or_says_why() {
        match open(true, false, 1920, 1080) {
            Ok((d, why)) => eprintln!("hardware H.264: {} {:?}", d.name(), why),
            Err(e) => panic!("the CPU's decoder is always there: {e}"),
        }
        match open(true, true, 1920, 1080) {
            Ok((d, _)) => eprintln!("hardware H.265: {}", d.name()),
            Err(e) => eprintln!("hardware H.265: {e}"),
        }
    }
}
