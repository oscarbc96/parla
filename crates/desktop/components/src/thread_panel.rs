//! Right-hand panel showing one thread: the root, its replies and a reply composer.

use std::rc::Rc;

use domain::{
    Capabilities, ConversationId, DeliveryState, EmojiRef, Member, Message, MessageId,
    ThreadWindow, UserId,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ListAlignment, ListState, Render, Subscription, Window, actions, div, list, prelude::*, px,
};
use i18n::Translate as _;
use jiff::tz::TimeZone;
use settings::{Clock, InlineImages};
use themes::{ActiveTheme, Theme, parla_tokens};

use crate::composer::{Composer, ComposerEvent, ComposerSource};
use crate::message_files::{FileHost, FileRow, MessageFiles};
use crate::message_row::{MessageRow, author_name, continues, format_day_time, format_time};
use crate::reaction_motion::ReactionMotion;
use crate::reactions::{Pill, pills_row};
use crate::render_cache::RenderCache;
use crate::rich_text::{RichColors, RichTextCx, render_rich_text};
use crate::timeline::TimelineSource;
use crate::truncate::Ellipsize as _;

actions!(workspace, [ClosePanel]);

/// Key context of the panel (the workspace-level panel context).
pub const KEY_CONTEXT: &str = "Workspace";
/// The panel's own contexts: the workspace's keys, and the ones that act on
/// its messages.
const PANEL_KEY_CONTEXT: &str = "Workspace ThreadPanel";

/// What the thread panel needs from the session, so `components` does not depend on `parla`.
pub trait ThreadSource {
    fn thread(&self, root: &MessageId) -> Option<&ThreadWindow>;
    fn member(&self, u: &UserId) -> Option<&Member>;
    fn capabilities(&self) -> &Capabilities;
    fn open_thread(&mut self, root: MessageId, cx: &mut App);
    fn close_thread(&mut self, root: MessageId, cx: &mut App);
    /// The replies of the thread under `root` failed to load (Retry is offered).
    fn replies_failed(&self, _root: &MessageId) -> bool {
        false
    }
    /// Requests the replies of the thread under `root` again.
    fn retry_replies(&mut self, _root: MessageId, _cx: &mut App) {}
    /// Whether the user follows the thread under `root`; `None` when the
    /// provider cannot follow threads (no bell is shown).
    fn thread_follow(&self, _root: &MessageId) -> Option<bool> {
        None
    }
    /// Follows (`follow`) or unfollows the thread under `root`.
    fn set_thread_followed(&mut self, _root: MessageId, _follow: bool, _cx: &mut App) {}
    fn reply(&mut self, root: MessageId, text: String, broadcast: bool, cx: &mut App);
    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut App);
    /// Image of the custom emoji `shortcode`, if the workspace has one. Called
    /// while rendering, so implementations must look it up, not copy the table.
    fn custom_emoji_image(&self, _shortcode: &str) -> Option<domain::ImageRef> {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadPanelEvent {
    /// The panel was closed; the host removes it.
    Close(MessageId),
    /// Open this thread in its own window.
    PopOut(MessageId),
}

pub struct ThreadPanel<S: ThreadSource + ComposerSource + TimelineSource + 'static> {
    session: Entity<S>,
    root: MessageId,
    clock: Clock,
    tz: TimeZone,
    list: ListState,
    count: usize,
    /// See [`Self::signature`]; row heights are re-measured only when it changes.
    sig: u64,
    reveal: Option<MessageId>,
    last_revealed: Option<MessageId>,
    /// Goes to the top of the view once it is in the thread, and again as the
    /// thread fills, until it has that many rows.
    top: Option<(MessageId, usize)>,
    /// The reply the composer is editing: its row is marked.
    editing: Option<MessageId>,
    /// The row under the pointer: a grouped one shows its time.
    hovered: Option<MessageId>,
    composer: Entity<Composer<S>>,
    focus: FocusHandle,
    /// The header bell's focus.
    follow_focus: FocusHandle,
    cache: RenderCache,
    reaction_motion: ReactionMotion,
    /// The replies' [`domain::MessageWindow::loads`] last observed.
    loads: u64,
    /// The messages shown when [`Self::sync`] last saw a change.
    shown_ids: Vec<MessageId>,
    /// The message text selected with the mouse.
    selection: crate::text_selection::TextSelection,
    /// The menu of a right-clicked link or email address.
    link_menu: Entity<crate::link_menu::LinkMenu>,
    /// Row density, refreshed from the settings global (never read per row).
    density: settings::Density,
    /// How pictures preview (the `messages.inline_images` setting).
    inline_images: InlineImages,
    /// What the file cards keep (reveals, folds, strips, clips).
    files: MessageFiles,
    /// The conversation's previews are collapsed (copied from the source when
    /// it notifies).
    collapsed: bool,
    /// Pauses clips when the window loses focus.
    activation: Option<Subscription>,
    /// The theme typography the rows were measured with.
    typography: u64,
    /// Code font and avatar switch, refreshed from the settings global.
    code_font: gpui::SharedString,
    show_avatars: bool,
    /// Draw the panel's own header (title, pop-out, close); a host with its own
    /// header turns it off.
    show_header: bool,
    /// Draws the window's toasts above the composer (see [`Self::set_dock_toasts`]).
    dock_toasts: bool,
    /// Opacity of the replies while they fade in after loading.
    shown: f32,
    /// Offer the pop-out button; a host that cannot open a window turns it off.
    can_pop_out: bool,
    _subs: Vec<Subscription>,
}

impl<S: ThreadSource + ComposerSource + TimelineSource + 'static> EventEmitter<ThreadPanelEvent>
    for ThreadPanel<S>
{
}

impl<S: ThreadSource + ComposerSource + TimelineSource + 'static> ThreadPanel<S> {
    /// Opens `root` on the session and builds the panel.
    pub fn new(session: Entity<S>, root: MessageId, clock: Clock, cx: &mut Context<Self>) -> Self {
        let r = root.clone();
        session.update(cx, |s, cx| s.open_thread(r, cx));
        let composer = {
            let (s, c, r) = (session.clone(), root.conversation.clone(), root.clone());
            cx.new(|cx| {
                let mut comp = Composer::new(s, c, cx);
                comp.set_reply_root(Some(r), cx);
                // The panel is a surface: its composer keeps that ground, not
                // the main pane's app ground.
                comp.set_app_ground(false, cx);
                // The panel draws its own gutter (board Thread): 0 16 16.
                comp.set_outer_pad(
                    Some((
                        themes::metrics::SPACE_0,
                        themes::metrics::SPACE_6,
                        themes::metrics::SPACE_6,
                        themes::metrics::SPACE_6,
                    )),
                    cx,
                );
                comp
            })
        };
        let mut subs = Vec::new();
        subs.push(cx.observe(&session, |this, _, cx| {
            this.sync_collapsed(cx);
            this.sync(cx);
            this.follow_selection(cx);
            cx.notify();
        }));
        subs.push(cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            this.list.remeasure();
            cx.notify();
        }));
        subs.push(cx.observe_global::<settings::SettingsStore>(|this, cx| {
            let density = crate::density::current(cx);
            let typography = themes::typography_generation();
            let mut changed = density != this.density || typography != this.typography;
            this.density = density;
            this.typography = typography;
            if let Some(d) = crate::live_settings::display(cx) {
                changed |= d.clock != this.clock
                    || d.code_font != this.code_font
                    || d.inline_images != this.inline_images
                    || d.show_avatars != this.show_avatars;
                this.clock = d.clock;
                this.code_font = d.code_font;
                this.inline_images = d.inline_images;
                this.show_avatars = d.show_avatars;
            }
            if changed {
                this.list.remeasure();
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(
            &composer,
            |this, _, ev: &ComposerEvent, cx| match ev.clone() {
                ComposerEvent::SubmitReply {
                    root,
                    body,
                    broadcast,
                } => {
                    this.session.update(cx, |s, cx| {
                        let text = ComposerSource::encode(s, &body);
                        s.reply(root, text, broadcast, cx)
                    });
                }
                ComposerEvent::SubmitEdit { id, body } => {
                    this.session.update(cx, |s, cx| {
                        let text = ComposerSource::encode(s, &body);
                        TimelineSource::edit(s, id, text, cx)
                    });
                }
                // The reply being edited is marked and brought into view.
                ComposerEvent::EditingChanged(id) => {
                    this.editing = id;
                    this.list.remeasure();
                    this.scroll_to_editing(cx);
                    cx.notify();
                }
                _ => {}
            },
        ));
        let collapsed = session.read(cx).previews_collapsed(&root.conversation, cx);
        let mut this = Self {
            session,
            root,
            clock,
            tz: crate::time_zone(cx),
            // design: allow list overdraw estimate in pixels, a rendering heuristic and not chrome
            list: ListState::new(0, ListAlignment::Top, px(200.0)),
            count: 0,
            sig: 0,
            reveal: None,
            last_revealed: None,
            top: None,
            editing: None,
            hovered: None,
            composer,
            focus: cx.focus_handle(),
            follow_focus: cx.focus_handle().tab_stop(true),
            cache: RenderCache::new(),
            reaction_motion: ReactionMotion::default(),
            loads: 0,
            shown_ids: Vec::new(),
            selection: crate::text_selection::TextSelection::new(cx.entity_id()),
            link_menu: cx.new(crate::link_menu::LinkMenu::new),
            density: crate::density::current(cx),
            typography: themes::typography_generation(),
            code_font: crate::live_settings::code_font(cx),
            inline_images: crate::live_settings::display(cx)
                .map_or(InlineImages::OnClick, |d| d.inline_images),
            files: MessageFiles::new(cx),
            collapsed,
            activation: None,
            show_avatars: crate::live_settings::display(cx).is_none_or(|d| d.show_avatars),
            show_header: true,
            dock_toasts: false,
            shown: 1.0,
            can_pop_out: true,
            _subs: subs,
        };
        this.sync(cx);
        this
    }

    /// Offers or hides the pop-out button (a host without windows hides it).
    pub fn set_can_pop_out(&mut self, can: bool) {
        self.can_pop_out = can;
    }

    /// `messages.inline_images`, for a host without a settings store.
    pub fn set_inline_images(&mut self, mode: InlineImages, cx: &mut Context<Self>) {
        self.inline_images = mode;
        self.list.remeasure();
        cx.notify();
    }

    /// Copies the source's collapsed flag; a flip drops the reveals made under
    /// the old one and lays the rows out again.
    fn sync_collapsed(&mut self, cx: &mut Context<Self>) {
        let now = self
            .session
            .read(cx)
            .previews_collapsed(&self.root.conversation, cx);
        if now == self.collapsed {
            return;
        }
        self.collapsed = now;
        self.selection.clear(cx);
        if now {
            self.files.revealed.clear();
        }
        self.list.remeasure();
        cx.notify();
    }

    /// Shows or hides the panel's own header.
    /// For a host where the panel takes the conversation's place: the toasts
    /// dock above the panel's composer. A popped-out thread does this by itself.
    pub fn set_dock_toasts(&mut self, dock: bool) {
        self.dock_toasts = dock;
    }

    pub fn set_show_header(&mut self, show: bool) {
        self.show_header = show;
    }

    /// The popped-out window's chrome (board PopoutThread): no panel header, the
    /// composer at the window's own padding and "Reply in thread".
    pub fn set_popout_chrome(&mut self, cx: &mut Context<Self>) {
        self.show_header = false;
        let l = i18n::gpui::localizer(cx);
        let placeholder: gpui::SharedString = t!(l, "composer-reply-in-thread-placeholder")
            .into_owned()
            .into();
        let composer = self.composer.clone();
        composer.update(cx, |c, cx| {
            c.set_placeholder(Some(placeholder), cx);
            c.set_outer_pad(
                Some((
                    themes::metrics::SPACE_4,
                    themes::metrics::SPACE_7,
                    themes::metrics::SPACE_6,
                    themes::metrics::SPACE_7,
                )),
                cx,
            );
        });
    }

    /// The clock, code font and avatar switch the rows render with (test hooks).
    pub fn clock(&self) -> Clock {
        self.clock
    }
    pub fn code_font(&self) -> &gpui::SharedString {
        &self.code_font
    }
    pub fn shows_avatars(&self) -> bool {
        self.show_avatars
    }

    /// The row density the list is laid out for (a test hook).
    pub fn density(&self) -> settings::Density {
        self.density
    }

    pub fn root(&self) -> &MessageId {
        &self.root
    }

    /// "Also sent to #<conversation>" for the reply `id` when it was also sent
    /// to the channel; `None` for the root and ordinary replies.
    pub fn broadcast_label(&self, id: &MessageId, cx: &App) -> Option<String> {
        let s = self.session.read(cx);
        let t = s.thread(&self.root)?;
        let m = t.replies.messages().iter().find(|m| &m.id == id)?;
        if !m.broadcast {
            return None;
        }
        broadcast_text(s, &self.root, cx.localizer())
    }

    /// Brings `id` into view in the thread, when it is present.
    pub fn reveal(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.reveal = Some(id);
        self.apply_reveal(cx);
    }

    /// The message at the top of the view; `None` at the start of the thread.
    pub fn top_message(&self) -> Option<MessageId> {
        let ix = self.list.logical_scroll_top().item_ix;
        self.shown_ids.get(ix).filter(|_| ix > 0).cloned()
    }

    /// Puts `id` at the top of the view, when it is in the thread.
    pub fn scroll_to_top_message(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.restore_top(id, 0, cx);
    }

    /// [`Self::scroll_to_top_message`] for a view moved from one of `rows`
    /// rows: a list still short of them pulls its top up to fill itself.
    pub fn restore_top(&mut self, id: MessageId, rows: usize, cx: &mut Context<Self>) {
        self.top = Some((id, rows));
        self.apply_top(cx);
    }

    /// The rows listed, the root included.
    pub fn rows(&self) -> usize {
        self.count
    }

    fn apply_top(&mut self, cx: &App) {
        let Some((id, rows)) = &self.top else {
            return;
        };
        let Some(t) = self.session.read(cx).thread(&self.root) else {
            return;
        };
        let mut messages = t.root.iter().chain(t.replies.messages());
        // Kept until the list has that row: a new panel's list is still empty,
        // and filling it goes back to the top.
        if let Some(ix) = messages.position(|m| &m.id == id)
            && ix < self.count
        {
            let filled = self.count >= *rows;
            self.list.scroll_to(gpui::ListOffset {
                item_ix: ix,
                offset_in_item: px(0.0),
            });
            if filled {
                self.top = None;
            }
        }
    }

    /// The last message successfully scrolled into view by [`Self::reveal`].
    pub fn last_revealed(&self) -> Option<&MessageId> {
        self.last_revealed.as_ref()
    }

    pub fn composer(&self) -> &Entity<Composer<S>> {
        &self.composer
    }

    /// Message texts shown, root first.
    pub fn texts(&self, cx: &App) -> Vec<String> {
        self.session
            .read(cx)
            .thread(&self.root)
            .map(|t| {
                t.root
                    .iter()
                    .chain(t.replies.messages())
                    .map(|m| m.text.to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Hash of what a row's height depends on: ids, edit stamps, which text
    /// and extension the message carries, delivery state and reactions.
    fn signature(&self, cx: &App) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(t) = self.session.read(cx).thread(&self.root) {
            for m in t.root.iter().chain(t.replies.messages()) {
                m.id.ts.0.hash(&mut h);
                m.edited.as_ref().map(|e| &e.0).hash(&mut h);
                crate::render_cache::hash_content_identity(m, &mut h);
                std::mem::discriminant(&m.state).hash(&mut h);
                m.author.as_ref().map(|a| &a.0).hash(&mut h);
                m.files.len().hash(&mut h);
                for f in m.files.iter() {
                    f.tombstone.hash(&mut h);
                }
                for r in m.reactions.iter() {
                    (&r.emoji.shortcode, r.count, r.me).hash(&mut h);
                }
            }
        }
        h.finish()
    }

    fn sync(&mut self, cx: &App) {
        let n = self.session.read(cx).thread(&self.root).map_or(0, |t| {
            usize::from(t.root.is_some()) + t.replies.messages().len()
        });
        let sig = self.signature(cx);
        let loads = self
            .session
            .read(cx)
            .thread(&self.root)
            .map_or(0, |t| t.replies.loads());
        if n != self.count || sig != self.sig || loads != self.loads {
            self.observe_reactions(cx);
        }
        if n != self.count {
            self.count = n;
            self.sig = sig;
            self.list.reset(n);
            self.apply_reveal(cx);
            // Only as the rows change, so it never fights a scroll.
            self.apply_top(cx);
        } else if sig != self.sig {
            self.sig = sig;
            self.list.remeasure();
            self.apply_reveal(cx);
        } else {
            self.apply_reveal(cx);
        }
    }

    /// Starts the pill animations for what changed in the thread.
    fn observe_reactions(&mut self, cx: &App) {
        let Some(t) = self.session.read(cx).thread(&self.root) else {
            return;
        };
        let messages = t.root.iter().chain(t.replies.messages());
        let moved = !messages.clone().map(|m| &m.id).eq(self.shown_ids.iter());
        let loaded = std::mem::replace(&mut self.loads, t.replies.loads()) != t.replies.loads();
        let shown = &self.shown_ids;
        self.reaction_motion.observe(
            messages.clone(),
            |id| shown.contains(id),
            moved,
            cx.background_executor().now(),
            loaded || crate::motion::still(cx),
        );
        if moved {
            self.shown_ids = messages.map(|m| m.id.clone()).collect();
        }
    }

    /// Drops the selected text when its message left the thread or changed.
    fn follow_selection(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection.clone();
        let content = |key, cx: &App| {
            let session = self.session.read(cx);
            let t = session.thread(&self.root)?;
            let m = (t.root.iter().chain(t.replies.messages()))
                .find(|m| crate::rich_text::element_key(&m.id) == key)?;
            Some(self.cache.get_or_parse(m, session.content().as_ref()))
        };
        selection.follow(content, cx);
    }

    fn apply_reveal(&mut self, cx: &App) {
        let Some(id) = self.reveal.clone() else {
            return;
        };
        let Some(t) = self.session.read(cx).thread(&self.root) else {
            return;
        };
        let offset = usize::from(t.root.is_some());
        let ix = if t.root.as_ref().is_some_and(|m| m.id == id) {
            Some(0)
        } else {
            t.replies
                .messages()
                .iter()
                .position(|m| m.id == id)
                .map(|i| i + offset)
        };
        if let Some(ix) = ix {
            self.reveal = None;
            self.last_revealed = Some(id);
            self.list.scroll_to_reveal_item(ix);
        }
    }

    /// Scrolls the reply being edited into view (no selection, no highlight).
    fn scroll_to_editing(&self, cx: &App) {
        let (Some(id), Some(t)) = (&self.editing, self.session.read(cx).thread(&self.root)) else {
            return;
        };
        let offset = usize::from(t.root.is_some());
        if let Some(i) = t.replies.messages().iter().position(|m| m.id == *id) {
            self.list.scroll_to_reveal_item(i + offset);
        }
    }

    /// Whether the user follows this thread; `None` when it cannot be followed.
    pub fn followed(&self, cx: &App) -> Option<bool> {
        self.session.read(cx).thread_follow(&self.root)
    }

    /// Follows the thread when it is not followed, else unfollows it.
    pub fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.followed(cx) else {
            return;
        };
        let root = self.root.clone();
        self.session
            .update(cx, |s, cx| s.set_thread_followed(root, !now, cx));
        cx.notify();
    }

    /// Moves the keyboard focus to the header bell.
    pub fn focus_follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.follow_focus, cx);
    }

    /// Copies the selected text; without a selection the key goes on.
    fn copy_selection(
        &mut self,
        _: &crate::text_input::Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selection.copy(cx) {
            cx.propagate();
        }
    }

    fn close(&mut self, _: &ClosePanel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ThreadPanelEvent::Close(self.root.clone()));
    }

    fn pop_out(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ThreadPanelEvent::PopOut(self.root.clone()));
    }

    fn toggle_reaction(&mut self, id: MessageId, emoji: EmojiRef, cx: &mut Context<Self>) {
        let me = self
            .session
            .read(cx)
            .thread(&self.root)
            .into_iter()
            .flat_map(|t| t.root.iter().chain(t.replies.messages()))
            .find(|m| m.id == id)
            .is_some_and(|m| {
                m.reactions
                    .iter()
                    .any(|r| r.emoji.shortcode == emoji.shortcode && r.me)
            });
        self.session
            .update(cx, |s, cx| ThreadSource::react(s, id, emoji, !me, cx));
    }

    /// Tooltip text of a pill, built when its tooltip opens.
    fn reaction_names(&self, users: &[domain::UserId], cx: &App) -> String {
        let s = self.session.read(cx);
        crate::reactions::tooltip_for(users, |u| ThreadSource::member(s, u), cx.localizer())
    }

    /// Pills of message `id` in the thread, in provider order.
    pub fn reaction_pills(&self, id: &MessageId, cx: &App) -> Vec<Pill> {
        let s = self.session.read(cx);
        s.thread(&self.root)
            .into_iter()
            .flat_map(|t| t.root.iter().chain(t.replies.messages()))
            .find(|m| &m.id == id)
            .map(|m| crate::reactions::pills_of(m, |c| ThreadSource::custom_emoji_image(s, c)))
            .unwrap_or_default()
    }

    fn render_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let s = self.session.read(cx);
        let Some(t) = s.thread(&self.root) else {
            return div().into_any_element();
        };
        // Row 0 is the root when there is one, then the replies.
        let offset = usize::from(t.root.is_some());
        let replies = t.replies.messages();
        let at = |i: usize| match i.checked_sub(offset) {
            Some(r) => replies.get(r),
            None => t.root.as_ref(),
        };
        let Some(m) = at(ix) else {
            return div().into_any_element();
        };
        let is_root = offset == 1 && ix == 0;
        // The panel's rows sit 16 px in (board Thread); the popped-out
        // window keeps the timeline's 20 (board PopoutThread).
        let inset = if self.show_header {
            themes::metrics::SPACE_6
        } else {
            themes::metrics::SPACE_7
        };
        // The rule under the root counts the thread's replies, also the ones
        // not loaded yet.
        let divider_count =
            (is_root && !replies.is_empty()).then(|| (m.reply_count as usize).max(replies.len()));
        let grouped = crate::message_row::headerless(m)
            || (ix > 1 && at(ix - 1).is_some_and(|p| continues(p, m)));
        let l = cx.localizer();
        let author = author_name(
            m.author.as_ref().and_then(|u| ThreadSource::member(s, u)),
            l,
        );
        let pills = crate::reactions::pills_of(m, |c| ThreadSource::custom_emoji_image(s, c));
        let motion = self
            .reaction_motion
            .frame(
                &m.id,
                cx.background_executor().now(),
                crate::motion::still(cx),
            )
            .map(|mut f| {
                window.request_animation_frame();
                f.resolve_images(|c| ThreadSource::custom_emoji_image(s, c));
                f
            });
        let id = m.id.clone();
        let files = m.files.clone();
        let delivered = m.state == DeliveryState::Delivered;
        let parser = s.content();
        let (rich, code) = self.cache.get_or_parse_with_code(m, parser.as_ref());
        // The "(edited)" mark is appended inline to the body's last text run.
        let edited_mark = m
            .edited
            .is_some()
            .then(|| domain::timeline::edited_text(l).into_owned());
        // The root of the thread carries the day before an older time, like the
        // board ("Yesterday 17:05").
        let time = if is_root {
            format_day_time(&m.id.ts, self.clock, &self.tz, crate::now(cx), l)
        } else {
            format_time(&m.id.ts, self.clock, &self.tz, l)
        };
        // A pending reply dims through the inherited text colour, which does
        // not reach the colours the rich text sets itself; fade them over the
        // panel's editor ground (main's group opacity, one paint each).
        let queued = TimelineSource::offline(s);
        // A notice reads quieter than a person's reply, as in the timeline.
        let notice = crate::message_row::headerless(m);
        let mut base_colors = RichColors::from_theme(&theme);
        if notice {
            base_colors.text = base_colors.muted;
        }
        let colors = crate::message_row::rich_colors(
            base_colors,
            &m.state,
            queued,
            theme.colors().editor_background,
        );
        let mut rcx = RichTextCx::new(s, colors, i18n::gpui::localizer(cx), self.tz.clone());
        rcx.message = Some(m.id.clone());
        rcx.clock = self.clock;
        rcx.code_font = self.code_font.clone();
        rcx.id = crate::rich_text::element_key(&m.id);
        rcx.suffix = edited_mark.as_deref();
        rcx.code = Some(&code);
        rcx.on_link_menu = Some(crate::link_menu::LinkMenu::opener(&self.link_menu));
        rcx.selection = Some(&self.selection);
        // Links open as in the timeline.
        let (for_channel, for_user, for_group) = (
            self.session.clone(),
            self.session.clone(),
            self.session.clone(),
        );
        rcx.on_open_conversation = Some(Rc::new(move |id, _, cx| {
            for_channel.update(cx, |s, cx| TimelineSource::open_conversation(s, id, cx))
        }));
        rcx.on_open_user = Some(Rc::new(move |user, _, cx| {
            for_user.update(cx, |s, cx| TimelineSource::open_profile(s, user, cx))
        }));
        rcx.on_open_group = Some(Rc::new(move |group, _, cx| {
            for_group.update(cx, |s, cx| TimelineSource::open_user_group(s, group, cx))
        }));
        let gutter_tip = (grouped && self.hovered.as_ref() == Some(&m.id)).then(|| {
            crate::message_row::format_date_time(&m.id.ts, self.clock, &self.tz, l).into()
        });
        let row = MessageRow {
            failed_opacity: None,
            rich: Some({
                let el = render_rich_text(&rich, &rcx);
                if notice {
                    // Plain runs inherit the text colour: set it here too.
                    div()
                        .debug_selector(|| "message-notice".into())
                        .text_color(theme.colors().text_muted)
                        .child(el)
                        .into_any_element()
                } else {
                    el
                }
            }),
            author,
            status: None,
            org: crate::external::org_label(
                m.author.as_ref().and_then(|u| ThreadSource::member(s, u)),
                l,
            ),
            is_bot: m
                .author
                .as_ref()
                .and_then(|u| ThreadSource::member(s, u))
                .is_some_and(|mem| mem.is_bot),
            author_link: None,
            time: time.into(),
            text: gpui::SharedString::default(),
            state: m.state.clone(),
            queued,
            failed_actions: {
                let (retry, discard) = (self.session.clone(), self.session.clone());
                crate::message_row::failed_actions_for(
                    m,
                    move |id, cx| retry.update(cx, |s, cx| TimelineSource::retry_send(s, id, cx)),
                    move |id, cx| {
                        discard.update(cx, |s, cx| TimelineSource::discard_send(s, id, cx))
                    },
                    cx,
                )
            },
            grouped,
            selected: false,
            editing: self.editing.as_ref() == Some(&m.id),
            ground: theme.colors().editor_background,
            density: self.density,
            show_avatar: self.show_avatars,
            avatar: m
                .author
                .as_ref()
                .and_then(|u| ThreadSource::member(s, u))
                .and_then(|mem| {
                    mem.avatar_for(themes::metrics::LAYOUT_MSG_AVATAR.as_f32())
                        .cloned()
                }),
            bot: m
                .author
                .as_ref()
                .and_then(|u| ThreadSource::member(s, u))
                .is_some_and(|mem| mem.is_bot),
            inset,
            pad_y: (is_root && !self.show_header)
                .then_some(themes::metrics::LAYOUT_MSG_PAD_THREAD_ROOT),
            gutter_tip,
        }
        .render(&theme, l);
        let divider = divider_count.map(|n| replies_divider(n, &theme, l, !self.show_header));
        // A reply also sent to the channel says so, on a tinted row.
        let broadcast = (!is_root && m.broadcast)
            .then(|| broadcast_text(s, &self.root, l))
            .flatten();
        let hover_id = m.id.clone();
        let hover_ts = m.id.ts.0.clone();
        let mut el = div()
            .id(("thread-row", ix))
            .debug_selector(|| format!("thread-row-{}", hover_ts))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    if this.hovered.as_ref() != Some(&hover_id) {
                        this.hovered = Some(hover_id.clone());
                        cx.notify();
                    }
                } else if this.hovered.as_ref() == Some(&hover_id) {
                    this.hovered = None;
                    cx.notify();
                }
            }))
            .w_full()
            .when(!is_root && self.shown < 1.0, |d| d.opacity(self.shown))
            .when(m.broadcast && !is_root, |d| {
                d.bg(parla_tokens(&theme).bg_broadcast)
            })
            .children(broadcast.map(|text| {
                div()
                    .debug_selector(|| "thread-broadcast-label".into())
                    .pl(inset + themes::metrics::LAYOUT_MSG_AVATAR + themes::metrics::SPACE_5)
                    .pr(inset)
                    .pt(themes::metrics::SPACE_2)
                    .text_size(themes::metrics::font_size_xs())
                    .text_color(theme.colors().text_muted)
                    .child(text)
            }))
            .child(row);
        if !files.is_empty() {
            // Under the body, at the rows' own inset.
            let cards = self.message_files(
                FileRow {
                    id: &id,
                    files: &files,
                    ix,
                    row_key: crate::rich_text::element_key(&id),
                    delivered,
                },
                window,
                cx,
            );
            el = el.child(
                cards
                    .pl(inset + themes::metrics::LAYOUT_MSG_AVATAR + themes::metrics::SPACE_5)
                    .pr(inset),
            );
        }
        if !pills.is_empty() || motion.is_some() {
            // Under the body, at the rows' own inset.
            el = el.child(
                pills_row(
                    ix,
                    &id,
                    pills,
                    cx,
                    Self::toggle_reaction,
                    None,
                    Self::reaction_names,
                    motion,
                )
                .pl(inset + themes::metrics::LAYOUT_MSG_AVATAR + themes::metrics::SPACE_5)
                .pr(inset),
            );
        }
        el.children(divider).into_any_element()
    }
}

impl<S: ThreadSource + ComposerSource + TimelineSource + 'static> FileHost for ThreadPanel<S> {
    type Source = S;

    fn files(&self) -> &MessageFiles {
        &self.files
    }
    fn files_mut(&mut self) -> &mut MessageFiles {
        &mut self.files
    }
    fn file_session(&self) -> &Entity<S> {
        &self.session
    }
    fn file_source<'a>(&self, cx: &'a App) -> &'a S {
        self.session.read(cx)
    }
    fn file_conversation(&self) -> &ConversationId {
        &self.root.conversation
    }
    fn file_messages<'a>(&self, cx: &'a App) -> Box<dyn Iterator<Item = &'a Message> + 'a> {
        match self.session.read(cx).thread(&self.root) {
            Some(t) => Box::new(t.root.iter().chain(t.replies.messages())),
            None => Box::new(std::iter::empty()),
        }
    }
    fn inline_mode(&self) -> InlineImages {
        self.inline_images
    }
    fn previews_are_collapsed(&self) -> bool {
        self.collapsed
    }
    fn file_clock(&self) -> Clock {
        self.clock
    }
    fn file_tz(&self) -> TimeZone {
        self.tz.clone()
    }
    fn file_code_font(&self) -> gpui::SharedString {
        self.code_font.clone()
    }
    fn remeasure_files(&self) {
        self.list.remeasure();
    }
}

impl<S: ThreadSource + ComposerSource + TimelineSource + 'static> Focusable for ThreadPanel<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The line between a thread's root and its replies: "3 replies" and a rule.
/// The panel draws it at its own inset, the popped-out window slightly higher
/// and heavier (board Thread vs PopoutThread).
fn replies_divider(count: usize, theme: &Theme, l: &i18n::Localizer, popout: bool) -> AnyElement {
    let (px, py, gap, weight) = if popout {
        (
            themes::metrics::SPACE_7,
            themes::metrics::SPACE_3,
            themes::metrics::SPACE_5,
            themes::metrics::font_weight_semibold(),
        )
    } else {
        (
            themes::metrics::SPACE_6,
            themes::metrics::SPACE_4,
            themes::metrics::LAYOUT_MSG_PAD_COZY,
            themes::metrics::font_weight_regular(),
        )
    };
    div()
        .debug_selector(|| "thread-replies-divider".into())
        .w_full()
        .flex()
        .items_center()
        .gap(gap)
        .px(px)
        .py(py)
        .text_size(themes::metrics::font_size_xs())
        .font_weight(weight)
        .text_color(parla_tokens(theme).text_subtle)
        .child(domain::timeline::replies_text(count as u32, l).into_owned())
        .child(div().flex_1().h(gpui::px(1.0)).bg(theme.colors().border))
        .into_any_element()
}

/// "Also sent to #design-system": the label of a reply sent to the channel too.
fn broadcast_text<S: TimelineSource>(
    source: &S,
    root: &MessageId,
    l: &i18n::Localizer,
) -> Option<String> {
    let c = TimelineSource::conversation(source, &root.conversation)?;
    let name = match c.kind {
        domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel => {
            format!("#{}", c.name)
        }
        _ => c.name.to_string(),
    };
    Some(t!(l, "thread-broadcast-label", name = name).into_owned())
}

/// The conversation a thread belongs to, as the header's subtitle:
/// "# design-system" (the thread's own conversation, not the workspace).
fn thread_subtitle<S: TimelineSource>(source: &S, root: &MessageId) -> Option<String> {
    let c = TimelineSource::conversation(source, &root.conversation)?;
    Some(match c.kind {
        domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel => {
            format!("# {}", c.name)
        }
        _ => c.name.to_string(),
    })
}

impl<S: ThreadSource + ComposerSource + TimelineSource + 'static> Render for ThreadPanel<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.activation.is_none() {
            self.activation = Some(cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.files.window_inactive();
                    cx.notify();
                }
            }));
        }
        self.sweep_clips();
        if self.selection.is_new() {
            self.follow_selection(cx);
        }
        let theme = cx.theme().clone();
        let colors = theme.colors();
        // Replies still in flight (a skeleton) or failed (Retry) show under
        // the root instead of nothing.
        let subtitle = {
            let s = self.session.read(cx);
            thread_subtitle(s, &self.root)
        };
        let replies_pending = self
            .session
            .read(cx)
            .thread(&self.root)
            .is_some_and(|t| !t.replies.is_loaded() && t.replies.is_empty());
        let failed = replies_pending && self.session.read(cx).replies_failed(&self.root);
        self.shown = crate::motion::handoff(
            gpui::SharedString::from(format!("thread-handoff-{}", self.root.ts.0)),
            replies_pending && !failed,
            window,
            cx,
        );
        let status = replies_pending.then(|| {
            let l = i18n::gpui::localizer(cx);
            if failed {
                let root = self.root.clone();
                crate::load_state::load_error(
                    "thread-load-error",
                    "thread-retry",
                    t!(l, "thread-load-error-title").into_owned(),
                    domain::timeline::load_error_hint(&l).into_owned(),
                    domain::timeline::retry_text(&l).into_owned(),
                    cx,
                    move |this: &mut Self, _, cx| {
                        let r = root.clone();
                        this.session.update(cx, |s, cx| s.retry_replies(r, cx));
                    },
                )
            } else {
                crate::load_state::skeleton(
                    "thread-loading",
                    1,
                    t!(l, "thread-loading").into_owned(),
                    cx,
                )
                .into_any_element()
            }
        });
        div()
            .id("thread-panel")
            .key_context(PANEL_KEY_CONTEXT)
            .role(gpui::Role::Complementary)
            .aria_label(t!(cx, "thread-title").into_owned())
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .when(self.selection.is_active(), |d| {
                d.on_action(cx.listener(Self::copy_selection))
            })
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.editor_background)
            .text_color(colors.text)
            .when(self.show_header, |d| {
                d.child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .gap(themes::metrics::SPACE_3)
                        // Board Thread: 16 px on the title side, 12 px on the
                        // buttons'.
                        .pl(themes::metrics::SPACE_6)
                        .pr(themes::metrics::SPACE_5)
                        .h(themes::metrics::ruled_rows(
                            themes::metrics::LAYOUT_HEADER,
                            &[
                                themes::metrics::font_size_lg(),
                                themes::metrics::font_size_xs(),
                            ],
                            1,
                        ))
                        .debug_selector(|| "thread-header".into())
                        .bg(colors.surface_background)
                        .border_b_1()
                        .border_color(parla_tokens(&theme).border_subtle)
                        .child(
                            div()
                                .debug_selector(|| "thread-heading".into())
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .text_size(themes::metrics::font_size_lg())
                                .font_weight(themes::metrics::font_weight_bold())
                                .child(crate::pane_workspace::titled(
                                    div()
                                        .debug_selector(|| "thread-title".into())
                                        .ellipsize()
                                        .child(t!(cx, "thread-title").into_owned()),
                                    crate::pane_workspace::name(cx.entity_id(), cx),
                                    cx,
                                ))
                                .when_some(subtitle, |d, line| {
                                    d.child(
                                        div()
                                            .debug_selector(|| "thread-subtitle".into())
                                            .truncate()
                                            .text_size(themes::metrics::font_size_xs())
                                            .font_weight(themes::metrics::font_weight_regular())
                                            .text_color(parla_tokens(&theme).text_subtle)
                                            .child(line),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when_some(self.followed(cx), |d, on| {
                                    let (icon, label) = if on {
                                        (
                                            crate::icon::IconName::Bell,
                                            t!(cx, "thread-unfollow").into_owned(),
                                        )
                                    } else {
                                        (
                                            crate::icon::IconName::BellOff,
                                            t!(cx, "thread-follow").into_owned(),
                                        )
                                    };
                                    let this = cx.entity();
                                    d.child(
                                        crate::controls::icon_button_styled(
                                            "thread-follow",
                                            icon,
                                            label,
                                            crate::controls::IconButtonSize::Large,
                                            on.then_some(colors.text_accent),
                                            on,
                                            colors,
                                            move |_, cx| {
                                                this.update(cx, |this, cx| this.toggle_follow(cx))
                                            },
                                        )
                                        .track_focus(&self.follow_focus)
                                        .debug_selector(|| "thread-follow".into()),
                                    )
                                })
                                .when(self.can_pop_out, |d| {
                                    d.child(
                                        crate::controls::icon_button(
                                            "thread-pop-out",
                                            crate::icon::IconName::External,
                                            t!(cx, "thread-pop-out").into_owned(),
                                            colors,
                                            {
                                                let this = cx.entity();
                                                move |w, cx| {
                                                    this.update(cx, |this, cx| this.pop_out(w, cx))
                                                }
                                            },
                                        )
                                        .debug_selector(|| "thread-pop-out".into()),
                                    )
                                })
                                .child(
                                    crate::controls::icon_button(
                                        "thread-close",
                                        crate::icon::IconName::X,
                                        t!(cx, "close-label").into_owned(),
                                        colors,
                                        {
                                            let this = cx.entity();
                                            move |w, cx| {
                                                this.update(cx, |this, cx| {
                                                    this.close(&ClosePanel, w, cx)
                                                })
                                            }
                                        },
                                    )
                                    .debug_selector(|| "thread-close".into()),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(list(self.list.clone(), cx.processor(Self::render_item)).size_full())
                    .child(crate::text_selection::listener(&self.selection)),
            )
            .when_some(status, |d, el| {
                d.child(
                    div()
                        .flex_none()
                        .h(themes::metrics::LAYOUT_LOAD_STATE_HEIGHT)
                        .child(el),
                )
            })
            // A popped-out thread is the whole window: its toasts sit here.
            .when(!self.show_header || self.dock_toasts, |d| {
                d.child(crate::toast_stack::Toasts::dock(window, cx))
            })
            // The popped-out window separates the composer with a rule and
            // sits it on the board's own padding (PopoutThread).
            .child(
                div()
                    .flex_none()
                    .when(!self.show_header, |d| {
                        d.border_t_1()
                            .border_color(parla_tokens(&theme).border_subtle)
                    })
                    .child(self.composer.clone()),
            )
            .child(self.link_menu.clone())
    }
}
