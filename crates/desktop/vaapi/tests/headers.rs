use vaapi::headers::*;

use crate::h264_parse::*;

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn sps_640x360_matches_the_hand_derived_bytes() {
    // Derivation: see the module comment of `headers`.
    let g = Geometry::new(640, 360).unwrap();
    assert_eq!((g.coded_width(), g.coded_height()), (640, 368));
    assert_eq!(
        hex(&sps_nal(&g, 31)),
        "00 00 00 01 67 42 C0 1F DA 02 80 BF E5 40"
    );
}

#[test]
fn sps_1280x720_matches_the_hand_derived_bytes() {
    let g = Geometry::new(1280, 720).unwrap();
    assert_eq!(
        hex(&sps_nal(&g, 31)),
        "00 00 00 01 67 42 C0 1F DA 01 40 16 E4"
    );
}

#[test]
fn pps_matches_the_hand_derived_bytes() {
    assert_eq!(hex(&pps_nal()), "00 00 00 01 68 CE 3C 80");
}

#[test]
fn sps_parses_back_for_several_sizes() {
    for (w, h, cw, ch) in [
        (640, 360, 640, 368),
        (1280, 720, 1280, 720),
        (320, 180, 320, 192),
        (1920, 1080, 1920, 1088),
        (16, 16, 16, 16),
    ] {
        let g = Geometry::new(w, h).unwrap();
        assert_eq!((g.coded_width(), g.coded_height()), (cw, ch));
        let nal = sps_nal(&g, level_idc(g.mbs(), 30));
        let units = nal_units(&nal);
        assert_eq!(units.len(), 1);
        let sps = parse_sps(units[0]);
        assert_eq!((sps.width, sps.height), (w, h), "{w}x{h}");
        assert_eq!(sps.profile_idc, 66);
        assert_eq!(
            sps.constraint_flags & 0xC0,
            0xC0,
            "constraint_set0 and set1"
        );
        assert_eq!(sps.constraint_flags & 0x3F, 0);
        assert_eq!(sps.max_num_ref_frames, 1);
        assert_eq!(sps.log2_max_frame_num, 4);
        assert!(sps.frame_mbs_only && sps.direct_8x8 && !sps.vui);
    }
}

#[test]
fn odd_sizes_lose_the_last_column_and_row() {
    let g = Geometry::new(641, 361).unwrap();
    assert_eq!((g.width, g.height), (640, 360));
    let nal = sps_nal(&g, 31);
    let sps = parse_sps(nal_units(&nal)[0]);
    assert_eq!((sps.width, sps.height), (640, 360));
}

#[test]
fn bad_sizes_are_rejected() {
    assert!(Geometry::new(8, 360).is_err());
    assert!(Geometry::new(640, 0).is_err());
    assert!(Geometry::new(9000, 360).is_err());
}

#[test]
fn pps_parses_back_as_cavlc_single_slice_group() {
    let nal = pps_nal();
    let pps = parse_pps(nal_units(&nal)[0]);
    assert_eq!(
        pps,
        Pps {
            entropy_cabac: false,
            num_slice_groups: 1,
            num_ref_idx_l0_default: 1,
            weighted_pred: false,
            pic_init_qp: 26,
            deblocking_control: true,
            constrained_intra: false,
        }
    );
}

#[test]
fn level_is_3_1_for_the_call_profiles_and_grows_when_needed() {
    let mbs = |w: u32, h: u32| Geometry::new(w, h).unwrap().mbs();
    assert_eq!(level_idc(mbs(640, 360), 30), 31);
    assert_eq!(level_idc(mbs(1280, 720), 30), 31);
    assert_eq!(level_idc(mbs(1920, 1080), 30), 40);
    assert_eq!(level_idc(mbs(1280, 720), 60), 32);
    assert_eq!(level_idc(mbs(3840, 2160), 30), 51);
    assert_eq!(level_idc(1_000_000, 60), 52);
}

fn parse_packed(h: &PackedHeader) -> (u8, Slice) {
    assert_eq!(&h.data[..4], &[0, 0, 0, 1]);
    let nal_header = h.data[4];
    let slice = parse_slice(nal_header, &h.data[5..], 4);
    // bit_length covers start code, NAL header and exactly the header bits.
    assert_eq!(h.bit_length as usize, 40 + slice.header_bits);
    assert_eq!(h.data.len(), (h.bit_length as usize).div_ceil(8));
    (nal_header, slice)
}

#[test]
fn idr_slice_header_parses_back() {
    let p = slice_header_packed(&SliceHeader {
        idr: true,
        idr_pic_id: 7,
        frame_num: 0,
        slice_qp_delta: 0,
    });
    let (nal, s) = parse_packed(&p);
    assert_eq!(nal, 0x65);
    assert_eq!(s.slice_type, 2);
    assert_eq!(s.frame_num, 0);
    assert_eq!(s.idr_pic_id, Some(7));
    assert_eq!((s.slice_qp_delta, s.disable_deblocking), (0, 0));
}

#[test]
fn p_slice_header_parses_back_for_every_frame_num() {
    for frame_num in 0..MAX_FRAME_NUM {
        let p = slice_header_packed(&SliceHeader {
            idr: false,
            idr_pic_id: 0,
            frame_num,
            slice_qp_delta: -3,
        });
        let (nal, s) = parse_packed(&p);
        assert_eq!(nal, 0x41);
        assert_eq!(
            (s.slice_type, s.frame_num, s.idr_pic_id),
            (0, frame_num, None)
        );
        assert_eq!(s.slice_qp_delta, -3);
    }
}

#[test]
fn idr_pic_id_survives_large_values() {
    let p = slice_header_packed(&SliceHeader {
        idr: true,
        idr_pic_id: 65_535,
        frame_num: 0,
        slice_qp_delta: 0,
    });
    assert_eq!(parse_packed(&p).1.idr_pic_id, Some(65_535));
}
