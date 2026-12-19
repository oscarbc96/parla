use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ext::ProviderExt;
use crate::ids::{FileId, RemoteUrl};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Video,
    Audio,
    Pdf,
    Snippet,
    /// A list document; `ChatProvider::list` reads it.
    List,
    /// A canvas document (`ChatProvider::canvas` reads its body).
    Canvas,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendition {
    pub url: RemoteUrl,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoInfo {
    pub mp4_low: Option<RemoteUrl>,
    pub mp4: Option<RemoteUrl>,
    pub poster: Option<Rendition>,
    pub duration_ms: Option<u64>,
    /// WebVTT captions, when the provider supplies them.
    pub vtt: Option<RemoteUrl>,
    /// A video file someone uploaded, not a clip recorded in the client: the
    /// timeline shows it as a compact row that plays inline on request.
    pub uploaded: bool,
    /// The picture's height in pixels (`1080` for 1080p), when known.
    pub height: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct FileRef {
    pub id: FileId,
    pub name: Arc<str>,
    pub title: Option<Arc<str>>,
    pub mime: Arc<str>,
    pub size: u64,
    pub kind: FileKind,
    pub thumbs: Arc<[Rendition]>,
    /// Animated renditions of an animated image (a GIF), when the provider
    /// makes them; `thumbs` are stills. Empty for everything else.
    pub animated: Arc<[Rendition]>,
    pub download: Option<RemoteUrl>,
    pub preview: Option<Arc<str>>,
    /// Lines in the whole file, when the provider says (a text file or snippet). The
    /// preview may hold fewer.
    pub lines: Option<u32>,
    pub video: Option<VideoInfo>,
    pub tombstone: bool,
    pub ext: ProviderExt,
}

/// Marks `file` deleted in `files`; true when any of them held it.
pub fn tombstone(files: &mut Arc<[FileRef]>, file: &FileId) -> bool {
    if !files.iter().any(|f| f.id == *file) {
        return false;
    }
    let mut out = files.to_vec();
    for f in &mut out {
        if f.id == *file {
            f.tombstone = true;
        }
    }
    *files = out.into();
    true
}

impl FileRef {
    /// The name a row shows: the title, or the file name when the title is
    /// missing or empty.
    pub fn display_name(&self) -> &str {
        self.title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or(&self.name)
    }

    /// Smallest rendition at least `max_w` wide, else the largest.
    pub fn best_thumb(&self, max_w: u32) -> Option<&Rendition> {
        self.thumbs
            .iter()
            .filter(|r| r.width >= max_w)
            .min_by_key(|r| r.width)
            .or_else(|| self.thumbs.iter().max_by_key(|r| r.width))
    }

    /// [`Self::best_thumb`] among the animated renditions; `None` when the
    /// file has none.
    pub fn best_animated(&self, max_w: u32) -> Option<&Rendition> {
        self.animated
            .iter()
            .filter(|r| r.width >= max_w)
            .min_by_key(|r| r.width)
            .or_else(|| self.animated.iter().max_by_key(|r| r.width))
    }
}

/// Where an upload's content comes from.
#[derive(Clone, PartialEq, Eq)]
pub enum UploadSource {
    /// A file on disk, read when the upload runs.
    Path(PathBuf),
    /// Content already in memory (a browser file input has no path).
    Bytes(Arc<[u8]>),
}

impl UploadSource {
    /// The file path, when the content lives on disk.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Path(p) => Some(p),
            Self::Bytes(_) => None,
        }
    }

    /// The in-memory content, when there is any.
    pub fn bytes(&self) -> Option<&Arc<[u8]>> {
        match self {
            Self::Bytes(b) => Some(b),
            Self::Path(_) => None,
        }
    }
}

impl std::fmt::Debug for UploadSource {
    /// Prints the length of in-memory content, never the content.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(p) => f.debug_tuple("Path").field(p).finish(),
            Self::Bytes(b) => write!(f, "Bytes({} bytes)", b.len()),
        }
    }
}

/// What a recorded clip holds. A provider that has native clips sends the file as one
/// (player, transcript); one without sends it as a plain file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipKind {
    Audio,
    Video,
}

impl ClipKind {
    /// The kind of a recorded file from its name: `.mp4` is video, anything else audio.
    pub fn of_file_name(name: &str) -> Self {
        if name.to_ascii_lowercase().ends_with(".mp4") {
            Self::Video
        } else {
            Self::Audio
        }
    }
}

/// A file queued for upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    pub source: UploadSource,
    pub name: Arc<str>,
    pub mime: Arc<str>,
    /// Size in bytes; equals the content length for [`UploadSource::Bytes`].
    pub size: u64,
    /// Syntax hint of a code snippet (`rust`, `python`, ...): the provider shows the
    /// file as a snippet of that language. `None` for ordinary files.
    pub filetype: Option<Arc<str>>,
    /// Set for a recorded clip: the provider sends it as a native clip where it has them.
    pub clip: Option<ClipKind>,
}

impl Upload {
    /// A file on disk of `size` bytes.
    pub fn from_path(
        path: impl Into<PathBuf>,
        name: impl Into<Arc<str>>,
        mime: impl Into<Arc<str>>,
        size: u64,
    ) -> Self {
        Self {
            source: UploadSource::Path(path.into()),
            name: name.into(),
            mime: mime.into(),
            size,
            filetype: None,
            clip: None,
        }
    }

    /// In-memory content; `size` is its length.
    pub fn from_bytes(
        bytes: impl Into<Arc<[u8]>>,
        name: impl Into<Arc<str>>,
        mime: impl Into<Arc<str>>,
    ) -> Self {
        let bytes: Arc<[u8]> = bytes.into();
        Self {
            size: bytes.len() as u64,
            source: UploadSource::Bytes(bytes),
            name: name.into(),
            mime: mime.into(),
            filetype: None,
            clip: None,
        }
    }

    /// The same upload sent as a recorded clip of `kind`.
    pub fn with_clip(mut self, kind: ClipKind) -> Self {
        self.clip = Some(kind);
        self
    }

    /// The same upload shown as a snippet of `filetype`.
    pub fn with_filetype(mut self, filetype: impl Into<Arc<str>>) -> Self {
        self.filetype = Some(filetype.into());
        self
    }

    /// The file path, when the content lives on disk.
    pub fn path(&self) -> Option<&Path> {
        self.source.path()
    }
}
