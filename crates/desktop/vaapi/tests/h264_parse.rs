//! A minimal H.264 parser for the tests: Annex B splitting, emulation prevention removal, SPS,
//! PPS and slice header (the shapes the encoder writes). Vaapi cannot depend on `calls`, so the
//! little that is needed is repeated here.
#![allow(dead_code)]

pub fn nal_units(annexb: &[u8]) -> Vec<&[u8]> {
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
    for (n, &s) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(annexb.len(), |&next| next - 3);
        while end > s && annexb[end - 1] == 0 {
            end -= 1;
        }
        out.push(&annexb[s..end]);
    }
    out
}

pub fn nal_type(nal: &[u8]) -> u8 {
    nal[0] & 0x1f
}

pub fn nal_ref_idc(nal: &[u8]) -> u8 {
    (nal[0] >> 5) & 3
}

pub fn unescape(nal_payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut zeros = 0;
    for &b in nal_payload {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn bit(&mut self) -> u32 {
        let b = (self.data[self.pos / 8] >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        u32::from(b)
    }
    pub fn bits(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |a, _| (a << 1) | self.bit())
    }
    pub fn ue(&mut self) -> u32 {
        let mut zeros = 0;
        while self.bit() == 0 {
            zeros += 1;
        }
        (1 << zeros) - 1 + self.bits(zeros)
    }
    pub fn se(&mut self) -> i32 {
        let k = self.ue();
        if k % 2 == 1 {
            k.div_ceil(2) as i32
        } else {
            -((k / 2) as i32)
        }
    }
    pub fn bit_pos(&self) -> usize {
        self.pos
    }
    /// After the RBSP trailing bits: a one followed by zeros to the end.
    pub fn at_trailing_bits(&self) -> bool {
        let mut p = self.pos;
        if p >= self.data.len() * 8 {
            return false;
        }
        let first = (self.data[p / 8] >> (7 - p % 8)) & 1;
        if first != 1 {
            return false;
        }
        p += 1;
        while p < self.data.len() * 8 {
            if (self.data[p / 8] >> (7 - p % 8)) & 1 != 0 {
                return false;
            }
            p += 1;
        }
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Sps {
    pub profile_idc: u32,
    pub constraint_flags: u32,
    pub level_idc: u32,
    pub log2_max_frame_num: u32,
    pub poc_type: u32,
    pub max_num_ref_frames: u32,
    pub width: u32,
    pub height: u32,
    pub frame_mbs_only: bool,
    pub direct_8x8: bool,
    pub vui: bool,
}

pub fn parse_sps(nal: &[u8]) -> Sps {
    assert_eq!(nal_type(nal), 7);
    let rbsp = unescape(&nal[1..]);
    let mut r = Reader::new(&rbsp);
    let profile_idc = r.bits(8);
    let constraint_flags = r.bits(8);
    let level_idc = r.bits(8);
    assert_eq!(r.ue(), 0, "sps id");
    let log2_max_frame_num = r.ue() + 4;
    let poc_type = r.ue();
    assert_eq!(poc_type, 2);
    let max_num_ref_frames = r.ue();
    assert_eq!(r.bit(), 0, "gaps");
    let mbw = r.ue() + 1;
    let mbh = r.ue() + 1;
    let frame_mbs_only = r.bit() == 1;
    let direct_8x8 = r.bit() == 1;
    let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
    if r.bit() == 1 {
        cl = r.ue();
        cr = r.ue();
        ct = r.ue();
        cb = r.ue();
    }
    let vui = r.bit() == 1;
    assert!(r.at_trailing_bits(), "trailing bits");
    Sps {
        profile_idc,
        constraint_flags,
        level_idc,
        log2_max_frame_num,
        poc_type,
        max_num_ref_frames,
        width: mbw * 16 - 2 * (cl + cr),
        height: mbh * 16 - 2 * (ct + cb),
        frame_mbs_only,
        direct_8x8,
        vui,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Pps {
    pub entropy_cabac: bool,
    pub num_slice_groups: u32,
    pub num_ref_idx_l0_default: u32,
    pub weighted_pred: bool,
    pub pic_init_qp: i32,
    pub deblocking_control: bool,
    pub constrained_intra: bool,
}

pub fn parse_pps(nal: &[u8]) -> Pps {
    assert_eq!(nal_type(nal), 8);
    let rbsp = unescape(&nal[1..]);
    let mut r = Reader::new(&rbsp);
    assert_eq!(r.ue(), 0);
    assert_eq!(r.ue(), 0);
    let entropy_cabac = r.bit() == 1;
    assert_eq!(r.bit(), 0);
    let num_slice_groups = r.ue() + 1;
    let num_ref_idx_l0_default = r.ue() + 1;
    assert_eq!(r.ue(), 0);
    let weighted_pred = r.bit() == 1;
    assert_eq!(r.bits(2), 0);
    let pic_init_qp = 26 + r.se();
    assert_eq!(r.se(), 0);
    assert_eq!(r.se(), 0);
    let deblocking_control = r.bit() == 1;
    let constrained_intra = r.bit() == 1;
    assert_eq!(r.bit(), 0, "redundant_pic_cnt_present");
    assert!(r.at_trailing_bits());
    Pps {
        entropy_cabac,
        num_slice_groups,
        num_ref_idx_l0_default,
        weighted_pred,
        pic_init_qp,
        deblocking_control,
        constrained_intra,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Slice {
    pub slice_type: u32,
    pub frame_num: u32,
    pub idr_pic_id: Option<u32>,
    pub slice_qp_delta: i32,
    pub disable_deblocking: u32,
    /// Bits consumed by the header.
    pub header_bits: usize,
}

/// Parse a slice header the way our PPS and SPS define it (`log2_max_frame_num` from the SPS).
/// `body` is the NAL payload after the NAL header byte, not unescaped (headers have no emulation).
pub fn parse_slice(nal_header: u8, body: &[u8], log2_max_frame_num: u32) -> Slice {
    let idr = nal_header & 0x1f == 5;
    let rbsp = unescape(body);
    let mut r = Reader::new(&rbsp);
    assert_eq!(r.ue(), 0, "first_mb");
    let slice_type = r.ue();
    assert_eq!(r.ue(), 0, "pps id");
    let frame_num = r.bits(log2_max_frame_num);
    let idr_pic_id = idr.then(|| r.ue());
    if slice_type.is_multiple_of(5) {
        assert_eq!(r.bit(), 0, "num_ref_idx_active_override");
        assert_eq!(r.bit(), 0, "ref_pic_list_modification_flag_l0");
    }
    if idr {
        assert_eq!(r.bit(), 0, "no_output_of_prior_pics");
        assert_eq!(r.bit(), 0, "long_term_reference");
    } else {
        assert_eq!(r.bit(), 0, "adaptive_ref_pic_marking");
    }
    let slice_qp_delta = r.se();
    let disable_deblocking = r.ue();
    if disable_deblocking != 1 {
        assert_eq!(r.se(), 0);
        assert_eq!(r.se(), 0);
    }
    Slice {
        slice_type,
        frame_num,
        idr_pic_id,
        slice_qp_delta,
        disable_deblocking,
        header_bits: r.bit_pos(),
    }
}
