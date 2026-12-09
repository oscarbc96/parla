//! The SFrame header check of the relay (design D 9).
//!
//! With end-to-end encryption on, a media packet whose `MediaPacket.data` does
//! not start with a well-formed SFrame header (RFC 9605 section 4.3) plus at
//! least an authentication tag is dropped as `Dropped::Plain`. The relay reads
//! no key, no epoch and no KID layout: it only checks the framing, so an old
//! or broken client cannot send readable media. This is not a defence against
//! the server, which clients do not need.

/// The authentication tag of the chosen suite, `AES_128_GCM_SHA256_128`.
pub const TAG_BYTES: usize = 16;

/// The length of a well-formed SFrame header at the start of `data`, or
/// `None` when the config byte, a length or a value is not RFC 9605.
///
/// The config byte is `X|K|Y|C`: a KID or CTR in `0..=7` sits in the byte, a
/// larger one is appended in the fewest bytes that hold it.
pub fn header_len(data: &[u8]) -> Option<usize> {
    let config = *data.first()?;
    let extended_kid = config & 0x80 != 0;
    let k = usize::from((config >> 4) & 0x07);
    let extended_ctr = config & 0x08 != 0;
    let c = usize::from(config & 0x07);
    let kid_len = if extended_kid { k + 1 } else { 0 };
    let ctr_len = if extended_ctr { c + 1 } else { 0 };
    let total = 1 + kid_len + ctr_len;
    let rest = data.get(1..total)?;
    if extended_kid && !minimal(&rest[..kid_len], 8) {
        return None;
    }
    if extended_ctr && !minimal(&rest[kid_len..], 8) {
        return None;
    }
    Some(total)
}

/// Whether `data` starts with an SFrame header and has a tag's worth of
/// ciphertext after it.
pub fn well_formed(data: &[u8]) -> bool {
    header_len(data).is_some_and(|n| data.len() >= n + TAG_BYTES)
}

/// A value carried outside the config byte must need that many bytes: the
/// first is not zero, and a one-byte value is at least 8 (0 to 7 stay in the
/// byte).
fn minimal(bytes: &[u8], small: u8) -> bool {
    match bytes {
        [] => false,
        [one] => *one >= small,
        [first, ..] => *first != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(header: &[u8]) -> Vec<u8> {
        let mut v = header.to_vec();
        v.extend_from_slice(&[0u8; TAG_BYTES]);
        v
    }

    #[test]
    fn the_four_header_forms_are_read() {
        // KID and CTR in the config byte.
        assert_eq!(header_len(&frame(&[0b0000_0001])), Some(1));
        assert_eq!(header_len(&[0b0000_0111]), Some(1));
        // KID in the byte, CTR appended (one byte, two bytes).
        assert_eq!(header_len(&[0b0000_1000, 0x08]), Some(2));
        assert_eq!(header_len(&[0b0000_1001, 0x01, 0x00]), Some(3));
        // KID appended, CTR in the byte.
        assert_eq!(header_len(&[0b1000_0001, 0x08]), Some(2));
        // Both appended: a two-byte KID and a three-byte CTR.
        assert_eq!(
            header_len(&[0b1001_1010, 0x01, 0x00, 0x01, 0x00, 0x00]),
            Some(6)
        );
    }

    #[test]
    fn only_the_shortest_encoding_is_well_formed() {
        // A value below 8 belongs in the config byte.
        assert_eq!(header_len(&[0b1000_0000, 0x07]), None);
        // A two-byte value with a leading zero is not the shortest.
        assert_eq!(header_len(&[0b1001_0000, 0x00, 0x01]), None);
        // The prefix 11 is invalid.
        assert_eq!(header_len(&[0b1100_0000]), None);
        // 8 in one byte and 256 in two are fine.
        assert_eq!(header_len(&[0b1000_0000, 0x08]), Some(2));
        assert_eq!(header_len(&[0b1001_0000, 0x01, 0x00]), Some(3));
    }

    #[test]
    fn a_tag_is_required() {
        assert!(!well_formed(&[]));
        assert!(!well_formed(&[0]));
        assert!(!well_formed(&[0u8; TAG_BYTES]));
        assert!(well_formed(&frame(&[0])));
        // A header whose lengths run past the packet is not SFrame.
        assert!(!well_formed(&[0xff]));
        assert!(!well_formed(&[0b1111_1111, 0x01, 0x00]));
    }
}
