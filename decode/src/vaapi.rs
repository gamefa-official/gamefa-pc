//! Linux: VA-API's decoder on the graphics chip (Intel, AMD, and NVIDIA through its VA-API driver),
//! H.264 and, where the chip has it, H.265. libva is loaded when hardware decoding is chosen
//! (moq-vaapi dlopens `libva-drm.so.2`, which brings `libva.so.2`): nothing links to it, so the
//! app starts where libva or a graphics chip is missing, and decodes on the CPU there, saying why.
//!
//! VA-API decodes what it's told, picture by picture: the stream's parameter sets and slice headers
//! are parsed, and the reference pictures kept track of, here. moq-vaapi brings the parsers and the
//! reference handling (ChromiumOS' cros-codecs'), and its H.265 decoder is used as it is (it puts a
//! picture out as soon as the stream's reordering allows: at once for a stream without). Its H.264
//! decoder keeps pictures for output as the standard's bumping says, which holds each back until
//! the next ones arrive (up to the whole picture buffer: 4 pictures at 1080p): the H.264 decoder
//! below is that one with the output changed, each picture read back as soon as it's decoded (a
//! game stream has no reordering) and the picture buffer kept for references only.
//!
//! The H.264 decoder ([`H264`] and the functions after it) is adapted from moq-vaapi's
//! `src/decode.rs` (BSD-3-Clause; itself from ChromiumOS' cros-codecs
//! `decoder/stateless/h264.rs` and `decoder/stateless/h264/vaapi.rs`):
//! Copyright 2022 The ChromiumOS Authors. Use of this source code is governed by a BSD-style
//! license that can be found in moq-vaapi's LICENSE.cros-codecs.

use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use moq_vaapi as va;
use va::codec::h264::dpb::{Dpb, DpbEntry, DpbPicRefList, MmcoError, ReferencePicLists};
use va::codec::h264::parser::{Level, MaxLongTermFrameIdx, Nalu, NaluType, Parser, Pps, Profile, RefPicListModification, Slice, SliceHeader, SliceType, Sps};
use va::codec::h264::picture::{Field, IsIdr, PictureData, Reference};
use va::{
    BufferType, Codec, Context, Display, H264PicFields, H264SeqFields, IQMatrix, IQMatrixBufferH264, Image, OpenDrmDisplayError, Picture, PictureH264, PictureNew, PictureParameter,
    PictureParameterBufferH264, SliceParameter, SliceParameterBufferH264, Surface, UsageHint, VA_FOURCC_NV12, VA_INVALID_ID, VA_PICTURE_H264_INVALID, VA_PICTURE_H264_LONG_TERM_REFERENCE,
    VA_PICTURE_H264_SHORT_TERM_REFERENCE, VA_RT_FORMAT_YUV420, VA_SLICE_DATA_FLAG_ALL, VAConfigAttrib, VAConfigAttribType, VAEntrypoint, VAProfile, VASurfaceID,
};

use super::{Decoded, I420, VideoDecoder, nv12_planes_to_i420, nv12_to_i420};

/// The graphics chips' render nodes (`/dev/dri/renderD128`…), in order.
fn render_nodes() -> Vec<PathBuf> {
    let mut nodes: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("renderD")).map(|e| e.path()).collect())
        .unwrap_or_default();
    nodes.sort();
    nodes
}

/// A VA-API display on the first graphics chip that decodes the codec, or why there's none.
fn open_display(h265: bool) -> Result<(PathBuf, Arc<Display>), String> {
    let codec = if h265 { Codec::H265 } else { Codec::H264 };
    let name = if h265 { "HEVC" } else { "H.264" };
    let nodes = render_nodes();
    if nodes.is_empty() {
        return Err("no graphics chip for VA-API (no /dev/dri/renderD*)".into());
    }
    let mut why = Vec::new();
    for node in nodes {
        let display = match Display::open_drm_display(&node) {
            Ok(d) => d,
            // (the same for every node)
            Err(OpenDrmDisplayError::LibvaUnavailable(e)) => return Err(format!("libva isn't installed ({e})")),
            Err(OpenDrmDisplayError::DeviceOpen(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                why.push(format!("{}: not allowed to use it (not in its group, e.g. render)", node.display()));
                continue;
            }
            Err(OpenDrmDisplayError::DeviceOpen(e)) => {
                why.push(format!("{}: {e}", node.display()));
                continue;
            }
            Err(OpenDrmDisplayError::VaInitialize(e)) => {
                why.push(format!("{}: no VA-API driver for it ({e})", node.display()));
                continue;
            }
            Err(e) => {
                why.push(format!("{}: {e}", node.display()));
                continue;
            }
        };
        match va::decode::probe(&display, codec) {
            Ok(()) => return Ok((node, display)),
            Err(_) => why.push(format!("{}: the graphics chip has no {name} decoding", node.display())),
        }
    }
    Err(why.join("; "))
}

/// The graphics chip's decoder for H.264 or H.265, or why it can't start.
pub fn open(h265: bool) -> Result<Box<dyn VideoDecoder>, String> {
    let (node, display) = open_display(h265)?;
    if h265 {
        let config = va::decode::Config { codec: Codec::H265, device: Some(node) };
        let d = va::decode::Decoder::new(config).map_err(|e| format!("VA-API: {e:#}"))?;
        Ok(Box::new(Hevc { d, n: 0 }))
    } else {
        Ok(Box::new(H264::new(display)))
    }
}

#[cfg(test)]
/// Is VA-API's library there at all (for the tests: a system without it must only be told so)?
pub fn libva_loads() -> bool {
    // (opening a display loads libva first; /dev/null is no graphics chip, so it stops there or at
    // the driver)
    !matches!(Display::open_drm_display(std::path::Path::new("/dev/null")), Err(OpenDrmDisplayError::LibvaUnavailable(_)))
}

/// moq-vaapi's H.265 decoder.
struct Hevc {
    d: va::decode::Decoder,
    n: u64,
}

// (its Rc's and the display stay inside it, and it's used by one thread at a time; libva's calls
// are thread-safe)
unsafe impl Send for Hevc {}

impl VideoDecoder for Hevc {
    fn decode(&mut self, data: &[u8], want: bool) -> Result<Decoded, String> {
        self.n += 1;
        let frames = self.d.decode(data, self.n).map_err(|e| format!("decoding: {e:#}"))?;
        let Some(f) = frames.into_iter().last() else { return Ok(Decoded::Nothing) };
        if !want {
            return Ok(Decoded::Skipped { w: f.width, h: f.height });
        }
        let (w, h) = (f.width as usize, f.height as usize);
        Ok(Decoded::Picture(nv12_to_i420(&f.data, w, h, w, h)))
    }
    fn name(&self) -> &'static str {
        "VA-API (GPU)"
    }
}

/// The H.264 decoder: moq-vaapi's, with each picture put out as soon as it's decoded (see the top).
struct H264 {
    parser: Parser,
    /// the pictures kept for reference (each was put out when it was decoded)
    dpb: Dpb<Handle>,
    /// cached variables from the previous reference picture, and the previous picture (8.2.1)
    prev_ref_pic_info: PrevReferencePicInfo,
    prev_pic_info: PrevPicInfo,
    max_long_term_frame_idx: MaxLongTermFrameIdx,
    /// the VA config, context and surfaces for the stream's sequence, made again when the SPS
    /// changes what they depend on
    sequence: Option<Sequence>,
    // (last: everything above uses the display)
    display: Arc<Display>,
}

// (as `Hevc`)
unsafe impl Send for H264 {}

/// What one access unit gave: its picture's surface (to read back), if it had a picture.
type Out = Option<Handle>;

impl H264 {
    fn new(display: Arc<Display>) -> Self {
        Self {
            parser: Parser::default(),
            dpb: Dpb::default(),
            prev_ref_pic_info: PrevReferencePicInfo::default(),
            prev_pic_info: PrevPicInfo::default(),
            max_long_term_frame_idx: MaxLongTermFrameIdx::default(),
            sequence: None,
            display,
        }
    }

    /// Decodes one access unit; its (last) picture, decoded.
    fn submit(&mut self, access_unit: &[u8], timestamp: u64) -> Result<Out, String> {
        let mut cursor = Cursor::new(access_unit);
        let mut current: Option<CurrentPicture> = None;
        let mut out = None;
        // (`Nalu::next` takes the end of the buffer for an error: it stops there)
        while let Ok(nalu) = Nalu::next(&mut cursor) {
            match nalu.header.type_ {
                NaluType::Sps => {
                    self.parser.parse_sps(&nalu).map_err(|e| format!("SPS: {e}"))?;
                }
                NaluType::Pps => {
                    self.parser.parse_pps(&nalu).map_err(|e| format!("PPS: {e}"))?;
                }
                NaluType::Slice | NaluType::SliceDpa | NaluType::SliceDpb | NaluType::SliceDpc | NaluType::SliceIdr | NaluType::SliceExt => {
                    let slice = self.parser.parse_slice_header(nalu).map_err(|e| format!("slice header: {e}"))?;
                    let mut picture = match current.take() {
                        // (a slice starting at macroblock 0 starts a new picture: the one in flight
                        // is done)
                        Some(picture) if slice.header.first_mb_in_slice == 0 => {
                            out = self.finish_picture(picture)?;
                            self.begin_picture(&slice, timestamp)?
                        }
                        Some(picture) => picture,
                        None => self.begin_picture(&slice, timestamp)?,
                    };
                    self.decode_slice(&mut picture, &slice)?;
                    current = Some(picture);
                }
                _ => {}
            }
        }
        // (finished here, not when the next unit's first slice arrives: the picture is wanted now)
        if let Some(picture) = current.take() {
            out = self.finish_picture(picture)?;
        }
        Ok(out)
    }

    /// The picture buffer's size for `sps`, and the VA config, context and surfaces made again if
    /// it changes what they depend on.
    fn apply_sps(&mut self, sps: &Sps) -> Result<(), String> {
        let info = SequenceInfo::new(sps)?;
        // (no reordering: a picture is put out when it's decoded, so the buffer holds references)
        self.dpb.set_limits(sps.max_dpb_frames(), 0);
        let format = Format { profile: va_profile(sps)?, coded: info.coded, visible: info.visible, max_dpb_frames: info.max_dpb_frames };
        if self.sequence.as_ref().map(|s| &s.format) == Some(&format) {
            return Ok(());
        }
        // (the references are on the old surfaces: a new sequence starts with an IDR anyway)
        self.dpb.clear();
        self.sequence = None;
        self.sequence = Some(Sequence::new(&self.display, format)?);
        Ok(())
    }

    /// Starts a picture: its order count, the picture numbers in the buffer, and the picture's
    /// parameters for the driver.
    fn begin_picture(&mut self, slice: &Slice, timestamp: u64) -> Result<CurrentPicture, String> {
        let pps = Rc::clone(self.parser.get_pps(slice.header.pic_parameter_set_id).ok_or("a slice refers to an unknown PPS")?);
        let sps = Rc::clone(&pps.sps);
        self.apply_sps(&sps)?;
        if slice.nalu.header.idr_pic_flag {
            self.prev_ref_pic_info.frame_num = 0;
        }
        let frame_num = u32::from(slice.header.frame_num);
        if frame_num != self.prev_ref_pic_info.frame_num && frame_num != (self.prev_ref_pic_info.frame_num + 1) % sps.max_frame_num() {
            self.handle_frame_num_gap(&sps, frame_num, timestamp)?;
        }
        let pic = self.init_current_pic(slice, &sps, timestamp)?;
        let ref_pic_lists = self.dpb.build_ref_pic_lists(&pic);

        let sequence = self.sequence.as_mut().ok_or("no sequence")?;
        let context = Rc::clone(&sequence.context);
        let handle = sequence.handle()?;
        let mut picture = Picture::new(timestamp, Rc::clone(&context), handle.clone());
        let pic_param = build_pic_param(&slice.header, &pic, handle.surface.id(), &self.dpb, &sps, &pps);
        picture.add_buffer(create_buffer(&context, pic_param)?);
        picture.add_buffer(create_buffer(&context, build_iq_matrix(&pps))?);
        Ok(CurrentPicture { pic, pps, handle, picture, ref_pic_lists })
    }

    /// One slice for the driver: its parameters, its reference lists and the slice itself.
    fn decode_slice(&mut self, current: &mut CurrentPicture, slice: &Slice) -> Result<(), String> {
        // (a VA slice parameter has 16 bits for each: past 8K)
        if slice.header.first_mb_in_slice > u32::from(u16::MAX) || slice.header.header_bit_size > usize::from(u16::MAX) {
            return Err("a slice past what VA-API addresses".into());
        }
        // (a slice may name another PPS than the picture's first, of the same SPS)
        let pps = Rc::clone(self.parser.get_pps(slice.header.pic_parameter_set_id).ok_or("a slice refers to an unknown PPS")?);
        if SequenceInfo::new(&pps.sps)? != SequenceInfo::new(&current.pps.sps)? {
            return Err("the sequence changed between slices of a picture".into());
        }
        current.pps = Rc::clone(&pps);
        let (list0, list1) = self.create_ref_pic_lists(&current.pic, &slice.header, &current.ref_pic_lists)?;
        let context = &self.sequence.as_ref().ok_or("no sequence")?.context;
        let slice_param = build_slice_param(&slice.header, slice.nalu.size, &list0, &list1, &pps.sps, &pps);
        current.picture.add_buffer(create_buffer(context, slice_param)?);
        current.picture.add_buffer(create_buffer(context, BufferType::SliceData(slice.nalu.as_ref().to_vec()))?);
        Ok(())
    }

    /// Decodes the picture (waiting for it), then marks the references and keeps it if it's one.
    /// The picture, to put out now.
    fn finish_picture(&mut self, current: CurrentPicture) -> Result<Out, String> {
        let CurrentPicture { mut pic, pps, handle, picture, .. } = current;
        let sps = Rc::clone(&pps.sps);
        run(picture)?;
        if pic.is_ref() {
            self.reference_pic_marking(&mut pic, &sps).map_err(|e| format!("reference marking: {e}"))?;
            self.prev_ref_pic_info.fill(&pic);
        }
        self.prev_pic_info.fill(&pic);
        // (memory_management_control_operation 5 empties the buffer, C.4.5.3; its pictures were
        // put out already)
        if pic.has_mmco_5 {
            self.dpb.clear();
        }
        // (a picture that isn't a reference isn't needed again: it's put out, not kept)
        if pic.is_ref() {
            // (bumping only makes room here: what it hands back was put out already)
            let _ = self.dpb.bump_as_needed(&pic);
            self.dpb.store_picture(pic.into_rc(), Some(handle.clone())).map_err(|e| format!("picture buffer: {e}"))?;
        }
        Ok(Some(handle))
    }

    /// Builds the picture for `slice` and makes room for it in the buffer.
    fn init_current_pic(&mut self, slice: &Slice, sps: &Sps, timestamp: u64) -> Result<PictureData, String> {
        // (progressive only: a picture is never the second field of a frame)
        let mut pic = PictureData::new_from_slice(slice, sps, timestamp, None);
        self.compute_pic_order_count(&mut pic, sps)?;
        if matches!(pic.is_idr, IsIdr::Yes { .. }) {
            // (an IDR empties the buffer, C.4.4)
            self.dpb.clear();
        }
        self.dpb.update_pic_nums(u32::from(slice.header.frame_num), sps.max_frame_num(), &pic);
        Ok(pic)
    }

    /// 8.2.5.2: the pictures for the frame numbers a lossy stream skipped, so reference marking
    /// keeps working (where the stream allows gaps; else it's an error, and a key frame is asked for).
    fn handle_frame_num_gap(&mut self, sps: &Sps, frame_num: u32, timestamp: u64) -> Result<(), String> {
        if self.dpb.is_empty() {
            return Ok(());
        }
        if !sps.gaps_in_frame_num_value_allowed_flag {
            return Err(format!("frame_num {frame_num}: pictures were lost"));
        }
        let max_frame_num = sps.max_frame_num();
        let mut unused = (self.prev_ref_pic_info.frame_num + 1) % max_frame_num;
        while unused != frame_num {
            let mut pic = PictureData::new_non_existing(unused, timestamp);
            self.compute_pic_order_count(&mut pic, sps)?;
            self.dpb.update_pic_nums(unused, max_frame_num, &pic);
            self.dpb.sliding_window_marking(&mut pic, sps);
            let _ = self.dpb.bump_as_needed(&pic);
            self.dpb.store_picture(pic.into_rc(), None).map_err(|e| format!("picture buffer: {e}"))?;
            unused = (unused + 1) % max_frame_num;
        }
        Ok(())
    }

    /// 8.2.1: the picture order count.
    fn compute_pic_order_count(&mut self, pic: &mut PictureData, sps: &Sps) -> Result<(), String> {
        match pic.pic_order_cnt_type {
            // 8.2.1.1
            0 => {
                let (prev_pic_order_cnt_msb, prev_pic_order_cnt_lsb) = if matches!(pic.is_idr, IsIdr::Yes { .. }) {
                    (0, 0)
                } else if self.prev_ref_pic_info.has_mmco_5 {
                    if matches!(self.prev_ref_pic_info.field, Field::Bottom) { (0, 0) } else { (0, self.prev_ref_pic_info.top_field_order_cnt) }
                } else {
                    (self.prev_ref_pic_info.pic_order_cnt_msb, self.prev_ref_pic_info.pic_order_cnt_lsb)
                };
                let max_pic_order_cnt_lsb = 1 << (sps.log2_max_pic_order_cnt_lsb_minus4 + 4);
                pic.pic_order_cnt_msb = if (pic.pic_order_cnt_lsb < prev_pic_order_cnt_lsb) && (prev_pic_order_cnt_lsb - pic.pic_order_cnt_lsb >= max_pic_order_cnt_lsb / 2) {
                    prev_pic_order_cnt_msb + max_pic_order_cnt_lsb
                } else if (pic.pic_order_cnt_lsb > prev_pic_order_cnt_lsb) && (pic.pic_order_cnt_lsb - prev_pic_order_cnt_lsb > max_pic_order_cnt_lsb / 2) {
                    prev_pic_order_cnt_msb - max_pic_order_cnt_lsb
                } else {
                    prev_pic_order_cnt_msb
                };
                if !matches!(pic.field, Field::Bottom) {
                    pic.top_field_order_cnt = pic.pic_order_cnt_msb + pic.pic_order_cnt_lsb;
                }
                if !matches!(pic.field, Field::Top) {
                    pic.bottom_field_order_cnt = if matches!(pic.field, Field::Frame) { pic.top_field_order_cnt + pic.delta_pic_order_cnt_bottom } else { pic.pic_order_cnt_msb + pic.pic_order_cnt_lsb };
                }
            }
            // 8.2.1.2
            1 => {
                if self.prev_pic_info.has_mmco_5 {
                    self.prev_pic_info.frame_num_offset = 0;
                }
                pic.frame_num_offset = if matches!(pic.is_idr, IsIdr::Yes { .. }) {
                    0
                } else if self.prev_pic_info.frame_num > pic.frame_num {
                    self.prev_pic_info.frame_num_offset + sps.max_frame_num()
                } else {
                    self.prev_pic_info.frame_num_offset
                };
                let mut abs_frame_num = if sps.num_ref_frames_in_pic_order_cnt_cycle != 0 { pic.frame_num_offset + pic.frame_num } else { 0 };
                if pic.nal_ref_idc == 0 && abs_frame_num > 0 {
                    abs_frame_num -= 1;
                }
                let mut expected_pic_order_cnt = 0;
                if abs_frame_num > 0 {
                    if sps.num_ref_frames_in_pic_order_cnt_cycle == 0 {
                        return Err("invalid num_ref_frames_in_pic_order_cnt_cycle".into());
                    }
                    let cycle_len = u32::from(sps.num_ref_frames_in_pic_order_cnt_cycle);
                    let cycles = (abs_frame_num - 1) / cycle_len;
                    let position_in_cycle = (abs_frame_num - 1) % cycle_len;
                    expected_pic_order_cnt = cycles as i32 * sps.expected_delta_per_pic_order_cnt_cycle;
                    for i in 0..=position_in_cycle {
                        expected_pic_order_cnt += sps.offset_for_ref_frame[i as usize];
                    }
                }
                if pic.nal_ref_idc == 0 {
                    expected_pic_order_cnt += sps.offset_for_non_ref_pic;
                }
                match pic.field {
                    Field::Frame => {
                        pic.top_field_order_cnt = expected_pic_order_cnt + pic.delta_pic_order_cnt0;
                        pic.bottom_field_order_cnt = pic.top_field_order_cnt + sps.offset_for_top_to_bottom_field + pic.delta_pic_order_cnt1;
                    }
                    Field::Top => pic.top_field_order_cnt = expected_pic_order_cnt + pic.delta_pic_order_cnt0,
                    Field::Bottom => pic.bottom_field_order_cnt = expected_pic_order_cnt + sps.offset_for_top_to_bottom_field + pic.delta_pic_order_cnt0,
                }
            }
            // 8.2.1.3
            2 => {
                if self.prev_pic_info.has_mmco_5 {
                    self.prev_pic_info.frame_num_offset = 0;
                }
                pic.frame_num_offset = if matches!(pic.is_idr, IsIdr::Yes { .. }) {
                    0
                } else if self.prev_pic_info.frame_num > pic.frame_num {
                    self.prev_pic_info.frame_num_offset + sps.max_frame_num()
                } else {
                    self.prev_pic_info.frame_num_offset
                };
                let pic_order_cnt = if matches!(pic.is_idr, IsIdr::Yes { .. }) {
                    0
                } else if pic.nal_ref_idc == 0 {
                    2 * (pic.frame_num_offset + pic.frame_num) as i32 - 1
                } else {
                    2 * (pic.frame_num_offset + pic.frame_num) as i32
                };
                if matches!(pic.field, Field::Frame | Field::Top) {
                    pic.top_field_order_cnt = pic_order_cnt;
                }
                if matches!(pic.field, Field::Frame | Field::Bottom) {
                    pic.bottom_field_order_cnt = pic_order_cnt;
                }
            }
            other => return Err(format!("invalid pic_order_cnt_type {other}")),
        }
        pic.pic_order_cnt = match pic.field {
            Field::Frame => std::cmp::min(pic.top_field_order_cnt, pic.bottom_field_order_cnt),
            Field::Top => pic.top_field_order_cnt,
            Field::Bottom => pic.bottom_field_order_cnt,
        };
        Ok(())
    }

    /// 8.2.5.1: the decoded picture marked as used or unused for reference.
    fn reference_pic_marking(&mut self, pic: &mut PictureData, sps: &Sps) -> Result<(), MmcoError> {
        if matches!(pic.is_idr, IsIdr::Yes { .. }) {
            self.dpb.mark_all_as_unused_for_ref();
            if pic.ref_pic_marking.long_term_reference_flag {
                pic.set_reference(Reference::LongTerm, false);
                pic.long_term_frame_idx = 0;
                self.max_long_term_frame_idx = MaxLongTermFrameIdx::Idx(0);
            } else {
                pic.set_reference(Reference::ShortTerm, false);
                self.max_long_term_frame_idx = MaxLongTermFrameIdx::NoLongTermFrameIndices;
            }
            return Ok(());
        }
        if pic.ref_pic_marking.adaptive_ref_pic_marking_mode_flag {
            // 8.2.5.4
            let markings = pic.ref_pic_marking.clone();
            for marking in &markings.inner {
                match marking.memory_management_control_operation {
                    0 => break,
                    1 => self.dpb.mmco_op_1(pic, marking)?,
                    2 => self.dpb.mmco_op_2(pic, marking)?,
                    3 => self.dpb.mmco_op_3(pic, marking)?,
                    4 => self.max_long_term_frame_idx = self.dpb.mmco_op_4(marking),
                    5 => self.max_long_term_frame_idx = self.dpb.mmco_op_5(pic),
                    6 => self.dpb.mmco_op_6(pic, marking),
                    other => return Err(MmcoError::UnknownMmco(other)),
                }
            }
        } else {
            self.dpb.sliding_window_marking(pic, sps);
        }
        Ok(())
    }

    /// 8.2.4: RefPicList0 and RefPicList1 for a slice, from the picture's lists.
    fn create_ref_pic_lists<'a>(&'a self, pic: &PictureData, hdr: &SliceHeader, lists: &ReferencePicLists) -> Result<(DpbPicRefList<'a, Handle>, DpbPicRefList<'a, Handle>), String> {
        let list0 = match hdr.slice_type {
            SliceType::P | SliceType::Sp => self.modify_ref_pic_list(pic, hdr, false, &lists.ref_pic_list_p0)?,
            SliceType::B => self.modify_ref_pic_list(pic, hdr, false, &lists.ref_pic_list_b0)?,
            _ => Vec::new(),
        };
        let list1 = match hdr.slice_type {
            SliceType::B => self.modify_ref_pic_list(pic, hdr, true, &lists.ref_pic_list_b1)?,
            _ => Vec::new(),
        };
        Ok((list0, list1))
    }

    /// 8.2.4.3: the slice header's reference picture list modifications.
    fn modify_ref_pic_list<'a>(&'a self, pic: &PictureData, hdr: &SliceHeader, list1: bool, indices: &[usize]) -> Result<DpbPicRefList<'a, Handle>, String> {
        let (modify, num_ref_idx_active_minus1, modifications) = if list1 {
            (hdr.ref_pic_list_modification_flag_l1, hdr.num_ref_idx_l1_active_minus1, &hdr.ref_pic_list_modification_l1)
        } else {
            (hdr.ref_pic_list_modification_flag_l0, hdr.num_ref_idx_l0_active_minus1, &hdr.ref_pic_list_modification_l0)
        };
        let mut list: DpbPicRefList<'a, Handle> = indices.iter().map(|&i| &self.dpb.entries()[i]).take(usize::from(num_ref_idx_active_minus1) + 1).collect();
        if !modify {
            return Ok(list);
        }
        let mut pic_num_pred = pic.pic_num;
        let mut ref_idx = 0;
        for modification in modifications {
            match modification.modification_of_pic_nums_idc {
                idc @ (0 | 1) => self.short_term_modification(pic, &mut list, num_ref_idx_active_minus1, hdr.max_pic_num as i32, idc, modification, &mut pic_num_pred, &mut ref_idx)?,
                2 => self.long_term_modification(&mut list, num_ref_idx_active_minus1, modification, &mut ref_idx)?,
                3 => break,
                other => return Err(format!("unexpected modification_of_pic_nums_idc {other}")),
            }
        }
        Ok(list)
    }

    /// 8.2.4.3.1: modification for short-term references.
    #[allow(clippy::too_many_arguments)]
    fn short_term_modification<'a>(
        &'a self,
        pic: &PictureData,
        list: &mut DpbPicRefList<'a, Handle>,
        num_ref_idx_active_minus1: u8,
        max_pic_num: i32,
        idc: u8,
        modification: &RefPicListModification,
        pic_num_pred: &mut i32,
        ref_idx: &mut usize,
    ) -> Result<(), String> {
        let abs_diff_pic_num = modification.abs_diff_pic_num_minus1 as i32 + 1;
        let pic_num_no_wrap = if idc == 0 {
            if *pic_num_pred - abs_diff_pic_num < 0 { *pic_num_pred - abs_diff_pic_num + max_pic_num } else { *pic_num_pred - abs_diff_pic_num }
        } else if *pic_num_pred + abs_diff_pic_num >= max_pic_num {
            *pic_num_pred + abs_diff_pic_num - max_pic_num
        } else {
            *pic_num_pred + abs_diff_pic_num
        };
        *pic_num_pred = pic_num_no_wrap;
        let pic_num = if pic_num_no_wrap > pic.pic_num { pic_num_no_wrap - max_pic_num } else { pic_num_no_wrap };
        let entry = self.dpb.find_short_term_with_pic_num(pic_num).ok_or_else(|| format!("no short-term reference with pic_num {pic_num}"))?;
        insert_modification(list, entry, num_ref_idx_active_minus1, ref_idx, |target| target.pic_num_f(max_pic_num) != pic_num);
        Ok(())
    }

    /// 8.2.4.3.2: modification for long-term references.
    fn long_term_modification<'a>(&'a self, list: &mut DpbPicRefList<'a, Handle>, num_ref_idx_active_minus1: u8, modification: &RefPicListModification, ref_idx: &mut usize) -> Result<(), String> {
        let long_term_pic_num = modification.long_term_pic_num;
        let max_long_term_frame_idx = self.max_long_term_frame_idx;
        let entry = self.dpb.find_long_term_with_long_term_pic_num(long_term_pic_num).ok_or_else(|| format!("no long-term reference with long_term_pic_num {long_term_pic_num}"))?;
        insert_modification(list, entry, num_ref_idx_active_minus1, ref_idx, |target| target.long_term_pic_num_f(max_long_term_frame_idx) != long_term_pic_num);
        Ok(())
    }
}

/// The shared tail of 8.2.4.3.1 and 8.2.4.3.2: `entry` inserted at `ref_idx`, then the duplicate
/// `keep` finds shuffled out and the list cut to length.
fn insert_modification<'a>(list: &mut DpbPicRefList<'a, Handle>, entry: &'a DpbEntry<Handle>, num_ref_idx_active_minus1: u8, ref_idx: &mut usize, keep: impl Fn(&PictureData) -> bool) {
    // (an index past the list is a stream error)
    let at = (*ref_idx).min(list.len());
    list.insert(at, entry);
    *ref_idx = at + 1;
    let mut next = *ref_idx;
    for current in *ref_idx..=usize::from(num_ref_idx_active_minus1) + 1 {
        if current >= list.len() {
            break;
        }
        if keep(&list[current].pic.borrow()) {
            list[next] = list[current];
            next += 1;
        }
    }
    list.truncate(usize::from(num_ref_idx_active_minus1) + 1);
}

impl VideoDecoder for H264 {
    fn decode(&mut self, data: &[u8], want: bool) -> Result<Decoded, String> {
        let Some(handle) = self.submit(data, 0)? else { return Ok(Decoded::Nothing) };
        let (w, h) = self.sequence.as_ref().map(|s| s.format.visible).ok_or("no sequence")?;
        if !want {
            return Ok(Decoded::Skipped { w, h });
        }
        read_back(&handle.surface, w, h).map(Decoded::Picture)
    }
    fn name(&self) -> &'static str {
        "VA-API (GPU)"
    }
}

/// The picture being put together, across its slices.
struct CurrentPicture {
    pic: PictureData,
    /// the PPS of its last slice
    pps: Rc<Pps>,
    /// the surface it's decoded into
    handle: Handle,
    picture: Picture<PictureNew, Handle>,
    /// its reference lists, changed per slice
    ref_pic_lists: ReferencePicLists,
}

/// A decoded picture's surface (cloned into the picture buffer: a surface isn't used again while
/// the buffer holds it).
#[derive(Clone)]
struct Handle {
    surface: Rc<Surface<()>>,
}

impl std::borrow::Borrow<Surface<()>> for Handle {
    fn borrow(&self) -> &Surface<()> {
        &self.surface
    }
}

/// What the VA config, context and surfaces are made from: a change in any rebuilds them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SequenceInfo {
    visible: (u32, u32),
    coded: (u32, u32),
    profile_idc: u8,
    max_dpb_frames: usize,
}

impl SequenceInfo {
    fn new(sps: &Sps) -> Result<Self, String> {
        // (what VA-API's 8-bit 4:2:0 decoding takes: every game stream)
        if !sps.frame_mbs_only_flag {
            return Err("interlaced H.264".into());
        }
        if sps.chroma_format_idc != 1 || sps.bit_depth_luma_minus8 != 0 || sps.bit_depth_chroma_minus8 != 0 {
            return Err("only 8-bit 4:2:0 H.264".into());
        }
        if sps.frame_cropping_flag && (sps.frame_crop_left_offset != 0 || sps.frame_crop_top_offset != 0) {
            return Err("H.264 cropped on the left or the top".into());
        }
        let (crop_right, crop_bottom) = if sps.frame_cropping_flag { (sps.frame_crop_right_offset, sps.frame_crop_bottom_offset) } else { (0, 0) };
        let width = crop_right.checked_mul(2).and_then(|c| sps.width().checked_sub(c)).ok_or("invalid H.264 crop")?;
        let height = crop_bottom.checked_mul(2).and_then(|c| sps.height().checked_sub(c)).ok_or("invalid H.264 crop")?;
        if width == 0 || height == 0 {
            return Err(format!("H.264 picture of {width} x {height}"));
        }
        Ok(Self { visible: (width, height), coded: (sps.width(), sps.height()), profile_idc: sps.profile_idc, max_dpb_frames: sps.max_dpb_frames() })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Format {
    profile: VAProfile::Type,
    coded: (u32, u32),
    /// the size after cropping (1080 of 1088)
    visible: (u32, u32),
    max_dpb_frames: usize,
}

/// The VA state for one sequence.
struct Sequence {
    format: Format,
    /// the surfaces decoded into (one is free when only this holds it)
    surfaces: Vec<Rc<Surface<()>>>,
    // (the context goes before the config it was made from)
    context: Rc<Context>,
    _config: va::Config,
    display: Arc<Display>,
}

impl Sequence {
    fn new(display: &Arc<Display>, format: Format) -> Result<Self, String> {
        let attrs = vec![VAConfigAttrib { type_: VAConfigAttribType::VAConfigAttribRTFormat, value: VA_RT_FORMAT_YUV420 }];
        let config = display.create_config(attrs, format.profile, VAEntrypoint::VAEntrypointVLD).map_err(|e| format!("VA config: {e}"))?;
        let (cw, ch) = format.coded;
        let context = display.create_context::<()>(&config, cw, ch, None, true).map_err(|e| format!("VA context: {e}"))?;
        Ok(Self { format, surfaces: Vec::new(), context, _config: config, display: Arc::clone(display) })
    }

    /// A surface no reference holds (made when there's none: the buffer's references and the
    /// picture being decoded, at most).
    fn handle(&mut self) -> Result<Handle, String> {
        if let Some(s) = self.surfaces.iter().find(|s| Rc::strong_count(s) == 1) {
            return Ok(Handle { surface: Rc::clone(s) });
        }
        let (cw, ch) = self.format.coded;
        let s = self
            .display
            .create_surfaces::<()>(VA_RT_FORMAT_YUV420, Some(VA_FOURCC_NV12), cw, ch, Some(UsageHint::USAGE_HINT_DECODER), vec![()])
            .map_err(|e| format!("VA surface: {e}"))?
            .pop()
            .ok_or("no VA surface")?;
        let s = Rc::new(s);
        self.surfaces.push(Rc::clone(&s));
        Ok(Handle { surface: s })
    }
}

fn create_buffer(context: &Rc<Context>, buffer: BufferType) -> Result<va::Buffer, String> {
    context.create_buffer(buffer).map_err(|e| format!("VA buffer: {e}"))
}

/// Submits a picture with its buffers and waits until it's decoded (it's read back, and a reference
/// for the next ones, right after).
fn run(picture: Picture<PictureNew, Handle>) -> Result<(), String> {
    let picture = picture.begin::<()>().map_err(|e| format!("decoding: {e}"))?;
    let picture = picture.render().map_err(|e| format!("decoding: {e}"))?;
    let picture = picture.end().map_err(|e| format!("decoding: {e}"))?;
    drop(picture.sync::<()>().map_err(|(e, _)| format!("decoding: {e}"))?);
    Ok(())
}

/// A decoded surface's NV12 planes read back as I420 (the surface itself where the driver lets it
/// be mapped, else a copy the driver makes).
fn read_back(surface: &Surface<()>, w: u32, h: u32) -> Result<I420, String> {
    let image = match Image::derive_from(surface, (w, h)) {
        Ok(image) if image.image().format.fourcc == VA_FOURCC_NV12 => image,
        _ => {
            let format = surface
                .display()
                .query_image_formats()
                .map_err(|e| format!("picture: {e}"))?
                .into_iter()
                .find(|f| f.fourcc == VA_FOURCC_NV12)
                .ok_or("picture: the driver has no NV12")?;
            Image::create_from(surface, format, surface.size(), (w, h)).map_err(|e| format!("reading the picture back: {e}"))?
        }
    };
    let vi = image.image();
    let src: &[u8] = image.as_ref();
    let (w, h) = (w as usize, h as usize);
    let (yo, yp, uvo, uvp) = (vi.offsets[0] as usize, vi.pitches[0] as usize, vi.offsets[1] as usize, vi.pitches[1] as usize);
    let (cw, ch) = (w.div_ceil(2) * 2, h.div_ceil(2));
    if yp < w || uvp < cw || src.len() < yo + yp * (h - 1) + w || src.len() < uvo + uvp * (ch - 1) + cw {
        return Err("picture: unexpected layout".into());
    }
    Ok(nv12_planes_to_i420(&src[yo..], yp, &src[uvo..], uvp, w, h))
}

/// The SPS's profile as VA-API's.
fn va_profile(sps: &Sps) -> Result<VAProfile::Type, String> {
    let profile = Profile::try_from(sps.profile_idc).map_err(|e| format!("H.264 profile: {e}"))?;
    Ok(match profile {
        // (VA-API has no plain Baseline: its FMO and ASO are what no encoder uses)
        Profile::Baseline => VAProfile::VAProfileH264ConstrainedBaseline,
        Profile::Main | Profile::Extended => VAProfile::VAProfileH264Main,
        // (8-bit 4:2:0 only reaches here: SequenceInfo)
        Profile::High | Profile::High10 | Profile::High422P => VAProfile::VAProfileH264High,
    })
}

/// 8.2.1's variables from the previous reference picture.
#[derive(Debug)]
struct PrevReferencePicInfo {
    frame_num: u32,
    has_mmco_5: bool,
    top_field_order_cnt: i32,
    pic_order_cnt_msb: i32,
    pic_order_cnt_lsb: i32,
    field: Field,
}

impl Default for PrevReferencePicInfo {
    fn default() -> Self {
        Self { frame_num: 0, has_mmco_5: false, top_field_order_cnt: 0, pic_order_cnt_msb: 0, pic_order_cnt_lsb: 0, field: Field::Frame }
    }
}

impl PrevReferencePicInfo {
    fn fill(&mut self, pic: &PictureData) {
        self.has_mmco_5 = pic.has_mmco_5;
        self.top_field_order_cnt = pic.top_field_order_cnt;
        self.pic_order_cnt_msb = pic.pic_order_cnt_msb;
        self.pic_order_cnt_lsb = pic.pic_order_cnt_lsb;
        self.field = pic.field;
        self.frame_num = pic.frame_num;
    }
}

/// 8.2.1's variables from the previous picture.
#[derive(Debug, Default)]
struct PrevPicInfo {
    frame_num: u32,
    frame_num_offset: u32,
    has_mmco_5: bool,
}

impl PrevPicInfo {
    fn fill(&mut self, pic: &PictureData) {
        self.frame_num = pic.frame_num;
        self.has_mmco_5 = pic.has_mmco_5;
        self.frame_num_offset = pic.frame_num_offset;
    }
}

/// A buffer entry's surface (none for the pictures made up for a frame_num gap).
fn va_surface_id(handle: &Option<Handle>) -> VASurfaceID {
    match handle {
        Some(h) => h.surface.id(),
        None => VA_INVALID_ID,
    }
}

/// cros-codecs' `fill_va_h264_pic` (progressive: the field cases are the frame's).
fn fill_va_h264_pic(pic: &PictureData, surface_id: VASurfaceID) -> PictureH264 {
    let mut flags = 0;
    let frame_idx = match pic.reference() {
        Reference::LongTerm => {
            flags |= VA_PICTURE_H264_LONG_TERM_REFERENCE;
            pic.long_term_frame_idx
        }
        Reference::ShortTerm => {
            flags |= VA_PICTURE_H264_SHORT_TERM_REFERENCE;
            pic.frame_num
        }
        Reference::None => pic.frame_num,
    };
    PictureH264::new(surface_id, frame_idx, flags, pic.top_field_order_cnt, pic.bottom_field_order_cnt)
}

fn invalid_va_h264_pic() -> PictureH264 {
    PictureH264::new(VA_INVALID_ID, 0, VA_PICTURE_H264_INVALID, 0, 0)
}

/// cros-codecs' `build_iq_matrix`: the scaling lists in raster order (the PPS has them zig-zag).
fn build_iq_matrix(pps: &Pps) -> BufferType {
    const ZIGZAG_4X4: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
    const ZIGZAG_8X8: [usize; 64] = [
        0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
        52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
    ];
    let mut scaling_list4x4 = [[0u8; 16]; 6];
    for (list, src) in scaling_list4x4.iter_mut().zip(pps.scaling_lists_4x4.iter()) {
        for (i, &value) in src.iter().enumerate() {
            list[ZIGZAG_4X4[i]] = value;
        }
    }
    let mut scaling_list8x8 = [[0u8; 64]; 2];
    for (list, src) in scaling_list8x8.iter_mut().zip(pps.scaling_lists_8x8.iter()) {
        for (i, &value) in src.iter().enumerate() {
            list[ZIGZAG_8X8[i]] = value;
        }
    }
    BufferType::IQMatrix(IQMatrix::H264(IQMatrixBufferH264::new(scaling_list4x4, scaling_list8x8)))
}

/// cros-codecs' `build_pic_param`.
fn build_pic_param(hdr: &SliceHeader, pic: &PictureData, surface_id: VASurfaceID, dpb: &Dpb<Handle>, sps: &Sps, pps: &Pps) -> BufferType {
    let curr_pic = fill_va_h264_pic(pic, surface_id);
    let short_term = dpb.short_term_refs_iter().filter(|entry| !entry.pic.borrow().nonexisting);
    let mut refs: Vec<PictureH264> = short_term.chain(dpb.long_term_refs_iter()).take(16).map(|entry| fill_va_h264_pic(&entry.pic.borrow(), va_surface_id(&entry.reference))).collect();
    refs.resize_with(16, invalid_va_h264_pic);
    let refs: [PictureH264; 16] = refs.try_into().unwrap_or_else(|_| unreachable!("resized to 16"));
    let seq_fields = H264SeqFields::new(
        sps.chroma_format_idc as u32,
        sps.separate_colour_plane_flag as u32,
        sps.gaps_in_frame_num_value_allowed_flag as u32,
        sps.frame_mbs_only_flag as u32,
        sps.mb_adaptive_frame_field_flag as u32,
        sps.direct_8x8_inference_flag as u32,
        // (A.3.3.2)
        (sps.level_idc >= Level::L3_1) as u32,
        sps.log2_max_frame_num_minus4 as u32,
        sps.pic_order_cnt_type as u32,
        sps.log2_max_pic_order_cnt_lsb_minus4 as u32,
        sps.delta_pic_order_always_zero_flag as u32,
    );
    let pic_fields = H264PicFields::new(
        pps.entropy_coding_mode_flag as u32,
        pps.weighted_pred_flag as u32,
        pps.weighted_bipred_idc as u32,
        pps.transform_8x8_mode_flag as u32,
        hdr.field_pic_flag as u32,
        pps.constrained_intra_pred_flag as u32,
        pps.bottom_field_pic_order_in_frame_present_flag as u32,
        pps.deblocking_filter_control_present_flag as u32,
        pps.redundant_pic_cnt_present_flag as u32,
        (pic.nal_ref_idc != 0) as u32,
    );
    BufferType::PictureParameter(PictureParameter::H264(PictureParameterBufferH264::new(
        curr_pic,
        refs,
        sps.pic_width_in_mbs_minus1,
        // (progressive: map units are macroblocks)
        sps.pic_height_in_map_units_minus1,
        sps.bit_depth_luma_minus8,
        sps.bit_depth_chroma_minus8,
        sps.max_num_ref_frames,
        &seq_fields,
        // (FMO: not in VA-API)
        0,
        0,
        0,
        pps.pic_init_qp_minus26,
        pps.pic_init_qs_minus26,
        pps.chroma_qp_index_offset,
        pps.second_chroma_qp_index_offset,
        &pic_fields,
        hdr.frame_num,
    )))
}

/// cros-codecs' `fill_ref_pic_list`.
fn fill_ref_pic_list(list: &[&DpbEntry<Handle>]) -> [PictureH264; 32] {
    let mut pics: Vec<PictureH264> = list.iter().take(32).map(|entry| fill_va_h264_pic(&entry.pic.borrow(), va_surface_id(&entry.reference))).collect();
    pics.resize_with(32, invalid_va_h264_pic);
    pics.try_into().unwrap_or_else(|_| unreachable!("resized to 32"))
}

/// cros-codecs' `build_slice_param`.
fn build_slice_param(hdr: &SliceHeader, slice_size: usize, list0: &[&DpbEntry<Handle>], list1: &[&DpbEntry<Handle>], sps: &Sps, pps: &Pps) -> BufferType {
    let pwt = &hdr.pred_weight_table;
    let mut luma_weight_l0 = [0i16; 32];
    let mut luma_offset_l0 = [0i16; 32];
    let mut chroma_weight_l0 = [[0i16; 2]; 32];
    let mut chroma_offset_l0 = [[0i16; 2]; 32];
    let mut luma_weight_l1 = [0i16; 32];
    let mut luma_offset_l1 = [0i16; 32];
    let mut chroma_weight_l1 = [[0i16; 2]; 32];
    let mut chroma_offset_l1 = [[0i16; 2]; 32];
    // (explicit weighted prediction: P and SP slices weight list 0, B slices both; implicit is the
    // hardware's)
    let fill_l0 = (pps.weighted_pred_flag && (hdr.slice_type.is_p() || hdr.slice_type.is_sp())) || (pps.weighted_bipred_idc == 1 && hdr.slice_type.is_b());
    let fill_l1 = pps.weighted_bipred_idc == 1 && hdr.slice_type.is_b();
    let chroma = sps.chroma_array_type() != 0;
    if fill_l0 {
        for i in 0..=usize::from(hdr.num_ref_idx_l0_active_minus1) {
            luma_weight_l0[i] = pwt.luma_weight_l0[i];
            luma_offset_l0[i] = i16::from(pwt.luma_offset_l0[i]);
            if chroma {
                for j in 0..2 {
                    chroma_weight_l0[i][j] = pwt.chroma_weight_l0[i][j];
                    chroma_offset_l0[i][j] = i16::from(pwt.chroma_offset_l0[i][j]);
                }
            }
        }
    }
    if fill_l1 {
        for i in 0..=usize::from(hdr.num_ref_idx_l1_active_minus1) {
            luma_weight_l1[i] = pwt.luma_weight_l1[i];
            luma_offset_l1[i] = i16::from(pwt.luma_offset_l1[i]);
            if chroma {
                for j in 0..2 {
                    chroma_weight_l1[i][j] = pwt.chroma_weight_l1[i][j];
                    chroma_offset_l1[i][j] = i16::from(pwt.chroma_offset_l1[i][j]);
                }
            }
        }
    }
    BufferType::SliceParameter(SliceParameter::H264(SliceParameterBufferH264::new(
        slice_size as u32,
        0,
        VA_SLICE_DATA_FLAG_ALL,
        hdr.header_bit_size as u16,
        hdr.first_mb_in_slice as u16,
        hdr.slice_type as u8,
        hdr.direct_spatial_mv_pred_flag as u8,
        hdr.num_ref_idx_l0_active_minus1,
        hdr.num_ref_idx_l1_active_minus1,
        hdr.cabac_init_idc,
        hdr.slice_qp_delta,
        hdr.disable_deblocking_filter_idc,
        hdr.slice_alpha_c0_offset_div2,
        hdr.slice_beta_offset_div2,
        fill_ref_pic_list(list0),
        fill_ref_pic_list(list1),
        pwt.luma_log2_weight_denom,
        pwt.chroma_log2_weight_denom,
        fill_l0 as u8,
        luma_weight_l0,
        luma_offset_l0,
        (fill_l0 && chroma) as u8,
        chroma_weight_l0,
        chroma_offset_l0,
        fill_l1 as u8,
        luma_weight_l1,
        luma_offset_l1,
        (fill_l1 && chroma) as u8,
        chroma_weight_l1,
        chroma_offset_l1,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sps() -> Sps {
        Sps { frame_mbs_only_flag: true, chroma_format_idc: 1, pic_width_in_mbs_minus1: 119, pic_height_in_map_units_minus1: 67, ..Default::default() }
    }

    #[test]
    fn the_visible_size_is_the_cropped_one() {
        // 1920 x 1088 coded, 8 rows cropped at the bottom (as 1080p streams are)
        let s = Sps { frame_cropping_flag: true, frame_crop_bottom_offset: 4, ..sps() };
        let i = SequenceInfo::new(&s).unwrap();
        assert_eq!((i.coded, i.visible), ((1920, 1088), (1920, 1080)));
        assert!(SequenceInfo::new(&Sps { frame_mbs_only_flag: false, ..sps() }).is_err());
        assert!(SequenceInfo::new(&Sps { bit_depth_luma_minus8: 2, ..sps() }).is_err());
    }

    /// Without libva or a graphics chip (as on CI): no decoder, and a reason, not a crash.
    #[test]
    fn without_a_graphics_chip_says_why() {
        eprintln!("libva loads: {}, render nodes: {:?}", libva_loads(), render_nodes());
        for h265 in [false, true] {
            match open(h265) {
                Ok(d) => eprintln!("VA-API {}: {}", if h265 { "H.265" } else { "H.264" }, d.name()),
                Err(why) => {
                    eprintln!("VA-API {}: {why}", if h265 { "H.265" } else { "H.264" });
                    assert!(!why.is_empty());
                }
            }
        }
    }
}
