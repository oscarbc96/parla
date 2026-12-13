//! Reads the formats a camera node offers (its `EnumFormat` params) into
//! [`CameraCandidate`]s. Pure over the pod bytes, so it is unit-tested with
//! pods serialized in the test.

use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::pod::deserialize::PodDeserializer;
use pipewire::spa::pod::{ChoiceValue, Value};
use pipewire::spa::utils::{Choice, ChoiceEnum, Fraction, Id, Rectangle};

use super::super::camera_format::{CameraCandidate, camera_pixels};

/// The frame rate assumed when a format names none.
const UNBOUNDED_FPS: f64 = 1000.0;

/// What one `EnumFormat` pod offers: the raw video formats Parla reads, each
/// at every size the pod names (a size range gives its default and its
/// maximum) with the best frame rate the pod names. Anything else (another
/// media type, MJPG and other encoded subtypes, other pixel formats) offers
/// nothing.
pub fn parse_enum_format(bytes: &[u8]) -> Vec<CameraCandidate> {
    let Ok((_, Value::Object(object))) = PodDeserializer::deserialize_any_from(bytes) else {
        return Vec::new();
    };
    let get = |key: FormatProperties| {
        object
            .properties
            .iter()
            .find(|p| p.key == key.as_raw())
            .map(|p| &p.value)
    };
    if !is_id(get(FormatProperties::MediaType), MediaType::Video.as_raw())
        || !is_id(
            get(FormatProperties::MediaSubtype),
            MediaSubtype::Raw.as_raw(),
        )
    {
        return Vec::new();
    }
    let formats: Vec<_> = ids(get(FormatProperties::VideoFormat))
        .into_iter()
        .filter_map(camera_pixels)
        .collect();
    let sizes = rectangles(get(FormatProperties::VideoSize));
    let max_fps = get(FormatProperties::VideoFramerate)
        .and_then(max_framerate)
        .unwrap_or(UNBOUNDED_FPS);
    let mut out = Vec::new();
    for &pixels in &formats {
        for size in &sizes {
            if size.width == 0 || size.height == 0 {
                continue;
            }
            out.push(CameraCandidate {
                pixels,
                width: size.width,
                height: size.height,
                max_fps,
            });
        }
    }
    out
}

fn is_id(value: Option<&Value>, id: u32) -> bool {
    matches!(value, Some(Value::Id(Id(found))) if *found == id)
}

/// Pushes `item` unless it is already there.
fn push_new<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// The default and every alternative of a choice, or the value itself.
fn enum_values<T: pipewire::spa::pod::CanonicalFixedSizedPod + PartialEq + Copy>(
    choice: &Choice<T>,
) -> Vec<T> {
    let mut out = Vec::new();
    match &choice.1 {
        ChoiceEnum::None(v) => push_new(&mut out, *v),
        ChoiceEnum::Enum {
            default,
            alternatives,
        } => {
            push_new(&mut out, *default);
            for v in alternatives {
                push_new(&mut out, *v);
            }
        }
        // A range or step: its default and its top, the two that matter.
        ChoiceEnum::Range { default, max, .. } | ChoiceEnum::Step { default, max, .. } => {
            push_new(&mut out, *default);
            push_new(&mut out, *max);
        }
        ChoiceEnum::Flags { default, flags } => {
            push_new(&mut out, *default);
            for v in flags {
                push_new(&mut out, *v);
            }
        }
    }
    out
}

fn ids(value: Option<&Value>) -> Vec<u32> {
    match value {
        Some(Value::Id(Id(id))) => vec![*id],
        Some(Value::Choice(ChoiceValue::Id(choice))) => {
            enum_values(choice).into_iter().map(|Id(id)| id).collect()
        }
        _ => Vec::new(),
    }
}

fn rectangles(value: Option<&Value>) -> Vec<Rectangle> {
    match value {
        Some(Value::Rectangle(r)) => vec![*r],
        Some(Value::Choice(ChoiceValue::Rectangle(choice))) => enum_values(choice),
        _ => Vec::new(),
    }
}

fn fps_of(f: Fraction) -> Option<f64> {
    (f.denom != 0).then(|| f64::from(f.num) / f64::from(f.denom))
}

/// The highest frame rate the value names.
fn max_framerate(value: &Value) -> Option<f64> {
    let rates: Vec<Fraction> = match value {
        Value::Fraction(f) => vec![*f],
        Value::Choice(ChoiceValue::Fraction(choice)) => match &choice.1 {
            ChoiceEnum::Range { default, max, .. } | ChoiceEnum::Step { default, max, .. } => {
                vec![*default, *max]
            }
            _ => enum_values(choice),
        },
        _ => return None,
    };
    rates.into_iter().filter_map(fps_of).reduce(f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewire::spa;
    use pipewire::spa::param::ParamType;
    use pipewire::spa::param::video::VideoFormat;
    use pipewire::spa::pod::Object;
    use pipewire::spa::pod::serialize::PodSerializer;
    use pipewire::spa::utils::SpaTypes;
    use std::io::Cursor;

    use super::super::super::camera_format::CameraPixels;

    fn bytes(object: Object) -> Vec<u8> {
        PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
            .unwrap()
            .0
            .into_inner()
    }

    fn rect(width: u32, height: u32) -> Rectangle {
        Rectangle { width, height }
    }

    fn fraction(num: u32) -> Fraction {
        Fraction { num, denom: 1 }
    }

    #[test]
    fn the_spa_format_ids_match_the_portable_table() {
        use super::super::super::camera_format::camera_pixels;
        assert_eq!(
            camera_pixels(VideoFormat::I420.as_raw()),
            Some(CameraPixels::I420)
        );
        assert_eq!(
            camera_pixels(VideoFormat::NV12.as_raw()),
            Some(CameraPixels::Nv12)
        );
        assert_eq!(
            camera_pixels(VideoFormat::YUY2.as_raw()),
            Some(CameraPixels::Yuy2)
        );
        assert_eq!(camera_pixels(VideoFormat::YV12.as_raw()), None);
    }

    #[test]
    fn a_fixed_format_is_one_candidate() {
        let pod = bytes(spa::pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            spa::pod::property!(FormatProperties::VideoFormat, Id, VideoFormat::YUY2),
            spa::pod::property!(FormatProperties::VideoSize, Rectangle, rect(640, 480)),
            spa::pod::property!(FormatProperties::VideoFramerate, Fraction, fraction(30)),
        ));
        assert_eq!(
            parse_enum_format(&pod),
            vec![CameraCandidate {
                pixels: CameraPixels::Yuy2,
                width: 640,
                height: 480,
                max_fps: 30.0
            }]
        );
    }

    #[test]
    fn format_and_size_enums_multiply_and_the_best_rate_is_kept() {
        let pod = bytes(spa::pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            spa::pod::property!(
                FormatProperties::VideoFormat,
                Choice,
                Enum,
                Id,
                VideoFormat::NV12,
                VideoFormat::NV12,
                VideoFormat::YV12,
                VideoFormat::I420
            ),
            spa::pod::property!(
                FormatProperties::VideoSize,
                Choice,
                Enum,
                Rectangle,
                rect(1280, 720),
                rect(1280, 720),
                rect(640, 360)
            ),
            spa::pod::property!(
                FormatProperties::VideoFramerate,
                Choice,
                Enum,
                Fraction,
                fraction(15),
                fraction(15),
                fraction(30),
                fraction(10)
            ),
        ));
        let out = parse_enum_format(&pod);
        // NV12 and I420 (YV12 is skipped) at two sizes each.
        assert_eq!(out.len(), 4, "{out:?}");
        assert!(out.iter().all(|c| c.max_fps == 30.0));
        assert!(
            out.iter()
                .any(|c| c.pixels == CameraPixels::I420 && (c.width, c.height) == (640, 360))
        );
        assert!(out.iter().all(|c| c.pixels != CameraPixels::Yuy2));
    }

    #[test]
    fn a_size_range_gives_its_default_and_its_maximum() {
        let pod = bytes(spa::pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            spa::pod::property!(FormatProperties::VideoFormat, Id, VideoFormat::I420),
            spa::pod::property!(
                FormatProperties::VideoSize,
                Choice,
                Range,
                Rectangle,
                rect(640, 480),
                rect(160, 120),
                rect(1920, 1080)
            ),
            spa::pod::property!(
                FormatProperties::VideoFramerate,
                Choice,
                Range,
                Fraction,
                fraction(30),
                fraction(1),
                fraction(60)
            ),
        ));
        let out = parse_enum_format(&pod);
        let sizes: Vec<_> = out.iter().map(|c| (c.width, c.height)).collect();
        assert_eq!(sizes, vec![(640, 480), (1920, 1080)]);
        assert!(out.iter().all(|c| c.max_fps == 60.0));
    }

    #[test]
    fn encoded_subtypes_and_other_media_offer_nothing() {
        let mjpg = bytes(spa::pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
            spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Mjpg),
            spa::pod::property!(FormatProperties::VideoSize, Rectangle, rect(1280, 720)),
            spa::pod::property!(FormatProperties::VideoFramerate, Fraction, fraction(30)),
        ));
        assert!(parse_enum_format(&mjpg).is_empty());
        let audio = bytes(spa::pod::object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Audio),
            spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        ));
        assert!(parse_enum_format(&audio).is_empty());
        assert!(parse_enum_format(&[1, 2, 3]).is_empty());
    }
}
