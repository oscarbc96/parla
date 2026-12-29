//! The file cards under a message and what they do (reveal, open, download,
//! play, expand, scroll), shared by the timeline and the thread panel: both
//! implement [`FileHost`] and draw with [`FileHost::message_files`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use domain::{ConversationId, FileId, FileRef, Message, MessageId, RemoteUrl};
use gpui::{
    App, Context, Entity, FocusHandle, ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use jiff::tz::TimeZone;
use settings::{Clock, InlineImages};

use crate::attachment_strip as strip;
use crate::clip::{self, ClipAction, ClipControl, ClipController, ClipKey, ClipState};
use crate::files;
use crate::icon::IconName;
use crate::snippet;
use crate::timeline::{ClipOpened, OpenActions, TimelineSource};
use crate::vtt as clip_vtt;

/// Snippet cards the timeline keeps built at most.
const SNIPPET_CACHE_MAX: usize = 64;

/// What a message's attachment strip keeps between frames: where it is scrolled
/// and, per file, the focus of the tile (with its buttons) and of its surface.
#[derive(Default)]
pub(crate) struct Strip {
    scroll: ScrollHandle,
    focus: HashMap<domain::FileId, (FocusHandle, FocusHandle)>,
}

/// Most messages whose attachment strip keeps its fold or scroll state.
const ATTACHMENT_STATE_MAX: usize = 64;

/// The file is a tile of the strip; a clip or a code snippet keeps its own card.
fn tiled(f: &FileRef) -> bool {
    f.tombstone || (!clip::is_clip(f) && !files::previews_as_code(f))
}

/// A built snippet card and what it was built from.
struct CachedSnippet {
    preview: Arc<str>,
    lines: Option<u32>,
    size: u64,
    card: snippet::SnippetCard,
}

/// Space, Left, Right or M without modifiers.
fn clip_key_of(ev: &gpui::KeyDownEvent) -> Option<ClipKey> {
    let m = &ev.keystroke.modifiers;
    if m.platform || m.control || m.alt || m.shift || m.function {
        return None;
    }
    ClipKey::from_key(&ev.keystroke.key)
}

/// Whether `ev` is a held Space, which must not play and pause over and over.
fn repeats_play(key: ClipKey, ev: &gpui::KeyDownEvent) -> bool {
    key == ClipKey::PlayPause && ev.is_held
}

/// GPUI also clicks a focused card when Space is released. Enter has no key
/// handler on a clip card, so its click stays.
fn is_space_release(ev: &gpui::ClickEvent) -> bool {
    matches!(ev, gpui::ClickEvent::Keyboard(k) if k.button == gpui::KeyboardButton::Space)
}

/// A clip card is a tab stop with the focus ring, but a click on it does not
/// take keyboard focus (the composer keeps it): reach it with Tab.
fn clip_card_focus(
    card: gpui::Stateful<gpui::Div>,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    card.tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(colors))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
}

/// What a view keeps for the files it draws.
pub(crate) struct MessageFiles {
    /// Held-back images and clips the user asked to see.
    pub(crate) revealed: HashSet<FileId>,
    /// Snippet cards shown in full (the rest show their first lines). One id per snippet the
    /// user expanded in this view; ids are short and the set is dropped with the view.
    snippets_expanded: HashSet<FileId>,
    /// Messages whose attachments are folded under their header; at most
    /// [`ATTACHMENT_STATE_MAX`].
    pub(crate) folded: HashSet<MessageId>,
    /// Each message's strip scroll and focus handles; at most
    /// [`ATTACHMENT_STATE_MAX`].
    pub(crate) strips: HashMap<MessageId, Strip>,
    /// Uploaded videos whose row was swapped for the player.
    videos_inline: HashSet<FileId>,
    /// Snippet cards already built from their file, so a repaint builds none (keyed by file,
    /// checked against its preview). Kept across conversations, at most
    /// [`SNIPPET_CACHE_MAX`]: the cache is emptied when it fills.
    snippet_cards: HashMap<FileId, CachedSnippet>,
    /// Snippet cards built so far (for tests).
    snippet_card_builds: usize,
    /// Clips the user started; at most one holds a decoder.
    pub(crate) clips: HashMap<FileId, ClipController>,
    /// Clips whose row was painted since the last render.
    clips_seen: HashSet<FileId>,
    /// The open clip's seek bar.
    clip_seek_focus: FocusHandle,
}

impl MessageFiles {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            revealed: HashSet::new(),
            snippets_expanded: HashSet::new(),
            folded: HashSet::new(),
            strips: HashMap::new(),
            videos_inline: HashSet::new(),
            snippet_cards: HashMap::new(),
            snippet_card_builds: 0,
            clips: HashMap::new(),
            clips_seen: HashSet::new(),
            clip_seek_focus: cx.focus_handle().tab_stop(true),
        }
    }

    /// The window lost focus: playing clips pause.
    pub(crate) fn window_inactive(&mut self) {
        for c in self.clips.values_mut() {
            c.window_inactive();
        }
    }
}

/// The message whose files [`FileHost::message_files`] draws.
pub(crate) struct FileRow<'a> {
    pub(crate) id: &'a MessageId,
    pub(crate) files: &'a Arc<[FileRef]>,
    /// The row's place in its list.
    pub(crate) ix: usize,
    /// Keys the cards' element ids.
    pub(crate) row_key: usize,
    pub(crate) delivered: bool,
}

/// A view that draws message files. The required methods say where its
/// messages and settings come from; the behaviour is all provided.
pub(crate) trait FileHost: Sized + 'static {
    type Source: TimelineSource + 'static;

    fn files(&self) -> &MessageFiles;
    fn files_mut(&mut self) -> &mut MessageFiles;
    fn file_session(&self) -> &Entity<Self::Source>;
    /// The session, read while drawing.
    fn file_source<'a>(&self, cx: &'a App) -> &'a Self::Source;
    /// The conversation the messages belong to.
    fn file_conversation(&self) -> &ConversationId;
    /// The messages of this view, oldest first: the viewer steps through them.
    fn file_messages<'a>(&self, cx: &'a App) -> Box<dyn Iterator<Item = &'a Message> + 'a>;
    /// The `messages.inline_images` setting.
    fn inline_mode(&self) -> InlineImages;
    /// The conversation's previews are collapsed.
    fn previews_are_collapsed(&self) -> bool;
    fn file_clock(&self) -> Clock;
    fn file_tz(&self) -> TimeZone;
    fn file_code_font(&self) -> SharedString;
    /// A card's height may have changed.
    fn remeasure_files(&self);
    /// Whether the view has a message actions menu, so tiles offer "More".
    fn has_file_menu(&self) -> bool {
        false
    }
    fn toggle_file_menu(&mut self, _id: MessageId, _cx: &mut Context<Self>) {}

    /// How images preview now: a collapsed conversation always asks for a click.
    fn effective_inline(&self) -> InlineImages {
        if self.previews_are_collapsed() {
            InlineImages::OnClick
        } else {
            self.inline_mode()
        }
    }

    /// Swaps an uploaded video's compact row for the player and starts it.
    fn play_inline(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        self.files_mut().videos_inline.insert(f.id.clone());
        self.clip_click(f, msg, cx);
    }

    fn clip_click(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        if !self.files().clips.contains_key(&f.id) {
            // One decoder at a time keeps memory bounded.
            for c in self.files_mut().clips.values_mut() {
                c.release();
            }
            self.files_mut()
                .clips
                .retain(|_, c| *c.state() != ClipState::Poster);
            let mut c = ClipController::new(
                &f,
                &settings::paths::cache_dir(),
                Box::new(crate::platform::new_player),
            );
            c.set_on(self.clip_handler(f.clone(), msg.clone(), cx));
            self.files_mut().clips.insert(f.id.clone(), c);
        }
        self.files_mut().clips_seen.insert(f.id.clone());
        let Some(ctl) = self.files_mut().clips.get_mut(&f.id) else {
            return;
        };
        match ctl.click() {
            ClipAction::None => {}
            ClipAction::OpenInBrowser => {
                if let Some(url) = self.file_source(cx).web_url(&msg)
                    && let crate::links::LinkAction::OpenExternal(u) = crate::links::open_link(&url)
                {
                    cx.open_url(&u);
                }
            }
            ClipAction::Download { url, dest } => {
                let view = cx.entity().downgrade();
                let id = f.id.clone();
                self.file_session().clone().update(cx, |s, cx| {
                    s.download_clip(
                        url,
                        dest,
                        Box::new(move |r, cx| {
                            view.update(cx, |t, cx| t.clip_downloaded(id, r, cx)).ok();
                        }),
                        cx,
                    )
                });
            }
        }
        cx.notify();
    }

    fn clip_downloaded(&mut self, id: FileId, r: Result<(), String>, cx: &mut Context<Self>) {
        if let Some(c) = self.files_mut().clips.get_mut(&id) {
            match r {
                Ok(()) => c.downloaded(),
                Err(e) => c.download_failed(e),
            }
            self.remeasure_files();
            cx.notify();
        }
    }

    /// Runs a clip control from the card; returns whether it applied.
    fn clip_control(
        &mut self,
        f: FileRef,
        msg: MessageId,
        control: ClipControl,
        cx: &mut Context<Self>,
    ) -> bool {
        match control {
            ClipControl::PlayPause => {
                self.clip_click(f, msg, cx);
                return true;
            }
            ClipControl::Key(k) => return self.clip_key(f, msg, k, cx),
            ClipControl::OpenInViewer | ClipControl::FullScreen => {
                let full = control == ClipControl::FullScreen;
                return self.clip_to_viewer(f, msg, full, cx);
            }
            _ => {}
        }
        let Some(ctl) = self.files_mut().clips.get_mut(&f.id) else {
            return false;
        };
        if control == ClipControl::Captions {
            if let Some(url) = ctl.toggle_captions() {
                self.fetch_captions(f.id.clone(), url, cx);
            }
            self.remeasure_files();
        } else if !ctl.adjust(control) {
            return false;
        }
        cx.notify();
        true
    }

    /// Hands an open video clip to the media viewer at its position (full
    /// screen when asked). The card goes back to its poster first, so one
    /// decoder plays at a time; when the viewer cannot open, the clip comes
    /// back and plays on in the card from where it was.
    fn clip_to_viewer(
        &mut self,
        f: FileRef,
        msg: MessageId,
        full_screen: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(c) = self.files_mut().clips.get_mut(&f.id) else {
            return false;
        };
        let Some(clip) = c.handoff() else {
            return false;
        };
        c.release();
        self.remeasure_files();
        cx.notify();
        let id = f.id.clone();
        let g = self.single(f, msg, cx);
        let view = cx.entity().downgrade();
        let done: ClipOpened = Box::new(move |r, cx| {
            let Err(clip) = r else { return };
            // Deferred: a source may answer at once, inside this update.
            cx.defer(move |cx| {
                view.update(cx, |t, cx| t.clip_back(&id, clip, cx)).ok();
            });
        });
        self.file_session()
            .clone()
            .update(cx, |s, cx| s.open_clip(g, clip, full_screen, done, cx));
        true
    }

    /// The viewer could not take the clip: it plays on in its card.
    fn clip_back(&mut self, id: &FileId, clip: crate::clip::ClipHandoff, cx: &mut Context<Self>) {
        if let Some(c) = self.files_mut().clips.get_mut(id) {
            c.resume(clip);
            self.remeasure_files();
            cx.notify();
        }
    }

    /// A key on a focused clip card; returns whether it applied, so an unused
    /// Left or Right still reaches the timeline.
    fn clip_key(
        &mut self,
        f: FileRef,
        msg: MessageId,
        key: ClipKey,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == ClipKey::PlayPause {
            self.clip_click(f, msg, cx);
            return true;
        }
        let applied = self
            .files_mut()
            .clips
            .get_mut(&f.id)
            .is_some_and(|c| c.key(key));
        if applied {
            cx.notify();
        }
        applied
    }

    /// The control handler a clip keeps for its open life: built once, so a
    /// frame clones no file or message.
    fn clip_handler(
        &self,
        f: FileRef,
        msg: MessageId,
        cx: &mut Context<Self>,
    ) -> clip::OnClipControl {
        let this = cx.entity().downgrade();
        Rc::new(move |control, _: &mut Window, cx: &mut App| {
            this.update(cx, |t, cx| {
                t.clip_control(f.clone(), msg.clone(), control, cx)
            })
            .unwrap_or(false)
        })
    }

    /// Fetches a clip's captions (at most [`clip_vtt::MAX_BYTES`], capped while
    /// streaming, kept in memory only), then parses them off the UI thread.
    fn fetch_captions(&mut self, id: FileId, url: RemoteUrl, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        self.file_session().clone().update(cx, |s, cx| {
            s.fetch_captions(
                url,
                clip_vtt::MAX_BYTES as u64,
                // Deferred: a source may answer at once, inside this update.
                Box::new(move |r, cx| {
                    cx.defer(move |cx| {
                        view.update(cx, |t, cx| match r {
                            Ok(bytes) => t.load_captions(id, bytes, cx),
                            Err(_) => t.captions_failed(&id, cx),
                        })
                        .ok();
                    });
                }),
                cx,
            )
        });
    }

    fn load_captions(&mut self, id: FileId, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let parse = cx.background_spawn(async move {
            (bytes.len() <= clip_vtt::MAX_BYTES)
                .then(|| clip_vtt::parse(&String::from_utf8_lossy(&bytes)))
        });
        cx.spawn(async move |this, cx| {
            let cues = parse.await;
            this.update(cx, |t, cx| match cues {
                Some(cues) => {
                    if let Some(c) = t.files_mut().clips.get_mut(&id) {
                        c.captions_loaded(cues);
                        t.remeasure_files();
                        cx.notify();
                    }
                }
                None => t.captions_failed(&id, cx),
            })
            .ok();
        })
        .detach();
    }

    fn captions_failed(&mut self, id: &FileId, cx: &mut Context<Self>) {
        if let Some(c) = self.files_mut().clips.get_mut(id) {
            c.captions_failed();
            self.remeasure_files();
            cx.notify();
        }
    }

    /// Moves keyboard focus to the open clip's seek bar.
    fn focus_clip_seek(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.files().clip_seek_focus, cx);
    }

    /// Puts a ready controller on a clip card, as a click and a download would.
    /// For fixtures and tests (a scripted player, a staged position).
    fn insert_clip(
        &mut self,
        f: FileRef,
        msg: MessageId,
        mut ctl: ClipController,
        cx: &mut Context<Self>,
    ) {
        let id = f.id.clone();
        ctl.set_on(self.clip_handler(f, msg, cx));
        // Seen, so the first render's sweep keeps it.
        self.files_mut().clips_seen.insert(id.clone());
        self.files_mut().clips.insert(id, ctl);
        self.remeasure_files();
        cx.notify();
    }

    /// Pauses clips whose rows were not painted since the last render and drops
    /// their decoders (a download in flight is kept).
    fn sweep_clips(&mut self) {
        // Cleared, not replaced, so the set keeps its room between frames.
        let MessageFiles {
            clips, clips_seen, ..
        } = self.files_mut();
        clips.retain(|id, c| {
            if clips_seen.contains(id) {
                return true;
            }
            c.scrolled_away();
            if *c.state() == ClipState::Downloading {
                return true;
            }
            c.release();
            false
        });
        clips_seen.clear();
    }

    fn file_click(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        if self.previews_are_collapsed()
            && clip::is_clip(&f)
            && !self.files().revealed.contains(&f.id)
            && !self.files().clips.contains_key(&f.id)
        {
            // A collapsed clip is a click-to-show card first.
            self.files_mut().revealed.insert(f.id.clone());
            self.remeasure_files();
            cx.notify();
            return;
        }
        if clip::is_clip(&f) {
            return self.clip_click(f, msg, cx);
        }
        if self.effective_inline() == InlineImages::OnClick
            && f.kind == domain::FileKind::Image
            && !f.tombstone
            && !self.files().revealed.contains(&f.id)
            && files::inline_source(&f).is_some()
        {
            self.files_mut().revealed.insert(f.id.clone());
            self.remeasure_files();
            cx.notify();
        } else if let Some(g) = self.gallery(&f, &msg, cx) {
            self.file_session()
                .clone()
                .update(cx, |s, cx| s.open_media(g, cx));
        } else if f.kind == domain::FileKind::List && !f.tombstone {
            self.file_session()
                .clone()
                .update(cx, |s, cx| s.open_list(&f, cx));
        } else if f.kind == domain::FileKind::Canvas && !f.tombstone {
            self.file_session()
                .clone()
                .update(cx, |s, cx| s.open_canvas(&f, cx));
        } else if crate::code_viewer::is_code(&f) {
            self.open_code(f, msg, cx);
        } else if !f.tombstone {
            self.file_session()
                .clone()
                .update(cx, |s, cx| s.download(&f, cx));
        }
    }

    /// "N attachments", the fold toggle and Download all.
    #[allow(clippy::too_many_arguments)]
    fn attachments_header(
        &self,
        ix: usize,
        id: &MessageId,
        files: &Arc<[FileRef]>,
        folded: bool,
        colors: &themes::ThemeColors,
        l: &i18n::Localizer,
        cx: &Context<Self>,
    ) -> gpui::Div {
        use themes::metrics::*;
        let (icon, toggle_label) = if folded {
            (IconName::ChevRight, t!(l, "file-attachments-show"))
        } else {
            (IconName::ChevDown, t!(l, "file-attachments-hide"))
        };
        let this = cx.entity().downgrade();
        let target = id.clone();
        let toggle = crate::controls::icon_button_sized(
            ("attachments-toggle", ix),
            icon,
            toggle_label.into_owned(),
            crate::controls::IconButtonSize::Small,
            colors,
            move |_, cx| {
                cx.stop_propagation();
                this.update(cx, |t, cx| t.toggle_attachments(target.clone(), cx))
                    .ok();
            },
        )
        .debug_selector(|| "attachments-toggle".into());
        let mut header = div()
            .debug_selector(|| "attachments-header".into())
            .flex()
            .items_center()
            .gap(SPACE_4)
            .pt(SPACE_2)
            .text_size(font_size_xs())
            .text_color(colors.text_muted)
            .child(t!(l, "file-attachments", count = files.len() as i64).into_owned())
            .child(toggle);
        if files.iter().any(|f| !f.tombstone && f.download.is_some()) {
            let files = files.clone();
            let label: SharedString = t!(l, "file-download-all").into_owned().into();
            let all = div()
                .id(("attachments-download-all", ix))
                .debug_selector(|| "attachments-download-all".into())
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .cursor_pointer()
                .text_color(colors.text_accent)
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .child(label);
            header = header.child(crate::controls::on_activate(all, cx, move |this, _, cx| {
                cx.stop_propagation();
                for f in files
                    .iter()
                    .filter(|f| !f.tombstone && f.download.is_some())
                {
                    this.file_session()
                        .clone()
                        .update(cx, |s, cx| s.download(f, cx));
                }
            }));
        }
        header
    }

    /// Folds or unfolds the attachments of message `id`.
    fn toggle_attachments(&mut self, id: MessageId, cx: &mut Context<Self>) {
        if !self.files_mut().folded.remove(&id) {
            if self.files().folded.len() >= ATTACHMENT_STATE_MAX {
                self.files_mut().folded.clear();
            }
            self.files_mut().folded.insert(id);
        }
        self.remeasure_files();
        cx.notify();
    }

    /// The row of tiles of message `id`, with arrows while it overflows. Only
    /// the tiles near its viewport load their picture.
    #[allow(clippy::too_many_arguments)]
    fn attachment_strip(
        &mut self,
        tiles: &[(usize, &FileRef)],
        id: &MessageId,
        row_key: usize,
        theme: &themes::Theme,
        l: &i18n::Localizer,
        delivered: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> strip::Fit {
        use themes::metrics::*;
        if self.files_mut().strips.len() >= ATTACHMENT_STATE_MAX
            && !self.files_mut().strips.contains_key(id)
        {
            self.files_mut().strips.clear();
        }
        let state = self.files_mut().strips.entry(id.clone()).or_default();
        let handle = state.scroll.clone();
        let focus: Vec<(FocusHandle, FocusHandle)> = tiles
            .iter()
            .map(|(_, f)| {
                let handles = state
                    .focus
                    .entry(f.id.clone())
                    .or_insert_with(|| (cx.focus_handle(), cx.focus_handle()));
                handles.clone()
            })
            .collect();
        let mut viewport = handle.bounds().size.width;
        if viewport <= px(0.0) {
            // Not painted yet (the list state is borrowed while rows render, so
            // it cannot be asked): the window bounds the strip.
            viewport = window.viewport_size().width;
        }
        let viewport = viewport.as_f32();
        let mut x = handle.offset().x.as_f32();
        // Tabbing to a clipped tile brings it into view; a pointer scroll is
        // left where the user put it.
        let keyboard = window.last_input_was_keyboard();
        if keyboard
            && let Some(n) = focus
                .iter()
                .position(|(tile, _)| tile.contains_focused(window, cx))
        {
            let left = n as f32 * strip::step(viewport);
            let right = left + strip::tile_width(viewport);
            let shown = x.min(-left).max(viewport - right);
            if shown != x {
                x = shown;
                handle.set_offset(gpui::point(px(x), handle.offset().y));
            }
        }
        let shown = strip::Shown::at(x, viewport, tiles.len());
        let mut wraps = Vec::with_capacity(tiles.len());
        let row = div()
            .id(("attachment-strip", row_key))
            .flex()
            .gap(SPACE_4)
            .w_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&handle);
        for (n, &(fi, f)) in tiles.iter().enumerate() {
            let card = files::card_with(
                f,
                self.effective_inline(),
                self.files().revealed.contains(&f.id),
                false,
            );
            let key = row_key.wrapping_mul(64).wrapping_add(fi);
            let sel = f.id.0.clone();
            let mut surface =
                strip::tile(&card, theme, l, ("file-card", key), shown.near.contains(&n));
            let wrap = div()
                .debug_selector(move || format!("file-card-{sel}"))
                .group("attachment-tile")
                .track_focus(&focus[n].0)
                .relative()
                .flex_none()
                .h(LAYOUT_ATTACHMENT_TILE_HEIGHT);
            if card == files::Card::Tombstone {
                wraps.push(wrap.child(surface));
                continue;
            }
            let (file, msg, key_file, key_msg) = (f.clone(), id.clone(), f.clone(), id.clone());
            surface = surface
                .cursor_pointer()
                .track_focus(&focus[n].1.clone().tab_stop(true))
                .relative()
                // Over the picture: a ring on the tile itself paints under it.
                .children((keyboard && focus[n].1.is_focused(window)).then(|| {
                    div()
                        .debug_selector(|| "attachment-focus-ring".into())
                        .absolute()
                        .inset_0()
                        .rounded(radius_md())
                        .shadow(crate::controls::ring(theme.colors()))
                }))
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(f.display_name().to_string()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.file_click(file.clone(), msg.clone(), cx)
                }));
            surface = crate::controls::on_action_once(
                surface,
                cx.listener(move |this, _: &OpenActions, _, cx| {
                    this.file_click(key_file.clone(), key_msg.clone(), cx);
                }),
            );
            let mut actions = div()
                .absolute()
                .top(SPACE_2)
                .right(SPACE_2)
                .flex()
                .gap(SPACE_2);
            if f.download.is_some() {
                let (this, f2) = (cx.entity().downgrade(), f.clone());
                let file_id = f.id.0.clone();
                actions = actions.child(
                    strip::action(
                        ("file-download", key),
                        IconName::Download,
                        t!(l, "file-download").into_owned().into(),
                        theme,
                        move |_, cx| {
                            cx.stop_propagation();
                            this.update(cx, |t, cx| {
                                t.file_session()
                                    .clone()
                                    .update(cx, |s, cx| s.download(&f2, cx))
                            })
                            .ok();
                        },
                    )
                    .debug_selector(move || format!("file-download-{file_id}")),
                );
            }
            if delivered && self.has_file_menu() {
                let (this, target) = (cx.entity().downgrade(), id.clone());
                let file_id = f.id.0.clone();
                actions = actions.child(
                    strip::action(
                        ("file-more", key),
                        IconName::More,
                        t!(l, "message-actions-more").into_owned().into(),
                        theme,
                        move |_, cx| {
                            cx.stop_propagation();
                            this.update(cx, |t, cx| t.toggle_file_menu(target.clone(), cx))
                                .ok();
                        },
                    )
                    .debug_selector(move || format!("file-more-{file_id}")),
                );
            }
            wraps.push(wrap.child(surface).child(actions));
        }
        let arrows = [
            (
                false,
                shown.previous,
                "attachments-prev",
                IconName::ChevLeft,
            ),
            (true, shown.next, "attachments-next", IconName::ChevRight),
        ];
        let mut sides = [None, None];
        for (forward, show, name, icon) in arrows {
            if !show {
                continue;
            }
            let label = if forward {
                t!(l, "file-scroll-next")
            } else {
                t!(l, "file-scroll-previous")
            };
            let (handle, this) = (handle.clone(), cx.entity().downgrade());
            let count = tiles.len();
            let colors = theme.colors();
            let ring = crate::controls::focus_style(colors);
            let arrow = crate::controls::icon_button_sized(
                (name, row_key),
                icon,
                label.into_owned(),
                crate::controls::IconButtonSize::Large,
                colors,
                move |_, cx| {
                    cx.stop_propagation();
                    // The width of now, not of the frame that built the arrow.
                    let viewport = handle.bounds().size.width.as_f32();
                    let content = strip::content_width(count, viewport);
                    let x = strip::page(handle.offset().x.as_f32(), viewport, content, forward);
                    handle.set_offset(gpui::point(px(x), handle.offset().y));
                    this.update(cx, |_, cx| cx.notify()).ok();
                },
            )
            .debug_selector(move || name.into())
            .bg(colors.elevated_surface_background)
            .opacity(0.0)
            .group_hover("attachment-strip", |s| s.opacity(1.0))
            .focus_visible(move |s| ring(s).opacity(1.0));
            let side = div()
                .absolute()
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(arrow);
            sides[usize::from(forward)] = Some(if forward {
                side.right(SPACE_2)
            } else {
                side.left(SPACE_2)
            });
        }
        strip::Fit::new(row, wraps, sides, (x, shown))
    }

    /// The viewer gallery a click on `f` opens: the images of the loaded window.
    fn gallery(
        &self,
        f: &FileRef,
        msg: &MessageId,
        cx: &App,
    ) -> Option<crate::media_viewer::Gallery> {
        if !crate::media_viewer::viewable(f) {
            return None;
        }
        let l = i18n::gpui::localizer(cx);
        let src = self.file_source(cx);
        let g =
            crate::media_viewer::Gallery::from_messages(self.file_messages(cx), msg, &f.id, |u| {
                crate::message_row::author_name(u.and_then(|u| src.member(u)), &l)
            })?;
        Some(self.placed(g, cx))
    }

    /// Opens the code viewer on file `f` of message `msg` (Open in viewer on a
    /// snippet, or a click on a code file).
    fn open_code(&mut self, f: FileRef, msg: MessageId, cx: &mut Context<Self>) {
        let g = self.single(f, msg, cx);
        self.file_session()
            .clone()
            .update(cx, |s, cx| s.open_code(g, cx));
    }

    /// A viewer gallery of file `f` of message `msg` alone, named after its
    /// author and place.
    fn single(&self, f: FileRef, msg: MessageId, cx: &App) -> crate::media_viewer::Gallery {
        let sender = {
            let l = i18n::gpui::localizer(cx);
            let src = self.file_source(cx);
            let author = self
                .file_messages(cx)
                .find(|m| m.id == msg)
                .and_then(|m| m.author.clone());
            crate::message_row::author_name(author.as_ref().and_then(|u| src.member(u)), &l)
        };
        let item = crate::media_viewer::ViewerItem {
            file: f,
            message: msg,
            sender,
            created: None,
        };
        self.placed(crate::media_viewer::Gallery::new(vec![item], 0), cx)
    }

    /// `g` with the conversation's name and the clock settings.
    fn placed(&self, g: crate::media_viewer::Gallery, cx: &App) -> crate::media_viewer::Gallery {
        let l = i18n::gpui::localizer(cx);
        let src = self.file_source(cx);
        let place = match (
            src.workspace_state(),
            src.conversation(self.file_conversation()),
        ) {
            (Some(state), Some(c)) => Some(crate::media_viewer::place_label(
                &c.kind,
                &crate::sidebar::conversation_label(
                    state,
                    &crate::sidebar::MemberIndex::default(),
                    c,
                    &l,
                ),
            )),
            (None, Some(c)) if !c.name.is_empty() => {
                Some(crate::media_viewer::place_label(&c.kind, &c.name))
            }
            _ => None,
        };
        g.with_place(place)
            .with_time(self.file_clock(), self.file_tz())
    }

    /// The card of snippet file `f`, from the cache or built once.
    fn snippet_card(&mut self, f: &FileRef, expanded: bool) -> Option<snippet::SnippetCard> {
        if f.tombstone || !files::previews_as_code(f) {
            return None;
        }
        let preview = f.preview.as_ref()?;
        let fresh = |e: &CachedSnippet| {
            Arc::ptr_eq(&e.preview, preview) && e.lines == f.lines && e.size == f.size
        };
        if !self.files().snippet_cards.get(&f.id).is_some_and(fresh) {
            if self.files().snippet_cards.len() >= SNIPPET_CACHE_MAX {
                self.files_mut().snippet_cards.clear();
            }
            let files::Card::Snippet(card) = files::card_with(f, self.inline_mode(), false, false)
            else {
                return None;
            };
            self.files_mut().snippet_card_builds += 1;
            self.files_mut().snippet_cards.insert(
                f.id.clone(),
                CachedSnippet {
                    preview: preview.clone(),
                    lines: f.lines,
                    size: f.size,
                    card,
                },
            );
        }
        let mut card = self.files().snippet_cards.get(&f.id)?.card.clone();
        card.expanded = expanded;
        Some(card)
    }

    /// Snippet cards built so far; a repaint of unchanged snippets adds none.
    #[doc(hidden)]
    fn snippet_card_builds(&self) -> usize {
        self.files().snippet_card_builds
    }

    /// Snippet cards held in the cache.
    fn snippet_cache_len(&self) -> usize {
        self.files().snippet_cards.len()
    }

    /// Shows the snippet `id` in full, or cuts it back to its first lines.
    fn toggle_snippet(&mut self, id: FileId, cx: &mut Context<Self>) {
        if !self.files_mut().snippets_expanded.remove(&id) {
            self.files_mut().snippets_expanded.insert(id);
        }
        self.remeasure_files();
        cx.notify();
    }

    /// The files of a message: a strip of tiles when there are several, one
    /// card each for clips, snippets or a single file. The caller indents it.
    fn message_files(
        &mut self,
        row: FileRow<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use themes::ActiveTheme as _;
        let FileRow {
            id: id_for_pills,
            files: msg_files,
            ix,
            row_key,
            delivered,
        } = row;
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let l = i18n::gpui::localizer(cx);
        let mut cards = div().flex().flex_col();
        // Two or more files get a header and share one strip; clips and
        // snippets need their own card under it.
        let multi = msg_files.len() >= 2;
        let folded = multi && self.files().folded.contains(id_for_pills);
        if multi {
            cards = cards.child(self.attachments_header(
                ix,
                id_for_pills,
                msg_files,
                folded,
                colors,
                &l,
                cx,
            ));
            let tiles: Vec<(usize, &FileRef)> = msg_files
                .iter()
                .enumerate()
                .filter(|(_, f)| tiled(f))
                .collect();
            if !folded && !tiles.is_empty() {
                cards = cards.child(self.attachment_strip(
                    &tiles,
                    id_for_pills,
                    row_key,
                    &theme,
                    &l,
                    delivered,
                    window,
                    cx,
                ));
            }
        }
        let shown = if folded { &[][..] } else { &msg_files[..] };
        for (fi, f) in shown.iter().enumerate() {
            if multi && tiled(f) {
                continue;
            }
            if !self.files().videos_inline.contains(&f.id)
                && let Some(row) = files::video_row(f)
            {
                let (play_this, play_file, play_msg) =
                    (cx.entity(), f.clone(), id_for_pills.clone());
                let (dl_this, dl_file) = (cx.entity(), f.clone());
                cards = cards.child(files::render_video_row(
                    &row,
                    &theme,
                    &l,
                    ("file-card", row_key.wrapping_mul(64).wrapping_add(fi)),
                    &f.id.0.clone().into(),
                    move |_, cx| {
                        play_this.update(cx, |t, cx| {
                            t.play_inline(play_file.clone(), play_msg.clone(), cx)
                        })
                    },
                    move |_, cx| {
                        dl_this.update(cx, |t, cx| {
                            let f = dl_file.clone();
                            t.file_session()
                                .clone()
                                .update(cx, |s, cx| s.download(&f, cx))
                        })
                    },
                ));
                continue;
            }
            let expanded = self.files().snippets_expanded.contains(&f.id);
            let c = match self.snippet_card(f, expanded) {
                Some(s) => files::Card::Snippet(s),
                None => files::card_with(
                    f,
                    self.effective_inline(),
                    self.files().revealed.contains(&f.id),
                    false,
                ),
            };
            // A clip in a collapsed conversation waits for a click first.
            let c = if self.previews_are_collapsed()
                && matches!(c, files::Card::Clip { .. })
                && !self.files().revealed.contains(&f.id)
                && !self.files().clips.contains_key(&f.id)
            {
                files::collapsed_clip(f)
            } else {
                c
            };
            let card_id = ("file-card", row_key.wrapping_mul(64).wrapping_add(fi));
            if let files::Card::Snippet(s) = &c {
                let (this, toggle_id) = (cx.entity(), f.id.clone());
                let (dl_this, dl_file) = (cx.entity(), f.clone());
                let (open_this, open_file, open_msg) =
                    (cx.entity(), f.clone(), id_for_pills.clone());
                cards = cards.child(snippet::render_snippet(
                    s,
                    &theme,
                    &l,
                    card_id,
                    gpui::SharedString::from(f.id.0.clone()),
                    self.file_code_font(),
                    snippet::SnippetActions {
                        toggle: Box::new(move |_, cx| {
                            this.update(cx, |t, cx| t.toggle_snippet(toggle_id.clone(), cx))
                        }),
                        download: Box::new(move |_, cx| {
                            dl_this.update(cx, |t, cx| {
                                let f = dl_file.clone();
                                t.file_session()
                                    .clone()
                                    .update(cx, |s, cx| s.download(&f, cx))
                            })
                        }),
                        open: Box::new(move |_, cx| {
                            open_this.update(cx, |t, cx| {
                                t.open_code(open_file.clone(), open_msg.clone(), cx)
                            })
                        }),
                    },
                    cx,
                ));
                continue;
            }
            let st = self.files_mut();
            if let Some(ctl) = st.clips.get_mut(&f.id) {
                st.clips_seen.insert(f.id.clone());
                ctl.tick();
                if ctl.take_cue_changed() {
                    // A caption of another length can change the row height.
                    cx.on_next_frame(window, |this, _, cx| {
                        this.remeasure_files();
                        cx.notify();
                    });
                }
                // Frames and the position move only while playing (or
                // just after a seek while paused); otherwise nothing is
                // requested.
                if ctl.wants_frame() {
                    window.request_animation_frame();
                }
                if let Some(card) =
                    clip::render_open_clip(ctl, &st.clip_seek_focus, &theme, &l, card_id)
                    && let Some(on) = ctl.on()
                {
                    // Texts and the handler come from the controller, so
                    // a playing frame builds and clones nothing here.
                    let (click, keys) = (on.clone(), on.clone());
                    let sel = f.id.0.clone();
                    // With captions on, the transcript sits beside the
                    // player (under it when the row is narrow).
                    let transcript = clip::render_transcript(ctl, &theme, &l);
                    cards = cards.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap(themes::metrics::SPACE_4)
                            .child(
                                clip_card_focus(card, colors)
                                    .debug_selector(move || format!("file-card-{sel}"))
                                    .on_click(move |ev, window, cx| {
                                        // Space acts on the press, below.
                                        if !is_space_release(ev) {
                                            click(ClipControl::PlayPause, window, cx);
                                        }
                                    })
                                    .on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
                                        if let Some(k) = clip_key_of(ev)
                                            && (repeats_play(k, ev)
                                                || keys(ClipControl::Key(k), window, cx))
                                        {
                                            cx.stop_propagation();
                                        }
                                    }),
                            )
                            .children(transcript),
                    );
                    continue;
                }
            }
            let file = f.clone();
            let msg_id = id_for_pills.clone();
            let is_clip = matches!(c, files::Card::Clip { .. });
            let (dl_this, dl_file) = (cx.entity(), f.clone());
            let mut card = match self.files().clips.get(&f.id) {
                Some(ctl) if is_clip => clip::render_clip(&c, ctl.state(), &theme, &l, card_id),
                _ => {
                    if is_clip {
                        self.files_mut().clips_seen.insert(f.id.clone());
                    }
                    files::render_card(
                        &c,
                        &theme,
                        &l,
                        card_id,
                        &f.id.0.clone().into(),
                        move |_, cx| {
                            dl_this.update(cx, |t, cx| {
                                let f = dl_file.clone();
                                t.file_session()
                                    .clone()
                                    .update(cx, |s, cx| s.download(&f, cx))
                            });
                        },
                    )
                }
            };
            if is_clip {
                // Space plays or pauses, Left and Right seek, M mutes.
                let (kf, km) = (f.clone(), msg_id.clone());
                card = clip_card_focus(card, colors).on_key_down(cx.listener(
                    move |this, ev: &gpui::KeyDownEvent, _, cx| {
                        if let Some(k) = clip_key_of(ev)
                            && (repeats_play(k, ev) || this.clip_key(kf.clone(), km.clone(), k, cx))
                        {
                            cx.stop_propagation();
                        }
                    },
                ));
            }
            let sel = f.id.0.clone();
            card = card.debug_selector(move || format!("file-card-{sel}"));
            if c != files::Card::Tombstone {
                if let files::Card::List { name } | files::Card::Canvas { name } = &c {
                    // A list or canvas card opens its viewer: a tab stop
                    // that Enter and Space activate, named for a screen
                    // reader.
                    card = card
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(colors))
                        .role(gpui::Role::Button)
                        .aria_label(SharedString::from(name.to_string()));
                    // Enter is the timeline's "message actions" key and would
                    // win over the keyboard click: the card takes it first.
                    // Space clicks through the card's focus.
                    let (kf, km) = (file.clone(), msg_id.clone());
                    card = crate::controls::on_action_once(
                        card,
                        cx.listener(move |this, _: &OpenActions, _, cx| {
                            this.file_click(kf.clone(), km.clone(), cx);
                        }),
                    );
                }
                card = card.on_click(cx.listener(move |this, ev, _, cx| {
                    if !(is_clip && is_space_release(ev)) {
                        this.file_click(file.clone(), msg_id.clone(), cx)
                    }
                }));
            }
            cards = cards.child(card);
        }
        cards
    }
}
