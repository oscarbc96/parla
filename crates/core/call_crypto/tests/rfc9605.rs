//! RFC 9605 Appendix C test vectors: header encoding (C.1, every case) and SFrame
//! encryption (C.3) for the suites this crate implements (0x0004 and 0x0005).

use parla_call_crypto::SframeSuite;
use parla_call_crypto::sframe::{self, Header};
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    header: Vec<HeaderCase>,
    encryption: Vec<EncryptionCase>,
}

#[derive(Deserialize)]
struct HeaderCase {
    kid: String,
    ctr: String,
    header: String,
}

#[derive(Deserialize)]
struct EncryptionCase {
    cipher_suite: String,
    kid: String,
    ctr: String,
    base_key: String,
    sframe_key: String,
    sframe_salt: String,
    metadata: String,
    pt: String,
    ct: String,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("rfc9605_vectors.json")).expect("vectors parse")
}

fn num(s: &str) -> u64 {
    u64::from_str_radix(s, 16).expect("hex number")
}

fn bytes(s: &str) -> Vec<u8> {
    hex::decode(s).expect("hex bytes")
}

#[test]
fn header_vectors_encode_and_parse() {
    let v = vectors();
    assert_eq!(v.header.len(), 289, "17 KIDs by 17 CTRs");
    for case in &v.header {
        let header = Header {
            kid: num(&case.kid),
            ctr: num(&case.ctr),
        };
        let expected = bytes(&case.header);
        assert_eq!(
            header.to_vec(),
            expected,
            "encode {}/{}",
            case.kid,
            case.ctr
        );
        let (parsed, len) = Header::parse(&expected).expect("parse");
        assert_eq!(parsed, header);
        assert_eq!(len, expected.len());
        // Trailing bytes (the ciphertext) are not part of the header.
        let mut longer = expected.clone();
        longer.extend_from_slice(&[0xAA; 20]);
        assert_eq!(
            Header::parse(&longer).expect("parse"),
            (header, expected.len())
        );
        // A truncated header never parses.
        if expected.len() > 1 {
            assert!(Header::parse(&expected[..expected.len() - 1]).is_err());
        }
    }
}

#[test]
fn non_minimal_headers_are_refused() {
    // KID 5 sent in one extra byte instead of the config byte.
    assert!(Header::parse(&[0x80, 0x05]).is_err());
    // CTR 0x10 sent in two bytes.
    assert!(Header::parse(&[0x09, 0x00, 0x10]).is_err());
    // KID below 8 sent extended.
    assert!(Header::parse(&[0x88, 0x07, 0x00]).is_err());
    assert!(Header::parse(&[]).is_err());
}

#[test]
fn encryption_vectors() {
    let v = vectors();
    let mut seen = Vec::new();
    for case in &v.encryption {
        let suite = SframeSuite::from_id(num(&case.cipher_suite) as u16).expect("suite");
        seen.push(suite);
        let kid = num(&case.kid);
        let ctr = num(&case.ctr);
        let base_key = bytes(&case.base_key);
        let derived = sframe::derive_key_salt(suite, kid, &base_key).expect("derive");
        assert_eq!(derived.key(), bytes(&case.sframe_key).as_slice());
        assert_eq!(derived.salt(), bytes(&case.sframe_salt).as_slice());

        let ct = sframe::hazmat::encrypt(
            suite,
            &base_key,
            kid,
            ctr,
            &bytes(&case.metadata),
            &bytes(&case.pt),
        )
        .expect("encrypt");
        assert_eq!(ct, bytes(&case.ct));
        let pt = sframe::hazmat::decrypt(suite, &base_key, &bytes(&case.metadata), &ct)
            .expect("decrypt");
        assert_eq!(pt, bytes(&case.pt));

        // One flipped bit anywhere (header, ciphertext, tag) or other metadata fails.
        for i in 0..ct.len() {
            let mut bad = ct.clone();
            bad[i] ^= 0x01;
            assert!(
                sframe::hazmat::decrypt(suite, &base_key, &bytes(&case.metadata), &bad).is_err(),
                "flip at {i}"
            );
        }
        assert!(sframe::hazmat::decrypt(suite, &base_key, b"other", &ct).is_err());
    }
    assert!(seen.contains(&SframeSuite::AesGcm128Sha256));
    assert!(seen.contains(&SframeSuite::AesGcm256Sha512));
}
