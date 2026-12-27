//! Scaling lists: parsing, the fall-back rules of table 7-2 and the order libva wants.
//!
//! Lists are read in zig-zag (coded) order. [`Scaling`] keeps that order; [`Scaling::raster`]
//! converts to the raster order of `VAIQMatrixBufferH264`.

use super::reader::BitReader;
use crate::error::Error;

const DEFAULT_4X4_INTRA: [u8; 16] = [
    6, 13, 13, 20, 20, 20, 28, 28, 28, 28, 32, 32, 32, 37, 37, 42,
];
const DEFAULT_4X4_INTER: [u8; 16] = [
    10, 14, 14, 20, 20, 20, 24, 24, 24, 24, 27, 27, 27, 30, 30, 34,
];
const DEFAULT_8X8_INTRA: [u8; 64] = [
    6, 10, 10, 13, 11, 13, 16, 16, 16, 16, 18, 18, 18, 18, 18, 23, 23, 23, 23, 23, 23, 25, 25, 25,
    25, 25, 25, 25, 27, 27, 27, 27, 27, 27, 27, 27, 29, 29, 29, 29, 29, 29, 29, 31, 31, 31, 31, 31,
    31, 33, 33, 33, 33, 33, 36, 36, 36, 36, 38, 38, 38, 40, 40, 42,
];
const DEFAULT_8X8_INTER: [u8; 64] = [
    9, 13, 13, 15, 13, 15, 17, 17, 17, 17, 19, 19, 19, 19, 19, 21, 21, 21, 21, 21, 21, 22, 22, 22,
    22, 22, 22, 22, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 27, 27, 27, 27, 27,
    27, 28, 28, 28, 28, 28, 30, 30, 30, 30, 32, 32, 32, 33, 33, 35,
];

/// The six 4x4 lists (Intra Y, Cb, Cr, Inter Y, Cb, Cr) and the two 8x8 lists (Intra Y, Inter Y).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scaling {
    pub l4: [[u8; 16]; 6],
    pub l8: [[u8; 64]; 2],
}

impl Scaling {
    /// `Flat_4x4_16` and `Flat_8x8_16`: what a stream without scaling matrices uses.
    pub fn flat() -> Self {
        Self {
            l4: [[16; 16]; 6],
            l8: [[16; 64]; 2],
        }
    }

    /// The lists in raster order, the way libva takes them.
    pub fn raster(&self) -> Self {
        let z4 = zigzag(4);
        let z8 = zigzag(8);
        let mut out = Self::flat();
        for (dst, src) in out.l4.iter_mut().zip(&self.l4) {
            for (i, &v) in src.iter().enumerate() {
                dst[z4[i]] = v;
            }
        }
        for (dst, src) in out.l8.iter_mut().zip(&self.l8) {
            for (i, &v) in src.iter().enumerate() {
                dst[z8[i]] = v;
            }
        }
        out
    }
}

/// Raster index (`y * n + x`) of every position of the frame zig-zag scan of an `n` x `n` block.
pub fn zigzag(n: usize) -> Vec<usize> {
    let mut out = Vec::with_capacity(n * n);
    for s in 0..2 * n - 1 {
        // Odd diagonals run from the top right down to the left, even ones the other way.
        let xs: Vec<usize> = (0..=s).filter(|&x| x < n && s - x < n).collect();
        if s % 2 == 1 {
            out.extend(xs.iter().rev().map(|&x| (s - x) * n + x));
        } else {
            out.extend(xs.iter().map(|&x| (s - x) * n + x));
        }
    }
    out
}

/// What a `scaling_list()` loop wrote: which lists were present, which asked for the default
/// ("useDefaultScalingMatrixFlag"), and the values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScalingSyntax {
    pub present: [bool; 8],
    pub use_default: [bool; 8],
    pub lists: [Vec<u8>; 8],
}

impl ScalingSyntax {
    /// Read `count` (6 or 8) lists, each behind its presence flag.
    pub fn parse(r: &mut BitReader<'_>, count: usize) -> Result<Self, Error> {
        let mut s = Self {
            present: [false; 8],
            use_default: [false; 8],
            lists: Default::default(),
        };
        for i in 0..count {
            s.present[i] = r.flag()?;
            if s.present[i] {
                let size = if i < 6 { 16 } else { 64 };
                let (list, use_default) = parse_list(r, size)?;
                s.lists[i] = list;
                s.use_default[i] = use_default;
            }
        }
        Ok(s)
    }

    /// Apply the fall-back rules. `base` is the sequence level matrix when this is a picture
    /// level one (rule set B); with `None` rule set A applies (the defaults).
    pub fn resolve(&self, base: Option<&Scaling>) -> Scaling {
        let mut out = Scaling::flat();
        for i in 0..8 {
            let default = |i: usize| -> Vec<u8> {
                match i {
                    0..=2 => DEFAULT_4X4_INTRA.to_vec(),
                    3..=5 => DEFAULT_4X4_INTER.to_vec(),
                    6 => DEFAULT_8X8_INTRA.to_vec(),
                    _ => DEFAULT_8X8_INTER.to_vec(),
                }
            };
            let current = |out: &Scaling, i: usize| -> Vec<u8> {
                if i < 6 {
                    out.l4[i].to_vec()
                } else {
                    out.l8[i - 6].to_vec()
                }
            };
            let chosen: Vec<u8> = if self.present[i] && self.use_default[i] {
                default(i)
            } else if self.present[i] {
                self.lists[i].clone()
            } else if matches!(i, 0 | 3 | 6 | 7) {
                match base {
                    Some(b) => current(b, i),
                    None => default(i),
                }
            } else {
                current(&out, i - 1)
            };
            if i < 6 {
                out.l4[i].copy_from_slice(&chosen);
            } else {
                out.l8[i - 6].copy_from_slice(&chosen);
            }
        }
        out
    }
}

/// One `scaling_list()`: the values and whether it selected the default matrix.
fn parse_list(r: &mut BitReader<'_>, size: usize) -> Result<(Vec<u8>, bool), Error> {
    let mut list = vec![0u8; size];
    let (mut last, mut next) = (8i32, 8i32);
    let mut use_default = false;
    for (j, slot) in list.iter_mut().enumerate() {
        if next != 0 {
            let delta = r.se()?;
            if !(-128..=127).contains(&delta) {
                return Err(Error::Output("delta_scale is out of range".into()));
            }
            next = (last + delta + 256) % 256;
            use_default = j == 0 && next == 0;
        }
        *slot = if next == 0 { last as u8 } else { next as u8 };
        last = i32::from(*slot);
    }
    Ok((list, use_default))
}
