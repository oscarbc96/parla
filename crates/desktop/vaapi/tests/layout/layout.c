/*
 * Struct layout of the libva types that src/ffi.rs mirrors, taken from the real headers.
 * Not built by cargo. Produced with libva-dev 2.22.0 (Debian trixie) in a Linux container:
 *
 *   kiri run --rm --platform linux/<amd64|arm64> -v "$PWD":/w debian:trixie sh -c \
 *     'apt-get update -qq && apt-get install -y -qq gcc libva-dev >/dev/null &&
 *      gcc -o /tmp/layout /w/layout.c && /tmp/layout'
 *
 * Output lines: `size <Type> <bytes>` and `offset <Type>.<field> <bytes>`.
 * tests/layout.rs holds these numbers; regenerate both together.
 */
#include <stddef.h>
#include <stdio.h>
#include <va/va.h>
#include <va/va_drm.h>
#include <va/va_enc_h264.h>

#define S(T) printf("size " #T " %zu\n", sizeof(T))
#define O(T, F) printf("offset " #T "." #F " %zu\n", offsetof(T, F))

int main(void) {
    S(VAConfigAttrib); O(VAConfigAttrib, type); O(VAConfigAttrib, value);

    S(VAPictureH264);
    O(VAPictureH264, picture_id); O(VAPictureH264, frame_idx); O(VAPictureH264, flags);
    O(VAPictureH264, TopFieldOrderCnt); O(VAPictureH264, BottomFieldOrderCnt);

    S(VAEncSequenceParameterBufferH264);
    O(VAEncSequenceParameterBufferH264, seq_parameter_set_id);
    O(VAEncSequenceParameterBufferH264, level_idc);
    O(VAEncSequenceParameterBufferH264, intra_period);
    O(VAEncSequenceParameterBufferH264, intra_idr_period);
    O(VAEncSequenceParameterBufferH264, ip_period);
    O(VAEncSequenceParameterBufferH264, bits_per_second);
    O(VAEncSequenceParameterBufferH264, max_num_ref_frames);
    O(VAEncSequenceParameterBufferH264, picture_width_in_mbs);
    O(VAEncSequenceParameterBufferH264, picture_height_in_mbs);
    O(VAEncSequenceParameterBufferH264, seq_fields);
    O(VAEncSequenceParameterBufferH264, bit_depth_luma_minus8);
    O(VAEncSequenceParameterBufferH264, bit_depth_chroma_minus8);
    O(VAEncSequenceParameterBufferH264, num_ref_frames_in_pic_order_cnt_cycle);
    O(VAEncSequenceParameterBufferH264, offset_for_non_ref_pic);
    O(VAEncSequenceParameterBufferH264, offset_for_top_to_bottom_field);
    O(VAEncSequenceParameterBufferH264, offset_for_ref_frame);
    O(VAEncSequenceParameterBufferH264, frame_cropping_flag);
    O(VAEncSequenceParameterBufferH264, frame_crop_left_offset);
    O(VAEncSequenceParameterBufferH264, frame_crop_right_offset);
    O(VAEncSequenceParameterBufferH264, frame_crop_top_offset);
    O(VAEncSequenceParameterBufferH264, frame_crop_bottom_offset);
    O(VAEncSequenceParameterBufferH264, vui_parameters_present_flag);
    O(VAEncSequenceParameterBufferH264, vui_fields);
    O(VAEncSequenceParameterBufferH264, aspect_ratio_idc);
    O(VAEncSequenceParameterBufferH264, sar_width);
    O(VAEncSequenceParameterBufferH264, sar_height);
    O(VAEncSequenceParameterBufferH264, num_units_in_tick);
    O(VAEncSequenceParameterBufferH264, time_scale);

    S(VAEncPictureParameterBufferH264);
    O(VAEncPictureParameterBufferH264, CurrPic);
    O(VAEncPictureParameterBufferH264, ReferenceFrames);
    O(VAEncPictureParameterBufferH264, coded_buf);
    O(VAEncPictureParameterBufferH264, pic_parameter_set_id);
    O(VAEncPictureParameterBufferH264, seq_parameter_set_id);
    O(VAEncPictureParameterBufferH264, last_picture);
    O(VAEncPictureParameterBufferH264, frame_num);
    O(VAEncPictureParameterBufferH264, pic_init_qp);
    O(VAEncPictureParameterBufferH264, num_ref_idx_l0_active_minus1);
    O(VAEncPictureParameterBufferH264, num_ref_idx_l1_active_minus1);
    O(VAEncPictureParameterBufferH264, chroma_qp_index_offset);
    O(VAEncPictureParameterBufferH264, second_chroma_qp_index_offset);
    O(VAEncPictureParameterBufferH264, pic_fields);

    S(VAEncSliceParameterBufferH264);
    O(VAEncSliceParameterBufferH264, macroblock_address);
    O(VAEncSliceParameterBufferH264, num_macroblocks);
    O(VAEncSliceParameterBufferH264, macroblock_info);
    O(VAEncSliceParameterBufferH264, slice_type);
    O(VAEncSliceParameterBufferH264, pic_parameter_set_id);
    O(VAEncSliceParameterBufferH264, idr_pic_id);
    O(VAEncSliceParameterBufferH264, pic_order_cnt_lsb);
    O(VAEncSliceParameterBufferH264, delta_pic_order_cnt_bottom);
    O(VAEncSliceParameterBufferH264, delta_pic_order_cnt);
    O(VAEncSliceParameterBufferH264, direct_spatial_mv_pred_flag);
    O(VAEncSliceParameterBufferH264, num_ref_idx_active_override_flag);
    O(VAEncSliceParameterBufferH264, num_ref_idx_l0_active_minus1);
    O(VAEncSliceParameterBufferH264, num_ref_idx_l1_active_minus1);
    O(VAEncSliceParameterBufferH264, RefPicList0);
    O(VAEncSliceParameterBufferH264, RefPicList1);
    O(VAEncSliceParameterBufferH264, luma_log2_weight_denom);
    O(VAEncSliceParameterBufferH264, chroma_log2_weight_denom);
    O(VAEncSliceParameterBufferH264, luma_weight_l0_flag);
    O(VAEncSliceParameterBufferH264, luma_weight_l0);
    O(VAEncSliceParameterBufferH264, luma_offset_l0);
    O(VAEncSliceParameterBufferH264, chroma_weight_l0_flag);
    O(VAEncSliceParameterBufferH264, chroma_weight_l0);
    O(VAEncSliceParameterBufferH264, chroma_offset_l0);
    O(VAEncSliceParameterBufferH264, luma_weight_l1_flag);
    O(VAEncSliceParameterBufferH264, luma_weight_l1);
    O(VAEncSliceParameterBufferH264, luma_offset_l1);
    O(VAEncSliceParameterBufferH264, chroma_weight_l1_flag);
    O(VAEncSliceParameterBufferH264, chroma_weight_l1);
    O(VAEncSliceParameterBufferH264, chroma_offset_l1);
    O(VAEncSliceParameterBufferH264, cabac_init_idc);
    O(VAEncSliceParameterBufferH264, slice_qp_delta);
    O(VAEncSliceParameterBufferH264, disable_deblocking_filter_idc);
    O(VAEncSliceParameterBufferH264, slice_alpha_c0_offset_div2);
    O(VAEncSliceParameterBufferH264, slice_beta_offset_div2);

    S(VAEncMiscParameterBuffer); O(VAEncMiscParameterBuffer, type); O(VAEncMiscParameterBuffer, data);

    S(VAEncMiscParameterRateControl);
    O(VAEncMiscParameterRateControl, bits_per_second);
    O(VAEncMiscParameterRateControl, target_percentage);
    O(VAEncMiscParameterRateControl, window_size);
    O(VAEncMiscParameterRateControl, initial_qp);
    O(VAEncMiscParameterRateControl, min_qp);
    O(VAEncMiscParameterRateControl, basic_unit_size);
    O(VAEncMiscParameterRateControl, rc_flags);
    O(VAEncMiscParameterRateControl, ICQ_quality_factor);
    O(VAEncMiscParameterRateControl, max_qp);
    O(VAEncMiscParameterRateControl, quality_factor);
    O(VAEncMiscParameterRateControl, target_frame_size);

    S(VAEncMiscParameterFrameRate);
    O(VAEncMiscParameterFrameRate, framerate); O(VAEncMiscParameterFrameRate, framerate_flags);

    S(VAEncMiscParameterHRD);
    O(VAEncMiscParameterHRD, initial_buffer_fullness); O(VAEncMiscParameterHRD, buffer_size);

    S(VAEncPackedHeaderParameterBuffer);
    O(VAEncPackedHeaderParameterBuffer, type); O(VAEncPackedHeaderParameterBuffer, bit_length);
    O(VAEncPackedHeaderParameterBuffer, has_emulation_bytes);

    S(VACodedBufferSegment);
    O(VACodedBufferSegment, size); O(VACodedBufferSegment, bit_offset);
    O(VACodedBufferSegment, status); O(VACodedBufferSegment, reserved);
    O(VACodedBufferSegment, buf); O(VACodedBufferSegment, next);

    S(VAPictureParameterBufferH264);
    O(VAPictureParameterBufferH264, CurrPic);
    O(VAPictureParameterBufferH264, ReferenceFrames);
    O(VAPictureParameterBufferH264, picture_width_in_mbs_minus1);
    O(VAPictureParameterBufferH264, picture_height_in_mbs_minus1);
    O(VAPictureParameterBufferH264, bit_depth_luma_minus8);
    O(VAPictureParameterBufferH264, bit_depth_chroma_minus8);
    O(VAPictureParameterBufferH264, num_ref_frames);
    O(VAPictureParameterBufferH264, seq_fields);
    O(VAPictureParameterBufferH264, pic_init_qp_minus26);
    O(VAPictureParameterBufferH264, pic_init_qs_minus26);
    O(VAPictureParameterBufferH264, chroma_qp_index_offset);
    O(VAPictureParameterBufferH264, second_chroma_qp_index_offset);
    O(VAPictureParameterBufferH264, pic_fields);
    O(VAPictureParameterBufferH264, frame_num);

    S(VASliceParameterBufferH264);
    O(VASliceParameterBufferH264, slice_data_size);
    O(VASliceParameterBufferH264, slice_data_offset);
    O(VASliceParameterBufferH264, slice_data_flag);
    O(VASliceParameterBufferH264, slice_data_bit_offset);
    O(VASliceParameterBufferH264, first_mb_in_slice);
    O(VASliceParameterBufferH264, slice_type);
    O(VASliceParameterBufferH264, direct_spatial_mv_pred_flag);
    O(VASliceParameterBufferH264, num_ref_idx_l0_active_minus1);
    O(VASliceParameterBufferH264, num_ref_idx_l1_active_minus1);
    O(VASliceParameterBufferH264, cabac_init_idc);
    O(VASliceParameterBufferH264, slice_qp_delta);
    O(VASliceParameterBufferH264, disable_deblocking_filter_idc);
    O(VASliceParameterBufferH264, slice_alpha_c0_offset_div2);
    O(VASliceParameterBufferH264, slice_beta_offset_div2);
    O(VASliceParameterBufferH264, RefPicList0);
    O(VASliceParameterBufferH264, RefPicList1);
    O(VASliceParameterBufferH264, luma_log2_weight_denom);
    O(VASliceParameterBufferH264, chroma_log2_weight_denom);
    O(VASliceParameterBufferH264, luma_weight_l0_flag);
    O(VASliceParameterBufferH264, luma_weight_l0);
    O(VASliceParameterBufferH264, luma_offset_l0);
    O(VASliceParameterBufferH264, chroma_weight_l0_flag);
    O(VASliceParameterBufferH264, chroma_weight_l0);
    O(VASliceParameterBufferH264, chroma_offset_l0);
    O(VASliceParameterBufferH264, luma_weight_l1_flag);
    O(VASliceParameterBufferH264, luma_weight_l1);
    O(VASliceParameterBufferH264, luma_offset_l1);
    O(VASliceParameterBufferH264, chroma_weight_l1_flag);
    O(VASliceParameterBufferH264, chroma_weight_l1);
    O(VASliceParameterBufferH264, chroma_offset_l1);

    S(VAIQMatrixBufferH264);
    O(VAIQMatrixBufferH264, ScalingList4x4); O(VAIQMatrixBufferH264, ScalingList8x8);

    S(VAImageFormat);
    O(VAImageFormat, fourcc); O(VAImageFormat, byte_order); O(VAImageFormat, bits_per_pixel);
    O(VAImageFormat, depth); O(VAImageFormat, red_mask); O(VAImageFormat, green_mask);
    O(VAImageFormat, blue_mask); O(VAImageFormat, alpha_mask);

    S(VAImage);
    O(VAImage, image_id); O(VAImage, format); O(VAImage, buf); O(VAImage, width);
    O(VAImage, height); O(VAImage, data_size); O(VAImage, num_planes); O(VAImage, pitches);
    O(VAImage, offsets); O(VAImage, num_palette_entries); O(VAImage, entry_bytes);
    O(VAImage, component_order);

    S(VAGenericValue); O(VAGenericValue, type); O(VAGenericValue, value);
    S(VASurfaceAttrib); O(VASurfaceAttrib, type); O(VASurfaceAttrib, flags); O(VASurfaceAttrib, value);
    return 0;
}
