//! Does the GPU driver offer H.264 encode and decode through VA-API?

use std::path::Path;

use crate::Probe;
use crate::ffi::*;
use crate::loader::{Display, Libva};

/// What one entrypoint reports for the render target and rate control attributes
/// (`VA_ATTRIB_NOT_SUPPORTED` when the driver does not know them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EntrypointAttribs {
    pub rt_format: u32,
    pub rate_control: u32,
}

/// Pure decision: `(encode, decode)` from the entrypoints a profile lists.
pub(crate) fn capabilities(
    entrypoints: &[VAEntrypoint],
    attribs: impl Fn(VAEntrypoint) -> Option<EntrypointAttribs>,
) -> (bool, bool) {
    let yuv420 = |a: EntrypointAttribs| {
        a.rt_format != VA_ATTRIB_NOT_SUPPORTED && a.rt_format & VA_RT_FORMAT_YUV420 != 0
    };
    let cbr = |a: EntrypointAttribs| {
        a.rate_control != VA_ATTRIB_NOT_SUPPORTED && a.rate_control & VA_RC_CBR != 0
    };
    let encode = [VAEntrypointEncSlice, VAEntrypointEncSliceLP]
        .into_iter()
        .filter(|ep| entrypoints.contains(ep))
        .filter_map(&attribs)
        .any(|a| yuv420(a) && cbr(a));
    let decode =
        entrypoints.contains(&VAEntrypointVLD) && attribs(VAEntrypointVLD).is_some_and(yuv420);
    (encode, decode)
}

pub(crate) fn query_attribs(
    d: &Display<'_>,
    entrypoint: VAEntrypoint,
) -> Option<EntrypointAttribs> {
    let mut attrs = [
        VAConfigAttrib {
            type_: VAConfigAttribRTFormat,
            value: 0,
        },
        VAConfigAttrib {
            type_: VAConfigAttribRateControl,
            value: 0,
        },
    ];
    // SAFETY: valid display; `attrs` has the length passed.
    let status = unsafe {
        (d.va.vaGetConfigAttributes)(
            d.dpy,
            VAProfileH264ConstrainedBaseline,
            entrypoint,
            attrs.as_mut_ptr(),
            attrs.len() as _,
        )
    };
    (status == VA_STATUS_SUCCESS).then_some(EntrypointAttribs {
        rt_format: attrs[0].value,
        rate_control: attrs[1].value,
    })
}

pub(crate) fn entrypoints(d: &Display<'_>) -> Vec<VAEntrypoint> {
    // SAFETY: valid display.
    let max = unsafe { (d.va.vaMaxNumEntrypoints)(d.dpy) };
    if max <= 0 {
        return Vec::new();
    }
    let mut list = vec![0 as VAEntrypoint; max as usize];
    let mut n = 0;
    // SAFETY: `list` holds `max` entries, the most the driver may write.
    let status = unsafe {
        (d.va.vaQueryConfigEntrypoints)(
            d.dpy,
            VAProfileH264ConstrainedBaseline,
            list.as_mut_ptr(),
            &mut n,
        )
    };
    if status != VA_STATUS_SUCCESS {
        return Vec::new();
    }
    list.truncate(n.max(0) as usize);
    list
}

/// A `VLD` entrypoint with a YUV 4:2:0 render target for `profile`.
pub(crate) fn vld_yuv420(d: &Display<'_>, profile: VAProfile) -> bool {
    let mut attrs = [VAConfigAttrib {
        type_: VAConfigAttribRTFormat,
        value: 0,
    }];
    // SAFETY: valid display; `attrs` has the length passed.
    let status = unsafe {
        (d.va.vaGetConfigAttributes)(
            d.dpy,
            profile,
            VAEntrypointVLD,
            attrs.as_mut_ptr(),
            attrs.len() as _,
        )
    };
    status == VA_STATUS_SUCCESS
        && attrs[0].value != VA_ATTRIB_NOT_SUPPORTED
        && attrs[0].value & VA_RT_FORMAT_YUV420 != 0
}

/// The decoder works when any of the profiles it can use decodes.
pub(crate) fn any_decode_profile(
    profiles: &[VAProfile],
    decodes: impl Fn(VAProfile) -> bool,
) -> bool {
    profiles.iter().any(|&p| decodes(p))
}

/// Probe the render nodes in `dri_dir` (`/dev/dri` in production).
pub fn probe_in(dri_dir: &Path) -> Probe {
    let Ok(va) = Libva::load() else {
        return Probe::default();
    };
    let Some(display) = va.open_display(dri_dir) else {
        return Probe::default();
    };
    let eps = entrypoints(&display);
    let (encode, _) = capabilities(&eps, |ep| query_attribs(&display, ep));
    let decode = any_decode_profile(&crate::real_dec::PROFILES, |p| vld_yuv420(&display, p));
    Probe {
        encode,
        decode,
        driver: display.vendor_string(),
        device: Some(display.device.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: EntrypointAttribs = EntrypointAttribs {
        rt_format: VA_RT_FORMAT_YUV420,
        rate_control: VA_RC_CBR | VA_RC_VBR,
    };

    #[test]
    fn decode_needs_one_of_the_decoder_profiles() {
        let main_only = |p| p == VAProfileH264Main;
        assert!(any_decode_profile(&crate::real_dec::PROFILES, main_only));
        assert!(!any_decode_profile(&crate::real_dec::PROFILES, |_| false));
        // A profile the decoder never asks for does not count.
        assert!(!any_decode_profile(&crate::real_dec::PROFILES, |p| p == 1));
    }

    #[test]
    fn encode_needs_cbr_and_yuv420() {
        let eps = [VAEntrypointEncSliceLP];
        assert_eq!(capabilities(&eps, |_| Some(OK)), (true, false));
        let vbr_only = EntrypointAttribs {
            rate_control: VA_RC_VBR,
            ..OK
        };
        assert_eq!(capabilities(&eps, |_| Some(vbr_only)), (false, false));
        let no_rt = EntrypointAttribs {
            rt_format: VA_ATTRIB_NOT_SUPPORTED,
            ..OK
        };
        assert_eq!(capabilities(&eps, |_| Some(no_rt)), (false, false));
    }

    #[test]
    fn either_encode_entrypoint_counts() {
        assert_eq!(
            capabilities(&[VAEntrypointEncSlice], |_| Some(OK)),
            (true, false)
        );
        // EncSlice unusable (no CBR) but EncSliceLP fine.
        let eps = [VAEntrypointEncSlice, VAEntrypointEncSliceLP];
        let r = capabilities(&eps, |ep| {
            Some(if ep == VAEntrypointEncSlice {
                EntrypointAttribs {
                    rate_control: VA_RC_CQP,
                    ..OK
                }
            } else {
                OK
            })
        });
        assert_eq!(r, (true, false));
    }

    #[test]
    fn decode_is_independent_of_encode() {
        let dec = EntrypointAttribs {
            rt_format: VA_RT_FORMAT_YUV420,
            rate_control: VA_ATTRIB_NOT_SUPPORTED,
        };
        assert_eq!(
            capabilities(&[VAEntrypointVLD], |_| Some(dec)),
            (false, true)
        );
        assert_eq!(capabilities(&[], |_| Some(OK)), (false, false));
        assert_eq!(capabilities(&[VAEntrypointVLD], |_| None), (false, false));
    }
}
