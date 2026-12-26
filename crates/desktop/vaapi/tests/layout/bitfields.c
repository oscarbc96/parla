/*
 * Bit positions of the bitfield unions of VAPictureParameterBufferH264 (seq_fields, pic_fields),
 * taken from the real headers. Not built by cargo. Produced with libva-dev 2.22.0 (Debian
 * trixie) in a Linux container:
 *
 *   kiri run --rm --platform linux/<amd64|arm64> -v "$PWD":/w debian:trixie sh -c \
 *     'apt-get update -qq && apt-get install -y -qq gcc libva-dev >/dev/null &&
 *      gcc -o /tmp/bitfields /w/bitfields.c && /tmp/bitfields'
 *
 * Output lines: `seq|pic <field> <u32 with every bit of that field set>`.
 * tests/decode_va.rs holds these numbers; regenerate both together.
 */
#include <stdio.h>
#include <string.h>
#include <va/va.h>

#define SEQ(F, V) do { VAPictureParameterBufferH264 p; memset(&p, 0, sizeof p); \
    p.seq_fields.bits.F = V; printf("seq " #F " %u\n", p.seq_fields.value); } while (0)
#define PIC(F, V) do { VAPictureParameterBufferH264 p; memset(&p, 0, sizeof p); \
    p.pic_fields.bits.F = V; printf("pic " #F " %u\n", p.pic_fields.value); } while (0)

int main(void) {
    SEQ(chroma_format_idc, 3);
    SEQ(residual_colour_transform_flag, 1);
    SEQ(gaps_in_frame_num_value_allowed_flag, 1);
    SEQ(frame_mbs_only_flag, 1);
    SEQ(mb_adaptive_frame_field_flag, 1);
    SEQ(direct_8x8_inference_flag, 1);
    SEQ(MinLumaBiPredSize8x8, 1);
    SEQ(log2_max_frame_num_minus4, 15);
    SEQ(pic_order_cnt_type, 3);
    SEQ(log2_max_pic_order_cnt_lsb_minus4, 15);
    SEQ(delta_pic_order_always_zero_flag, 1);

    PIC(entropy_coding_mode_flag, 1);
    PIC(weighted_pred_flag, 1);
    PIC(weighted_bipred_idc, 3);
    PIC(transform_8x8_mode_flag, 1);
    PIC(field_pic_flag, 1);
    PIC(constrained_intra_pred_flag, 1);
    PIC(pic_order_present_flag, 1);
    PIC(deblocking_filter_control_present_flag, 1);
    PIC(redundant_pic_cnt_present_flag, 1);
    PIC(reference_pic_flag, 1);
    return 0;
}
