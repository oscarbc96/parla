//! VA-API (libva) for the live call video codecs, loaded at run time.
//!
//! libva is opened with `dlopen` (`libloading`) and never linked, so a build that uses this crate
//! still starts on a machine without libva. On Linux the real code lives here; on every other
//! OS the same API answers "unavailable".

use std::path::PathBuf;

pub mod bits;
#[doc(hidden)]
pub mod decode;
#[doc(hidden)]
pub mod dpb;
#[doc(hidden)]
pub mod engine;
pub mod error;
pub mod headers;
pub mod nv12;
#[doc(hidden)]
pub mod parse;
#[doc(hidden)]
pub mod poc;
#[cfg(target_os = "linux")]
mod real;
#[cfg(target_os = "linux")]
mod real_dec;

pub use decode::DecodedI420;
pub use engine::{Encoded, EncoderConfig};
pub use error::Error;

/// Plain C types and constants: they compile everywhere so the encoder logic is testable off Linux.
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
    /// A `VLD` (decode) entrypoint with a YUV 4:2:0 render target for Constrained Baseline, Main or
    /// High.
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

/// Can libva be loaded at all? Only the two libraries are opened and closed again (no
/// `vaInitialize`, no render node, no driver), so it is cheap enough to ask where a probe is not.
pub fn library_present() -> bool {
    #[cfg(target_os = "linux")]
    {
        Libva::load().is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// An H.264 Constrained Baseline encoder on the GPU. One picture size per encoder: when the size
/// changes, make a new one.
pub struct Encoder {
    #[cfg(target_os = "linux")]
    core: engine::Core<real::RealVa>,
    #[cfg(not(target_os = "linux"))]
    never: std::convert::Infallible,
}

impl Encoder {
    /// Open the first render node that can encode and set up the context.
    pub fn new(config: EncoderConfig) -> Result<Self, Error> {
        #[cfg(target_os = "linux")]
        {
            let (va, setup) = real::RealVa::open(&config)?;
            Ok(Self {
                core: engine::Core::new(va, setup, config)?,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = config;
            Err(Error::Unavailable("VA-API exists on Linux only".into()))
        }
    }

    /// Encode one I420 frame (strides in bytes). `force_keyframe` makes it an IDR; the first
    /// frame always is. The output is Annex B with SPS and PPS before every IDR.
    pub fn encode(
        &mut self,
        y: &[u8],
        u: &[u8],
        v: &[u8],
        strides: (usize, usize, usize),
        force_keyframe: bool,
    ) -> Result<Encoded, Error> {
        #[cfg(target_os = "linux")]
        {
            self.core.encode(y, u, v, strides, force_keyframe)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (y, u, v, strides, force_keyframe);
            match self.never {}
        }
    }

    /// Change the target bitrate; it takes effect with the next frame.
    pub fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        {
            self.core.set_bitrate_kbps(kbps)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = kbps;
            match self.never {}
        }
    }

    /// The size of the coded pictures: the configured size with odd values rounded down.
    pub fn size(&self) -> (u32, u32) {
        #[cfg(target_os = "linux")]
        {
            self.core.size()
        }
        #[cfg(not(target_os = "linux"))]
        {
            match self.never {}
        }
    }
}

/// An H.264 decoder on the GPU: Constrained Baseline, Main and High, progressive 4:2:0 8-bit.
/// Streams outside that (interlaced, FMO, 4:2:2, high bit depth) answer [`Error::Unsupported`].
pub struct Decoder {
    #[cfg(target_os = "linux")]
    core: decode::DecoderCore<real_dec::RealDec>,
    #[cfg(not(target_os = "linux"))]
    never: std::convert::Infallible,
}

impl Decoder {
    /// Open the first render node that can decode H.264.
    pub fn new() -> Result<Self, Error> {
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                core: decode::DecoderCore::new(real_dec::RealDec::open()?),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(Error::Unavailable("VA-API exists on Linux only".into()))
        }
    }

    /// Decode the Annex B bytes (normally one access unit) and return the oldest frame ready for
    /// display, if any. Nothing is shown before the first IDR picture. After an error the decoder
    /// drops everything until the next IDR picture.
    pub fn decode(&mut self, annexb: &[u8]) -> Result<Option<DecodedI420>, Error> {
        #[cfg(target_os = "linux")]
        {
            self.core.decode(annexb)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = annexb;
            match self.never {}
        }
    }

    /// The next frame already decoded and waiting for display (after `decode` returned one, more
    /// may be queued when the stream reorders).
    pub fn next_frame(&mut self) -> Option<DecodedI420> {
        #[cfg(target_os = "linux")]
        {
            self.core.next_frame()
        }
        #[cfg(not(target_os = "linux"))]
        {
            match self.never {}
        }
    }
}
