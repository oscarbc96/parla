//! The decoder's bitstream parser: exp-Golomb, NAL splitting, SPS, PPS, slice headers and
//! scaling lists, against hand-built bitstreams and the encoder's own headers.

use vaapi::bits::{BitWriter, annexb_nal};
use vaapi::headers::{self, Geometry, SliceHeader as EncSlice};
use vaapi::parse::nal::{NalHeader, split_annexb, unescape};
use vaapi::parse::pps::Pps;
use vaapi::parse::reader::BitReader;
use vaapi::parse::scaling::{Scaling, ScalingSyntax, zigzag};
use vaapi::parse::slice::{Mmco, RefMod, SliceHeader, SliceKind};
use vaapi::parse::sps::Sps;

/// The payload of the NAL unit at `index` of an Annex B buffer, unescaped, and its header.
fn payload(annexb: &[u8], index: usize) -> (NalHeader, Vec<u8>) {
    let nals = split_annexb(annexb);
    let nal = nals[index];
    (NalHeader::parse(nal[0]).unwrap(), unescape(&nal[1..]))
}

#[test]
fn exp_golomb_codes() {
    // ue: 0, 1, 2, 3 = 1 010 011 00100
    let mut r = BitReader::new(&[0xA6, 0x40]);
    assert_eq!(
        [
            r.ue().unwrap(),
            r.ue().unwrap(),
            r.ue().unwrap(),
            r.ue().unwrap()
        ],
        [0, 1, 2, 3]
    );
    // se: 0, 1, -1, 2
    let mut r = BitReader::new(&[0xA6, 0x40]);
    assert_eq!(
        [
            r.se().unwrap(),
            r.se().unwrap(),
            r.se().unwrap(),
            r.se().unwrap()
        ],
        [0, 1, -1, 2]
    );
}

#[test]
fn exp_golomb_round_trips_the_writer() {
    let mut w = BitWriter::new();
    let values = [0u32, 1, 2, 7, 8, 254, 255, 65535, 1 << 20, u32::MAX - 1];
    for v in values {
        w.put_ue(v);
    }
    for v in [0i32, 5, -5, 1000, -1000, i32::MAX / 2] {
        w.put_se(v);
    }
    w.put_trailing_bits();
    let bytes = w.into_bytes();
    let mut r = BitReader::new(&bytes);
    for v in values {
        assert_eq!(r.ue().unwrap(), v);
    }
    for v in [0i32, 5, -5, 1000, -1000, i32::MAX / 2] {
        assert_eq!(r.se().unwrap(), v);
    }
    assert!(!r.more_rbsp_data());
}

#[test]
fn truncated_data_is_an_error_not_a_panic() {
    let mut r = BitReader::new(&[0x00]);
    assert!(r.ue().is_err());
    assert!(BitReader::new(&[]).u(1).is_err());
}

#[test]
fn more_rbsp_data_stops_at_the_stop_bit() {
    // 1010 1000: the stop bit is the last one.
    let mut r = BitReader::new(&[0b1010_1000]);
    assert!(r.more_rbsp_data());
    r.skip(2).unwrap();
    assert!(r.more_rbsp_data());
    r.skip(2).unwrap();
    assert!(!r.more_rbsp_data());
}

#[test]
fn splits_three_and_four_byte_start_codes() {
    let data = [
        0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 0, 0,
    ];
    let nals = split_annexb(&data);
    assert_eq!(
        nals,
        vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 9][..]]
    );
    assert!(split_annexb(&[1, 2, 3]).is_empty());
    assert!(split_annexb(&[]).is_empty());
}

#[test]
fn removes_emulation_prevention_bytes() {
    assert_eq!(
        unescape(&[0, 0, 3, 1, 0, 0, 3, 0, 0, 3]),
        [0, 0, 1, 0, 0, 0, 0]
    );
    // 00 00 03 only counts after two zeros.
    assert_eq!(unescape(&[0, 3, 0, 3]), [0, 3, 0, 3]);
    // Round trip with the encoder's escaping.
    let rbsp = [0u8, 0, 0, 0, 1, 0, 0, 2, 0, 0, 3, 0, 0];
    assert_eq!(unescape(&vaapi::bits::escape_rbsp(&rbsp)), rbsp);
}

#[test]
fn nal_header_rejects_the_forbidden_bit() {
    assert!(NalHeader::parse(0x80 | 0x65).is_err());
    let h = NalHeader::parse(0x65).unwrap();
    assert_eq!((h.ref_idc, h.unit_type), (3, 5));
}

#[test]
fn parses_the_encoders_sps_and_pps() {
    let geom = Geometry::new(640, 360).unwrap();
    let nal = headers::sps_nal(&geom, 31);
    let (h, rbsp) = payload(&nal, 0);
    assert_eq!(h.unit_type, 7);
    let sps = Sps::parse(&rbsp).unwrap();
    assert_eq!(
        (sps.profile_idc, sps.constraint_flags, sps.level_idc),
        (66, 0xC0, 31)
    );
    assert_eq!((sps.mb_width, sps.mb_height()), (40, 23));
    assert_eq!(sps.cropped_size(), (640, 360));
    assert_eq!((sps.poc_type, sps.max_num_ref_frames), (2, 1));
    assert_eq!(sps.max_frame_num(), 16);
    assert!(sps.frame_mbs_only && sps.direct_8x8_inference);
    assert!(sps.scaling.is_none() && sps.vui.is_none());
    assert_eq!(sps.crop, [0, 0, 0, 4]);

    let (h, rbsp) = payload(&headers::pps_nal(), 0);
    assert_eq!(h.unit_type, 8);
    let pps = Pps::parse(&rbsp).unwrap();
    assert_eq!((pps.id, pps.sps_id, pps.cabac), (0, 0, false));
    assert_eq!(pps.num_ref_idx_default, [1, 1]);
    assert!(pps.deblocking_filter_control_present && !pps.transform_8x8_mode);
    assert_eq!(pps.second_chroma_qp_index_offset, 0);
}

fn encoder_sets() -> (Sps, Pps) {
    let geom = Geometry::new(640, 360).unwrap();
    let sps = Sps::parse(&payload(&headers::sps_nal(&geom, 31), 0).1).unwrap();
    let pps = Pps::parse(&payload(&headers::pps_nal(), 0).1).unwrap();
    (sps, pps)
}

#[test]
fn parses_the_encoders_slice_headers() {
    let (sps, pps) = encoder_sets();
    for (idr, frame_num, qp) in [(true, 0, -3), (false, 7, 4), (false, 15, 0)] {
        let h = EncSlice {
            idr,
            idr_pic_id: 5,
            frame_num,
            slice_qp_delta: qp,
        };
        let packed = headers::slice_header_packed(&h);
        let (nal, rbsp) = payload(&packed.data, 0);
        let s = SliceHeader::parse(&rbsp, nal, |_| Some((&pps, &sps))).unwrap();
        assert_eq!(s.idr, idr);
        assert_eq!(s.frame_num, frame_num);
        assert_eq!(s.slice_qp_delta, qp);
        assert_eq!(s.kind, if idr { SliceKind::I } else { SliceKind::P });
        assert_eq!(s.first_mb_in_slice, 0);
        assert_eq!(s.nal_ref_idc, h.nal_ref_idc());
        assert_eq!(s.mmco, None);
        if idr {
            assert_eq!(s.idr_pic_id, 5);
            assert!(!s.long_term_reference);
        } else {
            assert_eq!(s.num_ref_idx_active, [1, 0]);
        }
        // The packed header is the start code, the NAL byte and the header bits.
        assert_eq!(s.header_bits, packed.bit_length as usize - 40);
    }
}

#[test]
fn a_missing_pps_is_an_error() {
    let (sps, pps) = encoder_sets();
    let h = EncSlice {
        idr: true,
        idr_pic_id: 0,
        frame_num: 0,
        slice_qp_delta: 0,
    };
    let (nal, rbsp) = payload(&headers::slice_header_packed(&h).data, 0);
    let r = SliceHeader::parse(&rbsp, nal, |id| (id == 9).then_some((&pps, &sps)));
    assert!(r.is_err());
}

/// A High profile SPS: scaling matrix with a default list, 1920x1080 cropped, VUI with timing,
/// HRD and bitstream restriction.
fn high_sps() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.put_bits(100, 8);
    w.put_bits(0, 8);
    w.put_bits(40, 8);
    w.put_ue(3); // sps id
    w.put_ue(1); // chroma_format_idc
    w.put_ue(0);
    w.put_ue(0); // bit depths 8
    w.put_bit(false); // qpprime
    w.put_bit(true); // seq_scaling_matrix_present_flag
    for i in 0..8 {
        match i {
            0 => {
                // present, useDefault: first delta makes nextScale 0.
                w.put_bit(true);
                w.put_se(-8);
            }
            1 => {
                // present, explicit: every value 20 (delta 12, then 0s).
                w.put_bit(true);
                w.put_se(12);
                for _ in 1..16 {
                    w.put_se(0);
                }
            }
            6 => {
                // present, ends early: value 30 then repeats through "nextScale 0".
                w.put_bit(true);
                w.put_se(22); // 30
                w.put_se(-30); // next = 0: the rest repeats 30
            }
            _ => w.put_bit(false),
        }
    }
    w.put_ue(2); // log2_max_frame_num_minus4: 6
    w.put_ue(0); // poc type 0
    w.put_ue(4); // log2_max_poc_lsb_minus4: 8
    w.put_ue(4); // max_num_ref_frames
    w.put_bit(false);
    w.put_ue(119); // 120 MBs wide
    w.put_ue(67); // 68 map units
    w.put_bit(true); // frame_mbs_only
    w.put_bit(true); // direct_8x8
    w.put_bit(true); // cropping
    w.put_ue(0);
    w.put_ue(0);
    w.put_ue(0);
    w.put_ue(4); // bottom: 8 rows
    w.put_bit(true); // vui present
    w.put_bit(true); // aspect_ratio_info_present
    w.put_bits(255, 8);
    w.put_bits(1, 16);
    w.put_bits(1, 16);
    w.put_bit(true); // overscan_info_present
    w.put_bit(false);
    w.put_bit(true); // video_signal_type_present
    w.put_bits(5, 3);
    w.put_bit(false);
    w.put_bit(true); // colour description
    w.put_bits(1, 8);
    w.put_bits(1, 8);
    w.put_bits(1, 8);
    w.put_bit(true); // chroma_loc_info_present
    w.put_ue(0);
    w.put_ue(0);
    w.put_bit(true); // timing_info_present
    w.put_bits(1, 32);
    w.put_bits(60, 32);
    w.put_bit(true);
    w.put_bit(true); // nal_hrd_parameters_present
    w.put_ue(1); // cpb_cnt_minus1: two
    w.put_bits(0, 8);
    for _ in 0..2 {
        w.put_ue(100);
        w.put_ue(200);
        w.put_bit(false);
    }
    w.put_bits(0, 20);
    w.put_bit(false); // vcl_hrd
    w.put_bit(false); // low_delay_hrd_flag
    w.put_bit(false); // pic_struct_present
    w.put_bit(true); // bitstream_restriction_flag
    w.put_bit(true);
    for _ in 0..4 {
        w.put_ue(2);
    }
    w.put_ue(2); // max_num_reorder_frames
    w.put_ue(4); // max_dec_frame_buffering
    w.put_trailing_bits();
    w.into_bytes()
}

#[test]
fn parses_a_high_sps_with_scaling_lists_and_vui() {
    let sps = Sps::parse(&high_sps()).unwrap();
    assert_eq!(sps.profile_idc, 100);
    assert_eq!(sps.id, 3);
    assert_eq!((sps.mb_width, sps.mb_height()), (120, 68));
    assert_eq!(sps.cropped_size(), (1920, 1080));
    assert_eq!(sps.log2_max_frame_num, 6);
    assert_eq!(sps.log2_max_poc_lsb, 8);
    assert_eq!(sps.max_num_ref_frames, 4);
    let vui = sps.vui.expect("bitstream_restriction");
    assert_eq!(
        (vui.max_num_reorder_frames, vui.max_dec_frame_buffering),
        (2, 4)
    );
    let s = sps.scaling.expect("scaling matrix");
    // List 0: use default (rule: Default_4x4_Intra).
    assert_eq!(s.l4[0][0], 6);
    assert_eq!(s.l4[0][15], 42);
    // List 1: explicit 20s; list 2 falls back to list 1.
    assert_eq!(s.l4[1], [20; 16]);
    assert_eq!(s.l4[2], [20; 16]);
    // List 3 (not present): default Inter; 4 and 5 follow it.
    assert_eq!(s.l4[3][0], 10);
    assert_eq!(s.l4[4], s.l4[3]);
    assert_eq!(s.l4[5], s.l4[3]);
    // 8x8 intra: 30 repeated; 8x8 inter: default.
    assert_eq!(s.l8[0], [30; 64]);
    assert_eq!(s.l8[1][0], 9);
    assert_eq!(s.l8[1][63], 35);
}

#[test]
fn refuses_what_a_hardware_decoder_here_cannot_do() {
    // 4:4:4 scaling lists are refused with Unsupported rather than mis-parsed.
    let mut w = BitWriter::new();
    w.put_bits(244, 8);
    w.put_bits(0, 8);
    w.put_bits(40, 8);
    w.put_ue(0);
    w.put_ue(3);
    w.put_bit(false);
    w.put_ue(0);
    w.put_ue(0);
    w.put_bit(false);
    w.put_bit(true);
    w.put_trailing_bits();
    assert!(matches!(
        Sps::parse(&w.into_bytes()),
        Err(vaapi::Error::Unsupported(_))
    ));
    // FMO.
    let mut w = BitWriter::new();
    w.put_ue(0);
    w.put_ue(0);
    w.put_bit(false);
    w.put_bit(false);
    w.put_ue(1); // num_slice_groups_minus1
    w.put_trailing_bits();
    assert!(matches!(
        Pps::parse(&w.into_bytes()),
        Err(vaapi::Error::Unsupported(_))
    ));
}

#[test]
fn zigzag_matches_the_h264_scan() {
    assert_eq!(
        zigzag(4),
        [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15]
    );
    let z8 = zigzag(8);
    assert_eq!(&z8[..10], &[0, 1, 8, 16, 9, 2, 3, 10, 17, 24]);
    assert_eq!(z8[63], 63);
    let mut sorted = z8.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..64).collect::<Vec<_>>());
}

#[test]
fn raster_conversion_moves_the_zigzag_index_to_its_position() {
    let mut s = Scaling::flat();
    for (i, v) in s.l4[0].iter_mut().enumerate() {
        *v = i as u8;
    }
    let r = s.raster();
    // Scan index 2 is raster position 4 (x 0, y 1).
    assert_eq!(r.l4[0][4], 2);
    assert_eq!(r.l4[0][1], 1);
    assert_eq!(r.l4[0][15], 15);
}

#[test]
fn pps_scaling_uses_rule_b_against_the_sps() {
    let sps_lists = {
        let mut s = Scaling::flat();
        s.l4[0] = [11; 16];
        s.l4[3] = [13; 16];
        s.l8[0] = [15; 64];
        s
    };
    let none = ScalingSyntax {
        present: [false; 8],
        use_default: [false; 8],
        lists: Default::default(),
    };
    let b = none.resolve(Some(&sps_lists));
    assert_eq!(b.l4[0], [11; 16]);
    assert_eq!(b.l4[1], [11; 16]);
    assert_eq!(b.l4[3], [13; 16]);
    assert_eq!(b.l4[5], [13; 16]);
    assert_eq!(b.l8[0], [15; 64]);
    // Rule A: the defaults.
    let a = none.resolve(None);
    assert_eq!(a.l4[0][0], 6);
    assert_eq!(a.l4[3][0], 10);
}

/// A PPS with the 8x8 transform, a picture matrix (list 0 only) and a second chroma offset.
#[test]
fn parses_a_high_pps() {
    let mut w = BitWriter::new();
    w.put_ue(2);
    w.put_ue(3);
    w.put_bit(true); // CABAC
    w.put_bit(true); // bottom_field_pic_order_in_frame_present
    w.put_ue(0);
    w.put_ue(2); // l0 default 3
    w.put_ue(1); // l1 default 2
    w.put_bit(true); // weighted_pred
    w.put_bits(2, 2); // implicit
    w.put_se(-4);
    w.put_se(0);
    w.put_se(2);
    w.put_bit(true);
    w.put_bit(true); // constrained intra
    w.put_bit(false);
    w.put_bit(true); // transform_8x8_mode
    w.put_bit(true); // pic_scaling_matrix_present
    for i in 0..8 {
        if i == 0 {
            w.put_bit(true);
            w.put_se(12);
            for _ in 1..16 {
                w.put_se(0);
            }
        } else {
            w.put_bit(false);
        }
    }
    w.put_se(-3);
    w.put_trailing_bits();
    let pps = Pps::parse(&w.into_bytes()).unwrap();
    assert_eq!((pps.id, pps.sps_id), (2, 3));
    assert!(pps.cabac && pps.bottom_field_pic_order_in_frame_present);
    assert_eq!(pps.num_ref_idx_default, [3, 2]);
    assert_eq!((pps.weighted_pred, pps.weighted_bipred_idc), (true, 2));
    assert_eq!(pps.pic_init_qp_minus26, -4);
    assert_eq!(pps.chroma_qp_index_offset, 2);
    assert!(pps.transform_8x8_mode && pps.constrained_intra_pred);
    assert_eq!(pps.second_chroma_qp_index_offset, -3);
    let s = pps.scaling.expect("matrix").resolve(None);
    assert_eq!(s.l4[0], [20; 16]);
    assert_eq!(s.l4[1], [20; 16]);
}

/// A B slice header with every optional part: modifications, explicit weights, marking.
#[test]
fn parses_a_b_slice_header_with_all_the_optional_parts() {
    let mut sps = Sps::parse(&high_sps()).unwrap();
    sps.id = 0;
    let mut w = BitWriter::new();
    w.put_ue(7);
    w.put_ue(6); // slice_type B (all slices)
    w.put_ue(0);
    w.put_bits(37, 6); // frame_num
    w.put_bits(200, 8); // poc lsb
    // pps: bottom_field_pic_order_in_frame_present
    w.put_se(-2); // delta_pic_order_cnt_bottom
    w.put_bit(true); // direct_spatial_mv_pred
    w.put_bit(true); // override
    w.put_ue(1); // l0: 2
    w.put_ue(0); // l1: 1
    w.put_bit(true); // list 0 modification
    w.put_ue(0);
    w.put_ue(2);
    w.put_ue(1);
    w.put_ue(0);
    w.put_ue(2);
    w.put_ue(5);
    w.put_ue(3);
    w.put_bit(false); // list 1
    // pred_weight_table (weighted_bipred_idc 1)
    w.put_ue(5);
    w.put_ue(3);
    for i in 0..2 {
        if i == 0 {
            w.put_bit(true);
            w.put_se(40);
            w.put_se(-2);
            w.put_bit(true);
            w.put_se(9);
            w.put_se(1);
            w.put_se(10);
            w.put_se(2);
        } else {
            w.put_bit(false);
            w.put_bit(false);
        }
    }
    w.put_bit(false);
    w.put_bit(false); // l1 entry: none
    // dec_ref_pic_marking: adaptive
    w.put_bit(true);
    w.put_ue(1); // op 1
    w.put_ue(4);
    w.put_ue(2); // op 2
    w.put_ue(3);
    w.put_ue(3); // op 3
    w.put_ue(1);
    w.put_ue(2);
    w.put_ue(4); // op 4
    w.put_ue(3);
    w.put_ue(5); // op 5
    w.put_ue(6); // op 6
    w.put_ue(0);
    w.put_ue(0); // end
    w.put_ue(2); // cabac_init_idc
    w.put_se(-6); // slice_qp_delta
    w.put_ue(2); // disable_deblocking_filter_idc
    w.put_se(0);
    w.put_se(0);
    w.put_trailing_bits();
    let rbsp = w.into_bytes();

    let pps = Pps {
        id: 0,
        sps_id: 0,
        cabac: true,
        bottom_field_pic_order_in_frame_present: true,
        num_ref_idx_default: [1, 1],
        weighted_pred: false,
        weighted_bipred_idc: 1,
        pic_init_qp_minus26: 0,
        pic_init_qs_minus26: 0,
        chroma_qp_index_offset: 0,
        deblocking_filter_control_present: true,
        constrained_intra_pred: false,
        redundant_pic_cnt_present: false,
        transform_8x8_mode: true,
        scaling: None,
        second_chroma_qp_index_offset: 0,
    };
    let nal = NalHeader {
        ref_idc: 2,
        unit_type: 1,
    };
    let s = SliceHeader::parse(&rbsp, nal, |_| Some((&pps, &sps))).unwrap();
    assert_eq!(s.kind, SliceKind::B);
    assert_eq!(s.first_mb_in_slice, 7);
    assert_eq!((s.frame_num, s.poc_lsb, s.delta_poc_bottom), (37, 200, -2));
    assert!(s.direct_spatial_mv_pred);
    assert_eq!(s.num_ref_idx_active, [2, 1]);
    assert_eq!(
        s.ref_mods[0],
        [RefMod::Subtract(2), RefMod::Add(0), RefMod::LongTerm(5)]
    );
    assert!(s.ref_mods[1].is_empty());
    let pw = s.pred_weight.expect("weights");
    assert_eq!((pw.luma_log2_denom, pw.chroma_log2_denom), (5, 3));
    assert_eq!(pw.l0.len(), 2);
    assert_eq!((pw.l0[0].luma_weight, pw.l0[0].luma_offset), (40, -2));
    assert_eq!(pw.l0[0].chroma_weight, [9, 10]);
    assert_eq!(pw.l0[0].chroma_offset, [1, 2]);
    // Absent weights are the defaults.
    assert!(!pw.l0[1].luma_flag);
    assert_eq!((pw.l0[1].luma_weight, pw.l0[1].luma_offset), (32, 0));
    assert_eq!(pw.l0[1].chroma_weight, [8, 8]);
    assert_eq!(pw.l1.len(), 1);
    assert_eq!(
        s.mmco.unwrap(),
        [
            Mmco::UnmarkShort { diff_minus1: 4 },
            Mmco::UnmarkLong {
                long_term_pic_num: 3
            },
            Mmco::ShortToLong {
                diff_minus1: 1,
                idx: 2
            },
            Mmco::MaxLongTermIdx { plus1: 3 },
            Mmco::ClearAll,
            Mmco::CurrentToLong { idx: 0 },
        ]
    );
    assert_eq!(s.cabac_init_idc, 2);
    assert_eq!(s.slice_qp_delta, -6);
    assert_eq!(s.disable_deblocking_filter_idc, 2);
    assert_eq!(
        (s.slice_alpha_c0_offset_div2, s.slice_beta_offset_div2),
        (0, 0)
    );
}

#[test]
fn escape_and_split_compose_with_the_nal_builder() {
    let rbsp = [0u8, 0, 1, 0xff, 0, 0, 0];
    let nal = annexb_nal(2, 1, &rbsp);
    let (h, back) = payload(&nal, 0);
    assert_eq!((h.ref_idc, h.unit_type), (2, 1));
    // The NAL ends in the escape byte 03, so the last two zeros survive: cabac_zero_words.
    assert_eq!(back, &rbsp[..6]);
}
