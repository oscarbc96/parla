//! A minimal, bounded CBOR reader (RFC 8949) for WebAuthn attestation
//! objects and COSE keys. Definite lengths only; no tags, floats or
//! indefinite items; depth, item count and string sizes are capped.

const MAX_DEPTH: usize = 8;
const MAX_ITEMS: usize = 256;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Bool(bool),
    Null,
}

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
    /// The value of an integer or text key in a map.
    pub fn get(&self, key: &Value) -> Option<&Value> {
        match self {
            Value::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    items: usize,
}

/// Reads one item from the start of `buf`; returns it and the bytes used.
pub fn parse_prefix(buf: &[u8]) -> Result<(Value, usize), &'static str> {
    let mut r = Reader {
        buf,
        pos: 0,
        items: 0,
    };
    let v = r.item(0)?;
    Ok((v, r.pos))
}

/// Reads one item that must span all of `buf`.
pub fn parse(buf: &[u8]) -> Result<Value, &'static str> {
    let (v, n) = parse_prefix(buf)?;
    if n != buf.len() {
        return Err("trailing bytes after the CBOR item");
    }
    Ok(v)
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], &'static str> {
        let end = self.pos.checked_add(n).ok_or("truncated CBOR")?;
        let s = self.buf.get(self.pos..end).ok_or("truncated CBOR")?;
        self.pos = end;
        Ok(s)
    }

    fn arg(&mut self, info: u8) -> Result<u64, &'static str> {
        Ok(match info {
            0..=23 => u64::from(info),
            24 => u64::from(self.take(1)?[0]),
            25 => u64::from(u16::from_be_bytes(self.take(2)?.try_into().unwrap())),
            26 => u64::from(u32::from_be_bytes(self.take(4)?.try_into().unwrap())),
            27 => u64::from_be_bytes(self.take(8)?.try_into().unwrap()),
            _ => return Err("unsupported CBOR length form"),
        })
    }

    fn item(&mut self, depth: usize) -> Result<Value, &'static str> {
        if depth > MAX_DEPTH {
            return Err("CBOR nests too deeply");
        }
        self.items += 1;
        if self.items > MAX_ITEMS {
            return Err("CBOR has too many items");
        }
        let head = self.take(1)?[0];
        let (major, info) = (head >> 5, head & 31);
        match major {
            0 => {
                let n = self.arg(info)?;
                i64::try_from(n)
                    .map(Value::Int)
                    .map_err(|_| "integer too large")
            }
            1 => {
                let n = self.arg(info)?;
                i64::try_from(n)
                    .map(|n| Value::Int(-1 - n))
                    .map_err(|_| "integer too large")
            }
            2 | 3 => {
                let n = self.arg(info)?;
                let n = usize::try_from(n).map_err(|_| "string too long")?;
                if n > MAX_BYTES {
                    return Err("CBOR string too long");
                }
                let b = self.take(n)?.to_vec();
                if major == 2 {
                    Ok(Value::Bytes(b))
                } else {
                    String::from_utf8(b)
                        .map(Value::Text)
                        .map_err(|_| "text is not UTF-8")
                }
            }
            4 => {
                let n = self.arg(info)?;
                if n > MAX_ITEMS as u64 {
                    return Err("CBOR array too long");
                }
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.item(depth + 1)?);
                }
                Ok(Value::Array(v))
            }
            5 => {
                let n = self.arg(info)?;
                if n > MAX_ITEMS as u64 {
                    return Err("CBOR map too long");
                }
                let mut v = Vec::new();
                for _ in 0..n {
                    let k = self.item(depth + 1)?;
                    let val = self.item(depth + 1)?;
                    if v.iter().any(|(k2, _)| *k2 == k) {
                        return Err("duplicate CBOR map key");
                    }
                    v.push((k, val));
                }
                Ok(Value::Map(v))
            }
            7 => match info {
                20 => Ok(Value::Bool(false)),
                21 => Ok(Value::Bool(true)),
                22 => Ok(Value::Null),
                _ => Err("unsupported CBOR simple value"),
            },
            _ => Err("unsupported CBOR type"),
        }
    }
}
