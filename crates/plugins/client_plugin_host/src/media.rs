//! Media providers for the GIF picker: the neutral item and page types, the
//! rating setting, and the guest calls through the `media-provider` export.
//!
//! Everything that comes back is validated here before the picker sees it.
//! An invalid item is dropped, never a whole page; the only failures are the
//! deadline, a crash and the guest's own error. Every string a guest returns
//! has a length limit: an item over one is dropped (its title and attribution
//! are cut), a `next` cursor over 1 KiB ends the paging and error text is cut
//! to 256 bytes.

use std::time::Duration;

use wasmtime::component::Val;

use crate::api::http::MAX_URL_BYTES;
use crate::caps::{Grant, granted_https};
use crate::engine::{CallError, PluginEngine, PluginInstance};
use crate::limits::truncate;

/// Deadline of one `media-provider` call.
pub const MEDIA_DEADLINE: Duration = Duration::from_secs(5);

/// Longest `query`, in bytes; longer is cut on a char boundary.
pub const MAX_QUERY_BYTES: usize = 256;
/// `limit` is clamped to this range.
pub const LIMIT_RANGE: std::ops::RangeInclusive<u32> = 1..=50;
/// Most items one page keeps.
pub const MAX_ITEMS: usize = 50;

const MAX_ID_BYTES: usize = 256;
const MAX_TITLE_BYTES: usize = 256;
const MAX_ATTRIBUTION_BYTES: usize = 128;
/// Longest `mime-type`; an item with a longer one is dropped.
const MAX_MIME_BYTES: usize = 128;
/// Longest `next` cursor; a longer one ends the paging.
const MAX_CURSOR_BYTES: usize = 1024;
/// Longest guest error text; longer is cut on a char boundary.
const MAX_ERROR_BYTES: usize = 256;
const INTERFACE: &str = "parla:client-plugin/media-provider@0.2.0";

/// A picker item: what it shows, where the bytes come from and how it is
/// rated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaItem {
    pub id: String,
    pub preview_url: String,
    pub full_url: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub title: String,
    pub rating: ContentRating,
    pub attribution: Option<String>,
}

/// One page of results; `next` is the guest's cursor for the following one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaPage {
    pub items: Vec<MediaItem>,
    pub next: Option<String>,
}

/// The user's content limit, in the picker's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContentRating {
    G,
    Pg,
    #[default]
    Pg13,
    R,
    /// The source gave no rating; kept whatever the limit is.
    Unrated,
}

impl ContentRating {
    /// The `content_rating` setting's spelling; anything unknown is `pg-13`.
    pub fn from_setting(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "g" => Self::G,
            "pg" => Self::Pg,
            "pg-13" | "pg13" => Self::Pg13,
            "r" => Self::R,
            _ => Self::Pg13,
        }
    }

    /// The WIT enum case.
    fn wit(self) -> &'static str {
        match self {
            Self::G => "g",
            Self::Pg => "pg",
            Self::Pg13 => "pg13",
            Self::R => "r",
            Self::Unrated => "unrated",
        }
    }

    fn from_wit(name: &str) -> Option<Self> {
        Some(match name {
            "g" => Self::G,
            "pg" => Self::Pg,
            "pg13" => Self::Pg13,
            "r" => Self::R,
            "unrated" => Self::Unrated,
            _ => return None,
        })
    }

    /// Position in the scale; [`Unrated`](Self::Unrated) ranks with `g` and
    /// is never filtered out.
    fn rank(self) -> u8 {
        match self {
            Self::G | Self::Unrated => 0,
            Self::Pg => 1,
            Self::Pg13 => 2,
            Self::R => 3,
        }
    }
}

/// Why a media call failed. [`Invalid`](Self::Invalid) stays apart because
/// the picker shows "needs set-up" for `invalid("api key")`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("denied: {0}")]
    Denied(String),
    #[error("offline")]
    Offline,
    #[error("limit: {0}")]
    Limit(String),
    #[error("failed: {0}")]
    Failed(String),
    #[error("the provider ran past its deadline")]
    Deadline,
    #[error("the provider crashed")]
    Crashed,
}

impl From<CallError> for MediaError {
    fn from(e: CallError) -> Self {
        match e {
            CallError::Deadline => Self::Deadline,
            _ => Self::Crashed,
        }
    }
}

/// `media-search` for `provider_id`, with `query` cut to 256 bytes and
/// `limit` clamped to 1..=50.
pub async fn search(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    provider_id: &str,
    query: &str,
    cursor: Option<&str>,
    limit: u32,
    max_rating: ContentRating,
) -> Result<MediaPage, MediaError> {
    let params = vec![
        Val::String(provider_id.to_owned()),
        Val::String(truncate(query, MAX_QUERY_BYTES).to_owned()),
        cursor_val(cursor),
        Val::U32(clamp_limit(limit)),
        Val::Enum(max_rating.wit().to_owned()),
    ];
    let grant = instance.grant().clone();
    let page = call(engine, instance, "media-search", params).await?;
    page_from_val(&page, &grant, max_rating)
}

/// `media-trending`, the same validation and limits as [`search`].
pub async fn trending(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    provider_id: &str,
    cursor: Option<&str>,
    limit: u32,
    max_rating: ContentRating,
) -> Result<MediaPage, MediaError> {
    let params = vec![
        Val::String(provider_id.to_owned()),
        cursor_val(cursor),
        Val::U32(clamp_limit(limit)),
        Val::Enum(max_rating.wit().to_owned()),
    ];
    let grant = instance.grant().clone();
    let page = call(engine, instance, "media-trending", params).await?;
    page_from_val(&page, &grant, max_rating)
}

/// `media-resolve`: the one item for `item_id`, validated the same way.
pub async fn resolve(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    provider_id: &str,
    item_id: &str,
) -> Result<MediaItem, MediaError> {
    let params = vec![
        Val::String(provider_id.to_owned()),
        Val::String(item_id.to_owned()),
    ];
    let grant = instance.grant().clone();
    let item = call(engine, instance, "media-resolve", params).await?;
    item_from_val(&item, &grant, None)
        .ok_or_else(|| MediaError::Failed("the provider returned an invalid item".to_owned()))
}

async fn call(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    name: &str,
    params: Vec<Val>,
) -> Result<Val, MediaError> {
    let func = instance.export_func(INTERFACE, name).ok_or_else(|| {
        MediaError::Failed("the plugin does not export media-provider".to_owned())
    })?;
    let mut results = [Val::Result(Err(None))];
    engine
        .call(instance, func, &params, &mut results, MEDIA_DEADLINE)
        .await?;
    match results {
        [Val::Result(Ok(Some(v)))] => Ok(*v),
        [Val::Result(Err(e))] => Err(error_from_val(e.as_deref())),
        [other] => Err(MediaError::Failed(format!(
            "unexpected media-provider result {other:?}"
        ))),
    }
}

fn error_from_val(error: Option<&Val>) -> MediaError {
    let Some(Val::Variant(name, payload)) = error else {
        return MediaError::Failed("the provider returned an error".to_owned());
    };
    // Guest text: cut before it is copied.
    let text = truncate(
        payload.as_deref().and_then(as_str).unwrap_or_default(),
        MAX_ERROR_BYTES,
    )
    .to_owned();
    match name.as_str() {
        "invalid" => MediaError::Invalid(text),
        "denied" => MediaError::Denied(text),
        "offline" => MediaError::Offline,
        "limit" => MediaError::Limit(text),
        "failed" => MediaError::Failed(text),
        "unsupported" => MediaError::Failed("unsupported".to_owned()),
        "not-found" => MediaError::Failed("not found".to_owned()),
        "cancelled" => MediaError::Failed("cancelled".to_owned()),
        other => MediaError::Failed(truncate(other, MAX_ERROR_BYTES).to_owned()),
    }
}

fn page_from_val(
    value: &Val,
    grant: &Grant,
    max_rating: ContentRating,
) -> Result<MediaPage, MediaError> {
    let Val::Record(fields) = value else {
        return Err(MediaError::Failed(
            "the provider returned no page".to_owned(),
        ));
    };
    let items = match field(fields, "items") {
        Some(Val::List(items)) => items,
        _ => return Err(MediaError::Failed("the page has no items".to_owned())),
    };
    let items = items
        .iter()
        .filter_map(|item| item_from_val(item, grant, Some(max_rating)))
        .take(MAX_ITEMS)
        .collect();
    let next = match field(fields, "next") {
        Some(Val::Option(Some(cursor))) => as_str(cursor)
            .filter(|c| c.len() <= MAX_CURSOR_BYTES)
            .map(str::to_owned),
        _ => None,
    };
    Ok(MediaPage { items, next })
}

/// One item, `None` when any rule fails (the item is then dropped).
fn item_from_val(
    value: &Val,
    grant: &Grant,
    max_rating: Option<ContentRating>,
) -> Option<MediaItem> {
    let Val::Record(fields) = value else {
        return None;
    };
    let id = as_str(field(fields, "id")?)?.to_owned();
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return None;
    }
    // Lengths are checked on the guest's strings, before anything is copied
    // or parsed.
    let preview_url = as_str(field(fields, "preview-url")?)?;
    let full_url = as_str(field(fields, "full-url")?)?;
    if preview_url.len() > MAX_URL_BYTES || full_url.len() > MAX_URL_BYTES {
        return None;
    }
    // Both URLs: https on a granted host, no port, user info or IP.
    if !granted_https(grant, preview_url) || !granted_https(grant, full_url) {
        return None;
    }
    let mime_type = as_str(field(fields, "mime-type")?)?;
    if mime_type.len() > MAX_MIME_BYTES || !is_media_type(mime_type) {
        return None;
    }
    let width = as_u32(field(fields, "width")?)?;
    let height = as_u32(field(fields, "height")?)?;
    if width == 0 || height == 0 {
        return None;
    }
    let rating = ContentRating::from_wit(as_enum(field(fields, "rating")?)?)?;
    if let Some(limit) = max_rating
        && rating != ContentRating::Unrated
        && rating.rank() > limit.rank()
    {
        return None;
    }
    let bytes = as_u64(field(fields, "bytes")?)?;
    let title = truncate(as_str(field(fields, "title")?)?, MAX_TITLE_BYTES).to_owned();
    let attribution = match field(fields, "attribution") {
        Some(Val::Option(Some(v))) => Some(truncate(as_str(v)?, MAX_ATTRIBUTION_BYTES).to_owned()),
        _ => None,
    };
    Some(MediaItem {
        id,
        preview_url: preview_url.to_owned(),
        full_url: full_url.to_owned(),
        mime_type: mime_type.to_owned(),
        width,
        height,
        bytes,
        title,
        rating,
        attribution,
    })
}

/// `image/...` or `video/...`, in any case.
fn is_media_type(mime: &str) -> bool {
    mime.as_bytes()
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"image/") || p.eq_ignore_ascii_case(b"video/"))
}

fn field<'a>(fields: &'a [(String, Val)], name: &str) -> Option<&'a Val> {
    fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn as_str(value: &Val) -> Option<&str> {
    match value {
        Val::String(s) => Some(s),
        _ => None,
    }
}

fn as_u32(value: &Val) -> Option<u32> {
    match value {
        Val::U32(n) => Some(*n),
        _ => None,
    }
}

fn as_u64(value: &Val) -> Option<u64> {
    match value {
        Val::U64(n) => Some(*n),
        _ => None,
    }
}

fn as_enum(value: &Val) -> Option<&str> {
    match value {
        Val::Enum(name) => Some(name),
        _ => None,
    }
}

fn cursor_val(cursor: Option<&str>) -> Val {
    Val::Option(cursor.map(|c| Box::new(Val::String(c.to_owned()))))
}

fn clamp_limit(limit: u32) -> u32 {
    limit.clamp(*LIMIT_RANGE.start(), *LIMIT_RANGE.end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_map_to_ratings() {
        assert_eq!(ContentRating::from_setting("g"), ContentRating::G);
        assert_eq!(ContentRating::from_setting("PG"), ContentRating::Pg);
        assert_eq!(ContentRating::from_setting("pg-13"), ContentRating::Pg13);
        assert_eq!(ContentRating::from_setting("pg13"), ContentRating::Pg13);
        assert_eq!(ContentRating::from_setting("r"), ContentRating::R);
        assert_eq!(ContentRating::from_setting("nonsense"), ContentRating::Pg13);
    }

    #[test]
    fn limits_are_clamped() {
        assert_eq!(clamp_limit(0), 1);
        assert_eq!(clamp_limit(10), 10);
        assert_eq!(clamp_limit(500), 50);
    }

    fn item_val(preview: &str, full: &str) -> Val {
        let s = |v: &str| Val::String(v.to_owned());
        Val::Record(vec![
            ("id".to_owned(), s("a")),
            ("preview-url".to_owned(), s(preview)),
            ("full-url".to_owned(), s(full)),
            ("mime-type".to_owned(), s("image/gif")),
            ("width".to_owned(), Val::U32(10)),
            ("height".to_owned(), Val::U32(10)),
            ("bytes".to_owned(), Val::U64(1000)),
            ("title".to_owned(), s("A cat")),
            ("rating".to_owned(), Val::Enum("g".to_owned())),
            ("attribution".to_owned(), Val::Option(None)),
        ])
    }

    fn grant() -> Grant {
        let mut grant = Grant::default();
        grant
            .network
            .insert(crate::manifest::NetworkHost::parse("img.example.test").unwrap());
        grant
    }

    fn with_field(item: Val, name: &str, value: Val) -> Val {
        let Val::Record(mut fields) = item else {
            panic!("not a record");
        };
        fields.iter_mut().find(|(n, _)| n == name).unwrap().1 = value;
        Val::Record(fields)
    }

    const OK_URL: &str = "https://img.example.test/a.gif";
    const MB: usize = 1024 * 1024;

    #[test]
    fn item_mime_type_is_a_short_image_or_video_type() {
        let grant = grant();
        let mime = |m: &str| {
            let item = with_field(
                item_val(OK_URL, OK_URL),
                "mime-type",
                Val::String(m.to_owned()),
            );
            item_from_val(&item, &grant, None)
        };
        for ok in ["image/gif", "image/webp", "video/mp4", "Image/GIF"] {
            assert!(mime(ok).is_some(), "{ok}");
        }
        for bad in [
            "",
            "text/html",
            "application/octet-stream",
            "image",
            "xvideo/mp4",
        ] {
            assert!(mime(bad).is_none(), "{bad}");
        }
        assert!(mime(&format!("image/{}", "x".repeat(MB))).is_none());
        let at_limit = format!("image/{}", "x".repeat(MAX_MIME_BYTES - 6));
        assert!(mime(&at_limit).is_some());
        assert!(mime(&format!("{at_limit}x")).is_none());
    }

    #[test]
    fn item_with_an_oversize_url_is_dropped() {
        let grant = grant();
        let at_limit = format!("{OK_URL}?{}", "x".repeat(MAX_URL_BYTES - OK_URL.len() - 1));
        assert_eq!(at_limit.len(), MAX_URL_BYTES);
        assert!(item_from_val(&item_val(&at_limit, &at_limit), &grant, None).is_some());
        let long = format!("{at_limit}x");
        assert!(item_from_val(&item_val(&long, OK_URL), &grant, None).is_none());
        assert!(item_from_val(&item_val(OK_URL, &long), &grant, None).is_none());
    }

    fn page_val(items: Vec<Val>, next: Option<String>) -> Val {
        Val::Record(vec![
            ("items".to_owned(), Val::List(items)),
            (
                "next".to_owned(),
                Val::Option(next.map(|n| Box::new(Val::String(n)))),
            ),
        ])
    }

    #[test]
    fn page_drops_invalid_items_and_an_oversize_cursor() {
        let grant = grant();
        let good = item_val(OK_URL, OK_URL);
        let huge_mime = with_field(
            good.clone(),
            "mime-type",
            Val::String(format!("image/{}", "x".repeat(MB))),
        );
        let bad_mime = with_field(
            good.clone(),
            "mime-type",
            Val::String("text/html".to_owned()),
        );
        let long_url = item_val(&format!("{OK_URL}?{}", "x".repeat(MAX_URL_BYTES)), OK_URL);
        let page = page_from_val(
            &page_val(
                vec![huge_mime, bad_mime, long_url, good],
                Some("c".repeat(MB)),
            ),
            &grant,
            ContentRating::Pg13,
        )
        .unwrap();
        assert_eq!(page.items.len(), 1, "{}", page.items.len());
        assert_eq!(page.items[0].mime_type, "image/gif");
        assert_eq!(page.next, None);

        let at_limit = "c".repeat(MAX_CURSOR_BYTES);
        let page = page_from_val(
            &page_val(Vec::new(), Some(at_limit.clone())),
            &grant,
            ContentRating::Pg13,
        )
        .unwrap();
        assert_eq!(page.next, Some(at_limit));
    }

    #[test]
    fn guest_error_text_is_truncated() {
        // Multi-byte text, so the cut has to land on a char boundary.
        let text = "é".repeat(MB / 2);
        for case in ["invalid", "denied", "limit", "failed"] {
            let val = Val::Variant(case.to_owned(), Some(Box::new(Val::String(text.clone()))));
            let got = match error_from_val(Some(&val)) {
                MediaError::Invalid(t)
                | MediaError::Denied(t)
                | MediaError::Limit(t)
                | MediaError::Failed(t) => t,
                other => panic!("{other:?}"),
            };
            assert_eq!(got.len(), MAX_ERROR_BYTES, "{case}");
        }
        // An unknown case name is guest text too.
        let val = Val::Variant("x".repeat(MB), None);
        let MediaError::Failed(got) = error_from_val(Some(&val)) else {
            panic!("not failed");
        };
        assert_eq!(got.len(), MAX_ERROR_BYTES);
    }

    #[test]
    fn item_urls_must_be_plain_https_on_a_granted_host() {
        let mut grant = Grant::default();
        grant
            .network
            .insert(crate::manifest::NetworkHost::parse("img.example.test").unwrap());
        let ok = "https://img.example.test/a.gif";
        assert!(item_from_val(&item_val(ok, ok), &grant, None).is_some());
        for bad in [
            "https://img.example.test:8443/a.gif",
            "https://user@img.example.test/a.gif",
            "https://:pw@img.example.test/a.gif",
            "https://evil.example.test/a.gif",
            "http://img.example.test/a.gif",
            "https://127.0.0.1/a.gif",
        ] {
            assert!(
                item_from_val(&item_val(bad, ok), &grant, None).is_none(),
                "preview {bad}"
            );
            assert!(
                item_from_val(&item_val(ok, bad), &grant, None).is_none(),
                "full {bad}"
            );
        }
    }
}
