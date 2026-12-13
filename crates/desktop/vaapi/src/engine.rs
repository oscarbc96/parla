//! The encoder's sequencing, written against a small trait so it runs without a GPU.
//!
//! `Core` decides what every frame is (IDR or P), builds the VA parameter buffers and the packed
//! headers, drives `begin / render / end / sync / map` through [`Va`] and turns the coded buffer
//! into Annex B. The real libva calls live behind [`Va`] in `real.rs`; tests use a fake that
//! records every call.

use std::ffi::c_void;

use crate::error::Error;
use crate::ffi::*;
use crate::headers::{self, Geometry, PackedHeader, SliceHeader};

/// Seconds between IDR pictures at most (a safety net: the receiver also asks for keyframes).
const IDR_SECONDS: u32 = 10;
/// Rate control window of CBR, in milliseconds.
const RC_WINDOW_MS: u32 = 1000;
/// A coded buffer chain longer than this is a loop.
const MAX_SEGMENTS: usize = 4096;

/// One I420 frame as the caller holds it (strides in bytes, `width` and `height` in pixels).
pub struct I420<'a> {
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub strides: (usize, usize, usize),
    pub width: usize,
    pub height: usize,
}

/// The libva operations the encoder needs. Buffer IDs and surface IDs are libva's.
pub trait Va {
    /// `vaCreateBuffer` with a copy of `data`.
    fn create_buffer(&mut self, ty: VABufferType, data: &[u8]) -> Result<VABufferID, Error>;
    /// `vaCreateBuffer` of type `VAEncCodedBufferType` with room for `size` bytes.
    fn create_coded_buffer(&mut self, size: usize) -> Result<VABufferID, Error>;
    /// `vaDestroyBuffer`; failures are ignored (nothing sensible to do).
    fn destroy_buffer(&mut self, id: VABufferID);
    /// Write the frame into the NV12 surface (`vaDeriveImage`, or `vaCreateImage` + `vaPutImage`).
    fn upload(&mut self, surface: VASurfaceID, frame: &I420<'_>) -> Result<(), Error>;
    fn begin_picture(&mut self, surface: VASurfaceID) -> Result<(), Error>;
    fn render_picture(&mut self, buffers: &[VABufferID]) -> Result<(), Error>;
    fn end_picture(&mut self) -> Result<(), Error>;
    fn sync_surface(&mut self, surface: VASurfaceID) -> Result<(), Error>;
    /// `vaMapBuffer` of a coded buffer: a pointer to the first `VACodedBufferSegment`.
    fn map_buffer(&mut self, id: VABufferID) -> Result<*mut c_void, Error>;
    fn unmap_buffer(&mut self, id: VABufferID) -> Result<(), Error>;
}

/// What to encode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

/// One coded frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Encoded {
    /// Annex B, SPS and PPS in-band before every IDR.
    pub annexb: Vec<u8>,
    pub keyframe: bool,
}

/// What opening the display and the context produced.
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// The surfaces: `[input, recon0, recon1]`, all NV12 at the coded size.
    pub surfaces: [VASurfaceID; 3],
    /// The `VA_ENC_PACKED_HEADER_*` bits the driver supports.
    pub packed_headers: u32,
}

/// What the next picture is, decided before any libva call.
struct Plan {
    idr: bool,
    frame_num: u32,
    idr_pic_id: u16,
    /// `PicOrderCnt` of the picture: type 2 gives `2 * frames since the IDR`.
    poc: i32,
    /// The surface that receives the reconstruction.
    recon: VASurfaceID,
    /// The reference (surface, frame_num, poc) of a P picture.
    reference: Option<(VASurfaceID, u32, i32)>,
    /// Send sequence-wide misc buffers (rate control, frame rate, HRD) with this picture.
    send_rate: bool,
}

pub struct Core<V: Va> {
    va: V,
    cfg: EncoderConfig,
    geom: Geometry,
    level: u8,
    packed: u32,
    surfaces: [VASurfaceID; 3],
    coded: VABufferID,
    sps_nal: Vec<u8>,
    pps_nal: Vec<u8>,
    idr_period: u32,
    bitrate_kbps: u32,
    rate_dirty: bool,
    need_idr: bool,
    /// Pictures coded since (and including) the last IDR; 0 before the first one.
    since_idr: u32,
    last_frame_num: u32,
    /// The surface holding the last reconstruction, when there is one to reference.
    last_recon: Option<VASurfaceID>,
    next_idr_pic_id: u16,
    /// `idr_pic_id` of the last IDR (P slices carry it unused).
    last_idr_pic_id: u16,
}

impl<V: Va> Core<V> {
    pub fn new(mut va: V, setup: Setup, cfg: EncoderConfig) -> Result<Self, Error> {
        if cfg.fps == 0 {
            return Err(Error::InvalidInput("fps must be positive".into()));
        }
        if cfg.bitrate_kbps == 0 {
            return Err(Error::InvalidInput("bitrate must be positive".into()));
        }
        let geom = Geometry::new(cfg.width, cfg.height)?;
        let level = headers::level_idc(geom.mbs(), cfg.fps);
        let coded_size = (geom.coded_width() * geom.coded_height() * 3 / 2) as usize;
        let coded = va.create_coded_buffer(coded_size)?;
        Ok(Self {
            va,
            cfg,
            level,
            packed: setup.packed_headers
                & (VA_ENC_PACKED_HEADER_SEQUENCE
                    | VA_ENC_PACKED_HEADER_PICTURE
                    | VA_ENC_PACKED_HEADER_SLICE),
            surfaces: setup.surfaces,
            coded,
            sps_nal: headers::sps_nal(&geom, level),
            pps_nal: headers::pps_nal(),
            idr_period: cfg.fps.saturating_mul(IDR_SECONDS),
            bitrate_kbps: cfg.bitrate_kbps,
            rate_dirty: false,
            need_idr: true,
            since_idr: 0,
            last_frame_num: 0,
            last_recon: None,
            next_idr_pic_id: 0,
            last_idr_pic_id: 0,
            geom,
        })
    }

    pub fn backend(&self) -> &V {
        &self.va
    }

    pub fn backend_mut(&mut self) -> &mut V {
        &mut self.va
    }

    /// The picture size actually coded (odd sizes lose their last column or row).
    pub fn size(&self) -> (u32, u32) {
        (self.geom.width, self.geom.height)
    }

    /// Change the bitrate: the next picture carries new rate control buffers.
    pub fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), Error> {
        if kbps == 0 {
            return Err(Error::InvalidInput("bitrate must be positive".into()));
        }
        if kbps != self.bitrate_kbps {
            self.bitrate_kbps = kbps;
            self.rate_dirty = true;
        }
        Ok(())
    }

    pub fn encode(
        &mut self,
        y: &[u8],
        u: &[u8],
        v: &[u8],
        strides: (usize, usize, usize),
        force_keyframe: bool,
    ) -> Result<Encoded, Error> {
        let frame = I420 {
            y,
            u,
            v,
            strides,
            width: self.geom.width as usize,
            height: self.geom.height as usize,
        };
        validate_frame(&frame)?;
        let plan = self.plan(force_keyframe);
        match self.run(&plan, &frame) {
            Ok(out) => {
                self.since_idr = if plan.idr { 1 } else { self.since_idr + 1 };
                self.last_frame_num = plan.frame_num;
                self.last_recon = Some(plan.recon);
                self.need_idr = false;
                if plan.send_rate {
                    self.rate_dirty = false;
                }
                Ok(out)
            }
            Err(e) => {
                // The reference state is unknown: start over with an IDR.
                self.need_idr = true;
                self.last_recon = None;
                Err(e)
            }
        }
    }

    fn plan(&mut self, force: bool) -> Plan {
        let idr = force
            || self.need_idr
            || self.last_recon.is_none()
            || self.since_idr >= self.idr_period;
        if idr {
            let idr_pic_id = self.next_idr_pic_id;
            self.next_idr_pic_id = self.next_idr_pic_id.wrapping_add(1);
            self.last_idr_pic_id = idr_pic_id;
            Plan {
                idr,
                frame_num: 0,
                idr_pic_id,
                poc: 0,
                recon: self.surfaces[1],
                reference: None,
                send_rate: true,
            }
        } else {
            let last = self.last_recon.expect("checked above");
            let recon = if last == self.surfaces[1] {
                self.surfaces[2]
            } else {
                self.surfaces[1]
            };
            let ref_poc = 2 * (self.since_idr as i32 - 1);
            Plan {
                idr,
                frame_num: (self.last_frame_num + 1) % headers::MAX_FRAME_NUM,
                idr_pic_id: self.last_idr_pic_id,
                poc: 2 * self.since_idr as i32,
                recon,
                reference: Some((last, self.last_frame_num, ref_poc)),
                send_rate: self.rate_dirty,
            }
        }
    }

    fn create(
        &mut self,
        made: &mut Vec<VABufferID>,
        ty: VABufferType,
        data: &[u8],
    ) -> Result<VABufferID, Error> {
        let id = self.va.create_buffer(ty, data)?;
        made.push(id);
        Ok(id)
    }

    /// A packed header parameter buffer and its data buffer.
    fn create_packed(
        &mut self,
        made: &mut Vec<VABufferID>,
        kind: u32,
        header: &PackedHeader,
        has_emulation_bytes: u8,
    ) -> Result<[VABufferID; 2], Error> {
        let mut param = PodBuf::<VAEncPackedHeaderParameterBuffer>::zeroed();
        param.type_ = kind;
        param.bit_length = header.bit_length;
        param.has_emulation_bytes = has_emulation_bytes;
        let p = self.create(made, VAEncPackedHeaderParameterBufferType, param.bytes())?;
        let d = self.create(made, VAEncPackedHeaderDataBufferType, &header.data)?;
        Ok([p, d])
    }

    fn misc(
        &mut self,
        made: &mut Vec<VABufferID>,
        kind: u32,
        payload: &[u8],
    ) -> Result<VABufferID, Error> {
        let mut bytes = kind.to_le_bytes().to_vec();
        bytes.extend_from_slice(payload);
        self.create(made, VAEncMiscParameterBufferType, &bytes)
    }

    fn run(&mut self, plan: &Plan, frame: &I420<'_>) -> Result<Encoded, Error> {
        let mut made = Vec::new();
        let (mut begun, mut ended) = (false, false);
        let result = self.run_picture(plan, frame, &mut made, &mut begun, &mut ended);
        if begun && !ended {
            let _ = self.va.end_picture();
        }
        // libva does not free parameter buffers at vaEndPicture (vaDestroyBuffer in va.h): they
        // are ours to free whatever the result.
        for id in made {
            self.va.destroy_buffer(id);
        }
        result
    }

    fn run_picture(
        &mut self,
        plan: &Plan,
        frame: &I420<'_>,
        made: &mut Vec<VABufferID>,
        begun: &mut bool,
        ended: &mut bool,
    ) -> Result<Encoded, Error> {
        let mut groups: Vec<Vec<VABufferID>> = Vec::new();
        let packed_seq = self.packed & VA_ENC_PACKED_HEADER_SEQUENCE != 0;
        let packed_pic = self.packed & VA_ENC_PACKED_HEADER_PICTURE != 0;
        let packed_slice = self.packed & VA_ENC_PACKED_HEADER_SLICE != 0;

        if plan.idr {
            let seq = self.sequence_params();
            let mut g = vec![self.create(made, VAEncSequenceParameterBufferType, seq.bytes())?];
            if packed_seq {
                let h = PackedHeader::whole(self.sps_nal.clone());
                g.extend(self.create_packed(made, VAEncPackedHeaderSequence, &h, 1)?);
            }
            groups.push(g);
        }
        if plan.send_rate {
            groups.push(self.rate_buffers(made)?);
        }
        let pic = self.picture_params(plan);
        let mut g = vec![self.create(made, VAEncPictureParameterBufferType, pic.bytes())?];
        if plan.idr && packed_pic {
            let h = PackedHeader::whole(self.pps_nal.clone());
            g.extend(self.create_packed(made, VAEncPackedHeaderPicture, &h, 1)?);
        }
        groups.push(g);
        let slice = self.slice_params(plan);
        let mut g = vec![self.create(made, VAEncSliceParameterBufferType, slice.bytes())?];
        if packed_slice {
            let h = headers::slice_header_packed(&SliceHeader {
                idr: plan.idr,
                idr_pic_id: plan.idr_pic_id,
                frame_num: plan.frame_num,
                slice_qp_delta: 0,
            });
            g.extend(self.create_packed(made, VAEncPackedHeaderSlice, &h, 0)?);
        }
        groups.push(g);

        self.va.upload(self.surfaces[0], frame)?;
        self.va.begin_picture(self.surfaces[0])?;
        *begun = true;
        for g in &groups {
            self.va.render_picture(g)?;
        }
        *begun = false;
        self.va.end_picture()?;
        *ended = true;
        self.va.sync_surface(self.surfaces[0])?;
        let out = self.read_output()?;
        self.finish(plan, out)
    }

    fn read_output(&mut self) -> Result<Vec<u8>, Error> {
        let ptr = self.va.map_buffer(self.coded)?;
        // SAFETY: `ptr` is what vaMapBuffer returned for the coded buffer, valid until unmap.
        let read = unsafe { read_segments(ptr) };
        let unmapped = self.va.unmap_buffer(self.coded);
        let out = read?;
        unmapped?;
        Ok(out)
    }

    fn finish(&self, plan: &Plan, out: Vec<u8>) -> Result<Encoded, Error> {
        if out.is_empty() {
            return Err(Error::Output("the coded buffer is empty".into()));
        }
        let nals = split_nals(&out);
        let has = |kind: u8| nals.iter().any(|n| n[0] & 0x1f == kind);
        if plan.idr && !has(headers::NAL_IDR) {
            return Err(Error::Output(
                "an IDR was requested but no IDR slice came back".into(),
            ));
        }
        let annexb = if plan.idr && !(has(headers::NAL_SPS) && has(headers::NAL_PPS)) {
            with_parameter_sets(&nals, &self.sps_nal, &self.pps_nal)
        } else {
            out
        };
        Ok(Encoded {
            annexb,
            keyframe: plan.idr,
        })
    }

    fn sequence_params(&self) -> PodBuf<VAEncSequenceParameterBufferH264> {
        let g = &self.geom;
        let mut s = PodBuf::<VAEncSequenceParameterBufferH264>::zeroed();
        s.seq_parameter_set_id = 0;
        s.level_idc = self.level;
        s.intra_period = self.idr_period;
        s.intra_idr_period = self.idr_period;
        s.ip_period = 1;
        s.bits_per_second = self.bitrate_kbps.saturating_mul(1000);
        s.max_num_ref_frames = 1;
        s.picture_width_in_mbs = g.mb_width as u16;
        s.picture_height_in_mbs = g.mb_height as u16;
        // chroma_format_idc 1, frame_mbs_only 1, direct_8x8_inference 1, log2_max_frame_num_minus4,
        // pic_order_cnt_type 2.
        s.seq_fields =
            1 | (1 << 2) | (1 << 5) | (headers::LOG2_MAX_FRAME_NUM_MINUS4 << 6) | (2 << 10);
        if g.crop_right() > 0 || g.crop_bottom() > 0 {
            s.frame_cropping_flag = 1;
            s.frame_crop_right_offset = g.crop_right();
            s.frame_crop_bottom_offset = g.crop_bottom();
        }
        s
    }

    fn rate_buffers(&mut self, made: &mut Vec<VABufferID>) -> Result<Vec<VABufferID>, Error> {
        let bps = self.bitrate_kbps.saturating_mul(1000);
        let rc = VAEncMiscParameterRateControl {
            bits_per_second: bps,
            target_percentage: 100,
            window_size: RC_WINDOW_MS,
            // disable_frame_skip and disable_bit_stuffing: every frame is sent, no filler.
            rc_flags: 0b110,
            ..Default::default()
        };
        let fr = VAEncMiscParameterFrameRate {
            framerate: self.cfg.fps,
            ..Default::default()
        };
        let buffer_size = bps;
        let hrd = VAEncMiscParameterHRD {
            initial_buffer_fullness: buffer_size / 4 * 3,
            buffer_size,
            ..Default::default()
        };
        Ok(vec![
            self.misc(made, VAEncMiscParameterTypeRateControl, pod_bytes(&rc))?,
            self.misc(made, VAEncMiscParameterTypeFrameRate, pod_bytes(&fr))?,
            self.misc(made, VAEncMiscParameterTypeHRD, pod_bytes(&hrd))?,
        ])
    }

    fn picture_params(&self, plan: &Plan) -> PodBuf<VAEncPictureParameterBufferH264> {
        let mut p = PodBuf::<VAEncPictureParameterBufferH264>::zeroed();
        p.CurrPic = VAPictureH264 {
            picture_id: plan.recon,
            frame_idx: plan.frame_num,
            flags: VA_PICTURE_H264_SHORT_TERM_REFERENCE,
            TopFieldOrderCnt: plan.poc,
            BottomFieldOrderCnt: plan.poc,
            va_reserved: [0; VA_PADDING_LOW],
        };
        p.ReferenceFrames = [invalid_picture(); 16];
        if let Some((surface, frame_num, poc)) = plan.reference {
            p.ReferenceFrames[0] = VAPictureH264 {
                picture_id: surface,
                frame_idx: frame_num,
                flags: VA_PICTURE_H264_SHORT_TERM_REFERENCE,
                TopFieldOrderCnt: poc,
                BottomFieldOrderCnt: poc,
                va_reserved: [0; VA_PADDING_LOW],
            };
        }
        p.coded_buf = self.coded;
        p.pic_parameter_set_id = 0;
        p.seq_parameter_set_id = 0;
        p.frame_num = plan.frame_num as u16;
        p.pic_init_qp = 26;
        // idr_pic_flag, reference_pic_flag 1, CAVLC, deblocking_filter_control_present_flag.
        p.pic_fields = u32::from(plan.idr) | (1 << 1) | (1 << 9);
        p
    }

    fn slice_params(&self, plan: &Plan) -> PodBuf<VAEncSliceParameterBufferH264> {
        let mut s = PodBuf::<VAEncSliceParameterBufferH264>::zeroed();
        s.macroblock_address = 0;
        s.num_macroblocks = self.geom.mbs();
        s.macroblock_info = VA_INVALID_ID;
        s.slice_type = if plan.idr {
            headers::SLICE_I
        } else {
            headers::SLICE_P
        };
        s.pic_parameter_set_id = 0;
        s.idr_pic_id = plan.idr_pic_id;
        s.RefPicList0 = [invalid_picture(); 32];
        s.RefPicList1 = [invalid_picture(); 32];
        if let Some((surface, frame_num, poc)) = plan.reference {
            s.RefPicList0[0] = VAPictureH264 {
                picture_id: surface,
                frame_idx: frame_num,
                flags: VA_PICTURE_H264_SHORT_TERM_REFERENCE,
                TopFieldOrderCnt: poc,
                BottomFieldOrderCnt: poc,
                va_reserved: [0; VA_PADDING_LOW],
            };
        }
        s
    }
}

impl<V: Va> Drop for Core<V> {
    fn drop(&mut self) {
        self.va.destroy_buffer(self.coded);
    }
}

fn invalid_picture() -> VAPictureH264 {
    VAPictureH264 {
        picture_id: VA_INVALID_SURFACE,
        frame_idx: 0,
        flags: VA_PICTURE_H264_INVALID,
        TopFieldOrderCnt: 0,
        BottomFieldOrderCnt: 0,
        va_reserved: [0; VA_PADDING_LOW],
    }
}

fn validate_frame(f: &I420<'_>) -> Result<(), Error> {
    let plane = |name: &str, data: &[u8], stride: usize, w: usize, h: usize| {
        if stride < w {
            return Err(Error::InvalidInput(format!(
                "{name} stride {stride} is below the width {w}"
            )));
        }
        let need = stride * (h - 1) + w;
        if data.len() < need {
            return Err(Error::InvalidInput(format!(
                "{name} plane has {} bytes, {need} needed",
                data.len()
            )));
        }
        Ok(())
    };
    plane("Y", f.y, f.strides.0, f.width, f.height)?;
    plane("U", f.u, f.strides.1, f.width / 2, f.height / 2)?;
    plane("V", f.v, f.strides.2, f.width / 2, f.height / 2)
}

/// The NAL units of an Annex B buffer, without start codes and trailing zero bytes.
fn split_nals(annexb: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < annexb.len() {
        if annexb[i] == 0 && annexb[i + 1] == 0 && annexb[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(annexb.len(), |&next| next - 3);
        while end > start && annexb[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            out.push(&annexb[start..end]);
        }
    }
    out
}

/// SPS and PPS first (the driver's own when it wrote one, ours otherwise), then the other NAL
/// units in order.
fn with_parameter_sets(nals: &[&[u8]], sps: &[u8], pps: &[u8]) -> Vec<u8> {
    const START: [u8; 4] = [0, 0, 0, 1];
    let find = |kind: u8| nals.iter().find(|n| n[0] & 0x1f == kind).copied();
    let mut out = Vec::new();
    for (own, ours) in [(find(headers::NAL_SPS), sps), (find(headers::NAL_PPS), pps)] {
        out.extend_from_slice(&START);
        out.extend_from_slice(own.unwrap_or(&ours[START.len()..]));
    }
    for nal in nals {
        if !matches!(nal[0] & 0x1f, headers::NAL_SPS | headers::NAL_PPS) {
            out.extend_from_slice(&START);
            out.extend_from_slice(nal);
        }
    }
    out
}

/// A libva parameter struct that starts all zero and is filled in place, never moved by value
/// as a `T`, so its padding bytes stay initialised (zero) and `bytes` may read them.
#[derive(Clone, Copy)]
pub struct PodBuf<T: Copy>(std::mem::MaybeUninit<T>);

impl<T: Copy> PodBuf<T> {
    /// All bytes zero. Only for the `repr(C)` libva parameter structs of integers and arrays of
    /// integers, for which zero is a valid value.
    pub fn zeroed() -> Self {
        Self(std::mem::MaybeUninit::zeroed())
    }

    /// Every byte of the struct, padding included (it is zero unless a driver-facing field wrote it).
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: built by `zeroed` and only written through `DerefMut` field stores, which do not
        // touch padding, so all `size_of::<T>()` bytes are initialised.
        unsafe {
            std::slice::from_raw_parts(self.0.as_ptr().cast::<u8>(), std::mem::size_of::<T>())
        }
    }
}

impl<T: Copy> std::ops::Deref for PodBuf<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: zero-initialised valid `T`, see `zeroed`.
        unsafe { self.0.assume_init_ref() }
    }
}

impl<T: Copy> std::ops::DerefMut for PodBuf<T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as above.
        unsafe { self.0.assume_init_mut() }
    }
}

/// The bytes of a plain C struct, for `vaCreateBuffer`. Only for structs without padding (all
/// `u32` fields); padded ones go through [`PodBuf`], because padding bytes are uninitialised in
/// an ordinary value.
pub fn pod_bytes<T: Copy>(value: &T) -> &[u8] {
    // SAFETY: `T` is a `Copy` repr(C) parameter struct; reading its bytes is what vaCreateBuffer does.
    unsafe {
        std::slice::from_raw_parts((value as *const T).cast::<u8>(), std::mem::size_of::<T>())
    }
}

/// A plain C struct read back from the bytes `pod_bytes` produced.
pub fn read_pod<T: Copy>(bytes: &[u8]) -> T {
    assert!(bytes.len() >= std::mem::size_of::<T>(), "buffer too short");
    // SAFETY: length checked; unaligned read of a POD value.
    unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<T>()) }
}

/// Concatenate the payload of a `VACodedBufferSegment` chain.
///
/// # Safety
/// `first` is null or points to a valid chain whose `buf` pointers are valid for `size` bytes.
pub unsafe fn read_segments(first: *const c_void) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut p = first;
    let mut hops = 0;
    while !p.is_null() {
        hops += 1;
        if hops > MAX_SEGMENTS {
            return Err(Error::Output("the coded buffer chain does not end".into()));
        }
        // SAFETY: the caller guarantees a valid chain.
        let seg = unsafe { &*p.cast::<VACodedBufferSegment>() };
        if !seg.buf.is_null() && seg.size > 0 {
            // SAFETY: `buf` holds `size` bytes of coded data.
            out.extend_from_slice(unsafe {
                std::slice::from_raw_parts(seg.buf.cast::<u8>(), seg.size as usize)
            });
        }
        p = seg.next;
    }
    Ok(out)
}
