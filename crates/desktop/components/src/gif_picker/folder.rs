//! My GIFs: the GIF files of a folder the user picked (`gifs.folder`), read
//! when the tab opens. The listing is bounded to the newest
//! [`FOLDER_LIMIT`] files; nothing watches the folder.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::SharedString;

use super::GifItem;

/// The tab id of My GIFs in `gifs.providers`.
pub const MY_GIFS: &str = "my-gifs";

/// The most files the tab lists: the newest ones.
pub const FOLDER_LIMIT: usize = 200;

/// The GIF files directly in `dir`, newest first, at most `limit`. Each item
/// names its file in [`GifItem::local`]; its title is the file stem and its
/// size comes from the GIF header (0 x 0 when it cannot be read).
pub fn list_folder(dir: &Path, limit: usize) -> std::io::Result<Vec<GifItem>> {
    let mut found: Vec<(SystemTime, PathBuf, u64)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let is_gif = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
        if !is_gif {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        found.push((modified, path, meta.len()));
    }
    // Newest first; the name breaks ties so the order is stable.
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.truncate(limit);
    Ok(found
        .into_iter()
        .map(|(_, path, bytes)| {
            let (width, height) = header_size(&path).unwrap_or((0, 0));
            let mut item = local_item_at(&path);
            item.width = width;
            item.height = height;
            item.bytes = bytes;
            item
        })
        .collect())
}

/// The item for the file at `path`, without reading it.
pub fn local_item_at(path: &Path) -> GifItem {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    GifItem {
        id: SharedString::from(name),
        preview_url: SharedString::default(),
        full_url: SharedString::default(),
        width: 0,
        height: 0,
        bytes: 0,
        title: SharedString::from(title),
        attribution: None,
        local: Some(path.to_path_buf()),
    }
}

/// The logical screen size in a GIF header (bytes 6..10, little endian).
fn header_size(path: &Path) -> Option<(u32, u32)> {
    let mut head = [0u8; 10];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    if &head[..3] != b"GIF" {
        return None;
    }
    let w = u16::from_le_bytes([head[6], head[7]]);
    let h = u16::from_le_bytes([head[8], head[9]]);
    Some((u32::from(w), u32::from(h)))
}

/// The items whose file name holds every word of `query`, ignoring case, in
/// their order. A blank query keeps them all.
pub fn filter(items: Vec<GifItem>, query: &str) -> Vec<GifItem> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return items;
    }
    items
        .into_iter()
        .filter(|item| {
            let name = item.id.to_lowercase();
            words.iter().all(|w| name.contains(w.as_str()))
        })
        .collect()
}
