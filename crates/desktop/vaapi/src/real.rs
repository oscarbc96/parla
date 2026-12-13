//! The real libva behind [`Va`]: display, config, context, surfaces, buffers and images.

use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;

use crate::engine::{EncoderConfig, I420, Setup, Va};
use crate::error::Error;
use crate::ffi::*;
use crate::headers::Geometry;
use crate::loader::{Display, Libva};
use crate::nv12::{Nv12Layout, copy_i420_to_nv12};
use crate::probe::{EntrypointAttribs, entrypoints, query_attribs};

/// The process-wide libva: opened once, never closed, shared by every encoder.
pub(crate) fn libva() -> Result<&'static Libva, Error> {
    static LIBVA: OnceLock<Result<Libva, String>> = OnceLock::new();
    LIBVA
        .get_or_init(|| Libva::load().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| Error::Unavailable(e.clone()))
}

pub(crate) fn check(va: &Libva, call: &'static str, status: VAStatus) -> Result<(), Error> {
    if status == VA_STATUS_SUCCESS {
        Ok(())
    } else {
        Err(Error::Va {
            call,
            status,
            message: va.error_str(status),
        })
    }
}

/// `EncSlice` first, then `EncSliceLP`, the first one that does 4:2:0 and CBR.
pub(crate) fn choose_entrypoint(
    entrypoints: &[VAEntrypoint],
    attribs: impl Fn(VAEntrypoint) -> Option<EntrypointAttribs>,
) -> Option<VAEntrypoint> {
    [VAEntrypointEncSlice, VAEntrypointEncSliceLP]
        .into_iter()
        .filter(|ep| entrypoints.contains(ep))
        .find(|&ep| {
            attribs(ep).is_some_and(|a| {
                a.rt_format != VA_ATTRIB_NOT_SUPPORTED
                    && a.rt_format & VA_RT_FORMAT_YUV420 != 0
                    && a.rate_control != VA_ATTRIB_NOT_SUPPORTED
                    && a.rate_control & VA_RC_CBR != 0
            })
        })
}

pub struct RealVa {
    va: &'static Libva,
    config: VAConfigID,
    context: VAContextID,
    surfaces: [VASurfaceID; 3],
    coded_width: u32,
    coded_height: u32,
    // Last: `Drop for RealVa` frees the context and surfaces, then this terminates the display.
    display: Display<'static>,
}

// SAFETY: libva serialises calls on one display internally, and an encoder is driven by one thread
// at a time (`&mut self` everywhere). The raw display pointer is the only non-Send part.
unsafe impl Send for RealVa {}

impl RealVa {
    pub fn open(cfg: &EncoderConfig) -> Result<(Self, Setup), Error> {
        let geom = Geometry::new(cfg.width, cfg.height)?;
        let va = libva()?;
        let display = va
            .open_display(Path::new("/dev/dri"))
            .ok_or_else(|| Error::Unavailable("no VA-API display on /dev/dri".into()))?;
        let eps = entrypoints(&display);
        let entrypoint =
            choose_entrypoint(&eps, |ep| query_attribs(&display, ep)).ok_or_else(|| {
                Error::Unsupported("no H.264 encode entrypoint with 4:2:0 and CBR".into())
            })?;
        let mut attrs = [
            VAConfigAttrib {
                type_: VAConfigAttribEncPackedHeaders,
                value: 0,
            },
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
            (va.vaGetConfigAttributes)(
                display.dpy,
                VAProfileH264ConstrainedBaseline,
                entrypoint,
                attrs.as_mut_ptr(),
                attrs.len() as _,
            )
        };
        check(va, "vaGetConfigAttributes", status)?;
        let known = |v: u32| (v != VA_ATTRIB_NOT_SUPPORTED && v != 0).then_some(v);
        if known(attrs[1].value).is_some_and(|m| geom.coded_width() > m)
            || known(attrs[2].value).is_some_and(|m| geom.coded_height() > m)
        {
            return Err(Error::Unsupported(format!(
                "{}x{} is larger than the driver's maximum",
                geom.coded_width(),
                geom.coded_height()
            )));
        }
        let packed = if attrs[0].value == VA_ATTRIB_NOT_SUPPORTED {
            0
        } else {
            attrs[0].value
                & (VA_ENC_PACKED_HEADER_SEQUENCE
                    | VA_ENC_PACKED_HEADER_PICTURE
                    | VA_ENC_PACKED_HEADER_SLICE)
        };

        let mut this = Self {
            va,
            config: VA_INVALID_ID,
            context: VA_INVALID_ID,
            surfaces: [VA_INVALID_SURFACE; 3],
            coded_width: geom.coded_width(),
            coded_height: geom.coded_height(),
            display,
        };
        // From here a failure drops `this`, which frees what exists.
        let mut cfg_attrs = vec![
            VAConfigAttrib {
                type_: VAConfigAttribRTFormat,
                value: VA_RT_FORMAT_YUV420,
            },
            VAConfigAttrib {
                type_: VAConfigAttribRateControl,
                value: VA_RC_CBR,
            },
        ];
        if packed != 0 {
            cfg_attrs.push(VAConfigAttrib {
                type_: VAConfigAttribEncPackedHeaders,
                value: packed,
            });
        }
        // SAFETY: valid display, attribute list and out pointer.
        let status = unsafe {
            (va.vaCreateConfig)(
                this.display.dpy,
                VAProfileH264ConstrainedBaseline,
                entrypoint,
                cfg_attrs.as_mut_ptr(),
                cfg_attrs.len() as _,
                &mut this.config,
            )
        };
        check(va, "vaCreateConfig", status)?;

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
        // SAFETY: `surfaces` has room for the three ids; the attribute list matches its count.
        let status = unsafe {
            (va.vaCreateSurfaces)(
                this.display.dpy,
                VA_RT_FORMAT_YUV420,
                this.coded_width,
                this.coded_height,
                this.surfaces.as_mut_ptr(),
                3,
                surface_attrs.as_mut_ptr(),
                1,
            )
        };
        if let Err(e) = check(va, "vaCreateSurfaces", status) {
            this.surfaces = [VA_INVALID_SURFACE; 3];
            return Err(e);
        }
        // SAFETY: the config and surfaces were created above on this display.
        let status = unsafe {
            (va.vaCreateContext)(
                this.display.dpy,
                this.config,
                this.coded_width as _,
                this.coded_height as _,
                VA_PROGRESSIVE,
                this.surfaces.as_mut_ptr(),
                3,
                &mut this.context,
            )
        };
        check(va, "vaCreateContext", status)?;
        let setup = Setup {
            surfaces: this.surfaces,
            packed_headers: packed,
        };
        Ok((this, setup))
    }

    fn dpy(&self) -> VADisplay {
        self.display.dpy
    }

    /// Fill the mapped image of `image` from the frame.
    fn write_image(&self, image: &VAImage, frame: &I420<'_>) -> Result<(), Error> {
        if image.format.fourcc != VA_FOURCC_NV12 || image.num_planes < 2 {
            return Err(Error::Unsupported("the surface image is not NV12".into()));
        }
        let mut ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: `image.buf` is the image's buffer on this display.
        let status = unsafe { (self.va.vaMapBuffer)(self.dpy(), image.buf, &mut ptr) };
        check(self.va, "vaMapBuffer", status)?;
        // SAFETY: the mapping is `data_size` bytes and stays valid until vaUnmapBuffer below.
        let data =
            unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), image.data_size as usize) };
        let layout = Nv12Layout {
            pitch_y: image.pitches[0] as usize,
            pitch_uv: image.pitches[1] as usize,
            offset_y: image.offsets[0] as usize,
            offset_uv: image.offsets[1] as usize,
        };
        let copied = copy_i420_to_nv12(
            data,
            &layout,
            frame,
            self.coded_width as usize,
            self.coded_height as usize,
        );
        // SAFETY: mapped above.
        let status = unsafe { (self.va.vaUnmapBuffer)(self.dpy(), image.buf) };
        copied?;
        check(self.va, "vaUnmapBuffer", status)
    }

    fn destroy_image(&self, image: &VAImage) {
        // SAFETY: an image created on this display; the status is of no use here.
        let _ = unsafe { (self.va.vaDestroyImage)(self.dpy(), image.image_id) };
    }
}

impl Va for RealVa {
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

    fn create_coded_buffer(&mut self, size: usize) -> Result<VABufferID, Error> {
        let mut id = VA_INVALID_ID;
        // SAFETY: a null data pointer asks libva for an uninitialised buffer of `size` bytes.
        let status = unsafe {
            (self.va.vaCreateBuffer)(
                self.dpy(),
                self.context,
                VAEncCodedBufferType,
                size as _,
                1,
                std::ptr::null_mut(),
                &mut id,
            )
        };
        check(self.va, "vaCreateBuffer", status)?;
        Ok(id)
    }

    fn destroy_buffer(&mut self, id: VABufferID) {
        // SAFETY: an id from create_buffer; a buffer libva already consumed answers an error we ignore.
        let _ = unsafe { (self.va.vaDestroyBuffer)(self.dpy(), id) };
    }

    fn upload(&mut self, surface: VASurfaceID, frame: &I420<'_>) -> Result<(), Error> {
        let mut image = VAImage::default();
        // SAFETY: valid display and surface; `image` is the out value.
        let status = unsafe { (self.va.vaDeriveImage)(self.dpy(), surface, &mut image) };
        if status == VA_STATUS_SUCCESS {
            if image.format.fourcc == VA_FOURCC_NV12 {
                let r = self.write_image(&image, frame);
                self.destroy_image(&image);
                return r;
            }
            self.destroy_image(&image);
        }
        // The driver cannot hand out the surface's memory: write an image and put it.
        let mut format = VAImageFormat {
            fourcc: VA_FOURCC_NV12,
            byte_order: VA_LSB_FIRST,
            bits_per_pixel: 12,
            ..Default::default()
        };
        let mut image = VAImage::default();
        // SAFETY: valid display, format and out value.
        let status = unsafe {
            (self.va.vaCreateImage)(
                self.dpy(),
                &mut format,
                self.coded_width as _,
                self.coded_height as _,
                &mut image,
            )
        };
        check(self.va, "vaCreateImage", status)?;
        let r = self.write_image(&image, frame).and_then(|()| {
            // SAFETY: the image and the surface belong to this display and have the same size.
            let status = unsafe {
                (self.va.vaPutImage)(
                    self.dpy(),
                    surface,
                    image.image_id,
                    0,
                    0,
                    self.coded_width,
                    self.coded_height,
                    0,
                    0,
                    self.coded_width,
                    self.coded_height,
                )
            };
            check(self.va, "vaPutImage", status)
        });
        self.destroy_image(&image);
        r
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

    fn map_buffer(&mut self, id: VABufferID) -> Result<*mut c_void, Error> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: a coded buffer id; the out pointer is valid.
        let status = unsafe { (self.va.vaMapBuffer)(self.dpy(), id, &mut ptr) };
        check(self.va, "vaMapBuffer", status)?;
        Ok(ptr)
    }

    fn unmap_buffer(&mut self, id: VABufferID) -> Result<(), Error> {
        // SAFETY: mapped by map_buffer.
        let status = unsafe { (self.va.vaUnmapBuffer)(self.dpy(), id) };
        check(self.va, "vaUnmapBuffer", status)
    }
}

impl Drop for RealVa {
    fn drop(&mut self) {
        // SAFETY: each id was created on this display and is destroyed once; the display is
        // terminated afterwards by its own Drop.
        unsafe {
            if self.context != VA_INVALID_ID {
                (self.va.vaDestroyContext)(self.dpy(), self.context);
            }
            if self.surfaces[0] != VA_INVALID_SURFACE {
                (self.va.vaDestroySurfaces)(self.dpy(), self.surfaces.as_mut_ptr(), 3);
            }
            if self.config != VA_INVALID_ID {
                (self.va.vaDestroyConfig)(self.dpy(), self.config);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: EntrypointAttribs = EntrypointAttribs {
        rt_format: VA_RT_FORMAT_YUV420,
        rate_control: VA_RC_CBR,
    };

    #[test]
    fn prefers_enc_slice_then_the_low_power_one() {
        let both = [VAEntrypointEncSliceLP, VAEntrypointEncSlice];
        assert_eq!(
            choose_entrypoint(&both, |_| Some(OK)),
            Some(VAEntrypointEncSlice)
        );
        assert_eq!(
            choose_entrypoint(&[VAEntrypointEncSliceLP], |_| Some(OK)),
            Some(VAEntrypointEncSliceLP)
        );
        // EncSlice without CBR falls through to the low power one.
        let r = choose_entrypoint(&both, |ep| {
            Some(if ep == VAEntrypointEncSlice {
                EntrypointAttribs {
                    rate_control: VA_RC_VBR,
                    ..OK
                }
            } else {
                OK
            })
        });
        assert_eq!(r, Some(VAEntrypointEncSliceLP));
        assert_eq!(choose_entrypoint(&[VAEntrypointVLD], |_| Some(OK)), None);
        assert_eq!(choose_entrypoint(&both, |_| None), None);
    }
}
