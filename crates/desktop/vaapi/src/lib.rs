//! VA-API (libva) for the live call video codecs, loaded at run time.
//!
//! libva is opened with `dlopen` (`libloading`) and never linked, so a build that uses this crate
//! still starts on a machine without libva. On Linux the real code lives here; on every other
//! OS the same API answers "unavailable".

use std::path::PathBuf;

#[cfg(target_os = "linux")]
pub mod ffi;
#[cfg(target_os = "linux")]
mod loader;
#[cfg(target_os = "linux")]
mod probe;

#[cfg(target_os = "linux")]
pub use loader::{Display, Libva, LoadError};
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use probe::probe_in;

/// What the GPU driver offers for H.264 ConstrainedBaseline.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    /// An encode entrypoint (`EncSlice` or `EncSliceLP`) with CBR rate control and a YUV 4:2:0
    /// render target.
    pub encode: bool,
    /// A `VLD` (decode) entrypoint with a YUV 4:2:0 render target.
    pub decode: bool,
    /// The driver's vendor string (for example "Intel iHD driver ..."), when a display opened.
    pub driver: Option<String>,
    /// The DRM render node that opened.
    pub device: Option<PathBuf>,
}

/// Probe the machine's render nodes. Never panics: no libva, no render node or no usable driver
/// all answer `encode = false, decode = false`.
pub fn probe() -> Probe {
    #[cfg(target_os = "linux")]
    {
        probe_in(std::path::Path::new("/dev/dri"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Probe::default()
    }
}
