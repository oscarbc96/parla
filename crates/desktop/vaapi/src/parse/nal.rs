//! Annex B NAL unit splitting and emulation prevention removal.

use crate::error::Error;

pub const NAL_NON_IDR: u8 = 1;
pub const NAL_DATA_PARTITION_A: u8 = 2;
pub const NAL_DATA_PARTITION_C: u8 = 4;
pub const NAL_IDR: u8 = 5;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;

/// The one byte NAL unit header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NalHeader {
    pub ref_idc: u8,
    pub unit_type: u8,
}

impl NalHeader {
    pub fn parse(byte: u8) -> Result<Self, Error> {
        if byte & 0x80 != 0 {
            return Err(Error::Output("forbidden_zero_bit is set".into()));
        }
        Ok(Self {
            ref_idc: (byte >> 5) & 3,
            unit_type: byte & 0x1f,
        })
    }
}

/// The NAL units of an Annex B byte stream (three or four byte start codes), each starting at its
/// header byte. Trailing zero bytes (`trailing_zero_8bits`, the zero of a four byte start code)
/// are not part of a NAL unit. Bytes before the first start code are ignored.
pub fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < data.len() {
        if data[i + 2] > 1 {
            i += 3;
        } else if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (n, &s) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |&next| next - 3);
        while end > s && data[end - 1] == 0 {
            end -= 1;
        }
        if end > s {
            out.push(&data[s..end]);
        }
    }
    out
}

/// Remove emulation prevention bytes: `00 00 03` becomes `00 00`.
pub fn unescape(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len());
    let mut zeros = 0;
    for &b in payload {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}
