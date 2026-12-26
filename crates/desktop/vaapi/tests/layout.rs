//! Struct layout of the FFI mirror against the real libva 2.22 headers.
//!
//! The numbers come from `tests/layout/layout.c` (see its comment), run in a Linux container on
//! x86_64 and aarch64: both print the same values (LP64). Regenerate both together.
#![cfg(target_os = "linux")]
#![allow(non_snake_case)]

use std::mem::{offset_of, size_of};

use vaapi::ffi::*;

#[test]
fn layout_config_attrib() {
    assert_eq!(size_of::<VAConfigAttrib>(), 8);
    assert_eq!(offset_of!(VAConfigAttrib, type_), 0);
    assert_eq!(offset_of!(VAConfigAttrib, value), 4);
}

#[test]
fn layout_picture_h264() {
    assert_eq!(size_of::<VAPictureH264>(), 36);
    assert_eq!(offset_of!(VAPictureH264, picture_id), 0);
    assert_eq!(offset_of!(VAPictureH264, frame_idx), 4);
    assert_eq!(offset_of!(VAPictureH264, flags), 8);
    assert_eq!(offset_of!(VAPictureH264, TopFieldOrderCnt), 12);
    assert_eq!(offset_of!(VAPictureH264, BottomFieldOrderCnt), 16);
}

#[test]
fn layout_enc_sequence_parameter_buffer_h264() {
    assert_eq!(size_of::<VAEncSequenceParameterBufferH264>(), 1132);
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, seq_parameter_set_id),
        0
    );
    assert_eq!(offset_of!(VAEncSequenceParameterBufferH264, level_idc), 1);
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, intra_period),
        4
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, intra_idr_period),
        8
    );
    assert_eq!(offset_of!(VAEncSequenceParameterBufferH264, ip_period), 12);
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, bits_per_second),
        16
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, max_num_ref_frames),
        20
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, picture_width_in_mbs),
        24
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, picture_height_in_mbs),
        26
    );
    assert_eq!(offset_of!(VAEncSequenceParameterBufferH264, seq_fields), 28);
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, bit_depth_luma_minus8),
        32
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, bit_depth_chroma_minus8),
        33
    );
    assert_eq!(
        offset_of!(
            VAEncSequenceParameterBufferH264,
            num_ref_frames_in_pic_order_cnt_cycle
        ),
        34
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, offset_for_non_ref_pic),
        36
    );
    assert_eq!(
        offset_of!(
            VAEncSequenceParameterBufferH264,
            offset_for_top_to_bottom_field
        ),
        40
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, offset_for_ref_frame),
        44
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, frame_cropping_flag),
        1068
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, frame_crop_left_offset),
        1072
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, frame_crop_right_offset),
        1076
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, frame_crop_top_offset),
        1080
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, frame_crop_bottom_offset),
        1084
    );
    assert_eq!(
        offset_of!(
            VAEncSequenceParameterBufferH264,
            vui_parameters_present_flag
        ),
        1088
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, vui_fields),
        1092
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, aspect_ratio_idc),
        1096
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, sar_width),
        1100
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, sar_height),
        1104
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, num_units_in_tick),
        1108
    );
    assert_eq!(
        offset_of!(VAEncSequenceParameterBufferH264, time_scale),
        1112
    );
}

#[test]
fn layout_enc_picture_parameter_buffer_h264() {
    assert_eq!(size_of::<VAEncPictureParameterBufferH264>(), 648);
    assert_eq!(offset_of!(VAEncPictureParameterBufferH264, CurrPic), 0);
    assert_eq!(
        offset_of!(VAEncPictureParameterBufferH264, ReferenceFrames),
        36
    );
    assert_eq!(offset_of!(VAEncPictureParameterBufferH264, coded_buf), 612);
    assert_eq!(
        offset_of!(VAEncPictureParameterBufferH264, pic_parameter_set_id),
        616
    );
    assert_eq!(
        offset_of!(VAEncPictureParameterBufferH264, seq_parameter_set_id),
        617
    );
    assert_eq!(
        offset_of!(VAEncPictureParameterBufferH264, last_picture),
        618
    );
    assert_eq!(offset_of!(VAEncPictureParameterBufferH264, frame_num), 620);
    assert_eq!(
        offset_of!(VAEncPictureParameterBufferH264, pic_init_qp),
        622
    );
    assert_eq!(
        offset_of!(
            VAEncPictureParameterBufferH264,
            num_ref_idx_l0_active_minus1
        ),
        623
    );
    assert_eq!(
        offset_of!(
            VAEncPictureParameterBufferH264,
            num_ref_idx_l1_active_minus1
        ),
        624
    );
    assert_eq!(
        offset_of!(VAEncPictureParameterBufferH264, chroma_qp_index_offset),
        625
    );
    assert_eq!(
        offset_of!(
            VAEncPictureParameterBufferH264,
            second_chroma_qp_index_offset
        ),
        626
    );
    assert_eq!(offset_of!(VAEncPictureParameterBufferH264, pic_fields), 628);
}

#[test]
fn layout_enc_slice_parameter_buffer_h264() {
    assert_eq!(size_of::<VAEncSliceParameterBufferH264>(), 3140);
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, macroblock_address),
        0
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, num_macroblocks),
        4
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, macroblock_info),
        8
    );
    assert_eq!(offset_of!(VAEncSliceParameterBufferH264, slice_type), 12);
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, pic_parameter_set_id),
        13
    );
    assert_eq!(offset_of!(VAEncSliceParameterBufferH264, idr_pic_id), 14);
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, pic_order_cnt_lsb),
        16
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, delta_pic_order_cnt_bottom),
        20
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, delta_pic_order_cnt),
        24
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, direct_spatial_mv_pred_flag),
        32
    );
    assert_eq!(
        offset_of!(
            VAEncSliceParameterBufferH264,
            num_ref_idx_active_override_flag
        ),
        33
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, num_ref_idx_l0_active_minus1),
        34
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, num_ref_idx_l1_active_minus1),
        35
    );
    assert_eq!(offset_of!(VAEncSliceParameterBufferH264, RefPicList0), 36);
    assert_eq!(offset_of!(VAEncSliceParameterBufferH264, RefPicList1), 1188);
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, luma_log2_weight_denom),
        2340
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, chroma_log2_weight_denom),
        2341
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, luma_weight_l0_flag),
        2342
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, luma_weight_l0),
        2344
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, luma_offset_l0),
        2408
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, chroma_weight_l0_flag),
        2472
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, chroma_weight_l0),
        2474
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, chroma_offset_l0),
        2602
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, luma_weight_l1_flag),
        2730
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, luma_weight_l1),
        2732
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, luma_offset_l1),
        2796
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, chroma_weight_l1_flag),
        2860
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, chroma_weight_l1),
        2862
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, chroma_offset_l1),
        2990
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, cabac_init_idc),
        3118
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, slice_qp_delta),
        3119
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, disable_deblocking_filter_idc),
        3120
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, slice_alpha_c0_offset_div2),
        3121
    );
    assert_eq!(
        offset_of!(VAEncSliceParameterBufferH264, slice_beta_offset_div2),
        3122
    );
}

#[test]
fn layout_enc_misc_parameter_buffer() {
    assert_eq!(size_of::<VAEncMiscParameterBuffer>(), 4);
    assert_eq!(offset_of!(VAEncMiscParameterBuffer, type_), 0);
    assert_eq!(offset_of!(VAEncMiscParameterBuffer, data), 4);
}

#[test]
fn layout_enc_misc_parameter_rate_control() {
    assert_eq!(size_of::<VAEncMiscParameterRateControl>(), 60);
    assert_eq!(
        offset_of!(VAEncMiscParameterRateControl, bits_per_second),
        0
    );
    assert_eq!(
        offset_of!(VAEncMiscParameterRateControl, target_percentage),
        4
    );
    assert_eq!(offset_of!(VAEncMiscParameterRateControl, window_size), 8);
    assert_eq!(offset_of!(VAEncMiscParameterRateControl, initial_qp), 12);
    assert_eq!(offset_of!(VAEncMiscParameterRateControl, min_qp), 16);
    assert_eq!(
        offset_of!(VAEncMiscParameterRateControl, basic_unit_size),
        20
    );
    assert_eq!(offset_of!(VAEncMiscParameterRateControl, rc_flags), 24);
    assert_eq!(
        offset_of!(VAEncMiscParameterRateControl, ICQ_quality_factor),
        28
    );
    assert_eq!(offset_of!(VAEncMiscParameterRateControl, max_qp), 32);
    assert_eq!(
        offset_of!(VAEncMiscParameterRateControl, quality_factor),
        36
    );
    assert_eq!(
        offset_of!(VAEncMiscParameterRateControl, target_frame_size),
        40
    );
}

#[test]
fn layout_enc_misc_parameter_frame_rate() {
    assert_eq!(size_of::<VAEncMiscParameterFrameRate>(), 24);
    assert_eq!(offset_of!(VAEncMiscParameterFrameRate, framerate), 0);
    assert_eq!(offset_of!(VAEncMiscParameterFrameRate, framerate_flags), 4);
}

#[test]
fn layout_enc_misc_parameter_h_r_d() {
    assert_eq!(size_of::<VAEncMiscParameterHRD>(), 24);
    assert_eq!(
        offset_of!(VAEncMiscParameterHRD, initial_buffer_fullness),
        0
    );
    assert_eq!(offset_of!(VAEncMiscParameterHRD, buffer_size), 4);
}

#[test]
fn layout_enc_packed_header_parameter_buffer() {
    assert_eq!(size_of::<VAEncPackedHeaderParameterBuffer>(), 28);
    assert_eq!(offset_of!(VAEncPackedHeaderParameterBuffer, type_), 0);
    assert_eq!(offset_of!(VAEncPackedHeaderParameterBuffer, bit_length), 4);
    assert_eq!(
        offset_of!(VAEncPackedHeaderParameterBuffer, has_emulation_bytes),
        8
    );
}

#[test]
fn layout_coded_buffer_segment() {
    assert_eq!(size_of::<VACodedBufferSegment>(), 48);
    assert_eq!(offset_of!(VACodedBufferSegment, size), 0);
    assert_eq!(offset_of!(VACodedBufferSegment, bit_offset), 4);
    assert_eq!(offset_of!(VACodedBufferSegment, status), 8);
    assert_eq!(offset_of!(VACodedBufferSegment, reserved), 12);
    assert_eq!(offset_of!(VACodedBufferSegment, buf), 16);
    assert_eq!(offset_of!(VACodedBufferSegment, next), 24);
}

#[test]
fn layout_picture_parameter_buffer_h264() {
    assert_eq!(size_of::<VAPictureParameterBufferH264>(), 672);
    assert_eq!(offset_of!(VAPictureParameterBufferH264, CurrPic), 0);
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, ReferenceFrames),
        36
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, picture_width_in_mbs_minus1),
        612
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, picture_height_in_mbs_minus1),
        614
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, bit_depth_luma_minus8),
        616
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, bit_depth_chroma_minus8),
        617
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, num_ref_frames),
        618
    );
    assert_eq!(offset_of!(VAPictureParameterBufferH264, seq_fields), 620);
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, pic_init_qp_minus26),
        628
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, pic_init_qs_minus26),
        629
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, chroma_qp_index_offset),
        630
    );
    assert_eq!(
        offset_of!(VAPictureParameterBufferH264, second_chroma_qp_index_offset),
        631
    );
    assert_eq!(offset_of!(VAPictureParameterBufferH264, pic_fields), 632);
    assert_eq!(offset_of!(VAPictureParameterBufferH264, frame_num), 636);
}

#[test]
fn layout_slice_parameter_buffer_h264() {
    assert_eq!(size_of::<VASliceParameterBufferH264>(), 3128);
    assert_eq!(offset_of!(VASliceParameterBufferH264, slice_data_size), 0);
    assert_eq!(offset_of!(VASliceParameterBufferH264, slice_data_offset), 4);
    assert_eq!(offset_of!(VASliceParameterBufferH264, slice_data_flag), 8);
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, slice_data_bit_offset),
        12
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, first_mb_in_slice),
        14
    );
    assert_eq!(offset_of!(VASliceParameterBufferH264, slice_type), 16);
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, direct_spatial_mv_pred_flag),
        17
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, num_ref_idx_l0_active_minus1),
        18
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, num_ref_idx_l1_active_minus1),
        19
    );
    assert_eq!(offset_of!(VASliceParameterBufferH264, cabac_init_idc), 20);
    assert_eq!(offset_of!(VASliceParameterBufferH264, slice_qp_delta), 21);
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, disable_deblocking_filter_idc),
        22
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, slice_alpha_c0_offset_div2),
        23
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, slice_beta_offset_div2),
        24
    );
    assert_eq!(offset_of!(VASliceParameterBufferH264, RefPicList0), 28);
    assert_eq!(offset_of!(VASliceParameterBufferH264, RefPicList1), 1180);
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, luma_log2_weight_denom),
        2332
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, chroma_log2_weight_denom),
        2333
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, luma_weight_l0_flag),
        2334
    );
    assert_eq!(offset_of!(VASliceParameterBufferH264, luma_weight_l0), 2336);
    assert_eq!(offset_of!(VASliceParameterBufferH264, luma_offset_l0), 2400);
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, chroma_weight_l0_flag),
        2464
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, chroma_weight_l0),
        2466
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, chroma_offset_l0),
        2594
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, luma_weight_l1_flag),
        2722
    );
    assert_eq!(offset_of!(VASliceParameterBufferH264, luma_weight_l1), 2724);
    assert_eq!(offset_of!(VASliceParameterBufferH264, luma_offset_l1), 2788);
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, chroma_weight_l1_flag),
        2852
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, chroma_weight_l1),
        2854
    );
    assert_eq!(
        offset_of!(VASliceParameterBufferH264, chroma_offset_l1),
        2982
    );
}

#[test]
fn layout_i_q_matrix_buffer_h264() {
    assert_eq!(size_of::<VAIQMatrixBufferH264>(), 240);
    assert_eq!(offset_of!(VAIQMatrixBufferH264, ScalingList4x4), 0);
    assert_eq!(offset_of!(VAIQMatrixBufferH264, ScalingList8x8), 96);
}

#[test]
fn layout_image_format() {
    assert_eq!(size_of::<VAImageFormat>(), 48);
    assert_eq!(offset_of!(VAImageFormat, fourcc), 0);
    assert_eq!(offset_of!(VAImageFormat, byte_order), 4);
    assert_eq!(offset_of!(VAImageFormat, bits_per_pixel), 8);
    assert_eq!(offset_of!(VAImageFormat, depth), 12);
    assert_eq!(offset_of!(VAImageFormat, red_mask), 16);
    assert_eq!(offset_of!(VAImageFormat, green_mask), 20);
    assert_eq!(offset_of!(VAImageFormat, blue_mask), 24);
    assert_eq!(offset_of!(VAImageFormat, alpha_mask), 28);
}

#[test]
fn layout_image() {
    assert_eq!(size_of::<VAImage>(), 120);
    assert_eq!(offset_of!(VAImage, image_id), 0);
    assert_eq!(offset_of!(VAImage, format), 4);
    assert_eq!(offset_of!(VAImage, buf), 52);
    assert_eq!(offset_of!(VAImage, width), 56);
    assert_eq!(offset_of!(VAImage, height), 58);
    assert_eq!(offset_of!(VAImage, data_size), 60);
    assert_eq!(offset_of!(VAImage, num_planes), 64);
    assert_eq!(offset_of!(VAImage, pitches), 68);
    assert_eq!(offset_of!(VAImage, offsets), 80);
    assert_eq!(offset_of!(VAImage, num_palette_entries), 92);
    assert_eq!(offset_of!(VAImage, entry_bytes), 96);
    assert_eq!(offset_of!(VAImage, component_order), 100);
}

#[test]
fn layout_generic_value() {
    assert_eq!(size_of::<VAGenericValue>(), 16);
    assert_eq!(offset_of!(VAGenericValue, type_), 0);
    assert_eq!(offset_of!(VAGenericValue, value), 8);
}

#[test]
fn layout_surface_attrib() {
    assert_eq!(size_of::<VASurfaceAttrib>(), 24);
    assert_eq!(offset_of!(VASurfaceAttrib, type_), 0);
    assert_eq!(offset_of!(VASurfaceAttrib, flags), 4);
    assert_eq!(offset_of!(VASurfaceAttrib, value), 8);
}
