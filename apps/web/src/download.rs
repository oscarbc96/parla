//! Handing a file to the browser. The page saves the bytes the app fetched as
//! a download under the file's name; the trait keeps that browser glue out of
//! the logic, so the host tests run against [`MemoryDownloader`].

use std::cell::RefCell;
use std::rc::Rc;

/// The type every download is handed over as, whatever the file claims to be.
pub const DOWNLOAD_MIME: &str = "application/octet-stream";

/// The longest name offered to the browser, in characters.
const NAME_MAX: usize = 128;

/// The longest extension kept when a long name is cut, dot included.
const EXT_MAX: usize = 16;

/// A file name safe to offer the browser as a download name.
///
/// Path separators, control characters and the characters that reorder text
/// (bidi marks and overrides), line and paragraph separators and zero-width
/// characters are dropped; leading dots and spaces too, so the
/// name is never hidden, relative or disguised; a name over 128 characters is
/// cut, keeping its extension. Nothing left gives `fallback` (the caller
/// localises it).
pub fn safe_file_name(name: &str, fallback: &str) -> String {
    clean_name(name, fallback, false)
}

/// A file name to upload: the last part of a path (cut at `/` or `\`, so
/// `C:\Users\x\.env` is `.env`), as [`safe_file_name`] otherwise, but a name
/// that starts with a dot (`.env`, `.gitignore`) keeps it, since it is what
/// the file is called on the user's disk. Colons and trailing dots and spaces
/// go too. A name of dots only is no name.
pub fn safe_attach_name(name: &str, fallback: &str) -> String {
    clean_name(name, fallback, true)
}

fn clean_name(name: &str, fallback: &str, keep_dot: bool) -> String {
    // An uploaded name is what the file is called on the user's disk: the part
    // after the last separator of a path (`C:\Users\x\.env` is `.env`).
    let name = if keep_dot {
        name.rsplit(['/', '\\']).next().unwrap_or(name)
    } else {
        name
    };
    let kept: String = name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '/' | '\\')
                && !(keep_dot && *c == ':')
                && !matches!(
                    c,
                    '\u{ad}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{2060}'..='\u{2064}'
                        | '\u{206a}'..='\u{206f}'
                        | '\u{feff}'
                        | '\u{061c}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .collect();
    let kept = if keep_dot {
        kept.trim_start()
    } else {
        kept.trim_start_matches(|c: char| c == '.' || c.is_whitespace())
    };
    // A trailing dot or space is dropped by some systems: the name would change.
    let kept = if keep_dot {
        kept.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
    } else {
        kept.trim_end()
    };
    if kept.is_empty() || kept.chars().all(|c| c == '.') {
        return fallback.to_string();
    }
    if kept.chars().count() <= NAME_MAX {
        return kept.to_string();
    }
    let ext = match kept.rfind('.') {
        Some(i) if i > 0 && kept[i..].chars().count() <= EXT_MAX => &kept[i..],
        _ => "",
    };
    let stem: String = kept.chars().take(NAME_MAX - ext.chars().count()).collect();
    // The cut can leave a run of dots or spaces at the end of the stem.
    let stem = stem.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if stem.is_empty() {
        return fallback.to_string();
    }
    format!("{stem}{ext}")
}

/// Saves bytes as a file the user keeps.
pub trait Downloader {
    /// Offers `bytes` as a download named `name`, always as [`DOWNLOAD_MIME`]. An error is a short reason
    /// for the log; the user sees the shared failure notice.
    fn save(&self, name: &str, bytes: Vec<u8>) -> Result<(), String>;
}

/// A file a [`MemoryDownloader`] was handed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Keeps what it is handed, for tests.
#[derive(Default)]
pub struct MemoryDownloader {
    saved: RefCell<Vec<Saved>>,
}

impl MemoryDownloader {
    /// Everything saved since the last call.
    pub fn taken(&self) -> Vec<Saved> {
        std::mem::take(&mut *self.saved.borrow_mut())
    }
}

impl Downloader for MemoryDownloader {
    fn save(&self, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        self.saved.borrow_mut().push(Saved {
            name: name.to_string(),
            bytes,
        });
        Ok(())
    }
}

/// The downloader a session starts with: the page's own in the browser, a
/// memory one on the host.
pub fn default_downloader() -> Rc<dyn Downloader> {
    #[cfg(target_arch = "wasm32")]
    {
        Rc::new(BrowserDownloader)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        Rc::new(MemoryDownloader::default())
    }
}

/// How long the object URL of a download stays valid. The click has started
/// the download by then, but a browser may read the blob a little later; one
/// one-shot timer per download revokes it (nothing waits or polls).
#[cfg(target_arch = "wasm32")]
const REVOKE_AFTER_MS: i32 = 60_000;

/// Hands the bytes to the browser as a blob download: an object URL on a
/// temporary link that is clicked. The blob always has the opaque type
/// ([`DOWNLOAD_MIME`]) so the browser never renders it as a page. The URL is
/// revoked after [`REVOKE_AFTER_MS`], at once if the click was not made.
#[cfg(target_arch = "wasm32")]
pub struct BrowserDownloader;

#[cfg(target_arch = "wasm32")]
impl Downloader for BrowserDownloader {
    fn save(&self, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        use wasm_bindgen::JsCast as _;

        let fail = |what: &str| what.to_string();
        let window = web_sys::window().ok_or_else(|| fail("no window"))?;
        let doc = window.document().ok_or_else(|| fail("no document"))?;
        let part = js_sys::Uint8Array::from(bytes.as_slice());
        // The browser holds its own copy now: free ours before the blob adds
        // another.
        drop(bytes);
        let parts = js_sys::Array::of1(&part);
        let opts = web_sys::BlobPropertyBag::new();
        opts.set_type(DOWNLOAD_MIME);
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts)
            .map_err(|_| fail("blob"))?;
        let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(|_| fail("url"))?;
        let done = (|| {
            let a = doc
                .create_element("a")
                .map_err(|_| fail("anchor"))?
                .dyn_into::<web_sys::HtmlAnchorElement>()
                .map_err(|_| fail("anchor"))?;
            a.set_href(&url);
            a.set_download(name);
            a.style().set_property("display", "none").ok();
            let body = doc.body().ok_or_else(|| fail("no body"))?;
            body.append_child(&a).map_err(|_| fail("append"))?;
            a.click();
            body.remove_child(&a).ok();
            Ok(())
        })();
        // Not revoked in the same turn as the click: the browser may not have
        // read the blob yet. If the timer cannot be set, revoke now.
        let later = done.is_ok() && {
            let u = url.clone();
            let revoke = wasm_bindgen::closure::Closure::once_into_js(move || {
                let _ = web_sys::Url::revoke_object_url(&u);
            });
            window
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    revoke.unchecked_ref(),
                    REVOKE_AFTER_MS,
                )
                .is_ok()
        };
        if !later {
            let _ = web_sys::Url::revoke_object_url(&url);
        }
        done
    }
}
