//! Reading the text out of uploaded files, so file search can match what a
//! file says and not only what it is called (protocol 9.2.2, 9.3.2).
//!
//! Everything here is pure Rust over bytes in memory: no third-party tool, no
//! C library. The input is untrusted, so every stage has a hard limit (input
//! size, text kept, zip entries and inflated size, PDF pages and objects) and
//! checks a `stop` callback between units of work; the server binary also runs
//! each extraction in a resource-limited child process of itself (see
//! [`isolate`]). Anything that goes wrong
//! (damaged, encrypted, over a limit, stopped) is a [`Skip`]: the file is just
//! not indexable, never an error for its uploader.

use std::borrow::Cow;

mod markup;
mod office;
mod pdf;

pub mod isolate;
pub mod job;
pub mod sandbox;

/// Largest file read for extraction.
pub const MAX_INPUT_BYTES: u64 = 25 * 1024 * 1024;
/// Text kept per file, after whitespace is folded. The full-text index of
/// PostgreSQL has a hard 1 MiB limit per entry, so this stays well below it.
pub const MAX_TEXT_BYTES: usize = 128 * 1024;
/// Length of `File.excerpt`, in characters.
pub const EXCERPT_CHARS: usize = 240;
/// Entries a zip file may list.
pub const MAX_ZIP_ENTRIES: usize = 2_000;
/// Text parts (slides, sheets, headers) read from one zip file.
pub const MAX_ZIP_PARTS: usize = 400;
/// Inflated size of one zip entry.
pub const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
/// Inflated size of all the entries read from one zip file.
pub const MAX_TOTAL_BYTES: u64 = 48 * 1024 * 1024;
/// Inflated over stored size above which an entry larger than 1 MiB is a bomb.
pub const MAX_RATIO: u64 = 100;
/// Pages of a PDF whose text is read (the page count is still reported).
pub const MAX_PDF_PAGES: usize = 500;
/// Indirect objects a PDF may declare.
pub const MAX_PDF_OBJECTS: usize = 100_000;
/// Object streams a PDF may carry.
pub const MAX_PDF_OBJECT_STREAMS: usize = 256;
/// Members one PDF object stream may list.
pub const MAX_PDF_OBJSTM_MEMBERS: usize = 2_048;
/// Bound on members times decoded size of an object stream, and on the
/// decoded size of all object streams read for checking.
pub const MAX_PDF_OBJSTM_WORK: u64 = 64 * 1024 * 1024;
/// Inflated size of one PDF stream or page.
pub const MAX_PDF_STREAM_BYTES: usize = 4 * 1024 * 1024;

/// The limits of one extraction. [`Default`] is what the server uses; tests
/// pass small ones to reach each limit with a small file.
#[derive(Clone, Debug)]
pub struct Limits {
    pub input: u64,
    pub text: usize,
    pub zip_entries: usize,
    pub zip_parts: usize,
    pub entry_bytes: u64,
    pub total_bytes: u64,
    pub ratio: u64,
    /// Entries smaller than this are not judged by their ratio.
    pub ratio_min_bytes: u64,
    pub pdf_pages: usize,
    pub pdf_objects: usize,
    pub pdf_object_streams: usize,
    pub pdf_objstm_members: usize,
    pub pdf_objstm_work: u64,
    pub pdf_stream: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            input: MAX_INPUT_BYTES,
            text: MAX_TEXT_BYTES,
            zip_entries: MAX_ZIP_ENTRIES,
            zip_parts: MAX_ZIP_PARTS,
            entry_bytes: MAX_ENTRY_BYTES,
            total_bytes: MAX_TOTAL_BYTES,
            ratio: MAX_RATIO,
            ratio_min_bytes: 1024 * 1024,
            pdf_pages: MAX_PDF_PAGES,
            pdf_objects: MAX_PDF_OBJECTS,
            pdf_object_streams: MAX_PDF_OBJECT_STREAMS,
            pdf_objstm_members: MAX_PDF_OBJSTM_MEMBERS,
            pdf_objstm_work: MAX_PDF_OBJSTM_WORK,
            pdf_stream: MAX_PDF_STREAM_BYTES,
        }
    }
}

/// What was read out of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extracted {
    /// Whitespace folded, control characters removed, at most
    /// [`MAX_TEXT_BYTES`] bytes; may be empty (a scanned PDF).
    pub text: String,
    /// Page count of a PDF.
    pub pages: Option<u32>,
}

impl Extracted {
    /// The first words of the text, for `File.excerpt`.
    pub fn excerpt(&self) -> Option<String> {
        let t = self.text.trim();
        if t.is_empty() {
            return None;
        }
        Some(t.chars().take(EXCERPT_CHARS).collect())
    }
}

/// Why a file is not indexable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Not a format that holds text.
    Unsupported,
    TooLarge,
    Encrypted,
    Malformed,
    /// Over a zip or PDF limit.
    Bomb,
    /// The caller's `stop` said so (budget spent).
    Stopped,
    /// The reader ended abnormally (a panic, or its child process was killed
    /// by the system or gave unusable output).
    Crashed,
    /// The extractor could not be used now; the job is tried again later.
    Retry,
}

/// Returns true when the work must end.
pub type Stop<'a> = &'a dyn Fn() -> bool;

/// Whether a stored file may hold text worth reading, from its type.
pub fn is_candidate(mime: &str, kind: &str) -> bool {
    kind == "snippet"
        || is_text_mime(mime)
        || mime == "application/pdf"
        || mime == "application/zip"
        || mime == "application/octet-stream"
        || mime.starts_with("application/vnd.openxmlformats-officedocument.")
        || mime.starts_with("application/vnd.oasis.opendocument.")
}

fn is_text_mime(mime: &str) -> bool {
    mime.starts_with("text/") || matches!(mime, "application/json" | "application/x-ndjson")
}

fn utf16_bom(b: &[u8]) -> Option<bool> {
    match b {
        [0xFF, 0xFE, ..] => Some(true),
        [0xFE, 0xFF, ..] => Some(false),
        _ => None,
    }
}

/// Reads the text of `bytes`, a stored file of type `mime` called `name`.
/// The format is decided from the bytes (PDF and zip by their signature),
/// and from `mime` for plain text.
pub fn extract(bytes: &[u8], mime: &str, name: &str, stop: Stop<'_>) -> Result<Extracted, Skip> {
    extract_with(bytes, mime, name, stop, &Limits::default())
}

/// The checks made on a PDF before the PDF library reads it (for tests).
pub fn precheck_pdf(bytes: &[u8], stop: Stop<'_>, lim: &Limits) -> Result<(), Skip> {
    pdf::precheck(bytes, stop, lim)
}

/// [`extract`] under the given limits.
pub fn extract_with(
    bytes: &[u8],
    mime: &str,
    name: &str,
    stop: Stop<'_>,
    lim: &Limits,
) -> Result<Extracted, Skip> {
    if bytes.len() as u64 > lim.input {
        return Err(Skip::TooLarge);
    }
    let head = &bytes[..bytes.len().min(1024)];
    if head.windows(5).any(|w| w == b"%PDF-") {
        let (text, pages) = pdf::read(bytes, stop, lim)?;
        return Ok(Extracted {
            text: fold_to(&text, lim.text),
            pages: Some(pages),
        });
    }
    if bytes.starts_with(b"PK\x03\x04") {
        let text = office::read(bytes, stop, lim)?;
        return Ok(Extracted {
            text: fold_to(&text, lim.text),
            pages: None,
        });
    }
    let text: Cow<'_, str> = if let Some(le) = utf16_bom(bytes) {
        Cow::Owned(decode_utf16(&bytes[2..], le))
    } else if is_text_mime(mime) {
        let b = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        String::from_utf8_lossy(b)
    } else {
        return Err(Skip::Unsupported);
    };
    let text = if looks_like_html(&text, name) {
        Cow::Owned(markup::html_to_text(&text, stop, lim.text)?)
    } else {
        text
    };
    Ok(Extracted {
        text: fold_to(&text, lim.text),
        pages: None,
    })
}

fn decode_utf16(b: &[u8], le: bool) -> String {
    let units = b.as_chunks::<2>().0.iter().map(|c| {
        if le {
            u16::from_le_bytes(*c)
        } else {
            u16::from_be_bytes(*c)
        }
    });
    char::decode_utf16(units)
        .map(|r| r.unwrap_or('\u{FFFD}'))
        .collect()
}

fn looks_like_html(text: &str, name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".html") || n.ends_with(".htm") || n.ends_with(".xhtml") {
        return true;
    }
    let head: String = text
        .trim_start()
        .chars()
        .take(15)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

/// Folds runs of whitespace and control characters into one space, drops the
/// U+0002 and U+0003 the snippet markers use, and cuts at
/// [`MAX_TEXT_BYTES`] on a character boundary.
pub fn fold(text: &str) -> String {
    fold_to(text, MAX_TEXT_BYTES)
}

/// [`fold`] with the cut at `cap` bytes.
pub fn fold_to(text: &str, cap: usize) -> String {
    let mut out = String::with_capacity(text.len().min(cap) + 4);
    let mut space = true;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() || c == '\u{FFFD}' {
            if !space {
                out.push(' ');
                space = true;
            }
            continue;
        }
        if out.len() + c.len_utf8() > cap {
            break;
        }
        out.push(c);
        space = false;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}
