//! File cards under a message: image previews, PDF thumbnails, snippets and
//! plain file rows. The view-model ([`card`]) is pure; [`render_card`] draws it.

use std::path::PathBuf;

use domain::{FileKind, FileRef, ImageRef};
use gpui::{App, IntoElement, SharedString, Stateful, div, prelude::*};
use i18n::Localizer;
use settings::InlineImages;
use themes::Theme;

use media::MediaImage;

use crate::toast_stack::{Toast, ToastKind, Toasts};

/// Preview width asked of the provider and the box an inline image fits into.
pub(crate) fn preview_w() -> u32 {
    themes::metrics::LAYOUT_MEDIA_WIDTH.as_f32() as u32
}

/// What a file looks like in the timeline.
#[derive(Clone, Debug, PartialEq)]
pub enum Card {
    Tombstone,
    /// Image shown inline.
    Image {
        src: ImageRef,
        name: String,
        size: u64,
    },
    /// Image held back until clicked (`inline_images = on_click`).
    ImagePlaceholder {
        name: String,
        size: u64,
    },
    /// PDF with the provider's thumbnail (no local PDF rendering).
    Pdf {
        thumb: Option<ImageRef>,
        name: String,
        size: u64,
    },
    /// Code or text file: language, numbered lines, Expand and Copy ([`crate::snippet`]).
    Snippet(crate::snippet::SnippetCard),
    /// Video or audio clip: poster, name and a play control ([`crate::clip`]).
    Clip {
        poster: Option<ImageRef>,
        name: String,
        size: u64,
        duration_ms: Option<u64>,
        audio: bool,
        /// The provider supplies a caption file.
        captions: bool,
    },
    /// A list: a table tile, its title and "List"; a click opens it
    /// read-only (there is nothing to download).
    List {
        name: String,
    },
    /// A canvas: a document tile, its title and "Canvas"; a click opens it
    /// read-only (there is nothing to download).
    Canvas {
        name: String,
    },
    /// Icon, name and size.
    Plain {
        name: String,
        size: u64,
    },
}

/// The click-to-show card a collapsed conversation draws for a clip.
pub fn collapsed_clip(f: &FileRef) -> Card {
    Card::ImagePlaceholder {
        name: display_name(f),
        size: f.size,
    }
}

fn display_name(f: &FileRef) -> String {
    f.display_name().to_string()
}

/// What an image file shows inline. An animated image (a GIF) shows a source
/// that plays: the provider's animated rendition of the preview's size, or,
/// when it made none (a small GIF), the file itself while it is within the
/// fetch limit. Everything else, and a GIF with neither, shows the still.
pub fn inline_source(f: &FileRef) -> Option<ImageRef> {
    if let Some(r) = f.best_animated(preview_w()) {
        return Some(ImageRef::Provider(r.url.clone()));
    }
    if &*f.mime == "image/gif"
        && f.size <= media::MAX_IMAGE_BYTES
        && let Some(u) = &f.download
    {
        return Some(ImageRef::Provider(u.clone()));
    }
    f.best_thumb(preview_w())
        .map(|r| ImageRef::Provider(r.url.clone()))
}

/// Builds the card of `f`. `revealed` is true once the user clicked a held-back image.
pub fn card(f: &FileRef, inline: InlineImages, revealed: bool) -> Card {
    card_with(f, inline, revealed, false)
}

/// [`card`] with a snippet shown expanded (`expanded`) or cut to its first lines.
pub fn card_with(f: &FileRef, inline: InlineImages, revealed: bool, expanded: bool) -> Card {
    if f.tombstone {
        return Card::Tombstone;
    }
    let name = display_name(f);
    let size = f.size;
    let thumb = || {
        f.best_thumb(preview_w())
            .map(|r| ImageRef::Provider(r.url.clone()))
    };
    if crate::clip::is_clip(f) {
        let poster = f
            .video
            .as_ref()
            .and_then(|v| v.poster.as_ref())
            .map(|r| ImageRef::Provider(r.url.clone()))
            .or_else(thumb);
        return Card::Clip {
            poster,
            name,
            size,
            duration_ms: f.video.as_ref().and_then(|v| v.duration_ms),
            audio: f.kind == FileKind::Audio,
            captions: f.video.as_ref().is_some_and(|v| v.vtt.is_some()),
        };
    }
    match f.kind {
        FileKind::Image => match (inline_source(f), inline) {
            (Some(src), InlineImages::Always) => Card::Image { src, name, size },
            (Some(src), InlineImages::OnClick) if revealed => Card::Image { src, name, size },
            (Some(_), InlineImages::OnClick) => Card::ImagePlaceholder { name, size },
            _ => Card::Plain { name, size },
        },
        FileKind::List => Card::List { name },
        FileKind::Canvas => Card::Canvas { name },
        FileKind::Pdf => Card::Pdf {
            thumb: thumb(),
            name,
            size,
        },
        _ if previews_as_code(f) => {
            let mut card = crate::snippet::SnippetCard::new(
                name,
                f.preview.as_deref().unwrap_or(""),
                f.lines,
                f.size,
                expanded,
            );
            // A code file (not a snippet) also says its size (board
            // CodeFiles: "6 KB · Rust").
            if f.kind != FileKind::Snippet {
                card.file_size = Some(f.size);
            }
            Card::Snippet(card)
        }
        _ => Card::Plain { name, size },
    }
}

/// The file shows as a code card: a snippet, or another file of a known
/// code language whose first lines the provider sent.
pub fn previews_as_code(f: &FileRef) -> bool {
    f.preview.is_some()
        && (f.kind == FileKind::Snippet
            || (f.kind == FileKind::Other && crate::snippet::language_for_name(&f.name).is_some()))
}

/// `1.5 MB` style size.
pub fn format_size(bytes: u64, l: &Localizer) -> String {
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < 3 {
        v /= 1024.0;
        u += 1;
    }
    // One decimal, rounded here so the catalog only picks the unit and separators.
    let value = if u == 0 { v } else { (v * 10.0).round() / 10.0 };
    match u {
        0 => t!(l, "size-bytes", value = value),
        1 => t!(l, "size-kb", value = value),
        2 => t!(l, "size-mb", value = value),
        _ => t!(l, "size-gb", value = value),
    }
    .into_owned()
}

/// `1.2 MB of 1.9 MB · 64%`: what an upload in progress has sent of the whole file.
pub fn upload_progress(bytes: u64, progress: f32, l: &Localizer) -> String {
    let p = progress.clamp(0.0, 1.0);
    let done = (bytes as f64 * f64::from(p)).round() as u64;
    t!(
        l,
        "composer-staged-uploading-pct",
        done = format_size(done, l),
        size = format_size(bytes, l),
        percent = (p * 100.0).round() as i64
    )
    .into_owned()
}

/// A failed file action, shown under the timeline. A saved file is a toast
/// ([`toast_saved`]).
#[derive(Clone, Debug, PartialEq)]
pub enum FileNotice {
    /// Catalog text from any namespace, rendered in the active language.
    Error(i18n::LocalizedText),
}

/// Says a file was saved at `path`, offering to show it in its folder.
pub fn toast_saved(path: PathBuf, cx: &mut App) {
    let l = i18n::gpui::localizer(cx);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = t!(l, "file-saved", name = name.as_str()).into_owned();
    let show = t!(l, "file-show-in-folder").into_owned();
    Toasts::push(
        cx,
        Toast::new(ToastKind::Success, title).action(show, move |cx| cx.reveal_path(&path)),
    );
}

/// Where a staged file is on its way out.
#[derive(Clone, Debug, PartialEq)]
pub enum StagedState {
    /// Attached to the draft; it is sent with the next Send.
    Ready,
    /// Being sent. `Some(fraction)` (0.0 to 1.0) when the provider reports bytes,
    /// `None` when it only says done or failed.
    Uploading(Option<f32>),
    /// The provider refused or the connection broke; Retry sends it again.
    Failed(SharedString),
    /// The user cancelled the upload; Retry sends it again.
    Cancelled,
}

/// A file attached to a composer draft (picked, dropped or pasted), shown as a chip.
#[derive(Clone, Debug, PartialEq)]
pub struct StagedFile {
    pub id: u64,
    pub name: SharedString,
    pub size: u64,
    /// The chip shows a thumbnail of the file itself (a decodable image) instead of a type badge.
    pub thumb: Option<PathBuf>,
    /// Set for a snippet created from a long paste: its chip shows the language and line count.
    pub snippet: Option<StagedSnippet>,
    pub state: StagedState,
}

/// What a staged snippet chip shows besides its name.
#[derive(Clone, Debug, PartialEq)]
pub struct StagedSnippet {
    pub language: SharedString,
    pub lines: usize,
}

/// The framed box every card is drawn in.
pub(crate) fn shell(theme: &Theme, id: impl Into<gpui::ElementId>) -> Stateful<gpui::Div> {
    let colors = theme.colors();
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(themes::metrics::SPACE_2)
        .my(themes::metrics::SPACE_2)
        .py(themes::metrics::SPACE_4)
        .px(themes::metrics::SPACE_5)
        .max_w(themes::metrics::LAYOUT_MEDIA_WIDTH + themes::metrics::SPACE_8)
        .rounded(themes::metrics::radius_sm())
        .border(themes::metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.surface_background)
        .text_size(themes::metrics::text_xs())
        .text_color(colors.text)
}

/// The type badge text: the extension in caps (`PDF`, `ZIP`), or none when the
/// name has no short extension.
pub fn type_badge_text(name: &str) -> Option<String> {
    let ext = std::path::Path::new(name).extension()?.to_str()?;
    (!ext.is_empty() && ext.chars().count() <= 4).then(|| ext.to_uppercase())
}

/// An uploaded video shown as one compact row until played (board VideoClip).
#[derive(Clone, Debug, PartialEq)]
pub struct VideoRow {
    pub poster: Option<ImageRef>,
    pub name: String,
    pub size: u64,
    pub duration_ms: Option<u64>,
    /// The picture's height (`1080` for 1080p), when the provider says.
    pub height: Option<u32>,
}

/// The compact row of `f` when it is an uploaded video that can play here;
/// a clip recorded in the client keeps its player.
pub fn video_row(f: &FileRef) -> Option<VideoRow> {
    let v = f.video.as_ref().filter(|v| v.uploaded)?;
    if f.kind != FileKind::Video || !crate::clip::is_clip(f) {
        return None;
    }
    Some(VideoRow {
        poster: v
            .poster
            .as_ref()
            .or_else(|| f.best_thumb(preview_w()))
            .map(|r| ImageRef::Provider(r.url.clone())),
        name: display_name(f),
        size: f.size,
        duration_ms: v.duration_ms,
        height: v.height,
    })
}

/// `48 MB · MP4 · 1080p`: size, type and, when known, the picture height.
pub fn video_row_meta(row: &VideoRow, l: &Localizer) -> String {
    let mut parts = vec![format_size(row.size, l)];
    parts.extend(type_badge_text(&row.name));
    parts.extend(row.height.map(|h| format!("{h}p")));
    parts.join(" \u{b7} ")
}

/// Draws a [`VideoRow`]: poster with the length, name over the size line,
/// Play inline and Download.
pub fn render_video_row(
    row: &VideoRow,
    theme: &Theme,
    l: &Localizer,
    id: impl Into<gpui::ElementId>,
    file_id: &SharedString,
    on_play: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    on_download: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<gpui::Div> {
    use themes::metrics::*;
    let colors = theme.colors();
    let tokens = themes::parla_tokens(theme);
    let download_label: SharedString = t!(l, "file-download").into_owned().into();
    let play_label: SharedString = t!(l, "file-play-inline").into_owned().into();
    let (fid_play, fid_dl) = (file_id.clone(), file_id.clone());
    let thumb = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(LAYOUT_MEDIA_VIEWER_THUMB_WIDTH)
        .h(SPACE_10)
        .rounded(radius_sm())
        .overflow_hidden()
        .bg(tokens.viewer_bg)
        .children(row.poster.as_ref().map(|p| {
            div()
                .absolute()
                .inset_0()
                .child(MediaImage::new(p.clone(), row.name.clone()).cover())
        }))
        .child(
            crate::icon::Icon::new(crate::icon::IconName::Play)
                .size(ICON_SIZE_SM)
                .color(tokens.viewer_text),
        )
        .children(row.duration_ms.map(|d| {
            div()
                .absolute()
                .right(SPACE_1)
                .bottom(SPACE_1)
                .text_size(font_size_3xs())
                .font_weight(font_weight_semibold())
                .text_color(tokens.viewer_text)
                .child(crate::clip::format_time(d))
        }));
    shell(theme, id)
        .flex_row()
        .items_center()
        .gap(SPACE_5)
        .w(LAYOUT_MEDIA_WIDTH + SPACE_10 + SPACE_5)
        .max_w_full()
        .child(thumb)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(font_size_sm())
                        .font_weight(font_weight_semibold())
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(video_row_meta(row, l)),
                ),
        )
        .child(
            crate::controls::button_small(
                "file-play-inline",
                play_label.clone(),
                crate::controls::ButtonKind::Secondary,
                colors,
            )
            .flex_none()
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                on_play(w, cx);
            })
            .debug_selector(move || format!("file-play-inline-{fid_play}"))
            .role(gpui::Role::Button)
            .aria_label(play_label),
        )
        .child(
            crate::controls::icon_button_sized(
                "file-download",
                crate::icon::IconName::Download,
                download_label.clone(),
                crate::controls::IconButtonSize::Small,
                colors,
                move |w, cx| {
                    cx.stop_propagation();
                    on_download(w, cx);
                },
            )
            .debug_selector(move || format!("file-download-{fid_dl}"))
            .role(gpui::Role::Button)
            .aria_label(download_label),
        )
}

/// The tile, name and control row of a card: the media width, less in a narrow
/// card, so the name shortens there and the control stays inside. The negative
/// margin lets it reach the two hairlines into the right padding, which gives
/// the full media width in the widest card.
fn name_row() -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_5)
        .max_w(themes::metrics::LAYOUT_MEDIA_WIDTH)
        .mr(-themes::metrics::border_width_hairline() * 2.0)
}

/// A card's picture: the card's width, at most the media height, top kept.
fn preview(src: &ImageRef, name: &str) -> MediaImage {
    MediaImage::new(src.clone(), name).fill_width(themes::metrics::LAYOUT_MEDIA_HEIGHT.as_f32())
}

/// Draws a card. The caller adds the click handler.
pub fn render_card(
    c: &Card,
    theme: &Theme,
    l: &Localizer,
    id: impl Into<gpui::ElementId>,
    file_id: &SharedString,
    on_download: impl Fn(&mut gpui::Window, &mut gpui::App) + Clone + 'static,
) -> Stateful<gpui::Div> {
    let colors = theme.colors();
    let tokens = themes::parla_tokens(theme);
    let id: gpui::ElementId = id.into();
    let shell = shell(theme, id.clone());
    let download_label: SharedString = t!(l, "file-download").into_owned().into();
    // One download button per card, selected as `file-download-<file id>`.
    // The board's `.attach`: a 36×40 type tile, a 600 name over a quiet
    // "size · type" line, and the download control.
    let download_row = |name: &str, size: u64| -> gpui::Div {
        let cb = on_download.clone();
        let lbl = download_label.clone();
        let id = file_id.clone();
        let kind = type_badge_text(name);
        let meta = match &kind {
            Some(k) => format!("{} \u{b7} {k}", format_size(size, l)),
            None => format_size(size, l),
        };
        name_row()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(themes::metrics::LAYOUT_MSG_AVATAR)
                    .h(themes::metrics::SPACE_10)
                    .rounded(themes::metrics::radius_sm())
                    .bg(tokens.signal_soft)
                    .text_color(tokens.signal_text)
                    .text_size(themes::metrics::font_size_3xs())
                    .font_weight(themes::metrics::font_weight_bold())
                    .child(match kind {
                        Some(k) => div().child(k).into_any_element(),
                        None => crate::icon::Icon::new(crate::icon::IconName::File)
                            .size(themes::metrics::ICON_SIZE_MD)
                            .color(tokens.signal_text)
                            .into_any_element(),
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(themes::metrics::font_size_sm())
                            .font_weight(themes::metrics::font_weight_semibold())
                            .child(name.to_string()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(themes::metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(meta),
                    ),
            )
            .child(
                crate::controls::icon_button_sized(
                    "file-download",
                    crate::icon::IconName::Download,
                    lbl.clone(),
                    crate::controls::IconButtonSize::Small,
                    colors,
                    move |w, cx| {
                        cx.stop_propagation();
                        cb(w, cx);
                    },
                )
                .debug_selector(move || format!("file-download-{id}"))
                .role(gpui::Role::Button)
                .aria_label(lbl),
            )
    };
    match c {
        Card::Tombstone => shell
            .text_color(colors.text_muted)
            .child(t!(l, "file-deleted").into_owned()),
        Card::Image { src, name, .. } => shell.child(preview(src, name)),
        Card::ImagePlaceholder { name, size } => shell.child(download_row(name, *size)).child(
            div()
                .text_color(colors.text_accent)
                .child(t!(l, "file-click-to-show").into_owned()),
        ),
        Card::Pdf { thumb, name, size } => shell
            .children(thumb.as_ref().map(|t| preview(t, name)))
            .child(download_row(name, *size)),
        // Drawn by `snippet::render_snippet`, which needs the timeline's callbacks.
        Card::Snippet(s) => shell.child(div().text_color(colors.text_muted).child(s.name.clone())),
        // The same player as a clip with a controller, at its poster.
        Card::Clip { .. } => {
            crate::clip::render_clip(c, &crate::clip::ClipState::Poster, theme, l, id)
        }
        Card::List { name } | Card::Canvas { name } => {
            // A list and a canvas share the document card; only these differ.
            let (doc_selector, doc_icon, doc_label) = if matches!(c, Card::List { .. }) {
                ("file-list", crate::icon::IconName::Grid, t!(l, "file-list"))
            } else {
                (
                    "file-canvas",
                    crate::icon::IconName::File,
                    t!(l, "file-canvas"),
                )
            };
            shell.child(
                name_row()
                    .debug_selector(move || doc_selector.into())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(themes::metrics::LAYOUT_MSG_AVATAR)
                            .h(themes::metrics::SPACE_10)
                            .rounded(themes::metrics::radius_sm())
                            .bg(tokens.signal_soft)
                            .child(
                                crate::icon::Icon::new(doc_icon)
                                    .size(themes::metrics::ICON_SIZE_MD)
                                    .color(tokens.signal_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(themes::metrics::font_size_sm())
                                    .font_weight(themes::metrics::font_weight_semibold())
                                    .child(name.to_string()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(themes::metrics::font_size_xs())
                                    .text_color(tokens.text_subtle)
                                    .child(doc_label.into_owned()),
                            ),
                    ),
            )
        }
        Card::Plain { name, size } => shell.child(download_row(name, *size)),
    }
}
