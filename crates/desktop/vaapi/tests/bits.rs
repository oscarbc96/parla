use vaapi::bits::{BitWriter, annexb_nal, escape_rbsp};

use crate::h264_parse::Reader;

#[test]
fn bits_are_written_most_significant_first() {
    let mut w = BitWriter::new();
    w.put_bit(true);
    w.put_bits(0b01, 2);
    w.put_bits(0xA, 4);
    assert_eq!(w.bit_len(), 7);
    assert_eq!(w.into_bytes(), vec![0b1011_0100]);
}

#[test]
fn ue_matches_the_standard_table() {
    // Table 9-3: codeNum 0..=6.
    let expect = ["1", "010", "011", "00100", "00101", "00110", "00111"];
    for (v, bits) in expect.iter().enumerate() {
        let mut w = BitWriter::new();
        w.put_ue(v as u32);
        assert_eq!(w.bit_len(), bits.len(), "ue({v})");
        let bytes = w.into_bytes();
        let mut r = Reader::new(&bytes);
        let got: String = (0..bits.len())
            .map(|_| char::from(b'0' + r.bit() as u8))
            .collect();
        assert_eq!(&got, bits, "ue({v})");
    }
}

#[test]
fn ue_and_se_round_trip_including_the_extremes() {
    let mut w = BitWriter::new();
    let ues = [0u32, 1, 2, 255, 256, 65_535, u32::MAX - 1];
    let ses = [0i32, 1, -1, 2, -2, 1000, -1000, i32::MAX, -i32::MAX];
    for &v in &ues {
        w.put_ue(v);
    }
    for &v in &ses {
        w.put_se(v);
    }
    let bytes = w.into_bytes();
    let mut r = Reader::new(&bytes);
    for &v in &ues {
        assert_eq!(r.ue(), v);
    }
    for &v in &ses {
        assert_eq!(r.se(), v);
    }
}

#[test]
fn se_mapping_is_1_minus1_2_minus2() {
    for (v, code) in [(0, 0), (1, 1), (-1, 2), (2, 3), (-2, 4)] {
        let (mut a, mut b) = (BitWriter::new(), BitWriter::new());
        a.put_se(v);
        b.put_ue(code);
        assert_eq!(a.into_bytes(), b.into_bytes(), "se({v})");
    }
}

#[test]
fn trailing_bits_pad_to_a_byte() {
    let mut w = BitWriter::new();
    w.put_bits(0b101, 3);
    w.put_trailing_bits();
    assert_eq!(w.into_bytes(), vec![0b1011_0000]);
    let mut aligned = BitWriter::new();
    aligned.put_bits(0xFF, 8);
    aligned.put_trailing_bits();
    assert_eq!(aligned.into_bytes(), vec![0xFF, 0x80]);
}

#[test]
fn emulation_prevention_inserts_03() {
    assert_eq!(escape_rbsp(&[0, 0, 0]), vec![0, 0, 3, 0]);
    assert_eq!(escape_rbsp(&[0, 0, 1]), vec![0, 0, 3, 1]);
    assert_eq!(escape_rbsp(&[0, 0, 2]), vec![0, 0, 3, 2]);
    assert_eq!(escape_rbsp(&[0, 0, 3]), vec![0, 0, 3, 3]);
    assert_eq!(escape_rbsp(&[0, 0, 4]), vec![0, 0, 4]);
    assert_eq!(
        escape_rbsp(&[0, 1, 0, 0, 0, 0, 1]),
        vec![0, 1, 0, 0, 3, 0, 0, 3, 1]
    );
    assert_eq!(escape_rbsp(&[]), Vec::<u8>::new());
}

#[test]
fn escaped_payload_unescapes_to_the_original() {
    let raw = [0u8, 0, 0, 0, 0, 1, 0, 0, 2, 9, 0, 0, 3, 0, 0];
    assert_eq!(crate::h264_parse::unescape(&escape_rbsp(&raw)), raw);
}

#[test]
fn annexb_nal_has_start_code_and_header() {
    let nal = annexb_nal(3, 7, &[0x42, 0, 0, 1]);
    assert_eq!(nal, vec![0, 0, 0, 1, 0x67, 0x42, 0, 0, 3, 1]);
    assert_eq!(annexb_nal(2, 1, &[0xAA])[4], 0x41);
}
