//! Zipped XML office formats: word processing, spreadsheet and presentation
//! files of Office Open XML, and the OpenDocument equivalents. Only the parts
//! that hold text are opened. A zip file is the classic bomb, so the entry
//! count, the inflated size of every entry and of the sum, and the
//! compression ratio are bounded before and while inflating.

use std::io::{Cursor, Read};

use zip::ZipArchive;
use zip::result::ZipError;

use super::markup::{Take, xml_to_text};
use super::{Limits, Skip, Stop};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Docx,
    Xlsx,
    Pptx,
    OpenDocument,
}

fn format_of(names: &[String]) -> Option<Format> {
    let has = |n: &str| names.iter().any(|x| x == n);
    if has("word/document.xml") {
        Some(Format::Docx)
    } else if has("xl/workbook.xml") || has("xl/sharedStrings.xml") {
        Some(Format::Xlsx)
    } else if has("ppt/presentation.xml") || names.iter().any(|n| n.starts_with("ppt/slides/")) {
        Some(Format::Pptx)
    } else if has("content.xml") && has("mimetype") {
        Some(Format::OpenDocument)
    } else {
        None
    }
}

fn is_part(fmt: Format, name: &str) -> bool {
    let xml = name.ends_with(".xml");
    match fmt {
        Format::Docx => {
            xml && (name == "word/document.xml"
                || name == "word/footnotes.xml"
                || name == "word/endnotes.xml"
                || (name.starts_with("word/header") || name.starts_with("word/footer")))
        }
        Format::Xlsx => {
            xml && (name == "xl/sharedStrings.xml" || name.starts_with("xl/worksheets/sheet"))
        }
        Format::Pptx => {
            xml && (name.starts_with("ppt/slides/slide") || name.starts_with("ppt/notesSlides/"))
        }
        Format::OpenDocument => name == "content.xml",
    }
}

/// A reader that fails once the shared budget of inflated bytes is spent.
struct Budgeted<'a, R> {
    inner: R,
    entry_left: u64,
    total_left: &'a mut u64,
}

impl<R: Read> Read for Budgeted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        let n64 = n as u64;
        if n64 > self.entry_left || n64 > *self.total_left {
            return Err(std::io::Error::other("zip bomb"));
        }
        self.entry_left -= n64;
        *self.total_left -= n64;
        Ok(n)
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from(u16::from_le_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// The entry count the end-of-central-directory record declares (the zip64
/// record when the short one is saturated), read from the last bytes of the
/// file without parsing the directory. `None` when there is no end record.
fn declared_entries(b: &[u8]) -> Option<u64> {
    // The record is 22 bytes plus a comment of at most 65535 bytes.
    let from = b.len().saturating_sub(22 + 65_535);
    let at = from + b[from..].windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let total = u16_at(b, at + 10)?;
    if total != 0xFFFF {
        return Some(total);
    }
    // Saturated: the zip64 locator sits just before, and points at the
    // zip64 record whose total is a 64-bit number.
    let loc = at
        .checked_sub(20)
        .filter(|l| b.get(*l..*l + 4) == Some(b"PK\x06\x07"))?;
    let rec = usize::try_from(u64_at(b, loc + 8)?).ok()?;
    (b.get(rec..rec + 4) == Some(b"PK\x06\x06")).then_some(())?;
    u64_at(b, rec + 32)
}

pub fn read(bytes: &[u8], stop: Stop<'_>, lim: &Limits) -> Result<String, Skip> {
    // The count is read from the end record first: opening the archive parses
    // the whole directory, which is what a huge claim would make expensive.
    match declared_entries(bytes) {
        Some(n) if n > lim.zip_entries as u64 => return Err(Skip::Bomb),
        Some(_) => {}
        None => return Err(Skip::Malformed),
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Skip::Malformed)?;
    if zip.len() > lim.zip_entries {
        return Err(Skip::Bomb);
    }
    let names: Vec<String> = (0..zip.len())
        .map(|i| {
            zip.name_for_index(i)
                .and_then(Result::ok)
                .map(std::borrow::Cow::into_owned)
                .unwrap_or_default()
        })
        .collect();
    let fmt = format_of(&names).ok_or(Skip::Unsupported)?;
    let mut parts: Vec<(usize, &String)> = names
        .iter()
        .enumerate()
        .filter(|(_, n)| is_part(fmt, n))
        .collect();
    parts.sort_by(|a, b| natural(a.1, b.1));
    parts.truncate(lim.zip_parts);
    let take = match fmt {
        Format::Docx | Format::Pptx | Format::Xlsx => Take::Runs(&["t"]),
        Format::OpenDocument => Take::AllXml,
    };
    let mut total_left = lim.total_bytes;
    let mut out = String::new();
    for (idx, _) in parts {
        if stop() {
            return Err(Skip::Stopped);
        }
        let entry = match zip.by_index(idx) {
            Ok(e) => e,
            Err(ZipError::UnsupportedArchive(_)) => return Err(Skip::Encrypted),
            Err(_) => return Err(Skip::Malformed),
        };
        let (size, packed) = (entry.size(), entry.compressed_size());
        if size > lim.entry_bytes {
            return Err(Skip::Bomb);
        }
        if size > lim.ratio_min_bytes && size / packed.max(1) > lim.ratio {
            return Err(Skip::Bomb);
        }
        let mut limited = Budgeted {
            inner: entry,
            entry_left: lim.entry_bytes,
            total_left: &mut total_left,
        };
        let mut xml = Vec::with_capacity(size.min(lim.entry_bytes) as usize);
        limited.read_to_end(&mut xml).map_err(|_| Skip::Bomb)?;
        out.push_str(&xml_to_text(&xml, take, stop, lim.text)?);
        out.push(' ');
        if out.len() >= 2 * lim.text {
            break;
        }
    }
    Ok(out)
}

/// `slide2.xml` before `slide10.xml`.
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    fn key(s: &str) -> (String, u64) {
        let digits: String = s.chars().filter(char::is_ascii_digit).collect();
        let stem: String = s.chars().filter(|c| !c.is_ascii_digit()).collect();
        (stem, digits.parse().unwrap_or(0))
    }
    key(a).cmp(&key(b))
}
