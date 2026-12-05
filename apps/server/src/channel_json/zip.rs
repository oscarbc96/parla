//! A small, strict zip reader: stored and deflated entries only, no zip64,
//! no encryption. It extracts the `.json` entries into a directory, refusing
//! unsafe paths and enforcing size limits on what is actually inflated.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use super::Limits;

fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

struct Entry {
    name: String,
    method: u16,
    crc: u32,
    csize: u64,
    usize: u64,
    offset: u64,
}

/// Whether `p` looks like a zip file (by its first bytes).
pub fn is_zip(p: &Path) -> bool {
    let mut b = [0u8; 4];
    File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == [0x50, 0x4b, 0x03, 0x04]
}

/// A path inside the archive that stays inside the target directory.
fn safe_rel(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('\\') || name.contains('\0') || name.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for c in Path::new(name).components() {
        match c {
            Component::Normal(p) => out.push(p),
            _ => return None,
        }
    }
    Some(out)
}

fn entries(f: &mut File, lim: &Limits) -> Result<Vec<Entry>, String> {
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let tail = len.min(22 + 65_535);
    f.seek(SeekFrom::Start(len - tail))
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; tail as usize];
    f.read_exact(&mut buf).map_err(|e| e.to_string())?;
    let at = (0..buf.len().saturating_sub(21))
        .rev()
        .find(|i| buf[*i..*i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .ok_or("not a zip file (no end of central directory)")?;
    let eocd = &buf[at..];
    let total = u64::from(u16le(eocd, 10));
    let cd_size = u64::from(u32le(eocd, 12));
    let cd_off = u64::from(u32le(eocd, 16));
    if total == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_off == 0xFFFF_FFFF {
        return Err("zip64 archives are not supported".into());
    }
    if total > lim.max_entries {
        return Err(format!("the archive has too many entries ({total})"));
    }
    if cd_size > 64 * 1024 * 1024 || cd_off + cd_size > len {
        return Err("the zip central directory is invalid".into());
    }
    f.seek(SeekFrom::Start(cd_off)).map_err(|e| e.to_string())?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut p = 0usize;
    for _ in 0..total {
        if p + 46 > cd.len() || cd[p..p + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err("the zip central directory is invalid".into());
        }
        let flags = u16le(&cd, p + 8);
        let (nlen, elen, clen) = (
            usize::from(u16le(&cd, p + 28)),
            usize::from(u16le(&cd, p + 30)),
            usize::from(u16le(&cd, p + 32)),
        );
        if p + 46 + nlen + elen + clen > cd.len() {
            return Err("the zip central directory is invalid".into());
        }
        if flags & 1 != 0 {
            return Err("encrypted zip entries are not supported".into());
        }
        let name = String::from_utf8_lossy(&cd[p + 46..p + 46 + nlen]).into_owned();
        out.push(Entry {
            name,
            method: u16le(&cd, p + 10),
            crc: u32le(&cd, p + 16),
            csize: u64::from(u32le(&cd, p + 20)),
            usize: u64::from(u32le(&cd, p + 24)),
            offset: u64::from(u32le(&cd, p + 42)),
        });
        p += 46 + nlen + elen + clen;
    }
    Ok(out)
}

/// Extracts the `.json` entries of `zip` under `dest`. Any entry with an
/// unsafe path refuses the whole archive.
pub fn extract(zip: &Path, dest: &Path, lim: &Limits) -> Result<(), String> {
    let mut f = File::open(zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let list = entries(&mut f, lim)?;
    let mut total = 0u64;
    for e in &list {
        let rel = safe_rel(e.name.trim_end_matches('/'))
            .ok_or_else(|| format!("unsafe path in the archive: {:?}", e.name))?;
        if e.name.ends_with('/') || rel.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        if e.usize > lim.max_file_bytes {
            continue; // reported as a skipped file by the importer's own size check
        }
        total += e.usize;
        if total > lim.max_total_bytes {
            return Err(format!(
                "the archive is too large when unpacked (limit {} bytes)",
                lim.max_total_bytes
            ));
        }
        f.seek(SeekFrom::Start(e.offset))
            .map_err(|x| x.to_string())?;
        let mut h = [0u8; 30];
        f.read_exact(&mut h).map_err(|x| x.to_string())?;
        if h[..4] != [0x50, 0x4b, 0x03, 0x04] {
            return Err("a zip entry header is invalid".into());
        }
        let skip = i64::from(u16le(&h, 26)) + i64::from(u16le(&h, 28));
        f.seek(SeekFrom::Current(skip)).map_err(|x| x.to_string())?;
        let target = dest.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|x| x.to_string())?;
        }
        let raw = (&mut f).take(e.csize);
        let mut reader: Box<dyn Read> = match e.method {
            0 => Box::new(raw),
            8 => Box::new(flate2::read::DeflateDecoder::new(raw)),
            m => return Err(format!("unsupported zip compression method {m}")),
        };
        let mut out = File::create(&target).map_err(|x| format!("{}: {x}", target.display()))?;
        let mut crc = flate2::Crc::new();
        let mut written = 0u64;
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let n = reader
                .read(&mut chunk)
                .map_err(|x| format!("{}: {x}", e.name))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > e.usize.min(lim.max_file_bytes) {
                return Err(format!("{}: larger than its declared size", e.name));
            }
            crc.update(&chunk[..n]);
            out.write_all(&chunk[..n]).map_err(|x| x.to_string())?;
        }
        if written != e.usize || crc.sum() != e.crc {
            return Err(format!("{}: damaged entry (size or checksum)", e.name));
        }
    }
    Ok(())
}
