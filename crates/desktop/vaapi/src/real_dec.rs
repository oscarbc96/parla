//! The real libva behind [`DecVa`]: a VLD config and context per H.264 profile, NV12 surfaces,
//! buffers and the read-back of a decoded surface.

use std::ffi::c_void;
use std::path::Path;

use crate::decode::{DecVa, Nv12Planes};
use crate::error::Error;
use crate::ffi::*;
use crate::loader::{Display, Libva};
use crate::probe::vld_yuv420;
use crate::real::{check, libva};

/// The profiles the decoder may ask for, in the order the probe tries them.
pub(crate) const PROFILES: [VAProfile; 3] = [
    VAProfileH264ConstrainedBaseline,
    VAProfileH264Main,
    VAProfileH264High,
];

pub struct RealDec {
    va: &'static Libva,
    config: VAConfigID,
    context: VAContextID,
    surfaces: Vec<VASurfaceID>,
    // Last: `Drop for RealDec` frees the context, surfaces and config, then this terminates the
    // display.
    display: Display<'static>,
}

// SAFETY: libva serialises calls on one display internally, and a decoder is driven by one thread
// at a time (`&mut self` everywhere). The raw display pointer is the only non-Send part.
unsafe impl Send for RealDec {}

impl RealDec {
    /// Open the first render node that can decode H.264 (any of the supported profiles).
    pub fn open() -> Result<Self, Error> {
        let va = libva()?;
        let display = va
            .open_display(Path::new("/dev/dri"))
            .ok_or_else(|| Error::Unavailable("no VA-API display on /dev/dri".into()))?;
        if !PROFILES.iter().any(|&p| vld_yuv420(&display, p)) {
            return Err(Error::Unsupported(
                "no H.264 VLD entrypoint with 4:2:0".into(),
            ));
        }
        Ok(Self {
            va,
            config: VA_INVALID_ID,
            context: VA_INVALID_ID,
            surfaces: Vec::new(),
            display,
        })
    }

    fn dpy(&self) -> VADisplay {
        self.display.dpy
    }

    /// Free the context, surfaces and config, in that order. Safe to call twice.
    fn release(&mut self) {
        // SAFETY: each id was created on this display and is destroyed once (the fields are reset).
        unsafe {
            if self.context != VA_INVALID_ID {
                (self.va.vaDestroyContext)(self.dpy(), self.context);
                self.context = VA_INVALID_ID;
            }
            if !self.surfaces.is_empty() {
                (self.va.vaDestroySurfaces)(
                    self.dpy(),
                    self.surfaces.as_mut_ptr(),
                    self.surfaces.len() as _,
                );
                self.surfaces.clear();
            }
            if self.config != VA_INVALID_ID {
                (self.va.vaDestroyConfig)(self.dpy(), self.config);
                self.config = VA_INVALID_ID;
            }
        }
    }

    /// `VAConfigAttribMax*` for the profile: `None` when the driver does not say.
    fn max_size(&self, profile: VAProfile) -> (Option<u32>, Option<u32>) {
        let mut attrs = [
            VAConfigAttrib {
                type_: VAConfigAttribMaxPictureWidth,
                value: 0,
            },
            VAConfigAttrib {
                type_: VAConfigAttribMaxPictureHeight,
                value: 0,
            },
        ];
        // SAFETY: valid display; `attrs` has the length passed.
        let status = unsafe {
            (self.va.vaGetConfigAttributes)(
                self.dpy(),
                profile,
                VAEntrypointVLD,
                attrs.as_mut_ptr(),
                attrs.len() as _,
            )
        };
        if status != VA_STATUS_SUCCESS {
            return (None, None);
        }
        let known = |v: u32| (v != VA_ATTRIB_NOT_SUPPORTED && v != 0).then_some(v);
        (known(attrs[0].value), known(attrs[1].value))
    }

    /// Map `image`, hand its planes (`height` rows of luma) to `f` and unmap.
    fn with_image(
        &self,
        image: &VAImage,
        width: u32,
        height: u32,
        f: &mut dyn FnMut(Nv12Planes<'_>),
    ) -> Result<(), Error> {
        if image.format.fourcc != VA_FOURCC_NV12 || image.num_planes < 2 {
            return Err(Error::Unsupported("the surface image is not NV12".into()));
        }
        let mut ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: `image.buf` is the image's buffer on this display.
        let status = unsafe { (self.va.vaMapBuffer)(self.dpy(), image.buf, &mut ptr) };
        check(self.va, "vaMapBuffer", status)?;
        // SAFETY: the mapping is `data_size` bytes and stays valid until vaUnmapBuffer below.
        let data =
            unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), image.data_size as usize) };
        let planes = plane_slices(
            data,
            (image.offsets[0] as usize, image.pitches[0] as usize),
            (image.offsets[1] as usize, image.pitches[1] as usize),
            width as usize,
            height as usize,
        );
        if let Some(planes) = planes {
            f(planes);
        }
        // SAFETY: mapped above.
        let status = unsafe { (self.va.vaUnmapBuffer)(self.dpy(), image.buf) };
        if planes.is_none() {
            return Err(Error::Output(
                "the decoded surface image is smaller than its picture".into(),
            ));
        }
        check(self.va, "vaUnmapBuffer", status)
    }

    fn destroy_image(&self, image: &VAImage) {
        // SAFETY: an image created on this display; the status is of no use here.
        let _ = unsafe { (self.va.vaDestroyImage)(self.dpy(), image.image_id) };
    }
}

/// The luma and chroma planes of an NV12 image, `None` when the data is too short for them.
pub(crate) fn plane_slices(
    data: &[u8],
    (offset_y, pitch_y): (usize, usize),
    (offset_uv, pitch_uv): (usize, usize),
    width: usize,
    height: usize,
) -> Option<Nv12Planes<'_>> {
    if pitch_y < width || pitch_uv < width {
        return None;
    }
    // The last row needs only `width` bytes, not a whole pitch.
    let y_len = pitch_y.checked_mul(height - 1)?.checked_add(width)?;
    let uv_rows = height.div_ceil(2);
    let uv_len = pitch_uv.checked_mul(uv_rows - 1)?.checked_add(width)?;
    Some(Nv12Planes {
        y: data.get(offset_y..offset_y.checked_add(y_len)?)?,
        uv: data.get(offset_uv..offset_uv.checked_add(uv_len)?)?,
        pitch_y,
        pitch_uv,
    })
}

impl DecVa for RealDec {
    fn supports(&mut self, profile: VAProfile) -> bool {
        vld_yuv420(&self.display, profile)
    }

    fn configure(
        &mut self,
        profile: VAProfile,
        width: u32,
        height: u32,
        n_surfaces: usize,
    ) -> Result<Vec<VASurfaceID>, Error> {
        self.release();
        let (max_w, max_h) = self.max_size(profile);
        if max_w.is_some_and(|m| width > m) || max_h.is_some_and(|m| height > m) {
            return Err(Error::Unsupported(format!(
                "{width}x{height} is larger than the driver's maximum"
            )));
        }
        let va = self.va;
        let mut cfg_attrs = [VAConfigAttrib {
            type_: VAConfigAttribRTFormat,
            value: VA_RT_FORMAT_YUV420,
        }];
        // SAFETY: valid display, attribute list and out pointer.
        let status = unsafe {
            (va.vaCreateConfig)(
                self.dpy(),
                profile,
                VAEntrypointVLD,
                cfg_attrs.as_mut_ptr(),
                cfg_attrs.len() as _,
                &mut self.config,
            )
        };
        if status != VA_STATUS_SUCCESS {
            self.config = VA_INVALID_ID;
            return check(va, "vaCreateConfig", status).map(|()| Vec::new());
        }
        let mut surface_attrs = [VASurfaceAttrib {
            type_: VASurfaceAttribPixelFormat,
            flags: VA_SURFACE_ATTRIB_SETTABLE,
            value: VAGenericValue {
                type_: VAGenericValueTypeInteger,
                value: VAGenericValueUnion {
                    i: VA_FOURCC_NV12 as i32,
                },
            },
        }];
        let mut surfaces = vec![VA_INVALID_SURFACE; n_surfaces];
        // SAFETY: `surfaces` has room for `n_surfaces` ids; the attribute list matches its count.
        let status = unsafe {
            (va.vaCreateSurfaces)(
                self.dpy(),
                VA_RT_FORMAT_YUV420,
                width,
                height,
                surfaces.as_mut_ptr(),
                n_surfaces as _,
                surface_attrs.as_mut_ptr(),
                1,
            )
        };
        if status != VA_STATUS_SUCCESS {
            self.release();
            return check(va, "vaCreateSurfaces", status).map(|()| Vec::new());
        }
        self.surfaces = surfaces.clone();
        // SAFETY: the config and surfaces were created above on this display.
        let status = unsafe {
            (va.vaCreateContext)(
                self.dpy(),
                self.config,
                width as _,
                height as _,
                VA_PROGRESSIVE,
                surfaces.as_mut_ptr(),
                n_surfaces as _,
                &mut self.context,
            )
        };
        if status != VA_STATUS_SUCCESS {
            self.context = VA_INVALID_ID;
            self.release();
            return check(va, "vaCreateContext", status).map(|()| Vec::new());
        }
        Ok(surfaces)
    }

    fn create_buffer(&mut self, ty: VABufferType, data: &[u8]) -> Result<VABufferID, Error> {
        let mut id = VA_INVALID_ID;
        // SAFETY: libva copies `data.len()` bytes out of `data` before returning.
        let status = unsafe {
            (self.va.vaCreateBuffer)(
                self.dpy(),
                self.context,
                ty,
                data.len() as _,
                1,
                data.as_ptr() as *mut c_void,
                &mut id,
            )
        };
        check(self.va, "vaCreateBuffer", status)?;
        Ok(id)
    }

    fn destroy_buffer(&mut self, id: VABufferID) {
        // SAFETY: an id from create_buffer; one libva already consumed answers an error we ignore.
        let _ = unsafe { (self.va.vaDestroyBuffer)(self.dpy(), id) };
    }

    fn begin_picture(&mut self, surface: VASurfaceID) -> Result<(), Error> {
        // SAFETY: valid context and render target.
        let status = unsafe { (self.va.vaBeginPicture)(self.dpy(), self.context, surface) };
        check(self.va, "vaBeginPicture", status)
    }

    fn render_picture(&mut self, buffers: &[VABufferID]) -> Result<(), Error> {
        // SAFETY: ids from create_buffer; libva reads `buffers.len()` ids.
        let status = unsafe {
            (self.va.vaRenderPicture)(
                self.dpy(),
                self.context,
                buffers.as_ptr() as *mut VABufferID,
                buffers.len() as _,
            )
        };
        check(self.va, "vaRenderPicture", status)
    }

    fn end_picture(&mut self) -> Result<(), Error> {
        // SAFETY: valid context with a begun picture.
        let status = unsafe { (self.va.vaEndPicture)(self.dpy(), self.context) };
        check(self.va, "vaEndPicture", status)
    }

    fn sync_surface(&mut self, surface: VASurfaceID) -> Result<(), Error> {
        // SAFETY: valid surface.
        let status = unsafe { (self.va.vaSyncSurface)(self.dpy(), surface) };
        check(self.va, "vaSyncSurface", status)
    }

    fn read_surface(
        &mut self,
        surface: VASurfaceID,
        width: u32,
        height: u32,
        f: &mut dyn FnMut(Nv12Planes<'_>),
    ) -> Result<(), Error> {
        let mut image = VAImage::default();
        // SAFETY: valid display and surface; `image` is the out value.
        let status = unsafe { (self.va.vaDeriveImage)(self.dpy(), surface, &mut image) };
        if status == VA_STATUS_SUCCESS {
            if image.format.fourcc == VA_FOURCC_NV12 {
                let r = self.with_image(&image, width, height, f);
                self.destroy_image(&image);
                return r;
            }
            self.destroy_image(&image);
        }
        // The driver cannot hand out the surface's memory: copy it into an image.
        let mut format = VAImageFormat {
            fourcc: VA_FOURCC_NV12,
            byte_order: VA_LSB_FIRST,
            bits_per_pixel: 12,
            ..Default::default()
        };
        let mut image = VAImage::default();
        // SAFETY: valid display, format and out value.
        let status = unsafe {
            (self.va.vaCreateImage)(self.dpy(), &mut format, width as _, height as _, &mut image)
        };
        check(self.va, "vaCreateImage", status)?;
        // SAFETY: the image and the surface belong to this display; the rectangle is the size
        // both were created with.
        let status = unsafe {
            (self.va.vaGetImage)(self.dpy(), surface, 0, 0, width, height, image.image_id)
        };
        let r = check(self.va, "vaGetImage", status)
            .and_then(|()| self.with_image(&image, width, height, f));
        self.destroy_image(&image);
        r
    }
}

impl Drop for RealDec {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planes_are_cut_at_the_offsets_with_the_pitches() {
        // 4x2 luma (pitch 8) at 0, chroma (pitch 8, one row) at 16.
        let data: Vec<u8> = (0..24).collect();
        let p = plane_slices(&data, (0, 8), (16, 8), 4, 2).unwrap();
        assert_eq!((p.pitch_y, p.pitch_uv), (8, 8));
        assert_eq!(p.y.len(), 12);
        assert_eq!(p.uv, &data[16..20]);
    }

    #[test]
    fn short_data_or_a_pitch_below_the_width_gives_none() {
        let data = vec![0u8; 19];
        assert!(plane_slices(&data, (0, 8), (16, 8), 4, 2).is_none());
        assert!(plane_slices(&data, (0, 2), (8, 8), 4, 2).is_none());
        assert!(plane_slices(&data, (usize::MAX, 8), (0, 8), 4, 2).is_none());
    }
}
