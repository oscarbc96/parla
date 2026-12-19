//! `dlopen` of libva and libva-drm into one table of function pointers.

use std::ffi::{CStr, c_int};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use libloading::Library;

use crate::ffi::*;

/// Why libva could not be used. A machine without libva gets one of these, never a panic.
#[derive(Debug)]
pub enum LoadError {
    /// The shared library could not be opened.
    Open {
        path: PathBuf,
        source: libloading::Error,
    },
    /// The library opened but lacks a function libva 1.x always exports.
    Symbol {
        name: &'static str,
        source: libloading::Error,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => write!(f, "cannot open {}: {source}", path.display()),
            Self::Symbol { name, source } => write!(f, "missing libva symbol {name}: {source}"),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open { source, .. } | Self::Symbol { source, .. } => Some(source),
        }
    }
}

fn open(path: &Path) -> Result<Library, LoadError> {
    // SAFETY: libva's initialisers have no unsound side effects; the same call every libva client makes.
    unsafe { Library::new(path) }.map_err(|source| LoadError::Open {
        path: path.to_owned(),
        source,
    })
}

macro_rules! libva_table {
    ($(#[$m:meta])* pub struct $name:ident {
        va: [$($va_fn:ident: $va_ty:ty),* $(,)?],
        drm: [$($drm_fn:ident: $drm_ty:ty),* $(,)?],
    }) => {
        $(#[$m])*
        #[allow(non_snake_case)]
        pub struct $name {
            $(pub $va_fn: $va_ty,)*
            $(pub $drm_fn: $drm_ty,)*
            // Keep the libraries mapped for as long as the pointers above can be called.
            _va: Library,
            _drm: Library,
        }

        impl $name {
            /// Open the given libraries and resolve every function. Any failure is an `Err`.
            #[allow(non_snake_case)]
            pub fn load_from(va: &Path, drm: &Path) -> Result<Self, LoadError> {
                let va_lib = open(va)?;
                let drm_lib = open(drm)?;
                $(
                    // SAFETY: the symbol has the C signature declared in `ffi` (libva 1.x ABI).
                    let $va_fn = *unsafe { va_lib.get::<$va_ty>(concat!(stringify!($va_fn), "\0").as_bytes()) }
                        .map_err(|source| LoadError::Symbol { name: stringify!($va_fn), source })?;
                )*
                $(
                    // SAFETY: as above.
                    let $drm_fn = *unsafe { drm_lib.get::<$drm_ty>(concat!(stringify!($drm_fn), "\0").as_bytes()) }
                        .map_err(|source| LoadError::Symbol { name: stringify!($drm_fn), source })?;
                )*
                Ok(Self { $($va_fn,)* $($drm_fn,)* _va: va_lib, _drm: drm_lib })
            }
        }
    };
}

libva_table! {
    /// The libva entry points, resolved at run time. Calling them is `unsafe` (raw C ABI).
    pub struct Libva {
        va: [
            vaInitialize: FnInitialize,
            vaTerminate: FnTerminate,
            vaQueryVendorString: FnQueryVendorString,
            vaMaxNumProfiles: FnMaxNum,
            vaMaxNumEntrypoints: FnMaxNum,
            vaQueryConfigProfiles: FnQueryConfigProfiles,
            vaQueryConfigEntrypoints: FnQueryConfigEntrypoints,
            vaGetConfigAttributes: FnGetConfigAttributes,
            vaCreateConfig: FnCreateConfig,
            vaDestroyConfig: FnDestroyConfig,
            vaCreateSurfaces: FnCreateSurfaces,
            vaDestroySurfaces: FnDestroySurfaces,
            vaCreateContext: FnCreateContext,
            vaDestroyContext: FnDestroyContext,
            vaCreateBuffer: FnCreateBuffer,
            vaDestroyBuffer: FnDestroyBuffer,
            vaMapBuffer: FnMapBuffer,
            vaUnmapBuffer: FnUnmapBuffer,
            vaBeginPicture: FnBeginPicture,
            vaRenderPicture: FnRenderPicture,
            vaEndPicture: FnEndPicture,
            vaSyncSurface: FnSyncSurface,
            vaDeriveImage: FnDeriveImage,
            vaCreateImage: FnCreateImage,
            vaPutImage: FnPutImage,
            vaGetImage: FnGetImage,
            vaDestroyImage: FnDestroyImage,
            vaErrorStr: FnErrorStr,
        ],
        drm: [
            vaGetDisplayDRM: FnGetDisplayDRM,
        ],
    }
}

impl Libva {
    /// Open `libva.so.2` and `libva-drm.so.2` from the system library path.
    pub fn load() -> Result<Self, LoadError> {
        Self::load_from(Path::new("libva.so.2"), Path::new("libva-drm.so.2"))
    }

    /// `vaErrorStr` as a `String`.
    pub fn error_str(&self, status: VAStatus) -> String {
        // SAFETY: vaErrorStr returns a static NUL-terminated string (or null).
        unsafe {
            let p = (self.vaErrorStr)(status);
            if p.is_null() {
                format!("VA status {status}")
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    /// Open the first DRM render node `renderD128..=renderD135` in `dri_dir` whose `vaInitialize`
    /// succeeds. `None` when the directory has no such node or no driver initialises.
    pub fn open_display(&self, dri_dir: &Path) -> Option<Display<'_>> {
        for minor in 128..=135 {
            let path = dri_dir.join(format!("renderD{minor}"));
            // std opens with O_CLOEXEC.
            let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
                continue;
            };
            // SAFETY: the fd stays open for the lifetime of the returned `Display`.
            let dpy = unsafe { (self.vaGetDisplayDRM)(file.as_raw_fd() as c_int) };
            if dpy.is_null() {
                continue;
            }
            let (mut major, mut minor_v) = (0, 0);
            // SAFETY: `dpy` is a display from vaGetDisplayDRM; out pointers are valid.
            let status = unsafe { (self.vaInitialize)(dpy, &mut major, &mut minor_v) };
            if status == VA_STATUS_SUCCESS {
                return Some(Display {
                    va: self,
                    dpy,
                    device: path,
                    _file: file,
                });
            }
            // libva allocates the display context before the driver loads; free it on failure.
            // SAFETY: `dpy` came from vaGetDisplayDRM and is not used again.
            unsafe { (self.vaTerminate)(dpy) };
        }
        None
    }
}

/// An initialised VA display on a DRM render node. `vaTerminate` and closing the fd on drop.
pub struct Display<'a> {
    pub va: &'a Libva,
    pub dpy: VADisplay,
    pub device: PathBuf,
    _file: File,
}

impl Display<'_> {
    /// The driver's vendor string, if it reports one.
    pub fn vendor_string(&self) -> Option<String> {
        // SAFETY: valid initialised display; returns a string owned by the driver, or null.
        unsafe {
            let p = (self.va.vaQueryVendorString)(self.dpy);
            (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
        }
    }
}

impl Drop for Display<'_> {
    fn drop(&mut self) {
        // SAFETY: initialised in `open_display`, terminated exactly once, before the fd closes.
        unsafe { (self.va.vaTerminate)(self.dpy) };
    }
}
