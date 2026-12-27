//! A bit reader over an RBSP (emulation prevention bytes already removed): fixed width fields
//! and exp-Golomb codes.

use crate::error::Error;

fn truncated() -> Error {
    Error::Output("bitstream ends inside a syntax element".into())
}

#[derive(Clone, Debug)]
pub struct BitReader<'a> {
    data: &'a [u8],
    /// Next bit to read.
    pos: usize,
    /// Position of the `rbsp_stop_one_bit`: bits at and after it are trailing bits.
    stop: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        // The stop bit is the last one bit of the RBSP.
        let stop = data
            .iter()
            .rposition(|&b| b != 0)
            .map_or(0, |i| i * 8 + 7 - data[i].trailing_zeros() as usize);
        Self { data, pos: 0, stop }
    }

    /// Bits read so far.
    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn bit(&mut self) -> Result<u32, Error> {
        let byte = *self.data.get(self.pos / 8).ok_or_else(truncated)?;
        let b = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Ok(u32::from(b))
    }

    pub fn flag(&mut self) -> Result<bool, Error> {
        Ok(self.bit()? == 1)
    }

    /// `u(n)`, n at most 32.
    pub fn u(&mut self, n: u32) -> Result<u32, Error> {
        assert!(n <= 32);
        let mut v: u64 = 0;
        for _ in 0..n {
            v = (v << 1) | u64::from(self.bit()?);
        }
        Ok(v as u32)
    }

    pub fn skip(&mut self, n: usize) -> Result<(), Error> {
        if self.pos + n > self.data.len() * 8 {
            return Err(truncated());
        }
        self.pos += n;
        Ok(())
    }

    /// `ue(v)`.
    pub fn ue(&mut self) -> Result<u32, Error> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 32 {
                return Err(Error::Output("exp-Golomb code is too long".into()));
            }
        }
        if zeros == 32 {
            // Only 2^32 - 1 has 32 leading zeros: ue(v) = 2^32 - 2 at most.
            return Err(Error::Output("exp-Golomb value out of range".into()));
        }
        let rest = self.u(zeros)?;
        Ok(((1u64 << zeros) - 1 + u64::from(rest)) as u32)
    }

    /// `se(v)`.
    pub fn se(&mut self) -> Result<i32, Error> {
        let k = i64::from(self.ue()?);
        Ok(if k & 1 == 1 { (k + 1) / 2 } else { -(k / 2) } as i32)
    }

    /// `more_rbsp_data()`: true while something other than the trailing bits is left.
    pub fn more_rbsp_data(&self) -> bool {
        self.pos < self.stop
    }
}
