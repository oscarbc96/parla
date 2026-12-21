//! Decode the bytes of a `#json=` share link (`GET json.excalidraw.com/api/v2/<id>`).
//!
//! Two formats exist (`packages/excalidraw/data/encode.ts`, `compressData`, and
//! `excalidraw-app/data/index.ts`, `importFromBackend`):
//!
//! - v2: concatenated buffers `[version u32 BE = 1] ([len u32 BE] [bytes])*`
//!   holding `[encoding metadata JSON, iv (12), ciphertext]`. The ciphertext is
//!   AES-128-GCM of a zlib (pako `deflate`) stream that inflates to another
//!   concatenation `[contents metadata JSON, scene JSON]`.
//! - legacy: `iv (12) || AES-128-GCM(scene JSON)`, or, older still, the same
//!   without an iv and an all-zero iv.
//!
//! The key is the link's second part: the JWK `k` of a 128-bit key, base64url
//! without padding.

use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

const KEY_BYTES: usize = 16;
const IV_BYTES: usize = 12;

/// Largest accepted download.
pub const MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;
/// Largest accepted decompressed scene JSON. The guest runs on the Pulley
/// interpreter under a 5 s render deadline, so the cap is 512 KiB. It has 32 MiB (plugin.toml),
/// and the decrypted bytes, the inflated JSON and the scene live together.
pub const MAX_JSON_BYTES: usize = 512 * 1024;
/// Most elements in a scene.
pub const MAX_ELEMENTS: usize = 10_000;
/// Most points kept per line, arrow or freehand stroke.
pub const MAX_POINTS: usize = 2_000;

/// Why a scene could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneError {
    InputTooLarge,
    JsonTooLarge,
    TooManyElements,
    BadKey,
    /// Wrong key or damaged data (AES-GCM refused it, in every known format).
    Decrypt,
    Malformed(&'static str),
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge => f.write_str("drawing is larger than 2 MB"),
            Self::JsonTooLarge => f.write_str("drawing is larger than 1 MB when unpacked"),
            Self::TooManyElements => f.write_str("drawing has more than 10000 elements"),
            Self::BadKey => f.write_str("invalid key"),
            Self::Decrypt => f.write_str("could not decrypt the drawing"),
            Self::Malformed(what) => write!(f, "malformed drawing: {what}"),
        }
    }
}

impl std::error::Error for SceneError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    Rectangle,
    Ellipse,
    Diamond,
    Line,
    Arrow,
    Freedraw,
    Text,
    /// Drawn as a box; the picture itself is never fetched.
    Image,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub kind: ElementKind,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Radians, clockwise, around the element's centre.
    pub angle: f64,
    /// Relative to `x`, `y` (line, arrow, freedraw).
    pub points: Vec<(f64, f64)>,
    pub stroke_color: String,
    pub background_color: String,
    pub stroke_width: f64,
    pub text: Option<String>,
    pub is_deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene {
    pub elements: Vec<Element>,
}

/// Decode the bytes the share backend returned with the link's `key`.
pub fn decode(bytes: &[u8], key: &str) -> Result<Scene, SceneError> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(SceneError::InputTooLarge);
    }
    let key = parse_key(key)?;
    // Like `importFromBackend`: the v2 format first, the legacy one when that fails.
    // A size error is final: the legacy path would only repeat it.
    match decode_v2(bytes, &key) {
        Ok(json) => from_json(json.bytes()),
        Err(e @ (SceneError::JsonTooLarge | SceneError::TooManyElements)) => Err(e),
        Err(v2_error) => match decode_legacy(bytes, &key) {
            Ok(json) => from_json(json.bytes()),
            Err(SceneError::Decrypt) => Err(v2_error),
            Err(e) => Err(e),
        },
    }
}

fn parse_key(key: &str) -> Result<[u8; KEY_BYTES], SceneError> {
    use base64::Engine;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(key)
        .map_err(|_| SceneError::BadKey)?;
    raw.try_into().map_err(|_| SceneError::BadKey)
}

fn decrypt(key: &[u8; KEY_BYTES], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, SceneError> {
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes128Gcm, Nonce};
    if iv.len() != IV_BYTES {
        return Err(SceneError::Malformed("iv length"));
    }
    let nonce = Nonce::try_from(iv).map_err(|_| SceneError::Malformed("iv length"))?;
    Aes128Gcm::new(key.into())
        .decrypt(&nonce, data)
        .map_err(|_| SceneError::Decrypt)
}

/// `splitBuffers`: a u32 BE version (at most 1), then `(u32 BE length, bytes)` chunks.
fn split_buffers(buf: &[u8]) -> Result<Vec<&[u8]>, SceneError> {
    let bad = SceneError::Malformed("buffer framing");
    let version = u32_at(buf, 0).ok_or(bad.clone())?;
    if version > 1 {
        return Err(bad);
    }
    let mut cursor = 4usize;
    let mut chunks = Vec::new();
    loop {
        let len = u32_at(buf, cursor).ok_or(bad.clone())? as usize;
        cursor += 4;
        let end = cursor
            .checked_add(len)
            .filter(|e| *e <= buf.len())
            .ok_or(bad.clone())?;
        chunks.push(&buf[cursor..end]);
        cursor = end;
        if cursor >= buf.len() {
            return Ok(chunks);
        }
    }
}

fn u32_at(buf: &[u8], at: usize) -> Option<u32> {
    let b = buf.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn inflate(data: &[u8]) -> Result<Vec<u8>, SceneError> {
    use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_zlib_with_limit};
    decompress_to_vec_zlib_with_limit(data, MAX_JSON_BYTES).map_err(|e| {
        if e.status == TINFLStatus::HasMoreOutput {
            SceneError::JsonTooLarge
        } else {
            SceneError::Malformed("deflate stream")
        }
    })
}

/// The encoding metadata chunk: only whether a compression is named.
#[derive(Deserialize)]
struct EncodingMeta {
    #[serde(default)]
    compression: Val,
}

/// The scene JSON inside a decrypted buffer, without copying it out.
struct Json {
    buf: Vec<u8>,
    range: std::ops::Range<usize>,
}

impl Json {
    fn whole(buf: Vec<u8>) -> Self {
        let range = 0..buf.len();
        Self { buf, range }
    }
    fn bytes(&self) -> &[u8] {
        &self.buf[self.range.clone()]
    }
}

/// `decompressData`: returns the scene JSON.
fn decode_v2(bytes: &[u8], key: &[u8; KEY_BYTES]) -> Result<Json, SceneError> {
    let chunks = split_buffers(bytes)?;
    let [meta, iv, ciphertext] = chunks[..] else {
        return Err(SceneError::Malformed("chunk count"));
    };
    let meta: EncodingMeta =
        serde_json::from_slice(meta).map_err(|_| SceneError::Malformed("encoding metadata"))?;
    let decrypted = decrypt(key, iv, ciphertext)?;
    let plain = if !matches!(meta.compression, Val::Other) {
        let inflated = inflate(&decrypted)?;
        drop(decrypted);
        inflated
    } else {
        decrypted
    };
    let inner = split_buffers(&plain)?;
    let [_contents_metadata, contents] = inner[..] else {
        return Err(SceneError::Malformed("contents chunk count"));
    };
    if contents.len() > MAX_JSON_BYTES {
        return Err(SceneError::JsonTooLarge);
    }
    let start = contents.as_ptr() as usize - plain.as_ptr() as usize;
    let range = start..start + contents.len();
    Ok(Json { buf: plain, range })
}

/// `legacy_decodeFromBackend`: `iv || ciphertext`, then the fixed all-zero iv.
fn decode_legacy(bytes: &[u8], key: &[u8; KEY_BYTES]) -> Result<Json, SceneError> {
    if bytes.len() > IV_BYTES
        && let Ok(plain) = decrypt(key, &bytes[..IV_BYTES], &bytes[IV_BYTES..])
    {
        return Ok(Json::whole(plain));
    }
    decrypt(key, &[0; IV_BYTES], bytes).map(Json::whole)
}

/// Read a scene from its JSON (`{"elements": [...]}`), ignoring unknown fields
/// and element types. Only the fields the thumbnail draws are kept, so a
/// drawing at the size cap never becomes a generic JSON tree in guest memory.
pub fn from_json(json: &[u8]) -> Result<Scene, SceneError> {
    if json.len() > MAX_JSON_BYTES {
        return Err(SceneError::JsonTooLarge);
    }
    let root: Root = serde_json::from_slice(json).map_err(|e| {
        if e.to_string().contains(TOO_MANY) {
            SceneError::TooManyElements
        } else {
            SceneError::Malformed("json")
        }
    })?;
    let elements = root
        .elements
        .0
        .ok_or(SceneError::Malformed("no elements array"))?;
    Ok(Scene { elements })
}

const TOO_MANY: &str = "too many elements";

#[derive(Deserialize)]
struct Root {
    #[serde(default)]
    elements: ElementList,
}

/// The drawn elements; `None` when `elements` is not an array.
#[derive(Default)]
struct ElementList(Option<Vec<Element>>);

impl<'de> Deserialize<'de> for ElementList {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = ElementList;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a value")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<ElementList, A::Error> {
                let (mut seen, mut out) = (0usize, Vec::new());
                while let Some(slot) = seq.next_element::<Slot>()? {
                    seen += 1;
                    if seen > MAX_ELEMENTS {
                        return Err(de::Error::custom(TOO_MANY));
                    }
                    if let Some(e) = slot.0.and_then(RawElement::into_element) {
                        out.push(e);
                    }
                }
                Ok(ElementList(Some(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<ElementList, A::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(ElementList(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<ElementList, E> {
                Ok(ElementList(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<ElementList, E> {
                Ok(ElementList(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<ElementList, E> {
                Ok(ElementList(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<ElementList, E> {
                Ok(ElementList(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<ElementList, E> {
                Ok(ElementList(None))
            }
            fn visit_unit<E>(self) -> Result<ElementList, E> {
                Ok(ElementList(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// One array item: an object, or `None` for anything else.
struct Slot(Option<RawElement>);

impl<'de> Deserialize<'de> for Slot {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Slot;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a value")
            }
            fn visit_map<A: MapAccess<'de>>(self, m: A) -> Result<Slot, A::Error> {
                RawElement::deserialize(de::value::MapAccessDeserializer::new(m))
                    .map(|e| Slot(Some(e)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Slot, A::Error> {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Slot(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Slot, E> {
                Ok(Slot(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Slot, E> {
                Ok(Slot(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Slot, E> {
                Ok(Slot(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Slot, E> {
                Ok(Slot(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Slot, E> {
                Ok(Slot(None))
            }
            fn visit_unit<E>(self) -> Result<Slot, E> {
                Ok(Slot(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// A scalar field; any other shape is `Other` and read as missing.
#[derive(Default)]
enum Val {
    #[default]
    Other,
    Num(f64),
    Str(String),
    Bool(bool),
}

impl Val {
    fn num(&self, default: f64) -> f64 {
        match self {
            Val::Num(n) if n.is_finite() => *n,
            _ => default,
        }
    }
    fn string(&self, default: &str) -> String {
        match self {
            Val::Str(s) => s.clone(),
            _ => default.to_owned(),
        }
    }
    fn str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Val {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Val;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a value")
            }
            fn visit_bool<E>(self, b: bool) -> Result<Val, E> {
                Ok(Val::Bool(b))
            }
            fn visit_i64<E>(self, n: i64) -> Result<Val, E> {
                Ok(Val::Num(n as f64))
            }
            fn visit_u64<E>(self, n: u64) -> Result<Val, E> {
                Ok(Val::Num(n as f64))
            }
            fn visit_f64<E>(self, n: f64) -> Result<Val, E> {
                Ok(Val::Num(n))
            }
            fn visit_str<E>(self, s: &str) -> Result<Val, E> {
                Ok(Val::Str(s.to_owned()))
            }
            fn visit_string<E>(self, s: String) -> Result<Val, E> {
                Ok(Val::Str(s))
            }
            fn visit_unit<E>(self) -> Result<Val, E> {
                Ok(Val::Other)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Val, A::Error> {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Val::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Val, A::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Val::Other)
            }
        }
        d.deserialize_any(V)
    }
}

/// `[[x, y], ...]`, at most [`MAX_POINTS`] kept, bad points dropped.
#[derive(Default)]
struct Points(Vec<(f64, f64)>);

impl<'de> Deserialize<'de> for Points {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Points;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array of points")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Points, A::Error> {
                let mut out = Vec::new();
                while let Some(p) = seq.next_element::<Point>()? {
                    if let (Some(p), true) = (p.0, out.len() < MAX_POINTS) {
                        out.push(p);
                    }
                }
                Ok(Points(out))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Points, A::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Points(Vec::new()))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Points, E> {
                Ok(Points(Vec::new()))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Points, E> {
                Ok(Points(Vec::new()))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Points, E> {
                Ok(Points(Vec::new()))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Points, E> {
                Ok(Points(Vec::new()))
            }
            fn visit_str<E>(self, _: &str) -> Result<Points, E> {
                Ok(Points(Vec::new()))
            }
            fn visit_unit<E>(self) -> Result<Points, E> {
                Ok(Points(Vec::new()))
            }
        }
        d.deserialize_any(V)
    }
}

/// One point: the first two numbers of an array; `None` for anything else.
struct Point(Option<(f64, f64)>);

impl<'de> Deserialize<'de> for Point {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Point;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a point")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<Point, A::Error> {
                let x = s.next_element::<Val>()?;
                let y = s.next_element::<Val>()?;
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Point(match (x, y) {
                    (Some(Val::Num(x)), Some(Val::Num(y))) if x.is_finite() && y.is_finite() => {
                        Some((x, y))
                    }
                    _ => None,
                }))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Point, A::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Point(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Point, E> {
                Ok(Point(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Point, E> {
                Ok(Point(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Point, E> {
                Ok(Point(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Point, E> {
                Ok(Point(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Point, E> {
                Ok(Point(None))
            }
            fn visit_unit<E>(self) -> Result<Point, E> {
                Ok(Point(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// The fields of an element the thumbnail reads; everything else is skipped.
#[derive(Deserialize)]
struct RawElement {
    #[serde(default, rename = "type")]
    kind: Val,
    #[serde(default)]
    x: Val,
    #[serde(default)]
    y: Val,
    #[serde(default)]
    width: Val,
    #[serde(default)]
    height: Val,
    #[serde(default)]
    angle: Val,
    #[serde(default)]
    points: Points,
    #[serde(default, rename = "strokeColor")]
    stroke_color: Val,
    #[serde(default, rename = "backgroundColor")]
    background_color: Val,
    #[serde(default, rename = "strokeWidth")]
    stroke_width: Val,
    #[serde(default)]
    text: Val,
    #[serde(default, rename = "isDeleted")]
    is_deleted: Val,
}

impl RawElement {
    fn into_element(self) -> Option<Element> {
        let kind = match self.kind.str()? {
            "rectangle" => ElementKind::Rectangle,
            "ellipse" => ElementKind::Ellipse,
            "diamond" => ElementKind::Diamond,
            "line" => ElementKind::Line,
            "arrow" => ElementKind::Arrow,
            "freedraw" => ElementKind::Freedraw,
            "text" => ElementKind::Text,
            "image" => ElementKind::Image,
            _ => return None,
        };
        Some(Element {
            kind,
            x: self.x.num(0.0),
            y: self.y.num(0.0),
            width: self.width.num(0.0),
            height: self.height.num(0.0),
            angle: self.angle.num(0.0),
            points: self.points.0,
            stroke_color: self.stroke_color.string("#1e1e1e"),
            background_color: self.background_color.string("transparent"),
            stroke_width: self.stroke_width.num(2.0),
            text: self.text.str().map(str::to_owned),
            is_deleted: matches!(self.is_deleted, Val::Bool(true)),
        })
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! A matching encoder, so tests round-trip.
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes128Gcm, Nonce};
    use base64::Engine;

    pub fn key_bytes(key: &str) -> [u8; 16] {
        let v = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(key)
            .unwrap();
        v.try_into().unwrap()
    }

    pub fn encrypt(key: &str, iv: &[u8; 12], data: &[u8]) -> Vec<u8> {
        let cipher = Aes128Gcm::new(&key_bytes(key).into());
        cipher.encrypt(&Nonce::from(*iv), data).unwrap()
    }

    pub fn concat(chunks: &[&[u8]]) -> Vec<u8> {
        let mut out = 1u32.to_be_bytes().to_vec();
        for c in chunks {
            out.extend((c.len() as u32).to_be_bytes());
            out.extend_from_slice(c);
        }
        out
    }

    /// `compressData` with `{ metadata: null }`.
    pub fn encode_v2(scene_json: &[u8], key: &str, iv: &[u8; 12]) -> Vec<u8> {
        let meta = br#"{"version":2,"compression":"pako@1","encryption":"AES-GCM"}"#;
        let inner = concat(&[b"null", scene_json]);
        let deflated = miniz_oxide::deflate::compress_to_vec_zlib(&inner, 6);
        concat(&[meta, iv, &encrypt(key, iv, &deflated)])
    }

    pub fn encode_legacy(scene_json: &[u8], key: &str, iv: &[u8; 12]) -> Vec<u8> {
        let mut out = iv.to_vec();
        out.extend(encrypt(key, iv, scene_json));
        out
    }

    pub fn encode_legacy_fixed_iv(scene_json: &[u8], key: &str) -> Vec<u8> {
        encrypt(key, &[0; 12], scene_json)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use base64::Engine;

    const KEY: &str = "AAECAwQFBgcICQoLDA0ODw";
    const IV: [u8; 12] = [7; 12];

    const SCENE: &str = r##"{"type":"excalidraw","version":2,"source":"x","elements":[
      {"type":"rectangle","id":"a","x":10,"y":20,"width":100,"height":50,"angle":0.5,
       "strokeColor":"#1e1e1e","backgroundColor":"transparent","isDeleted":false,"seed":9,"roundness":{"type":3}},
      {"type":"arrow","x":0,"y":0,"width":30,"height":40,"points":[[0,0],[30,40]],"isDeleted":true},
      {"type":"text","x":5,"y":6,"width":40,"height":25,"text":"hi","isDeleted":false},
      {"type":"frame","x":0,"y":0,"width":1,"height":1},
      {"type":"image","x":1,"y":2,"width":3,"height":4,"fileId":"f"}
    ],"appState":{"viewBackgroundColor":"#fff"}}"##;

    fn vectors() -> serde_json::Value {
        let raw = include_str!("../tests/fixtures/share-vectors.json");
        serde_json::from_str(raw).unwrap()
    }

    fn b64(v: &serde_json::Value, name: &str) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(v[name].as_str().unwrap())
            .unwrap()
    }

    fn check_scene(scene: &Scene) {
        assert_eq!(scene.elements.len(), 4, "frame is dropped");
        let r = &scene.elements[0];
        assert_eq!(r.kind, ElementKind::Rectangle);
        assert_eq!(
            (r.x, r.y, r.width, r.height, r.angle),
            (10.0, 20.0, 100.0, 50.0, 0.5)
        );
        assert_eq!(r.stroke_color, "#1e1e1e");
        assert_eq!(r.background_color, "transparent");
        assert!(!r.is_deleted);
        let a = &scene.elements[1];
        assert_eq!(a.kind, ElementKind::Arrow);
        assert_eq!(a.points, vec![(0.0, 0.0), (30.0, 40.0)]);
        assert!(a.is_deleted);
        assert_eq!(scene.elements[2].text.as_deref(), Some("hi"));
        assert_eq!(scene.elements[3].kind, ElementKind::Image);
    }

    #[test]
    fn v2_round_trip() {
        let bytes = encode_v2(SCENE.as_bytes(), KEY, &IV);
        check_scene(&decode(&bytes, KEY).unwrap());
    }

    #[test]
    fn legacy_round_trip() {
        let bytes = encode_legacy(SCENE.as_bytes(), KEY, &IV);
        check_scene(&decode(&bytes, KEY).unwrap());
    }

    #[test]
    fn legacy_fixed_iv_round_trip() {
        let bytes = encode_legacy_fixed_iv(SCENE.as_bytes(), KEY);
        check_scene(&decode(&bytes, KEY).unwrap());
    }

    #[test]
    fn decodes_vectors_made_by_an_independent_implementation() {
        // tests/fixtures/share-vectors.json was built with Node's zlib and
        // WebCrypto following encode.ts, not with this crate.
        let v = vectors();
        let key = v["key"].as_str().unwrap();
        for name in ["v2", "legacy", "legacyFixed"] {
            let scene = decode(&b64(&v, name), key).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(scene.elements.len(), 1, "{name}");
            assert_eq!(scene.elements[0].kind, ElementKind::Rectangle, "{name}");
            assert_eq!(scene.elements[0].width, 100.0, "{name}");
        }
    }

    #[test]
    fn wrong_key_or_damage_is_a_decrypt_error() {
        let bytes = encode_v2(SCENE.as_bytes(), KEY, &IV);
        assert_eq!(
            decode(&bytes, "AAECAwQFBgcICQoLDA0ODg"),
            Err(SceneError::Decrypt)
        );
        let mut bad = bytes.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert_eq!(decode(&bad, KEY), Err(SceneError::Decrypt));
    }

    #[test]
    fn bad_keys() {
        let bytes = encode_v2(SCENE.as_bytes(), KEY, &IV);
        for key in [
            "",
            "short",
            "AAECAwQFBgcICQoLDA0OD",
            "AAECAwQFBgcICQoLDA0ODw==",
            "!AECAwQFBgcICQoLDA0ODw",
        ] {
            assert_eq!(decode(&bytes, key), Err(SceneError::BadKey), "{key:?}");
        }
    }

    #[test]
    fn rejects_oversized_input() {
        let big = vec![0u8; MAX_INPUT_BYTES + 1];
        assert_eq!(decode(&big, KEY), Err(SceneError::InputTooLarge));
    }

    #[test]
    fn rejects_oversized_json_after_inflate() {
        // A tiny zip bomb: highly compressible JSON padding past the cap.
        let pad = " ".repeat(MAX_JSON_BYTES + 1024);
        let json = format!(r#"{{"elements":[],"pad":"{pad}"}}"#);
        let bytes = encode_v2(json.as_bytes(), KEY, &IV);
        assert!(bytes.len() < MAX_INPUT_BYTES);
        assert_eq!(decode(&bytes, KEY), Err(SceneError::JsonTooLarge));
    }

    /// Per-thread allocation counter: the plugin guest has a 32 MiB linear
    /// memory, so decoding a scene at the size cap must stay well inside it.
    mod peak {
        use std::alloc::{GlobalAlloc, Layout, System};
        use std::cell::Cell;

        thread_local! {
            static CURRENT: Cell<usize> = const { Cell::new(0) };
            static PEAK: Cell<usize> = const { Cell::new(0) };
        }

        pub struct Counting;

        unsafe impl GlobalAlloc for Counting {
            unsafe fn alloc(&self, l: Layout) -> *mut u8 {
                grow(l.size());
                unsafe { System.alloc(l) }
            }
            unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
                let _ = CURRENT.try_with(|c| c.set(c.get().saturating_sub(l.size())));
                unsafe { System.dealloc(p, l) }
            }
            unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
                let _ = CURRENT.try_with(|c| c.set(c.get().saturating_sub(l.size())));
                grow(new);
                unsafe { System.realloc(p, l, new) }
            }
        }

        fn grow(n: usize) {
            let _ = CURRENT.try_with(|c| {
                let now = c.get() + n;
                c.set(now);
                let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
            });
        }

        /// Highest live bytes on this thread while `f` runs, above the start.
        pub fn of<T>(f: impl FnOnce() -> T) -> (T, usize) {
            let base = CURRENT.with(|c| c.get());
            PEAK.with(|p| p.set(base));
            let out = f();
            (out, PEAK.with(|p| p.get()) - base)
        }
    }

    #[global_allocator]
    static ALLOC: peak::Counting = peak::Counting;

    /// A scene whose JSON is just under the cap, built from `element` repeated.
    fn scene_at_cap(element: &str) -> Vec<u8> {
        let mut json = String::from(r#"{"elements":["#);
        while json.len() + element.len() + 3 < MAX_JSON_BYTES && json.matches("},{").count() < 9_999
        {
            if !json.ends_with('[') {
                json.push(',');
            }
            json.push_str(element);
        }
        json.push_str("]}");
        assert!(json.len() <= MAX_JSON_BYTES);
        json.into_bytes()
    }

    #[test]
    fn the_json_cap_is_512_kibibytes() {
        assert_eq!(MAX_JSON_BYTES, 512 * 1024);
    }

    #[test]
    fn decoding_a_scene_at_the_cap_stays_within_the_guest_budget() {
        // The guest memory limit is 32 MiB (plugin.toml); stay under a third.
        const BUDGET: usize = 10 << 20;
        let dense = r##"{"type":"freedraw","x":1,"y":2,"width":3,"height":4,"strokeColor":"#1e1e1e","backgroundColor":"transparent","isDeleted":false,"points":[[0,0],[1,1],[2,2],[3,3]]}"##;
        let tiny = r#"{"type":"rectangle"}"#;
        let one_stroke = format!(
            r#"{{"elements":[{{"type":"freedraw","points":[{}]}}]}}"#,
            vec!["[1,1]"; MAX_JSON_BYTES / 6 - 30].join(",")
        )
        .into_bytes();
        for (name, json) in [
            ("dense", scene_at_cap(dense)),
            ("tiny", scene_at_cap(tiny)),
            ("one stroke", one_stroke),
        ] {
            assert!(
                json.len() > MAX_JSON_BYTES * 9 / 10 || name == "tiny",
                "{name}"
            );
            let bytes = encode_v2(&json, KEY, &IV);
            let (scene, used) = peak::of(|| decode(&bytes, KEY));
            let scene = scene.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!scene.elements.is_empty(), "{name}");
            eprintln!("{name}: json {} bytes, peak {used} bytes", json.len());
            assert!(used < BUDGET, "{name}: peak {used} bytes");
        }
    }

    #[test]
    fn the_at_cap_fixture_decodes_and_draws() {
        // tests/fixtures/at-cap.mjs: a real v2 payload with a 512 KiB scene.
        let bytes = include_bytes!("../tests/fixtures/at-cap.bin");
        let t = std::time::Instant::now();
        let scene = decode(bytes, KEY).unwrap();
        let decoded = t.elapsed();
        assert!(scene.elements.len() > 1_500);
        let thumb = crate::thumb::render(&scene);
        eprintln!("decode {decoded:?}, thumb {:?}", t.elapsed() - decoded);
        assert!(thumb.svg.starts_with("<svg"));
    }

    #[test]
    fn points_are_capped_per_element() {
        let pts = vec!["[1,2]"; MAX_POINTS + 500].join(",");
        let json = format!(r#"{{"elements":[{{"type":"freedraw","points":[{pts}]}}]}}"#);
        let scene = from_json(json.as_bytes()).unwrap();
        assert_eq!(scene.elements[0].points.len(), MAX_POINTS);
    }

    #[test]
    fn caps_elements() {
        // The smallest element, so the element cap trips before the JSON cap.
        let one = r#"{"type":"rectangle"}"#;
        let ok = format!(r#"{{"elements":[{}]}}"#, vec![one; MAX_ELEMENTS].join(","));
        assert_eq!(
            from_json(ok.as_bytes()).unwrap().elements.len(),
            MAX_ELEMENTS
        );
        let over = format!(
            r#"{{"elements":[{}]}}"#,
            vec![one; MAX_ELEMENTS + 1].join(",")
        );
        assert_eq!(from_json(over.as_bytes()), Err(SceneError::TooManyElements));
    }

    #[test]
    fn malformed_buffers_do_not_panic() {
        let good = encode_v2(SCENE.as_bytes(), KEY, &IV);
        let mut cases: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            vec![0, 0, 0, 1],
            vec![0, 0, 0, 2, 0, 0, 0, 0],
            vec![0, 0, 0, 1, 255, 255, 255, 255, 1],
            vec![0, 0, 0, 1, 0, 0, 0, 2, b'{', b'}'],
        ];
        for n in 0..good.len().min(300) {
            cases.push(good[..n].to_vec());
        }
        for case in cases {
            assert!(decode(&case, KEY).is_err());
        }
    }

    #[test]
    fn from_json_is_lenient() {
        let s = from_json(br#"{"elements":[{"type":"rectangle"},{"type":"line","points":[[1,2],"x",[3]],"x":"bad"},{"type":"nope"},5,null]}"#).unwrap();
        assert_eq!(s.elements.len(), 2);
        assert_eq!(s.elements[0].width, 0.0);
        assert_eq!(s.elements[1].points, vec![(1.0, 2.0)]);
        assert_eq!(s.elements[1].x, 0.0);
        assert_eq!(
            from_json(b"[]"),
            Err(SceneError::Malformed("no elements array"))
        );
        assert!(from_json(b"not json").is_err());
        assert_eq!(from_json(br#"{"elements":[]}"#).unwrap(), Scene::default());
    }
}
