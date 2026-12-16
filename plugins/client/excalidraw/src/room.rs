//! Make a new live-room link, like Excalidraw's `generateCollaborationLinkData`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// `ROOM_ID_BYTES` in Excalidraw's `excalidraw-app/data/index.ts`.
const ROOM_ID_BYTES: usize = 10;
/// `ENCRYPTION_KEY_BITS` (128) in `@excalidraw/common`.
const KEY_BYTES: usize = 16;
const HEX: &[u8; 16] = b"0123456789abcdef";

/// A new live room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    /// 10 random bytes as 20 lowercase hex characters.
    pub id: String,
    /// 16 random bytes (an AES-128 key) as 22 base64url characters, no padding.
    pub key: String,
}

impl Room {
    /// The link to share: `<origin>/#room=<id>,<key>`. `origin` has no trailing slash.
    pub fn link(&self, origin: &str) -> String {
        format!("{origin}/#room={},{}", self.id, self.key)
    }
}

/// Make a room from `fill`, which writes random bytes (the room id first, then the key).
pub fn new_room(mut fill: impl FnMut(&mut [u8])) -> Room {
    let mut id = [0u8; ROOM_ID_BYTES];
    fill(&mut id);
    let mut key = [0u8; KEY_BYTES];
    fill(&mut key);
    let mut hex = String::with_capacity(ROOM_ID_BYTES * 2);
    for b in id {
        hex.push(char::from(HEX[usize::from(b >> 4)]));
        hex.push(char::from(HEX[usize::from(b & 15)]));
    }
    Room {
        id: hex,
        key: URL_SAFE_NO_PAD.encode(key),
    }
}

/// Fill `buf` from the operating system (`wasi:random` in the host).
pub fn os_random(buf: &mut [u8]) {
    getrandom::fill(buf).expect("the operating system provides random bytes");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{self, Link};

    fn counting(start: u8) -> impl FnMut(&mut [u8]) {
        let mut next = start;
        move |buf| {
            for b in buf {
                *b = next;
                next = next.wrapping_add(1);
            }
        }
    }

    #[test]
    fn id_is_10_bytes_lowercase_hex_then_key_16_bytes_base64url() {
        let room = new_room(counting(0xf0));
        assert_eq!(room.id, "f0f1f2f3f4f5f6f7f8f9");
        // bytes fa..=09, base64url without padding
        assert_eq!(room.key.len(), 22);
        let decoded = {
            use base64::Engine;
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(&room.key)
                .unwrap()
        };
        assert_eq!(
            decoded,
            [
                0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9
            ]
        );
    }

    #[test]
    fn known_key_encoding() {
        let room = new_room(counting(0));
        assert_eq!(room.id, "00010203040506070809");
        assert_eq!(
            room.key,
            URL_SAFE_NO_PAD.encode([
                10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25
            ])
        );
    }

    #[test]
    fn link_round_trips_through_the_parser() {
        let room = new_room(counting(7));
        let url = room.link("https://excalidraw.com");
        assert_eq!(
            url,
            format!("https://excalidraw.com/#room={},{}", room.id, room.key)
        );
        assert_eq!(
            link::parse(&url, None),
            Some(Link::Room {
                id: room.id.clone(),
                key: room.key.clone()
            })
        );
    }

    #[test]
    fn all_zero_and_all_ff_bytes_are_valid() {
        for byte in [0u8, 0xff] {
            let room = new_room(|buf| buf.fill(byte));
            assert!(link::parse(&room.link("https://excalidraw.com"), None).is_some());
        }
    }

    #[test]
    fn os_random_fills_and_differs() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        os_random(&mut a);
        os_random(&mut b);
        assert_ne!(a, [0u8; 32]);
        assert_ne!(a, b);
        let r = new_room(os_random);
        assert!(link::parse(&r.link("https://excalidraw.com"), None).is_some());
    }
}
