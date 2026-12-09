//! A tiny ustar writer and a strict, bounded reader. Only regular files with
//! safe, known names are accepted; links, absolute paths, `..`, oversized
//! entries and unknown names are refused. Extraction creates new files only.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use super::{ArchiveError, ENTITIES, MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_TOTAL_BYTES};

pub struct TarWriter<W: Write> {
    out: W,
    remaining: u64,
}

impl<W: Write> TarWriter<W> {
    pub fn new(out: W) -> Self {
        Self { out, remaining: 0 }
    }

    pub fn begin(&mut self, name: &str, size: u64) -> std::io::Result<()> {
        assert!(name.len() <= 100, "archive entry names are short");
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..107].copy_from_slice(b"0000600");
        h[108..115].copy_from_slice(b"0000000");
        h[116..123].copy_from_slice(b"0000000");
        if size < 8u64.pow(11) {
            h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        } else {
            h[124] = 0x80;
            h[128..136].copy_from_slice(&size.to_be_bytes());
        }
        h[136..147].copy_from_slice(b"00000000000");
        h[156] = b'0';
        h[257..262].copy_from_slice(b"ustar");
        h[263..265].copy_from_slice(b"00");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
        h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        self.out.write_all(&h)?;
        self.remaining = size;
        Ok(())
    }

    pub fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        if data.len() as u64 > self.remaining {
            return Err(std::io::Error::other("entry grew while it was written"));
        }
        self.remaining -= data.len() as u64;
        self.out.write_all(data)
    }

    /// Ends the entry; its size must have been written in full.
    pub fn end(&mut self, size: u64) -> std::io::Result<()> {
        if self.remaining != 0 {
            return Err(std::io::Error::other("entry is shorter than declared"));
        }
        let pad = (512 - size % 512) % 512;
        self.out.write_all(&vec![0u8; pad as usize])
    }

    pub fn finish(mut self) -> std::io::Result<W> {
        self.out.write_all(&[0u8; 1024])?;
        self.out.flush()?;
        Ok(self.out)
    }

    /// The writer, without the end-of-archive blocks; for a write that is
    /// being discarded.
    pub fn into_inner(self) -> W {
        self.out
    }
}

fn octal(field: &[u8]) -> Option<u64> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        // Base-256 (sizes of 8 GiB and more); anything above 64 bits is absurd.
        if field[1..field.len() - 8].iter().any(|b| *b != 0) {
            return Some(u64::MAX);
        }
        let mut be = [0u8; 8];
        be.copy_from_slice(&field[field.len() - 8..]);
        return Some(u64::from_be_bytes(be));
    }
    let s: String = field
        .iter()
        .take_while(|b| **b != 0)
        .map(|b| *b as char)
        .collect();
    let s = s.trim();
    if s.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(s, 8).ok()
}

/// Whether `name` is an entry an archive may hold, and safe.
pub fn check_name(name: &str) -> Result<(), ArchiveError> {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains('\0')
        || name
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err(format!("unsafe path in archive: `{}`", name.escape_debug()));
    }
    let known = name == "manifest.json"
        || ENTITIES.iter().any(|e| name == format!("{e}.jsonl"))
        || name.strip_prefix("blobs/").is_some_and(is_hex64);
    if known {
        Ok(())
    } else {
        Err(format!("unexpected entry in archive: `{name}`"))
    }
}

pub fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Extracts a tar archive into the empty directory `dest`.
pub fn extract(src: &Path, dest: &Path) -> Result<(), ArchiveError> {
    let mut f = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let (mut entries, mut total) = (0u64, 0u64);
    let mut seen = std::collections::HashSet::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut zeros = 0;
    loop {
        let mut h = [0u8; 512];
        match f.read_exact(&mut h) {
            Ok(()) => {}
            Err(_) if entries == 0 && zeros == 0 => {
                return Err("not a valid archive: too short to be a tar file".into());
            }
            Err(_) => return Err("truncated archive".into()),
        }
        if h.iter().all(|b| *b == 0) {
            zeros += 1;
            if zeros == 2 {
                return Ok(());
            }
            continue;
        }
        // Checksum over the header with the checksum field as spaces.
        let want = octal(&h[148..156]);
        let mut sum = 0u32;
        for (i, b) in h.iter().enumerate() {
            sum += if (148..156).contains(&i) {
                32
            } else {
                u32::from(*b)
            };
        }
        if want != Some(u64::from(sum)) {
            return Err("not a valid archive: bad tar header checksum".into());
        }
        let name_end = h[..100].iter().position(|b| *b == 0).unwrap_or(100);
        let name = std::str::from_utf8(&h[..name_end])
            .map_err(|_| "unsafe path in archive: not UTF-8".to_owned())?
            .to_owned();
        let prefix_end = h[345..500].iter().position(|b| *b == 0).unwrap_or(155);
        if prefix_end > 0 && &h[257..262] == b"ustar" {
            return Err(format!("unsafe path in archive: long name `{name}`"));
        }
        let kind = h[156];
        let size = octal(&h[124..136]).ok_or("not a valid archive: bad size field")?;
        match kind {
            b'0' | 0 => {}
            b'1' | b'2' => return Err(format!("archive holds a link (`{name}`); refused")),
            b'5' => {
                check_dir(&name)?;
                continue;
            }
            _ => return Err(format!("unsupported entry type in archive: `{name}`")),
        }
        if size > MAX_ENTRY_BYTES {
            return Err(format!(
                "entry `{}` is too large (size {size} bytes)",
                name.escape_debug()
            ));
        }
        check_name(&name)?;
        if !seen.insert(name.clone()) {
            return Err(format!("duplicate entry in archive: `{name}`"));
        }
        entries += 1;
        if entries > MAX_ENTRIES {
            return Err("archive has too many entries".into());
        }
        if size > MAX_ENTRY_BYTES {
            return Err(format!("entry `{name}` is too large (size {size} bytes)"));
        }
        total = total.saturating_add(size);
        if total > MAX_TOTAL_BYTES {
            return Err(format!(
                "archive is too large (size over {MAX_TOTAL_BYTES} bytes)"
            ));
        }
        let path = dest.join(&name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut left = size;
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..n])
                .map_err(|_| "truncated archive".to_owned())?;
            out.write_all(&buf[..n])
                .map_err(|e| format!("{}: {e}", path.display()))?;
            left -= n as u64;
        }
        let pad = (512 - size % 512) % 512;
        if pad > 0 {
            f.read_exact(&mut buf[..pad as usize])
                .map_err(|_| "truncated archive".to_owned())?;
        }
    }
}

fn check_dir(name: &str) -> Result<(), ArchiveError> {
    let n = name.trim_end_matches('/');
    if n == "blobs" {
        Ok(())
    } else {
        check_name(n).and(Err(format!("unexpected directory in archive: `{n}`")))
    }
}
