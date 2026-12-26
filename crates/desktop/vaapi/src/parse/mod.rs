//! An H.264 bitstream parser: Annex B NAL units, SPS, PPS and slice headers.
//!
//! Only what a hardware decoder needs: everything a VA-API picture needs is read, macroblock data
//! is not. Syntax this decoder does not handle (interlaced, slice groups, 4:2:2, 4:4:4, high bit
//! depth, SP/SI slices, data partitioning) is [`Error::Unsupported`](crate::Error::Unsupported)
//! where it is seen; broken syntax is [`Error::Output`](crate::Error::Output).

pub mod nal;
pub mod pps;
pub mod reader;
pub mod scaling;
pub mod slice;
pub mod sps;
