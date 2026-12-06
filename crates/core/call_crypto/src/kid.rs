//! The KID layout of design doc section 4.4, on RFC 9605 section 5.2:
//!
//! ```text
//! KID = (context << (S + E)) | (leaf_index << E) | (epoch mod 2^E)
//! ```
//!
//! with `E` = [`EPOCH_BITS`], `S` = [`index_bits`] of the epoch's leaf count, and the
//! context naming the [`Stream`].

use crate::aad::MediaKind;
use crate::error::KidError;

/// `E`: low epoch bits in a KID (16 epochs in flight).
pub const EPOCH_BITS: u8 = 4;

/// The largest `S`: leaf indices are `u32`.
pub const MAX_INDEX_BITS: u8 = 32;

/// A sender's stream, the KID context. Each has its own key, salt and counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Stream {
    /// Audio (context 0).
    Audio = 0,
    /// Camera video (context 1).
    Video = 1,
    /// Screen share (context 2).
    Screen = 2,
    /// Heartbeats (context 3, design doc section 4.6).
    Heartbeat = 3,
    /// Pointer and remote control events (context 4, remote control design doc
    /// `docs/specs/2026-11-28-call-remote-control-design.md` section 5.1).
    Control = 4,
}

impl Stream {
    /// The five streams in context order.
    pub const ALL: [Stream; 5] = [
        Stream::Audio,
        Stream::Video,
        Stream::Screen,
        Stream::Heartbeat,
        Stream::Control,
    ];

    /// The stream that carries a media type.
    pub const fn for_media(kind: MediaKind) -> Stream {
        match kind {
            MediaKind::Audio => Stream::Audio,
            MediaKind::Video => Stream::Video,
            MediaKind::Screen => Stream::Screen,
            MediaKind::Heartbeat => Stream::Heartbeat,
            MediaKind::Control => Stream::Control,
        }
    }

    /// The stream of a KID context, if it is one.
    pub const fn from_context(c: u64) -> Option<Stream> {
        match c {
            0 => Some(Stream::Audio),
            1 => Some(Stream::Video),
            2 => Some(Stream::Screen),
            3 => Some(Stream::Heartbeat),
            4 => Some(Stream::Control),
            _ => None,
        }
    }
}

/// `S`: the smallest number of bits with `leaf_count <= 2^S` (RFC 9605 section 5.2).
/// The leaf count of an epoch is its highest member leaf index plus one, so every member
/// index fits and every device computes the same value from the same tree.
pub const fn index_bits(leaf_count: u32) -> u8 {
    if leaf_count <= 1 {
        0
    } else {
        (32 - (leaf_count - 1).leading_zeros()) as u8
    }
}

/// The KID of `stream` of leaf `leaf` in `epoch`, with `index_bits` = `S`.
pub fn encode(stream: Stream, leaf: u32, epoch: u64, index_bits: u8) -> Result<u64, KidError> {
    if index_bits > MAX_INDEX_BITS {
        return Err(KidError::IndexBits);
    }
    if u64::from(leaf) >> index_bits != 0 {
        return Err(KidError::LeafTooLarge);
    }
    let epoch_lsb = epoch & ((1 << EPOCH_BITS) - 1);
    Ok(
        ((stream as u64) << (index_bits + EPOCH_BITS))
            | (u64::from(leaf) << EPOCH_BITS)
            | epoch_lsb,
    )
}

/// The low epoch bits of a KID, which select the epoch before `S` is known.
pub const fn epoch_lsb(kid: u64) -> u8 {
    (kid & ((1 << EPOCH_BITS) - 1)) as u8
}

/// The parts of a KID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KidParts {
    /// The stream (context).
    pub stream: Stream,
    /// The sender's leaf index.
    pub leaf: u32,
    /// The epoch's low [`EPOCH_BITS`] bits.
    pub epoch_lsb: u8,
}

/// Splits a KID with the epoch's `S`.
pub fn decode(kid: u64, index_bits: u8) -> Result<KidParts, KidError> {
    if index_bits > MAX_INDEX_BITS {
        return Err(KidError::IndexBits);
    }
    let leaf = (kid >> EPOCH_BITS) & ((1u64 << index_bits) - 1);
    let stream =
        Stream::from_context(kid >> (index_bits + EPOCH_BITS)).ok_or(KidError::UnknownStream)?;
    Ok(KidParts {
        stream,
        leaf: leaf as u32,
        epoch_lsb: epoch_lsb(kid),
    })
}
