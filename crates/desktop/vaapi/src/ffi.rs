//! Hand-written `repr(C)` mirror of the libva 1.x surface Parla needs (`libva.so.2`,
//! `libva-drm.so.2`). Field names follow the C headers so they can be checked against them;
//! `tests/layout.rs` compares every size and offset with numbers taken from the real headers.
//! C bitfield unions (`seq_fields`, `pic_fields`, ...) are a plain `u32`: set the bits by hand.
#![allow(
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    clippy::upper_case_acronyms
)]

use std::ffi::{c_char, c_int, c_uint, c_void};

pub type VADisplay = *mut c_void;
pub type VAStatus = c_int;
pub type VAGenericID = c_uint;
pub type VAConfigID = VAGenericID;
pub type VAContextID = VAGenericID;
pub type VASurfaceID = VAGenericID;
pub type VABufferID = VAGenericID;
pub type VAImageID = VAGenericID;
/// C enums are `int` sized.
pub type VAProfile = c_int;
pub type VAEntrypoint = c_int;
pub type VAConfigAttribType = c_int;
pub type VABufferType = c_int;

pub const VA_STATUS_SUCCESS: VAStatus = 0;
pub const VA_INVALID_ID: u32 = 0xffff_ffff;
pub const VA_INVALID_SURFACE: VASurfaceID = VA_INVALID_ID;
pub const VA_ATTRIB_NOT_SUPPORTED: u32 = 0x8000_0000;
pub const VA_PADDING_LOW: usize = 4;

// VAProfile
pub const VAProfileH264Main: VAProfile = 6;
pub const VAProfileH264High: VAProfile = 7;
pub const VAProfileH264ConstrainedBaseline: VAProfile = 13;

// VAEntrypoint
pub const VAEntrypointVLD: VAEntrypoint = 1;
pub const VAEntrypointEncSlice: VAEntrypoint = 6;
pub const VAEntrypointEncSliceLP: VAEntrypoint = 8;

// VAConfigAttribType
pub const VAConfigAttribRTFormat: VAConfigAttribType = 0;
pub const VAConfigAttribRateControl: VAConfigAttribType = 5;
pub const VAConfigAttribEncPackedHeaders: VAConfigAttribType = 10;
pub const VAConfigAttribEncMaxRefFrames: VAConfigAttribType = 13;
pub const VAConfigAttribEncSliceStructure: VAConfigAttribType = 15;
pub const VAConfigAttribMaxPictureWidth: VAConfigAttribType = 18;
pub const VAConfigAttribMaxPictureHeight: VAConfigAttribType = 19;

// Render target formats and rate control modes.
pub const VA_RT_FORMAT_YUV420: u32 = 0x0000_0001;
pub const VA_RC_NONE: u32 = 0x0000_0001;
pub const VA_RC_CBR: u32 = 0x0000_0002;
pub const VA_RC_VBR: u32 = 0x0000_0004;
pub const VA_RC_CQP: u32 = 0x0000_0010;

// VAEncPackedHeaderType and the packed header attribute bits.
pub const VAEncPackedHeaderSequence: u32 = 1;
pub const VAEncPackedHeaderPicture: u32 = 2;
pub const VAEncPackedHeaderSlice: u32 = 3;
pub const VAEncPackedHeaderRawData: u32 = 4;
pub const VA_ENC_PACKED_HEADER_NONE: u32 = 0x00;
pub const VA_ENC_PACKED_HEADER_SEQUENCE: u32 = 0x01;
pub const VA_ENC_PACKED_HEADER_PICTURE: u32 = 0x02;
pub const VA_ENC_PACKED_HEADER_SLICE: u32 = 0x04;
pub const VA_ENC_PACKED_HEADER_MISC: u32 = 0x08;
pub const VA_ENC_PACKED_HEADER_RAW_DATA: u32 = 0x10;

// VABufferType
pub const VAPictureParameterBufferType: VABufferType = 0;
pub const VAIQMatrixBufferType: VABufferType = 1;
pub const VASliceParameterBufferType: VABufferType = 4;
pub const VASliceDataBufferType: VABufferType = 5;
pub const VAEncCodedBufferType: VABufferType = 21;
pub const VAEncSequenceParameterBufferType: VABufferType = 22;
pub const VAEncPictureParameterBufferType: VABufferType = 23;
pub const VAEncSliceParameterBufferType: VABufferType = 24;
pub const VAEncPackedHeaderParameterBufferType: VABufferType = 25;
pub const VAEncPackedHeaderDataBufferType: VABufferType = 26;
pub const VAEncMiscParameterBufferType: VABufferType = 27;

// VAEncMiscParameterType
pub const VAEncMiscParameterTypeFrameRate: u32 = 0;
pub const VAEncMiscParameterTypeRateControl: u32 = 1;
pub const VAEncMiscParameterTypeMaxFrameSize: u32 = 4;
pub const VAEncMiscParameterTypeHRD: u32 = 5;

// VAPictureH264.flags
pub const VA_PICTURE_H264_INVALID: u32 = 0x01;
pub const VA_PICTURE_H264_TOP_FIELD: u32 = 0x02;
pub const VA_PICTURE_H264_BOTTOM_FIELD: u32 = 0x04;
pub const VA_PICTURE_H264_SHORT_TERM_REFERENCE: u32 = 0x08;
pub const VA_PICTURE_H264_LONG_TERM_REFERENCE: u32 = 0x10;

// VASliceParameterBufferH264.slice_data_flag
pub const VA_SLICE_DATA_FLAG_ALL: u32 = 0x00;
pub const VA_SLICE_DATA_FLAG_BEGIN: u32 = 0x01;
pub const VA_SLICE_DATA_FLAG_MIDDLE: u32 = 0x02;
pub const VA_SLICE_DATA_FLAG_END: u32 = 0x04;

pub const VA_PROGRESSIVE: c_int = 0x1;
pub const VA_FRAME_PICTURE: u32 = 0;
/// `VA_FOURCC('N', 'V', '1', '2')`.
pub const VA_FOURCC_NV12: u32 = 0x3231_564E;
pub const VA_LSB_FIRST: u32 = 1;

// VAGenericValueType and VASurfaceAttribType.
pub const VAGenericValueTypeInteger: i32 = 1;
pub const VAGenericValueTypePointer: i32 = 3;
pub const VASurfaceAttribPixelFormat: i32 = 1;
pub const VA_SURFACE_ATTRIB_SETTABLE: u32 = 0x0000_0002;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAConfigAttrib {
    pub type_: VAConfigAttribType,
    pub value: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAPictureH264 {
    pub picture_id: VASurfaceID,
    pub frame_idx: u32,
    pub flags: u32,
    pub TopFieldOrderCnt: i32,
    pub BottomFieldOrderCnt: i32,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VAEncSequenceParameterBufferH264 {
    pub seq_parameter_set_id: u8,
    pub level_idc: u8,
    pub intra_period: u32,
    pub intra_idr_period: u32,
    pub ip_period: u32,
    pub bits_per_second: u32,
    pub max_num_ref_frames: u32,
    pub picture_width_in_mbs: u16,
    pub picture_height_in_mbs: u16,
    /// Bitfield union: chroma_format_idc:2, frame_mbs_only_flag:1, mb_adaptive_frame_field_flag:1,
    /// seq_scaling_matrix_present_flag:1, direct_8x8_inference_flag:1, log2_max_frame_num_minus4:4,
    /// pic_order_cnt_type:2, log2_max_pic_order_cnt_lsb_minus4:4, delta_pic_order_always_zero_flag:1.
    pub seq_fields: u32,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub num_ref_frames_in_pic_order_cnt_cycle: u8,
    pub offset_for_non_ref_pic: i32,
    pub offset_for_top_to_bottom_field: i32,
    pub offset_for_ref_frame: [i32; 256],
    pub frame_cropping_flag: u8,
    pub frame_crop_left_offset: u32,
    pub frame_crop_right_offset: u32,
    pub frame_crop_top_offset: u32,
    pub frame_crop_bottom_offset: u32,
    pub vui_parameters_present_flag: u8,
    /// Bitfield union: aspect_ratio_info_present_flag:1, timing_info_present_flag:1,
    /// bitstream_restriction_flag:1, log2_max_mv_length_horizontal:5, log2_max_mv_length_vertical:5,
    /// fixed_frame_rate_flag:1, low_delay_hrd_flag:1, motion_vectors_over_pic_boundaries_flag:1.
    pub vui_fields: u32,
    pub aspect_ratio_idc: u8,
    pub sar_width: u32,
    pub sar_height: u32,
    pub num_units_in_tick: u32,
    pub time_scale: u32,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VAEncPictureParameterBufferH264 {
    pub CurrPic: VAPictureH264,
    pub ReferenceFrames: [VAPictureH264; 16],
    pub coded_buf: VABufferID,
    pub pic_parameter_set_id: u8,
    pub seq_parameter_set_id: u8,
    pub last_picture: u8,
    pub frame_num: u16,
    pub pic_init_qp: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    /// Bitfield union: idr_pic_flag:1, reference_pic_flag:2, entropy_coding_mode_flag:1,
    /// weighted_pred_flag:1, weighted_bipred_idc:2, constrained_intra_pred_flag:1,
    /// transform_8x8_mode_flag:1, deblocking_filter_control_present_flag:1,
    /// redundant_pic_cnt_present_flag:1, pic_order_present_flag:1, pic_scaling_matrix_present_flag:1.
    pub pic_fields: u32,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VAEncSliceParameterBufferH264 {
    pub macroblock_address: u32,
    pub num_macroblocks: u32,
    pub macroblock_info: VABufferID,
    pub slice_type: u8,
    pub pic_parameter_set_id: u8,
    pub idr_pic_id: u16,
    pub pic_order_cnt_lsb: u16,
    pub delta_pic_order_cnt_bottom: i32,
    pub delta_pic_order_cnt: [i32; 2],
    pub direct_spatial_mv_pred_flag: u8,
    pub num_ref_idx_active_override_flag: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub RefPicList0: [VAPictureH264; 32],
    pub RefPicList1: [VAPictureH264; 32],
    pub luma_log2_weight_denom: u8,
    pub chroma_log2_weight_denom: u8,
    pub luma_weight_l0_flag: u8,
    pub luma_weight_l0: [i16; 32],
    pub luma_offset_l0: [i16; 32],
    pub chroma_weight_l0_flag: u8,
    pub chroma_weight_l0: [[i16; 2]; 32],
    pub chroma_offset_l0: [[i16; 2]; 32],
    pub luma_weight_l1_flag: u8,
    pub luma_weight_l1: [i16; 32],
    pub luma_offset_l1: [i16; 32],
    pub chroma_weight_l1_flag: u8,
    pub chroma_weight_l1: [[i16; 2]; 32],
    pub chroma_offset_l1: [[i16; 2]; 32],
    pub cabac_init_idc: u8,
    pub slice_qp_delta: i8,
    pub disable_deblocking_filter_idc: u8,
    pub slice_alpha_c0_offset_div2: i8,
    pub slice_beta_offset_div2: i8,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

/// Header of a misc parameter buffer; the payload (`VAEncMiscParameterRateControl`, ...) follows
/// in the same buffer, starting at `data`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VAEncMiscParameterBuffer {
    pub type_: u32,
    pub data: [u32; 0],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAEncMiscParameterRateControl {
    pub bits_per_second: u32,
    pub target_percentage: u32,
    pub window_size: u32,
    pub initial_qp: u32,
    pub min_qp: u32,
    pub basic_unit_size: u32,
    /// Bitfield union: reset:1, disable_frame_skip:1, disable_bit_stuffing:1, mb_rate_control:4,
    /// temporal_id:8, cfs_I_frames:1, enable_parallel_brc:1, enable_dynamic_scaling:1,
    /// frame_tolerance_mode:2.
    pub rc_flags: u32,
    pub ICQ_quality_factor: u32,
    pub max_qp: u32,
    pub quality_factor: u32,
    pub target_frame_size: u32,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAEncMiscParameterFrameRate {
    /// Frames per second, or `num | (den << 16)`.
    pub framerate: u32,
    /// Bitfield union: temporal_id:8.
    pub framerate_flags: u32,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAEncMiscParameterHRD {
    pub initial_buffer_fullness: u32,
    pub buffer_size: u32,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAEncPackedHeaderParameterBuffer {
    pub type_: u32,
    pub bit_length: u32,
    pub has_emulation_bytes: u8,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VACodedBufferSegment {
    pub size: u32,
    pub bit_offset: u32,
    pub status: u32,
    pub reserved: u32,
    pub buf: *mut c_void,
    /// The next `VACodedBufferSegment`, or null.
    pub next: *mut c_void,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VAPictureParameterBufferH264 {
    pub CurrPic: VAPictureH264,
    pub ReferenceFrames: [VAPictureH264; 16],
    pub picture_width_in_mbs_minus1: u16,
    pub picture_height_in_mbs_minus1: u16,
    pub bit_depth_luma_minus8: u8,
    pub bit_depth_chroma_minus8: u8,
    pub num_ref_frames: u8,
    /// Bitfield union: chroma_format_idc:2, residual_colour_transform_flag:1,
    /// gaps_in_frame_num_value_allowed_flag:1, frame_mbs_only_flag:1, mb_adaptive_frame_field_flag:1,
    /// direct_8x8_inference_flag:1, MinLumaBiPredSize8x8:1, log2_max_frame_num_minus4:4,
    /// pic_order_cnt_type:2, log2_max_pic_order_cnt_lsb_minus4:4, delta_pic_order_always_zero_flag:1.
    pub seq_fields: u32,
    /// Deprecated in libva, still part of the layout.
    pub num_slice_groups_minus1: u8,
    pub slice_group_map_type: u8,
    pub slice_group_change_rate_minus1: u16,
    pub pic_init_qp_minus26: i8,
    pub pic_init_qs_minus26: i8,
    pub chroma_qp_index_offset: i8,
    pub second_chroma_qp_index_offset: i8,
    /// Bitfield union: entropy_coding_mode_flag:1, weighted_pred_flag:1, weighted_bipred_idc:2,
    /// transform_8x8_mode_flag:1, field_pic_flag:1, constrained_intra_pred_flag:1,
    /// pic_order_present_flag:1, deblocking_filter_control_present_flag:1,
    /// redundant_pic_cnt_present_flag:1, reference_pic_flag:1.
    pub pic_fields: u32,
    pub frame_num: u16,
    pub va_reserved: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VASliceParameterBufferH264 {
    pub slice_data_size: u32,
    pub slice_data_offset: u32,
    pub slice_data_flag: u32,
    pub slice_data_bit_offset: u16,
    pub first_mb_in_slice: u16,
    pub slice_type: u8,
    pub direct_spatial_mv_pred_flag: u8,
    pub num_ref_idx_l0_active_minus1: u8,
    pub num_ref_idx_l1_active_minus1: u8,
    pub cabac_init_idc: u8,
    pub slice_qp_delta: i8,
    pub disable_deblocking_filter_idc: u8,
    pub slice_alpha_c0_offset_div2: i8,
    pub slice_beta_offset_div2: i8,
    pub RefPicList0: [VAPictureH264; 32],
    pub RefPicList1: [VAPictureH264; 32],
    pub luma_log2_weight_denom: u8,
    pub chroma_log2_weight_denom: u8,
    pub luma_weight_l0_flag: u8,
    pub luma_weight_l0: [i16; 32],
    pub luma_offset_l0: [i16; 32],
    pub chroma_weight_l0_flag: u8,
    pub chroma_weight_l0: [[i16; 2]; 32],
    pub chroma_offset_l0: [[i16; 2]; 32],
    pub luma_weight_l1_flag: u8,
    pub luma_weight_l1: [i16; 32],
    pub luma_offset_l1: [i16; 32],
    pub chroma_weight_l1_flag: u8,
    pub chroma_weight_l1: [[i16; 2]; 32],
    pub chroma_offset_l1: [[i16; 2]; 32],
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VAIQMatrixBufferH264 {
    pub ScalingList4x4: [[u8; 16]; 6],
    pub ScalingList8x8: [[u8; 64]; 2],
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAImageFormat {
    pub fourcc: u32,
    pub byte_order: u32,
    pub bits_per_pixel: u32,
    pub depth: u32,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
    pub alpha_mask: u32,
    pub va_reserved: [u32; VA_PADDING_LOW],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VAImage {
    pub image_id: VAImageID,
    pub format: VAImageFormat,
    pub buf: VABufferID,
    pub width: u16,
    pub height: u16,
    pub data_size: u32,
    pub num_planes: u32,
    pub pitches: [u32; 3],
    pub offsets: [u32; 3],
    pub num_palette_entries: i32,
    pub entry_bytes: i32,
    pub component_order: [i8; 4],
    pub va_reserved: [u32; VA_PADDING_LOW],
}

/// `VAGenericValue.value`: a C union of `int32_t`, `float`, `void *` and a function pointer.
#[repr(C)]
#[derive(Clone, Copy)]
pub union VAGenericValueUnion {
    pub i: i32,
    pub f: f32,
    pub p: *mut c_void,
    pub fn_: Option<unsafe extern "C" fn()>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VAGenericValue {
    pub type_: i32,
    pub value: VAGenericValueUnion,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VASurfaceAttrib {
    pub type_: i32,
    pub flags: u32,
    pub value: VAGenericValue,
}

macro_rules! impl_zeroed {
    ($($t:ty),* $(,)?) => {$(
        impl $t {
            /// All bytes zero, the way C code starts a `va*` parameter struct.
            pub fn zeroed() -> Self {
                // SAFETY: plain-old-data C struct of integers and raw pointers; zero is valid.
                unsafe { std::mem::zeroed() }
            }
        }
    )*};
}
impl_zeroed!(
    VAEncSequenceParameterBufferH264,
    VAEncPictureParameterBufferH264,
    VAEncSliceParameterBufferH264,
    VACodedBufferSegment,
    VAPictureParameterBufferH264,
    VASliceParameterBufferH264,
    VAIQMatrixBufferH264,
);

pub type FnGetDisplayDRM = unsafe extern "C" fn(fd: c_int) -> VADisplay;
pub type FnInitialize = unsafe extern "C" fn(VADisplay, *mut c_int, *mut c_int) -> VAStatus;
pub type FnTerminate = unsafe extern "C" fn(VADisplay) -> VAStatus;
pub type FnQueryVendorString = unsafe extern "C" fn(VADisplay) -> *const c_char;
pub type FnMaxNum = unsafe extern "C" fn(VADisplay) -> c_int;
pub type FnQueryConfigProfiles =
    unsafe extern "C" fn(VADisplay, *mut VAProfile, *mut c_int) -> VAStatus;
pub type FnQueryConfigEntrypoints =
    unsafe extern "C" fn(VADisplay, VAProfile, *mut VAEntrypoint, *mut c_int) -> VAStatus;
pub type FnGetConfigAttributes = unsafe extern "C" fn(
    VADisplay,
    VAProfile,
    VAEntrypoint,
    *mut VAConfigAttrib,
    c_int,
) -> VAStatus;
pub type FnCreateConfig = unsafe extern "C" fn(
    VADisplay,
    VAProfile,
    VAEntrypoint,
    *mut VAConfigAttrib,
    c_int,
    *mut VAConfigID,
) -> VAStatus;
pub type FnDestroyConfig = unsafe extern "C" fn(VADisplay, VAConfigID) -> VAStatus;
pub type FnCreateSurfaces = unsafe extern "C" fn(
    VADisplay,
    c_uint,
    c_uint,
    c_uint,
    *mut VASurfaceID,
    c_uint,
    *mut VASurfaceAttrib,
    c_uint,
) -> VAStatus;
pub type FnDestroySurfaces = unsafe extern "C" fn(VADisplay, *mut VASurfaceID, c_int) -> VAStatus;
pub type FnCreateContext = unsafe extern "C" fn(
    VADisplay,
    VAConfigID,
    c_int,
    c_int,
    c_int,
    *mut VASurfaceID,
    c_int,
    *mut VAContextID,
) -> VAStatus;
pub type FnDestroyContext = unsafe extern "C" fn(VADisplay, VAContextID) -> VAStatus;
pub type FnCreateBuffer = unsafe extern "C" fn(
    VADisplay,
    VAContextID,
    VABufferType,
    c_uint,
    c_uint,
    *mut c_void,
    *mut VABufferID,
) -> VAStatus;
pub type FnDestroyBuffer = unsafe extern "C" fn(VADisplay, VABufferID) -> VAStatus;
pub type FnMapBuffer = unsafe extern "C" fn(VADisplay, VABufferID, *mut *mut c_void) -> VAStatus;
pub type FnUnmapBuffer = unsafe extern "C" fn(VADisplay, VABufferID) -> VAStatus;
pub type FnBeginPicture = unsafe extern "C" fn(VADisplay, VAContextID, VASurfaceID) -> VAStatus;
pub type FnRenderPicture =
    unsafe extern "C" fn(VADisplay, VAContextID, *mut VABufferID, c_int) -> VAStatus;
pub type FnEndPicture = unsafe extern "C" fn(VADisplay, VAContextID) -> VAStatus;
pub type FnSyncSurface = unsafe extern "C" fn(VADisplay, VASurfaceID) -> VAStatus;
pub type FnDeriveImage = unsafe extern "C" fn(VADisplay, VASurfaceID, *mut VAImage) -> VAStatus;
pub type FnCreateImage =
    unsafe extern "C" fn(VADisplay, *mut VAImageFormat, c_int, c_int, *mut VAImage) -> VAStatus;
pub type FnPutImage = unsafe extern "C" fn(
    VADisplay,
    VASurfaceID,
    VAImageID,
    c_int,
    c_int,
    c_uint,
    c_uint,
    c_int,
    c_int,
    c_uint,
    c_uint,
) -> VAStatus;
pub type FnGetImage = unsafe extern "C" fn(
    VADisplay,
    VASurfaceID,
    c_int,
    c_int,
    c_uint,
    c_uint,
    VAImageID,
) -> VAStatus;
pub type FnDestroyImage = unsafe extern "C" fn(VADisplay, VAImageID) -> VAStatus;
pub type FnErrorStr = unsafe extern "C" fn(VAStatus) -> *const c_char;
