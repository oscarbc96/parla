//! A bit writer with exp-Golomb codes and the NAL framing H.264 needs.

/// Writes bits most significant first, the order of an H.264 RBSP.
#[derive(Default, Debug, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    /// Bits used in the last byte of `bytes` (0 means the last byte is full or there is none).
    used: u32,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of bits written.
    pub fn bit_len(&self) -> usize {
        if self.used == 0 {
            self.bytes.len() * 8
        } else {
            (self.bytes.len() - 1) * 8 + self.used as usize
        }
    }

    /// One bit.
    pub fn put_bit(&mut self, bit: bool) {
        if self.used == 0 {
            self.bytes.push(0);
        }
        if bit {
            let last = self.bytes.len() - 1;
            self.bytes[last] |= 0x80 >> self.used;
        }
        self.used = (self.used + 1) % 8;
    }

    /// The low `n` bits of `value` (n at most 32), most significant first.
    pub fn put_bits(&mut self, value: u32, n: u32) {
        assert!(n <= 32);
        for i in (0..n).rev() {
            self.put_bit((value >> i) & 1 == 1);
        }
    }

    /// Unsigned exp-Golomb `ue(v)`.
    pub fn put_ue(&mut self, value: u32) {
        let v = u64::from(value) + 1;
        let len = 64 - v.leading_zeros();
        for _ in 0..len - 1 {
            self.put_bit(false);
        }
        for i in (0..len).rev() {
            self.put_bit((v >> i) & 1 == 1);
        }
    }

    /// Signed exp-Golomb `se(v)`: 1, -1, 2, -2 map to 1, 2, 3, 4.
    pub fn put_se(&mut self, value: i32) {
        let mapped = if value > 0 {
            (value as u32) * 2 - 1
        } else {
            value.unsigned_abs() * 2
        };
        self.put_ue(mapped);
    }

    /// The RBSP trailing bits: a one, then zeros up to the byte boundary.
    pub fn put_trailing_bits(&mut self) {
        self.put_bit(true);
        while self.used != 0 {
            self.put_bit(false);
        }
    }

    /// The bytes, the last one zero padded.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Inserts emulation prevention bytes: `00 00 0x` with x at most 3 becomes `00 00 03 0x`.
pub fn escape_rbsp(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + 4);
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// A NAL unit in Annex B: a four byte start code, the header and the escaped payload.
pub fn annexb_nal(nal_ref_idc: u8, nal_unit_type: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 1, (nal_ref_idc << 5) | nal_unit_type];
    out.extend_from_slice(&escape_rbsp(rbsp));
    out
}
