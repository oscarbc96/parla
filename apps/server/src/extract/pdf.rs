//! PDF text through `lopdf`: pure Rust, no rendering. The document is loaded
//! with a per-stream inflate limit, object and object-stream counts are
//! bounded before loading, and only the first pages are read, one at a time,
//! so the `stop` callback is looked at between pages.
//!
//! The PDF library has no memory cap while it loads, and one object stream
//! whose header repeats an offset makes it parse one copy of the same data per
//! id. So before loading, the file is read with a small tokenizer (strings, hex
//! strings, comments and nesting) and anything it cannot vouch for is refused
//! rather than guessed at: `/Encrypt` anywhere, a `/First` or `/ObjStm` that is
//! not inside a dictionary it could read, any object stream (a stream with
//! `/First` or `/Type /ObjStm`, names written with `#xx` escapes decoded) whose
//! filter is not exactly one `/FlateDecode`, one the check cannot inflate, and
//! headers with repeated or non-increasing offsets. One budget covers all object
//! streams of a file: members times the data behind each offset, and the
//! compressed objects together. `stop` is looked at while scanning. In the
//! server binary the whole read also runs in a child process with resource
//! limits (see `extract::isolate`).

use lopdf::{Document, LoadOptions};

use super::{Limits, Skip, Stop};

fn count(h: &[u8], needle: &[u8], cap: usize) -> usize {
    let mut n = 0;
    let mut from = 0;
    while let Some(p) = h[from..].windows(needle.len()).position(|w| w == needle) {
        n += 1;
        if n > cap {
            break;
        }
        from += p + needle.len();
    }
    n
}

fn is_delim(b: u8) -> bool {
    b.is_ascii_whitespace() || b"()<>[]{}/%".contains(&b) || b == 0
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// The name that starts at `b[0] == b'/'`, with `#xx` escapes decoded, and
/// the length of its source text.
fn name_at(b: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut i = 1;
    while i < b.len() && !is_delim(b[i]) {
        if b[i] == b'#'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    (out, i)
}

/// A parsed PDF value, as far as the checks need it.
enum Val {
    Int(i64),
    Name(Vec<u8>),
    Array(Vec<Val>),
    Other,
}

/// Nesting depth past which a dictionary or array is refused.
const MAX_DEPTH: usize = 32;

/// State shared by the dictionary tokenizer.
#[derive(Default)]
struct Cx {
    /// An `/Encrypt` name was seen.
    encrypt: bool,
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() {
        if b[*i].is_ascii_whitespace() || b[*i] == 0 {
            *i += 1;
        } else if b[*i] == b'%' {
            while *i < b.len() && b[*i] != b'\n' && b[*i] != b'\r' {
                *i += 1;
            }
        } else {
            break;
        }
    }
}

/// An unsigned integer at `*i`, if one starts there.
fn digits_at(b: &[u8], i: &mut usize) -> Option<i64> {
    let st = *i;
    while *i < b.len() && b[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i == st || *i - st > 18 {
        *i = st;
        return None;
    }
    std::str::from_utf8(&b[st..*i]).ok()?.parse().ok()
}

fn parse_value(b: &[u8], i: &mut usize, depth: usize, cx: &mut Cx) -> Result<Val, Skip> {
    if depth > MAX_DEPTH {
        return Err(Skip::Bomb);
    }
    skip_ws(b, i);
    let Some(&c) = b.get(*i) else {
        return Err(Skip::Malformed);
    };
    match c {
        b'/' => {
            let (name, len) = name_at(&b[*i..]);
            *i += len;
            if name == b"Encrypt" {
                cx.encrypt = true;
            }
            Ok(Val::Name(name))
        }
        b'(' => {
            let mut level = 0usize;
            while *i < b.len() {
                match b[*i] {
                    b'\\' => *i += 1,
                    b'(' => level += 1,
                    b')' => {
                        level -= 1;
                        if level == 0 {
                            *i += 1;
                            return Ok(Val::Other);
                        }
                    }
                    _ => {}
                }
                *i += 1;
            }
            Err(Skip::Malformed)
        }
        b'<' if b.get(*i + 1) == Some(&b'<') => {
            *i += 2;
            parse_dict_body(b, i, depth + 1, cx)?;
            Ok(Val::Other)
        }
        b'<' => {
            *i += 1;
            while *i < b.len() && b[*i] != b'>' {
                if hex(b[*i]).is_none() && !b[*i].is_ascii_whitespace() {
                    return Err(Skip::Malformed);
                }
                *i += 1;
            }
            if *i >= b.len() {
                return Err(Skip::Malformed);
            }
            *i += 1;
            Ok(Val::Other)
        }
        b'[' => {
            *i += 1;
            let mut items = Vec::new();
            loop {
                skip_ws(b, i);
                match b.get(*i) {
                    None => return Err(Skip::Malformed),
                    Some(b']') => {
                        *i += 1;
                        return Ok(Val::Array(items));
                    }
                    _ => items.push(parse_value(b, i, depth + 1, cx)?),
                }
                if items.len() > 4096 {
                    return Err(Skip::Bomb);
                }
            }
        }
        b'0'..=b'9' | b'+' | b'-' | b'.' => {
            let st = *i;
            *i += 1;
            let mut real = c == b'.';
            while *i < b.len() && (b[*i].is_ascii_digit() || b[*i] == b'.') {
                real |= b[*i] == b'.';
                *i += 1;
            }
            let v = std::str::from_utf8(&b[st..*i])
                .ok()
                .and_then(|t| t.parse::<i64>().ok());
            if real {
                return Ok(Val::Other);
            }
            let Some(v) = v else {
                return Ok(Val::Other);
            };
            // `n g R` is a reference, not a number.
            let after = *i;
            skip_ws(b, i);
            if digits_at(b, i).is_some() {
                skip_ws(b, i);
                if b.get(*i) == Some(&b'R') && b.get(*i + 1).is_none_or(|n| is_delim(*n)) {
                    *i += 1;
                    return Ok(Val::Other);
                }
            }
            *i = after;
            Ok(Val::Int(v))
        }
        c if c.is_ascii_alphabetic() => {
            while *i < b.len() && !is_delim(b[*i]) {
                *i += 1;
            }
            Ok(Val::Other)
        }
        _ => Err(Skip::Malformed),
    }
}

/// The entries of a dictionary whose `<<` was just read; the position ends
/// after its `>>`. A dictionary that does not close is an error.
fn parse_dict_body(
    b: &[u8],
    i: &mut usize,
    depth: usize,
    cx: &mut Cx,
) -> Result<Vec<(Vec<u8>, Val)>, Skip> {
    if depth > MAX_DEPTH {
        return Err(Skip::Bomb);
    }
    let mut out = Vec::new();
    loop {
        skip_ws(b, i);
        match b.get(*i) {
            None => return Err(Skip::Malformed),
            Some(b'>') if b.get(*i + 1) == Some(&b'>') => {
                *i += 2;
                return Ok(out);
            }
            Some(b'/') => {
                let (key, len) = name_at(&b[*i..]);
                *i += len;
                if key == b"Encrypt" {
                    cx.encrypt = true;
                }
                let v = parse_value(b, i, depth, cx)?;
                out.push((key, v));
                if out.len() > 4096 {
                    return Err(Skip::Bomb);
                }
            }
            _ => return Err(Skip::Malformed),
        }
    }
}

/// Whether an `obj` keyword starts at `at` of an `n g obj` header.
fn is_obj_header(b: &[u8], at: usize) -> bool {
    if !b[at..].starts_with(b"obj")
        || at == 0
        || !b[at - 1].is_ascii_whitespace()
        || b.get(at + 3).is_some_and(|c| !is_delim(*c))
    {
        return false;
    }
    let mut j = at;
    // Moves `j` back over bytes of one kind; whether it moved.
    let back = |j: &mut usize, f: fn(&u8) -> bool| {
        let st = *j;
        while *j > 0 && f(&b[*j - 1]) {
            *j -= 1;
        }
        *j < st
    };
    back(&mut j, u8::is_ascii_whitespace)
        && back(&mut j, u8::is_ascii_digit)
        && back(&mut j, u8::is_ascii_whitespace)
        && back(&mut j, u8::is_ascii_digit)
}

/// What the whole-file check adds up across object streams.
#[derive(Default)]
struct Totals {
    streams: usize,
    decoded: u64,
    members: u64,
    work: u64,
}

/// The one filter an object stream may have: exactly `/FlateDecode`, alone
/// or as a one-element array, and nothing that changes how it is decoded.
fn only_flate(dict: &[(Vec<u8>, Val)]) -> bool {
    let mut filter = false;
    for (k, v) in dict {
        match k.as_slice() {
            b"Filter" => {
                filter = match v {
                    Val::Name(n) => n == b"FlateDecode",
                    Val::Array(a) => {
                        matches!(a.as_slice(), [Val::Name(n)] if n == b"FlateDecode")
                    }
                    _ => false,
                }
            }
            b"DecodeParms" | b"DP" | b"F" | b"FFilter" | b"FDecodeParms" => return false,
            _ => {}
        }
    }
    filter
}

/// Checks one object stream whose data starts at `data`: it must inflate
/// within the cap, list a bounded number of strictly increasing offsets, and
/// fit the budget shared by every object stream of the file.
fn check_one(
    bytes: &[u8],
    dict: &[(Vec<u8>, Val)],
    data: usize,
    tot: &mut Totals,
    lim: &Limits,
) -> Result<(), Skip> {
    use std::io::Read as _;
    let int = |name: &[u8]| {
        dict.iter().find_map(|(k, v)| match v {
            Val::Int(n) if k == name => Some(*n),
            _ => None,
        })
    };
    // A duplicate key is read one way here and another by the library.
    for key in [&b"First"[..], b"N", b"Filter", b"Type"] {
        if dict.iter().filter(|(k, _)| k == key).count() > 1 {
            return Err(Skip::Malformed);
        }
    }
    if !only_flate(dict) {
        return Err(Skip::Malformed);
    }
    let (Some(first), Some(n)) = (int(b"First"), int(b"N")) else {
        return Err(Skip::Malformed);
    };
    let (first, n) = (
        usize::try_from(first).map_err(|_| Skip::Malformed)?,
        usize::try_from(n).map_err(|_| Skip::Malformed)?,
    );
    if n > lim.pdf_objstm_members {
        return Err(Skip::Bomb);
    }
    let mut start = data;
    if bytes.get(start) == Some(&b'\r') {
        start += 1;
    }
    if bytes.get(start) == Some(&b'\n') {
        start += 1;
    }
    let cap = lim.pdf_stream as u64;
    let mut plain = Vec::new();
    let mut r = flate2::read::ZlibDecoder::new(&bytes[start.min(bytes.len())..]).take(cap + 1);
    // Not inflatable (a failure, even with partial output): the library may
    // retry it another way, so it is refused rather than guessed at.
    r.read_to_end(&mut plain).map_err(|_| Skip::Malformed)?;
    if plain.len() as u64 > cap {
        return Err(Skip::Bomb);
    }
    tot.decoded += plain.len() as u64;
    if tot.decoded > lim.pdf_objstm_work {
        return Err(Skip::Bomb);
    }
    let header = plain.get(..first).ok_or(Skip::Malformed)?;
    let body = (plain.len() - first) as u64;
    let text = String::from_utf8_lossy(header);
    let mut numbers = Vec::new();
    for line in text.split(['\r', '\n']) {
        for tok in line
            .split('%')
            .next()
            .unwrap_or_default()
            .split_whitespace()
        {
            numbers.push(tok.parse::<u32>().map_err(|_| Skip::Malformed)?);
            if numbers.len() > 2 * lim.pdf_objstm_members {
                return Err(Skip::Bomb);
            }
        }
    }
    if numbers.len() != 2 * n {
        return Err(Skip::Malformed);
    }
    let mut last: Option<u64> = None;
    for pair in numbers.chunks(2) {
        let off = u64::from(pair[1]);
        if last.is_some_and(|l| off <= l) || off > body {
            return Err(Skip::Bomb);
        }
        last = Some(off);
        // The library parses each member from its own offset, and one nested
        // array can run to the end of the data.
        tot.work = tot.work.saturating_add(body - off);
    }
    tot.members += n as u64;
    if tot.members > lim.pdf_objects as u64 || tot.work > lim.pdf_objstm_work {
        return Err(Skip::Bomb);
    }
    Ok(())
}

/// Bytes scanned between two looks at the stop callback.
const STOP_EVERY: usize = 64 * 1024;

/// Looks at the whole file the way the library will and refuses what it
/// cannot vouch for: any encryption, any `/First` or `/ObjStm` that is not
/// inside a dictionary it could read, and any object stream that is not one
/// plain `/FlateDecode` stream within the budget shared by all of them.
fn check_object_streams(bytes: &[u8], stop: Stop<'_>, lim: &Limits) -> Result<(), Skip> {
    let mut tot = Totals::default();
    let mut cx = Cx::default();
    let mut i = 0usize;
    let mut next_stop = 0usize;
    while i < bytes.len() {
        if i >= next_stop {
            if stop() {
                return Err(Skip::Stopped);
            }
            next_stop = i + STOP_EVERY;
        }
        match bytes[i] {
            b'/' => {
                let (name, len) = name_at(&bytes[i..]);
                match name.as_slice() {
                    b"Encrypt" => return Err(Skip::Encrypted),
                    // Outside every dictionary read below: unresolved.
                    b"First" | b"ObjStm" => return Err(Skip::Malformed),
                    _ => {}
                }
                i += len.max(1);
            }
            b'o' if is_obj_header(bytes, i) => {
                let mut j = i + 3;
                skip_ws(bytes, &mut j);
                if !bytes[j..].starts_with(b"<<") {
                    i += 3;
                    continue;
                }
                j += 2;
                let dict = parse_dict_body(bytes, &mut j, 1, &mut cx)?;
                if cx.encrypt {
                    return Err(Skip::Encrypted);
                }
                let is_candidate = dict.iter().any(|(k, v)| {
                    k == b"First" || (k == b"Type" && matches!(v, Val::Name(n) if n == b"ObjStm"))
                });
                let mut k = j;
                skip_ws(bytes, &mut k);
                if is_candidate && bytes[k..].starts_with(b"stream") {
                    tot.streams += 1;
                    if tot.streams > lim.pdf_object_streams {
                        return Err(Skip::Bomb);
                    }
                    if stop() {
                        return Err(Skip::Stopped);
                    }
                    check_one(bytes, &dict, k + b"stream".len(), &mut tot, lim)?;
                }
                i = j;
            }
            _ => i += 1,
        }
    }
    if cx.encrypt {
        return Err(Skip::Encrypted);
    }
    Ok(())
}

/// Everything that is decided before the library sees the bytes.
pub fn precheck(bytes: &[u8], stop: Stop<'_>, lim: &Limits) -> Result<(), Skip> {
    if count(bytes, b"endobj", lim.pdf_objects) > lim.pdf_objects
        || count(bytes, b"/ObjStm", lim.pdf_object_streams) > lim.pdf_object_streams
    {
        return Err(Skip::Bomb);
    }
    check_object_streams(bytes, stop, lim)
}

/// The text of the first pages and the page count.
pub fn read(bytes: &[u8], stop: Stop<'_>, lim: &Limits) -> Result<(String, u32), Skip> {
    precheck(bytes, stop, lim)?;
    if stop() {
        return Err(Skip::Stopped);
    }
    let opts = LoadOptions::with_max_decompressed_size(lim.pdf_stream);
    let doc = Document::load_mem_with_options(bytes, opts).map_err(|_| Skip::Malformed)?;
    if doc.is_encrypted() {
        return Err(Skip::Encrypted);
    }
    if doc.objects.len() > lim.pdf_objects {
        return Err(Skip::Bomb);
    }
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    let mut out = String::new();
    for n in pages.iter().take(lim.pdf_pages) {
        if stop() {
            return Err(Skip::Stopped);
        }
        // A page that cannot be read (a font bomb, an odd encoding) is left out.
        if let Ok(t) = doc.extract_text_with_limit(&[*n], lim.pdf_stream) {
            out.push_str(&t);
            out.push(' ');
        }
        if out.len() >= 2 * lim.text {
            break;
        }
    }
    Ok((out, u32::try_from(pages.len()).unwrap_or(u32::MAX)))
}
