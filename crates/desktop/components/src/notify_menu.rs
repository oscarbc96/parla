//! The notification menus: "Pause notifications" for a workspace and the
//! per-conversation level. One small view, opened by the host at a point
//! (rail context menu, sidebar row context menu, conversation header).

use std::rc::Rc;

use domain::{ConversationId, ConversationPrefs, DndDay, DndEnds, NotifyExtras, NotifyLevel};
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, Render, SharedString, Window, div, prelude::*, px,
};
use i18n::Translate as _;
use jiff::tz::TimeZone;
use themes::{ActiveTheme as _, parla_tokens};

use crate::conversation_menu::{level_label, with_level};
use crate::dnd_menu::{PauseChoice, PauseRow, parse_custom_minutes, pause_rows};
use crate::emoji_picker::{
    Confirm, Dismiss, KEY_CONTEXT, SelectLeft, SelectNext, SelectPrev, SelectRight,
};
use crate::icon::{Icon, IconName};
use crate::motion::{self, PopupSample, Slide};
use crate::send_later::SendLaterConfig;
use crate::submenu::{SubmenuAnchor, menu_panel, submenu};
use crate::text_input::TextInput;
use crate::truncate::Ellipsize as _;

/// What the menus read from and write to a workspace session.
pub trait NotifyControls {
    /// The provider has do-not-disturb: the pause controls are shown.
    fn can_pause(&self) -> bool {
        false
    }
    /// When the user's own pause ends, if notifications are paused now.
    fn paused(&self, _now: i64, _tz: &TimeZone) -> Option<DndEnds> {
        None
    }
    fn pause(&mut self, _minutes: u32, _cx: &mut App) {}
    fn resume(&mut self, _cx: &mut App) {}
    /// The conversation's level and mute flag (the default when none is set).
    fn conversation_prefs(&self, _c: &ConversationId) -> ConversationPrefs {
        ConversationPrefs::default()
    }
    fn set_conversation_prefs(&mut self, _c: ConversationId, _p: ConversationPrefs, _cx: &mut App) {
    }
    /// Parla's own extras for the conversation: thread replies, sound and a
    /// timed mute (the default when none is set).
    fn notify_extras(&self, _c: &ConversationId) -> NotifyExtras {
        NotifyExtras::default()
    }
    fn set_notify_extras(&mut self, _c: ConversationId, _e: NotifyExtras, _cx: &mut App) {}
    /// The conversation is a channel (public or private): Mute reads "Mute
    /// channel" then.
    fn is_channel(&self, _c: &ConversationId) -> bool {
        false
    }
    /// The zone and clock the pause times are read and shown in.
    fn notify_config(&self, _cx: &App) -> SendLaterConfig {
        SendLaterConfig {
            presets: Vec::new(),
            zone: TimeZone::system(),
            clock: settings::Clock::H24,
            server: false,
        }
    }
}

/// "Paused until 15:30", "... until tomorrow 09:00", or with the date.
pub fn paused_text(ends: &DndEnds, cfg: &SendLaterConfig, l: &i18n::Localizer) -> String {
    let hc = crate::message_row::hour_cycle(cfg.clock);
    let time = l.time(ends.at.timestamp(), &cfg.zone, hc);
    match ends.day {
        DndDay::Today => t!(l, "notify-paused-today", time = time).into_owned(),
        DndDay::Tomorrow => t!(l, "notify-paused-tomorrow", time = time).into_owned(),
        DndDay::On(_) => {
            let when = l.date_time(ends.at.timestamp(), &cfg.zone, hc);
            t!(l, "notify-paused-date", when = when).into_owned()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// The pause controls (and the host's extra entries).
    Workspace,
    Conversation(ConversationId),
    /// Only the host's entries (details, pop out): the conversation's More menu.
    Actions(ConversationId),
    /// A sidebar row's menu: the host's entries around the notification rows
    /// (Notifications opens the levels, then Mute).
    Row(ConversationId),
}

/// A row of a row menu the arrows move through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nav {
    /// A host entry, by its index.
    Extra(usize),
    /// An entry of the open host submenu, by its index in it.
    Child(usize),
    /// Notifications: opens the levels.
    Levels,
    Mute,
    Level(NotifyLevel),
    /// The conversation menu's thread replies switch.
    Threads,
    /// The conversation menu's Sound row: opens its choices.
    Sound,
    /// "Mute for 1 hour".
    MuteHour,
    /// A Sound choice: the settings sound (`true`) or none.
    SoundChoice(bool),
}

/// The levels drawn as radios, in the board's order. `Default` is not one of
/// them: the radio of the level it stands for carries a "Default" tag.
pub const RADIO_LEVELS: [NotifyLevel; 3] = [
    NotifyLevel::All,
    NotifyLevel::Mentions,
    NotifyLevel::Nothing,
];

/// The level [`NotifyLevel::Default`] stands for: the `notifications.desktop`
/// setting (Mentions when no settings store is installed).
pub fn default_level(cx: &App) -> NotifyLevel {
    let desktop = cx
        .try_global::<settings::SettingsStore>()
        .map(|s| s.current().notifications.desktop);
    match desktop {
        Some(settings::DesktopNotifications::All) => NotifyLevel::All,
        Some(settings::DesktopNotifications::None) => NotifyLevel::Nothing,
        _ => NotifyLevel::Mentions,
    }
}

/// What a host entry does when chosen.
pub type ExtraAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// A keymap binding ("cmd-shift-o") for a menu hint.
pub fn display_binding(binding: &str, mac: bool) -> String {
    let parts: Vec<&str> = binding.split('-').collect();
    let (key, mods) = parts.split_last().map_or(("", &[][..]), |(k, m)| (*k, m));
    let key = if key.chars().count() == 1 {
        key.to_uppercase()
    } else {
        key.to_string()
    };
    let name = |m: &str| -> String {
        match (mac, m) {
            (true, "cmd") => crate::keycap::COMMAND.into(),
            (true, "shift") => crate::keycap::SHIFT.into(),
            (true, "alt") => crate::keycap::OPTION.into(),
            (true, "ctrl") => crate::keycap::CONTROL.into(),
            // Off macOS the keymap's own words, capitalised ("ctrl" is "Ctrl").
            (_, other) => {
                let mut cs = other.chars();
                cs.next()
                    .map(|f| f.to_uppercase().chain(cs).collect())
                    .unwrap_or_default()
            }
        }
    };
    let mods: Vec<String> = mods.iter().map(|m| name(m)).collect();
    if mac {
        format!("{}{key}", mods.concat())
    } else {
        mods.into_iter().chain([key]).collect::<Vec<_>>().join("+")
    }
}

/// An entry the host adds below the notification controls.
#[derive(Clone)]
pub struct MenuExtra {
    pub label: SharedString,
    pub action: ExtraAction,
    /// Drawn before the label (an icon column instead of the tick column).
    pub icon: Option<IconName>,
    /// In a [`MenuKind::Row`] menu: below the notification rows, not above.
    pub after: bool,
    /// The entry's key binding, shown right-aligned (only a real one).
    pub shortcut: Option<SharedString>,
    /// A step that cannot easily be undone (leave, archive): danger text.
    pub danger: bool,
    /// A divider above the entry, to set it apart.
    pub divider_before: bool,
    /// Entries that open beside this one instead of it running `action`.
    pub submenu: Vec<MenuExtra>,
}

impl MenuExtra {
    pub fn new(label: impl Into<SharedString>, action: ExtraAction) -> Self {
        Self {
            label: label.into(),
            action,
            icon: None,
            after: false,
            shortcut: None,
            danger: false,
            divider_before: false,
            submenu: Vec::new(),
        }
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn divider_before(mut self) -> Self {
        self.divider_before = true;
        self
    }

    /// The binding as the keymap writes it ("cmd-shift-o"); shown as glyphs
    /// on macOS (⌘⇧O) and as words elsewhere (Ctrl+Shift+O).
    pub fn shortcut(mut self, binding: Option<SharedString>) -> Self {
        self.shortcut = binding.map(|b| display_binding(&b, cfg!(target_os = "macos")).into());
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn with_submenu(mut self, entries: Vec<MenuExtra>) -> Self {
        self.submenu = entries;
        self
    }

    pub fn after_notifications(mut self) -> Self {
        self.after = true;
        self
    }
}

/// What the menu draws that can change under it. A leaving menu keeps the last
/// one, so its rows stay as they were at close.
#[derive(Clone)]
struct Shown {
    can_pause: bool,
    /// The paused line, while notifications are paused.
    paused: Option<String>,
    pause_rows: Vec<PauseRow>,
    prefs: ConversationPrefs,
    extras: NotifyExtras,
    muted: bool,
    /// The row the arrows marked.
    marked: Option<Nav>,
}

pub struct NotifyMenu<S: NotifyControls + 'static> {
    session: Entity<S>,
    kind: MenuKind,
    extra: Vec<MenuExtra>,
    custom: Option<Entity<TextInput>>,
    /// A row menu without the Notifications row (Mute stays).
    no_levels: bool,
    /// A row menu showing the notification levels instead of its entries.
    levels_open: bool,
    /// The row the arrows marked: an index into [`Self::nav`].
    highlight: Option<usize>,
    /// The Sound choices are shown in a submenu beside the Sound row.
    sound_open: bool,
    /// The host's open or close motion this frame, see [`Self::set_fade`].
    fade: Option<PopupSample>,
    /// What the last frame that was not leaving drew.
    shown: Option<Shown>,
    /// The sound the Sound choices mark, kept while they fade out.
    sound_off_shown: bool,
    /// The Sound row's window bounds, recorded while it paints: the
    /// submenu attaches to them.
    sound_row: SubmenuAnchor,
    /// The Notifications row, for the levels submenu.
    levels_row: SubmenuAnchor,
    /// The host entry whose submenu is open, and each host row's window bounds.
    extra_open: Option<usize>,
    /// The entry whose submenu was last open, drawn while it fades out.
    extra_shown: Option<usize>,
    extra_anchors: Vec<SubmenuAnchor>,
    /// The open submenu's panel, which hangs outside the menu's bounds.
    sub_panel: SubmenuAnchor,
    focus: FocusHandle,
    _sub: Option<gpui::Subscription>,
    /// Redraws the switches when the session applies a change.
    _observe: gpui::Subscription,
}

/// The length of "Mute for 1 hour".
pub const MUTE_FOR_SECS: i64 = 3600;

impl<S: NotifyControls + 'static> EventEmitter<DismissEvent> for NotifyMenu<S> {}

impl<S: NotifyControls + 'static> Focusable for NotifyMenu<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: NotifyControls + 'static> NotifyMenu<S> {
    pub fn new(
        session: Entity<S>,
        kind: MenuKind,
        extra: Vec<MenuExtra>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&session, |_, _, cx| cx.notify());
        let this = Self {
            session,
            kind,
            extra_anchors: extra.iter().map(|_| SubmenuAnchor::default()).collect(),
            extra,
            custom: None,
            no_levels: false,
            levels_open: false,
            highlight: None,
            sound_open: false,
            fade: None,
            shown: None,
            sound_off_shown: false,
            sound_row: SubmenuAnchor::default(),
            levels_row: SubmenuAnchor::default(),
            extra_open: None,
            extra_shown: None,
            sub_panel: SubmenuAnchor::default(),
            focus: cx.focus_handle(),
            _sub: None,
            _observe: observe,
        };
        window.focus(&this.focus, cx);
        this
    }

    pub fn kind(&self) -> &MenuKind {
        &self.kind
    }

    /// Opens the submenu of the host entry at `ix`.
    pub fn open_submenu(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.set_extra_open(Some(ix), cx);
    }

    /// The labels of the submenu of the host entry at `ix`.
    pub fn submenu_labels(&self, ix: usize) -> Vec<SharedString> {
        self.extra.get(ix).map_or_else(Vec::new, |e| {
            e.submenu.iter().map(|s| s.label.clone()).collect()
        })
    }

    /// Whether a window point is on the open submenu: a press there is not
    /// a press outside the menu.
    pub fn in_submenu(&self, p: &gpui::Point<gpui::Pixels>) -> bool {
        (self.sound_open || self.levels_open || self.extra_open.is_some())
            && self.sub_panel.contains(p)
    }

    /// The extra entries' labels, in order.
    pub fn extra_labels(&self) -> Vec<SharedString> {
        self.extra.iter().map(|e| e.label.clone()).collect()
    }

    fn rows(&self, cx: &App) -> Vec<PauseRow> {
        let cfg = self.session.read(cx).notify_config(cx);
        let now = crate::now(cx).to_zoned_datetime(cfg.zone);
        pause_rows(&now, cfg.clock, cx.localizer())
    }

    fn read_shown(&self, cx: &App) -> Shown {
        let session = self.session.read(cx);
        let can_pause = session.can_pause();
        let cfg = session.notify_config(cx);
        Shown {
            can_pause,
            paused: self
                .paused(cx)
                .map(|ends| paused_text(&ends, &cfg, cx.localizer())),
            pause_rows: self.rows(cx),
            prefs: self.prefs(cx).map(|(_, p)| p).unwrap_or_default(),
            extras: self.extras(cx).map(|(_, e)| e).unwrap_or_default(),
            muted: self.muted_now(cx),
            marked: self.highlighted(cx),
        }
    }

    /// The paused state to show, if notifications are paused now.
    pub fn paused(&self, cx: &App) -> Option<DndEnds> {
        let s = self.session.read(cx);
        let cfg = s.notify_config(cx);
        s.paused(crate::now_secs(cx), &cfg.zone)
    }

    /// Chooses row `ix` of the pause menu: pauses, or opens the custom field.
    pub fn choose_pause(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows(cx).into_iter().nth(ix) else {
            return;
        };
        match (row.choice, row.minutes) {
            (PauseChoice::Custom, _) => self.begin_custom(window, cx),
            (_, Some(m)) => {
                self.session.update(cx, |s, cx| s.pause(m, cx));
                cx.emit(DismissEvent);
            }
            _ => {}
        }
    }

    fn begin_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(TextInput::new);
        let l = cx.localizer();
        let ph = t!(l, "notify-pause-custom-placeholder").into_owned();
        input.update(cx, |i, _| i.set_placeholder(ph));
        self._sub = Some(cx.observe(&input, |_, _, cx| cx.notify()));
        let handle = input.read(cx).focus_handle(cx);
        self.custom = Some(input);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The custom duration typed so far, in minutes, if it is valid.
    pub fn custom_minutes(&self, cx: &App) -> Option<u32> {
        parse_custom_minutes(self.custom.as_ref()?.read(cx).text())
    }

    /// Sets the custom field (a test hook; the field is typed into in the app).
    pub fn set_custom(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(i) = &self.custom {
            i.update(cx, |i, cx| i.set_text(text, cx));
        }
    }

    /// Pauses for the custom duration when it is valid.
    pub fn submit_custom(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.custom_minutes(cx) {
            self.session.update(cx, |s, cx| s.pause(m, cx));
            cx.emit(DismissEvent);
        }
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| s.resume(cx));
        cx.emit(DismissEvent);
    }

    fn prefs(&self, cx: &App) -> Option<(ConversationId, ConversationPrefs)> {
        let (MenuKind::Conversation(c) | MenuKind::Row(c)) = &self.kind else {
            return None;
        };
        Some((c.clone(), self.session.read(cx).conversation_prefs(c)))
    }

    /// Sets the conversation's level (the mute flag is kept). Choosing the
    /// level the settings default to stores `Default`, so the conversation
    /// keeps following the setting.
    pub fn choose_level(&mut self, level: NotifyLevel, cx: &mut Context<Self>) {
        let level = if level == default_level(cx) {
            NotifyLevel::Default
        } else {
            level
        };
        if let Some((c, p)) = self.prefs(cx) {
            let next = with_level(p, level);
            self.session
                .update(cx, |s, cx| s.set_conversation_prefs(c, next, cx));
        }
        cx.emit(DismissEvent);
    }

    /// The conversation's Parla-side extras.
    fn extras(&self, cx: &App) -> Option<(ConversationId, NotifyExtras)> {
        let (MenuKind::Conversation(c) | MenuKind::Row(c)) = &self.kind else {
            return None;
        };
        Some((c.clone(), self.session.read(cx).notify_extras(c)))
    }

    /// "Mute channel" / "Unmute channel" for a channel, "... conversation"
    /// otherwise.
    fn mute_label(&self, muted: bool, cx: &App) -> String {
        let channel = match &self.kind {
            MenuKind::Conversation(c) | MenuKind::Row(c) => self.session.read(cx).is_channel(c),
            _ => false,
        };
        let l = cx.localizer();
        match (channel, muted) {
            (true, true) => t!(l, "notify-unmute-channel"),
            (true, false) => t!(l, "notify-mute-channel"),
            (false, true) => t!(l, "notify-unmute"),
            (false, false) => t!(l, "notify-mute"),
        }
        .into_owned()
    }

    /// Muted now: the flag, or a timed mute that has not run out.
    pub fn muted_now(&self, cx: &App) -> bool {
        let flag = self.prefs(cx).is_some_and(|(_, p)| p.muted);
        let timed = self
            .extras(cx)
            .is_some_and(|(_, e)| e.muted_at(crate::now_secs(cx)));
        flag || timed
    }

    /// Flips the mute (the level is kept): unmutes when muted by the flag or
    /// a timed mute, mutes otherwise.
    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let was_muted = self.muted_now(cx);
        if let Some((c, p)) = self.prefs(cx) {
            let next = ConversationPrefs {
                muted: !was_muted,
                ..p
            };
            // A timed mute alone leaves the flag as it is: no write then.
            if next.muted != p.muted {
                self.session
                    .update(cx, |s, cx| s.set_conversation_prefs(c, next, cx));
            }
        }
        if was_muted && let Some((c, e)) = self.extras(cx).filter(|(_, e)| e.mute_until.is_some()) {
            let next = NotifyExtras {
                mute_until: None,
                ..e
            };
            self.session
                .update(cx, |s, cx| s.set_notify_extras(c, next, cx));
        }
        cx.emit(DismissEvent);
    }

    /// Mutes the conversation for an hour: a stored deadline, one timer.
    pub fn mute_for_hour(&mut self, cx: &mut Context<Self>) {
        if let Some((c, e)) = self.extras(cx) {
            let next = NotifyExtras {
                mute_until: Some(crate::now_secs(cx) + MUTE_FOR_SECS),
                ..e
            };
            self.session
                .update(cx, |s, cx| s.set_notify_extras(c, next, cx));
        }
        cx.emit(DismissEvent);
    }

    /// Turns replies in followed threads on or off for the conversation.
    pub fn toggle_thread_replies(&mut self, cx: &mut Context<Self>) {
        if let Some((c, e)) = self.extras(cx) {
            let next = NotifyExtras {
                threads_off: !e.threads_off,
                ..e
            };
            self.session
                .update(cx, |s, cx| s.set_notify_extras(c, next, cx));
        }
    }

    /// The host's [`motion::popup`] sample: the host fades the panel, the
    /// submenus follow it, and a leaving menu takes no keys.
    pub fn set_fade(&mut self, fade: PopupSample, cx: &mut Context<Self>) {
        if self.fade != Some(fade) {
            self.fade = Some(fade);
            cx.notify();
        }
    }

    /// Shows or hides the Sound choices.
    pub fn toggle_sound_choices(&mut self, cx: &mut Context<Self>) {
        self.set_sound_open(!self.sound_open, cx);
    }

    /// Opens or closes the Sound submenu. Open, the mark (when the arrows
    /// had one) goes on the chosen choice; closed, back on the Sound row.
    fn set_sound_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.sound_open == open {
            return;
        }
        let marked = self.highlight.is_some();
        self.sound_open = open;
        if marked {
            let want = if open {
                let off = self.extras(cx).is_some_and(|(_, e)| e.sound_off);
                Nav::SoundChoice(!off)
            } else {
                Nav::Sound
            };
            self.highlight = self.nav(cx).iter().position(|n| *n == want);
        }
        cx.notify();
    }

    /// Whether the Sound choices are shown.
    pub fn sound_choices_open(&self) -> bool {
        self.sound_open
    }

    /// Picks the conversation's sound: the settings sound (`on`) or none.
    pub fn choose_sound(&mut self, on: bool, cx: &mut Context<Self>) {
        self.set_sound_open(false, cx);
        if self.extras(cx).is_some_and(|(_, e)| e.sound_off == on) {
            self.toggle_sound(cx);
        }
        cx.notify();
    }

    /// Turns the conversation's notification sound on or off.
    pub fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        if let Some((c, e)) = self.extras(cx) {
            let next = NotifyExtras {
                sound_off: !e.sound_off,
                ..e
            };
            self.session
                .update(cx, |s, cx| s.set_notify_extras(c, next, cx));
        }
    }

    /// One host entry, with its icon when it has one, and the divider above
    /// it when it asks for one.
    fn extra_rows(&self, ix: usize, e: &MenuExtra, out: &mut Vec<AnyElement>, cx: &Context<Self>) {
        let marked = self.shown.as_ref().and_then(|s| s.marked) == Some(Nav::Extra(ix));
        let exposed = !self.fade.is_some_and(|f| f.leaving);
        if e.divider_before {
            out.push(
                div()
                    .debug_selector(move || format!("notify-extra-divider-{ix}"))
                    .child(separator(cx))
                    .into_any_element(),
            );
        }
        let id = format!("notify-extra-{ix}");
        let label = e.label.to_string();
        let danger = e.danger.then(|| cx.theme().status().error);
        let shortcut = e.shortcut.clone();
        let opens = !e.submenu.is_empty();
        let open = self.extra_open == Some(ix);
        let row = match e.icon {
            Some(icon) => icon_item_tinted(id, icon, label, None, opens, danger, exposed, cx)
                .children(shortcut.map(|s| {
                    div()
                        .debug_selector(move || format!("notify-extra-shortcut-{ix}"))
                        .flex_none()
                        .child(
                            crate::keycap::kbd(
                                s,
                                cx.theme().colors().border,
                                parla_tokens(cx.theme()).text_subtle,
                                cx,
                            )
                            .bg(cx.theme().colors().surface_background),
                        )
                })),
            None => item(id, label, false, exposed, cx).when_some(danger, |d, c| d.text_color(c)),
        };
        let active = cx.theme().colors().element_active;
        out.push(
            row.when(opens, |d| {
                d.aria_expanded(open)
                    .relative()
                    // Painted while closed, so the submenu opens in place.
                    .children(self.extra_anchors.get(ix).map(SubmenuAnchor::probe))
            })
            .when(marked || open, |d| d.bg(active))
            .on_click(cx.listener(move |this, _, window, cx| this.run_extra(ix, window, cx)))
            .into_any_element(),
        );
    }

    /// A submenu's rows plus the probe that records its panel.
    fn probed(&self, mut rows: Vec<AnyElement>) -> Vec<AnyElement> {
        rows.push(self.sub_panel.probe().into_any_element());
        rows
    }

    /// The rows of an open host submenu.
    fn child_rows(
        &self,
        entries: &[MenuExtra],
        exposed: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let marked = self.highlighted(cx);
        let active = cx.theme().colors().element_active;
        entries
            .iter()
            .enumerate()
            .map(|(ix, e)| {
                item(
                    format!("notify-sub-extra-{ix}"),
                    e.label.to_string(),
                    false,
                    exposed,
                    cx,
                )
                .when(marked == Some(Nav::Child(ix)), |d| d.bg(active))
                .on_click(cx.listener(move |this, _, window, cx| this.run_child(ix, window, cx)))
                .into_any_element()
            })
            .collect()
    }

    /// A row menu: switches to the notification levels (`true`) or back.
    pub fn show_levels(&mut self, open: bool, cx: &mut Context<Self>) {
        self.levels_open = open;
        self.extra_open = None;
        // Into the levels unmarked; back out on the Notifications row.
        self.highlight = None;
        if !open {
            self.highlight = self.nav(cx).iter().position(|n| *n == Nav::Levels);
        }
        cx.notify();
    }

    /// Leaves the Notifications row out of a row menu (a direct message's
    /// title menu); Mute stays.
    pub fn hide_levels(&mut self, cx: &mut Context<Self>) {
        self.no_levels = true;
        self.highlight = None;
        cx.notify();
    }

    /// The rows the arrows move through, in the order drawn: a row menu's
    /// entries and notification rows, or its levels while they are open.
    /// Other menus have none.
    fn nav(&self, cx: &App) -> Vec<Nav> {
        let extras = |after: bool| {
            self.extra
                .iter()
                .enumerate()
                .filter(move |(_, e)| e.after == after)
                .map(|(ix, _)| Nav::Extra(ix))
        };
        if let Some(e) = self.extra_open.and_then(|ix| self.extra.get(ix)) {
            return (0..e.submenu.len()).map(Nav::Child).collect();
        }
        if matches!(self.kind, MenuKind::Conversation(_)) {
            if self.sound_open {
                return vec![Nav::SoundChoice(true), Nav::SoundChoice(false)];
            }
            let muted = self.muted_now(cx);
            return RADIO_LEVELS
                .into_iter()
                .map(Nav::Level)
                .chain([Nav::Threads, Nav::Sound])
                .chain((!muted).then_some(Nav::MuteHour))
                .chain([Nav::Mute])
                .chain((0..self.extra.len()).map(Nav::Extra))
                .collect();
        }
        if !matches!(self.kind, MenuKind::Row(_)) {
            return Vec::new();
        }
        if self.levels_open {
            return RADIO_LEVELS.into_iter().map(Nav::Level).collect();
        }
        extras(false)
            .chain((!self.no_levels).then_some(Nav::Levels))
            .chain([Nav::Mute])
            .chain(extras(true))
            .collect()
    }

    /// The row the arrows marked, if any.
    fn highlighted(&self, cx: &App) -> Option<Nav> {
        self.highlight.and_then(|i| self.nav(cx).get(i).copied())
    }

    /// Moves the mark `by` rows, wrapping round; the first press marks the
    /// first (down) or the last (up) row.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.nav(cx).len() as isize;
        if n == 0 {
            return;
        }
        let next = match self.highlight {
            None if by > 0 => 0,
            None => n - 1,
            Some(i) => (i as isize + by).rem_euclid(n),
        };
        self.highlight = Some(next as usize);
        cx.notify();
    }

    /// Enter: runs the marked row; without one, submits the custom pause.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.highlighted(cx) {
            Some(Nav::Extra(ix)) => self.run_extra(ix, window, cx),
            Some(Nav::Child(ix)) => self.run_child(ix, window, cx),
            Some(Nav::Levels) => self.show_levels(true, cx),
            Some(Nav::Mute) => self.toggle_mute(cx),
            Some(Nav::Level(level)) => self.choose_level(level, cx),
            Some(Nav::Threads) => self.toggle_thread_replies(cx),
            Some(Nav::Sound) => self.set_sound_open(true, cx),
            Some(Nav::MuteHour) => self.mute_for_hour(cx),
            Some(Nav::SoundChoice(on)) => self.choose_sound(on, cx),
            None => self.submit_custom(cx),
        }
    }

    /// True while a row menu shows the notification levels.
    pub fn levels_open(&self) -> bool {
        self.levels_open
    }

    /// Opens or closes the submenu of the host entry at `ix`. With the
    /// arrows, the mark goes to its first entry and back to the row.
    fn set_extra_open(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        let marked = self.highlight.is_some();
        let was = std::mem::replace(&mut self.extra_open, ix);
        self.levels_open = false;
        self.highlight = match (marked, ix, was) {
            (true, Some(_), _) => Some(0),
            (true, None, Some(was)) => self.nav(cx).iter().position(|n| *n == Nav::Extra(was)),
            _ => None,
        };
        cx.notify();
    }

    fn run_child(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.extra_open.and_then(|p| self.extra.get(p));
        if let Some(e) = open.and_then(|e| e.submenu.get(ix)).cloned() {
            (e.action)(window, cx);
        }
        cx.emit(DismissEvent);
    }

    /// Whether the entry at `ix` opens a submenu.
    fn opens_submenu(&self, ix: usize) -> bool {
        self.extra.get(ix).is_some_and(|e| !e.submenu.is_empty())
    }

    fn run_extra(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.opens_submenu(ix) {
            let next = (self.extra_open != Some(ix)).then_some(ix);
            return self.set_extra_open(next, cx);
        }
        if let Some(e) = self.extra.get(ix).cloned() {
            (e.action)(window, cx);
        }
        cx.emit(DismissEvent);
    }
}

/// One selectable row: 34 px, 6 px radius, the hover fill on pointer; the
/// chosen one sits on the soft accent with a check.
fn item(
    id: impl Into<SharedString>,
    label: String,
    checked: bool,
    exposed: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    // On the raised ground `element_hover` equals the ground in Parla Dark and
    // `element_selected` equals `accent_soft` in Parla Light, so the hover
    // uses the active fill.
    let hover = colors.element_active;
    let id: SharedString = id.into();
    let sel = id.to_string();
    div()
        .id(id)
        .debug_selector(move || sel)
        .when(exposed, |d| {
            d.role(gpui::Role::MenuItem).aria_label(label.clone())
        })
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_5)
        .px(themes::metrics::SPACE_4)
        .h(themes::metrics::text_rows(
            themes::metrics::layout_row_cozy(),
            &[themes::metrics::font_size_md()],
        ))
        .rounded(themes::metrics::radius_sm())
        .cursor_pointer()
        .when(!checked, |d| d.hover(move |d| d.bg(hover)))
        .when(checked, |d| {
            d.bg(colors.accent_soft)
                .text_color(tokens.accent_soft_text)
                .font_weight(themes::metrics::font_weight_semibold())
        })
        .child(
            div()
                .w(themes::metrics::SPACE_5)
                .text_color(if checked {
                    tokens.accent_soft_text
                } else {
                    colors.text_accent
                })
                .children(checked.then(|| {
                    Icon::new(IconName::Check)
                        .size(themes::metrics::ICON_SIZE_SM)
                        .color(tokens.accent_soft_text)
                })),
        )
        .child(div().flex_1().ellipsize().child(label))
}

/// One level of the radio group (the board's `.radio-mi`): a 16 px circle,
/// a thick accent ring when chosen on the soft accent; `tag` is a muted note
/// at the right ("Default").
pub(crate) fn radio_item(
    id: impl Into<SharedString>,
    label: String,
    checked: bool,
    tag: Option<String>,
    exposed: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let hover = colors.element_active;
    let id: SharedString = id.into();
    let sel = id.to_string();
    let radio = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(themes::metrics::SPACE_6)
        .rounded(themes::metrics::radius_full())
        .map(|d| {
            if checked {
                // The ring: an accent disc with the row's ground in the middle.
                d.bg(colors.element_background).child(
                    div()
                        .size(themes::metrics::SPACE_3)
                        .rounded(themes::metrics::radius_full())
                        .bg(colors.accent_soft),
                )
            } else {
                d.border(themes::metrics::border_width_hairline())
                    .border_color(colors.border_strong)
            }
        });
    div()
        .id(id)
        .debug_selector(move || sel)
        .when(exposed, |d| {
            d.role(gpui::Role::MenuItemRadio)
                .aria_label(label.clone())
                .aria_toggled(if checked {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
        })
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_5)
        .px(themes::metrics::SPACE_4)
        .h(themes::metrics::text_rows(
            themes::metrics::layout_row_cozy(),
            &[themes::metrics::font_size_md()],
        ))
        .rounded(themes::metrics::radius_sm())
        .cursor_pointer()
        .when(!checked, |d| d.hover(move |d| d.bg(hover)))
        .when(checked, |d| {
            d.bg(colors.accent_soft)
                .text_color(tokens.accent_soft_text)
                .font_weight(themes::metrics::font_weight_semibold())
        })
        .child(radio)
        .child(div().flex_1().ellipsize().child(label))
        .children(tag.map(|t| {
            div()
                .text_size(themes::metrics::font_size_xs())
                .font_weight(themes::metrics::font_weight_medium())
                .child(t)
        }))
}

/// The level radios: the conversation's level (the one `Default` stands for
/// when it follows the setting) is chosen, the setting's level is tagged.
fn level_radios<S: NotifyControls + 'static>(
    current: NotifyLevel,
    marked: Option<NotifyLevel>,
    exposed: bool,
    out: &mut Vec<AnyElement>,
    cx: &Context<NotifyMenu<S>>,
) {
    let active = cx.theme().colors().element_active;
    let default = default_level(cx);
    let chosen = if current == NotifyLevel::Default {
        default
    } else {
        current
    };
    let l = cx.localizer();
    let tag = t!(l, "notify-level-default").into_owned();
    for (ix, level) in RADIO_LEVELS.into_iter().enumerate() {
        let label = level_label(level, l);
        out.push(
            radio_item(
                format!("notify-level-{ix}"),
                label,
                chosen == level,
                (level == default).then(|| tag.clone()),
                exposed,
                cx,
            )
            .when(marked == Some(level) && chosen != level, |d| d.bg(active))
            .on_click(cx.listener(move |this, _, _, cx| this.choose_level(level, cx)))
            .into_any_element(),
        );
    }
}

/// An entry with an icon column (the row menu's layout); `trailing` is a
/// muted value at the right, `chevron` marks a drill-in.
fn icon_item(
    id: impl Into<SharedString>,
    icon: IconName,
    label: String,
    trailing: Option<String>,
    chevron: bool,
    exposed: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    icon_item_tinted(id, icon, label, trailing, chevron, None, exposed, cx)
}

/// [`icon_item`] with the label and icon in `tint` (danger entries).
#[allow(clippy::too_many_arguments)]
pub(crate) fn icon_item_tinted(
    id: impl Into<SharedString>,
    icon: IconName,
    label: String,
    trailing: Option<String>,
    chevron: bool,
    tint: Option<gpui::Hsla>,
    exposed: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let colors = cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let hover = colors.element_active;
    let id: SharedString = id.into();
    let sel = id.to_string();
    let icon_sel = format!("{sel}-icon");
    div()
        .id(id)
        .debug_selector(move || sel)
        .when(exposed, |d| {
            d.role(gpui::Role::MenuItem).aria_label(label.clone())
        })
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_5)
        .px(themes::metrics::SPACE_4)
        .h(themes::metrics::text_rows(
            themes::metrics::layout_row_cozy(),
            &[themes::metrics::font_size_md()],
        ))
        .rounded(themes::metrics::radius_sm())
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .when_some(tint, |d, c| d.text_color(c))
        .child(
            div()
                .flex_none()
                .debug_selector(move || icon_sel)
                .child(Icon::new(icon).color(tint.unwrap_or(colors.text_muted))),
        )
        .child(div().flex_1().ellipsize().child(label))
        .children(trailing.map(|t| {
            div()
                .text_size(themes::metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(crate::keycap::glyph_row(
                    &t.into(),
                    themes::metrics::ICON_SIZE_SM,
                    tokens.text_subtle,
                    cx,
                ))
        }))
        .when(chevron, |d| {
            d.child(
                Icon::new(IconName::ChevRight)
                    .size(themes::metrics::ICON_SIZE_SM)
                    .color(tokens.text_subtle),
            )
        })
}

/// A row with an icon, a label (and a hint under it) and an on/off switch.
fn switch_item(
    id: &'static str,
    icon: IconName,
    label: String,
    hint: Option<String>,
    on: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let colors = cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let hover = colors.element_active;
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_5)
        .px(themes::metrics::SPACE_4)
        .min_h(themes::metrics::layout_row_cozy())
        .py(themes::metrics::SPACE_2)
        .rounded(themes::metrics::radius_sm())
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .child(Icon::new(icon).color(colors.text_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(label)
                .children(hint.map(|h| {
                    div()
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(h)
                })),
        )
        .child(crate::settings_controls::switch(
            format!("{id}-switch"),
            on,
            colors,
            tokens.switch_thumb,
        ))
}

/// The Sound row: an icon, the label and a small dropdown button naming
/// the conversation's sound (the board's "Subtle ▾").
fn sound_item(
    value: String,
    label: String,
    open: bool,
    row: &SubmenuAnchor,
    exposed: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let colors = cx.theme().colors();
    let hover = colors.element_active;
    div()
        .id("notify-sound")
        .debug_selector(|| "notify-sound".into())
        .when(exposed, |d| {
            d.role(gpui::Role::MenuItem)
                .aria_label(label.clone())
                .aria_expanded(open)
        })
        .relative()
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_5)
        .px(themes::metrics::SPACE_4)
        .h(themes::metrics::text_rows(
            themes::metrics::layout_row_cozy(),
            &[themes::metrics::font_size_md()],
        ))
        .rounded(themes::metrics::radius_sm())
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        // Records the row's window bounds for the submenu to attach to.
        .child(row.probe())
        .child(Icon::new(IconName::Volume).color(colors.text_muted))
        .child(div().flex_1().ellipsize().child(label))
        .child(
            div()
                .debug_selector(|| "notify-sound-value".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(themes::metrics::SPACE_2)
                .h(themes::metrics::ruled_rows(
                    themes::metrics::LAYOUT_MENU_ROW,
                    &[themes::metrics::font_size_xs()],
                    themes::metrics::border_width_hairline() * 2.0,
                ))
                .px(themes::metrics::SPACE_4)
                .rounded(themes::metrics::radius_sm())
                .border(themes::metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.surface_background)
                .text_size(themes::metrics::font_size_xs())
                .font_weight(themes::metrics::font_weight_medium())
                .child(value)
                .child(
                    Icon::new(IconName::ChevDown)
                        .size(themes::metrics::ICON_SIZE_SM)
                        .color(colors.text_muted),
                ),
        )
}

/// A small caption over a group of rows.
fn heading(label: String, cx: &App) -> AnyElement {
    let tokens = parla_tokens(cx.theme());
    div()
        .px(themes::metrics::SPACE_4)
        .pt(themes::metrics::SPACE_4)
        .pb(themes::metrics::SPACE_2)
        .text_size(themes::metrics::font_size_2xs())
        .font_weight(themes::metrics::font_weight_semibold())
        .text_color(tokens.text_subtle)
        .child(label.to_uppercase())
        .into_any_element()
}

fn separator(cx: &App) -> AnyElement {
    div()
        .my(themes::metrics::SPACE_2)
        .mx(themes::metrics::SPACE_3)
        .h(themes::metrics::border_width_hairline())
        .bg(parla_tokens(cx.theme()).border_subtle)
        .into_any_element()
}

impl<S: NotifyControls + 'static> Render for NotifyMenu<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fade = self.fade;
        let leaving = fade.is_some_and(|f| f.leaving);
        // A submenu is drawn deferred, so it takes the host's fade itself.
        let mut with_fade = |id: &'static str, open: bool| {
            motion::popup(id, open, Slide::Right, window, cx).map(|mut s: PopupSample| {
                if let Some(fade) = fade {
                    s.opacity *= fade.opacity;
                    s.leaving |= fade.leaving;
                }
                s
            })
        };
        let levels = with_fade("notify-sub-levels", self.levels_open);
        let sounds = with_fade("notify-sub-sound", self.sound_open);
        let extra_sample = with_fade("notify-sub-extra", self.extra_open.is_some());
        if self.extra_open.is_some() {
            self.extra_shown = self.extra_open;
        }
        let shown = self
            .shown
            .take()
            .filter(|_| leaving)
            .unwrap_or_else(|| self.read_shown(cx));
        self.shown = Some(shown.clone());
        if self.sound_open {
            self.sound_off_shown = shown.extras.sound_off;
        }
        let levels_exposed = !levels.is_some_and(|s| s.leaving);
        let sounds_exposed = !sounds.is_some_and(|s| s.leaving);
        let colors = cx.theme().colors();
        let l = cx.localizer();
        let mut out: Vec<AnyElement> = Vec::new();
        let mut sub: Option<Vec<AnyElement>> = None;
        let mut sound_sub: Option<Vec<AnyElement>> = None;
        match self.kind.clone() {
            MenuKind::Workspace => {
                if shown.can_pause {
                    if let Some(paused) = shown.paused.clone() {
                        out.push(heading(paused, cx));
                        out.push(
                            item(
                                "notify-resume",
                                t!(l, "notify-resume").into_owned(),
                                false,
                                !leaving,
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.resume(cx)))
                            .into_any_element(),
                        );
                    } else {
                        out.push(heading(t!(l, "notify-pause-title").into_owned(), cx));
                        for (ix, row) in shown.pause_rows.iter().enumerate() {
                            out.push(
                                item(
                                    format!("notify-pause-{ix}"),
                                    row.label.clone(),
                                    false,
                                    !leaving,
                                    cx,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose_pause(ix, window, cx)
                                }))
                                .into_any_element(),
                            );
                        }
                        if let Some(input) = &self.custom {
                            let ok = self.custom_minutes(cx).is_some();
                            out.push(
                                div()
                                    .px(themes::metrics::SPACE_4)
                                    .py(themes::metrics::SPACE_2)
                                    .flex()
                                    .flex_col()
                                    .gap(themes::metrics::SPACE_2)
                                    .child(
                                        crate::controls::field_frame(
                                            false,
                                            colors,
                                            themes::parla_tokens(cx.theme()).border_control,
                                        )
                                        .debug_selector(|| "notify-custom-field".into())
                                        .when(!ok, |d| d.border_color(cx.theme().status().error))
                                        .child(input.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(themes::metrics::font_size_xs())
                                            .text_color(colors.text_muted)
                                            .child(t!(l, "notify-pause-custom-hint").into_owned()),
                                    )
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
            MenuKind::Actions(_) => {}
            MenuKind::Row(_) => {
                let prefs = shown.prefs;
                for (ix, e) in self.extra.iter().enumerate().filter(|(_, e)| !e.after) {
                    self.extra_rows(ix, e, &mut out, cx);
                }
                let marked = shown.marked;
                if !self.no_levels {
                    out.push(
                        icon_item(
                            "notify-levels",
                            IconName::Bell,
                            t!(l, "notify-menu-notifications").into_owned(),
                            Some(level_label(prefs.level, l)),
                            true,
                            !leaving,
                            cx,
                        )
                        .aria_expanded(self.levels_open)
                        .relative()
                        .child(self.levels_row.probe())
                        .when(self.levels_open || marked == Some(Nav::Levels), |d| {
                            d.bg(colors.element_active)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            let open = !this.levels_open;
                            this.show_levels(open, cx)
                        }))
                        .into_any_element(),
                    );
                }
                if levels.is_some() {
                    let mut levels = vec![heading(t!(l, "notify-level-title").into_owned(), cx)];
                    let marked = match shown.marked {
                        Some(Nav::Level(level)) => Some(level),
                        _ => None,
                    };
                    level_radios(prefs.level, marked, levels_exposed, &mut levels, cx);
                    sub = Some(levels);
                }
                let label = self.mute_label(prefs.muted, cx);
                let icon = if prefs.muted {
                    IconName::Bell
                } else {
                    IconName::BellOff
                };
                out.push(
                    icon_item("notify-mute", icon, label, None, false, !leaving, cx)
                        .when(marked == Some(Nav::Mute), |d| d.bg(colors.element_active))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx)))
                        .into_any_element(),
                );
                if self.extra.iter().any(|e| e.after) {
                    out.push(separator(cx));
                }
                for (ix, e) in self.extra.iter().enumerate().filter(|(_, e)| e.after) {
                    self.extra_rows(ix, e, &mut out, cx);
                }
            }
            MenuKind::Conversation(_) => {
                let prefs = shown.prefs;
                let marked = shown.marked;
                let active = colors.element_active;
                out.push(heading(t!(l, "notify-level-title").into_owned(), cx));
                let marked_level = match marked {
                    Some(Nav::Level(level)) => Some(level),
                    _ => None,
                };
                level_radios(prefs.level, marked_level, !leaving, &mut out, cx);
                out.push(separator(cx));
                let extras = shown.extras;
                out.push(
                    switch_item(
                        "notify-threads",
                        IconName::Threads,
                        t!(l, "notify-threads").into_owned(),
                        Some(t!(l, "notify-threads-hint").into_owned()),
                        !extras.threads_off,
                        cx,
                    )
                    .when(marked == Some(Nav::Threads), |d| d.bg(active))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_thread_replies(cx)))
                    .into_any_element(),
                );
                // Sound: a small dropdown with the settings sound or none; its
                // choices open as a submenu beside the menu.
                let sound_on = t!(l, "notify-sound-on").into_owned();
                let sound_off = t!(l, "notify-sound-off").into_owned();
                out.push(
                    sound_item(
                        if extras.sound_off {
                            sound_off.clone()
                        } else {
                            sound_on.clone()
                        },
                        t!(l, "notify-sound").into_owned(),
                        self.sound_open,
                        &self.sound_row,
                        !leaving,
                        cx,
                    )
                    .when(self.sound_open || marked == Some(Nav::Sound), |d| {
                        d.bg(active)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sound_choices(cx)))
                    .into_any_element(),
                );
                if sounds.is_some() {
                    let mut choices = Vec::with_capacity(2);
                    for (ix, (on, label)) in [(true, sound_on), (false, sound_off)]
                        .into_iter()
                        .enumerate()
                    {
                        let chosen = self.sound_off_shown != on;
                        choices.push(
                            item(
                                format!("notify-sound-{ix}"),
                                label,
                                chosen,
                                sounds_exposed,
                                cx,
                            )
                            .when(sounds_exposed, |d| {
                                d.role(gpui::Role::MenuItemRadio).aria_toggled(if chosen {
                                    gpui::Toggled::True
                                } else {
                                    gpui::Toggled::False
                                })
                            })
                            .when(marked == Some(Nav::SoundChoice(on)), |d| d.bg(active))
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_sound(on, cx)))
                            .into_any_element(),
                        );
                    }
                    sound_sub = Some(choices);
                }
                out.push(separator(cx));
                let muted = shown.muted;
                if !muted {
                    out.push(
                        icon_item(
                            "notify-mute-hour",
                            IconName::BellOff,
                            t!(l, "notify-mute-hour").into_owned(),
                            None,
                            false,
                            !leaving,
                            cx,
                        )
                        .when(marked == Some(Nav::MuteHour), |d| d.bg(active))
                        .on_click(cx.listener(|this, _, _, cx| this.mute_for_hour(cx)))
                        .into_any_element(),
                    );
                }
                let label = self.mute_label(muted, cx);
                let icon = if muted {
                    IconName::Bell
                } else {
                    IconName::BellOff
                };
                out.push(
                    icon_item("notify-mute", icon, label, None, false, !leaving, cx)
                        .when(marked == Some(Nav::Mute), |d| d.bg(active))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx)))
                        .into_any_element(),
                );
            }
        }
        if !self.extra.is_empty() && !matches!(self.kind, MenuKind::Row(_)) {
            if !out.is_empty() {
                out.push(separator(cx));
            }
            for (ix, e) in self.extra.iter().enumerate() {
                self.extra_rows(ix, e, &mut out, cx);
            }
        }
        let root = div().id("notify-menu-root");
        // A menu fading out in its host takes no keys.
        let root = if leaving {
            root
        } else {
            root.key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
                .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
                .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.step(-1, cx)))
                .on_action(
                    cx.listener(|this, _: &SelectRight, _, cx| match this.highlighted(cx) {
                        Some(Nav::Sound) => this.set_sound_open(true, cx),
                        Some(Nav::Levels) => this.show_levels(true, cx),
                        Some(Nav::Extra(ix)) if this.opens_submenu(ix) => {
                            this.set_extra_open(Some(ix), cx)
                        }
                        _ => {}
                    }),
                )
                .on_action(cx.listener(|this, _: &SelectLeft, _, cx| {
                    this.set_sound_open(false, cx);
                    if this.levels_open {
                        this.show_levels(false, cx);
                    }
                    if this.extra_open.is_some() {
                        this.set_extra_open(None, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &Dismiss, _, cx| {
                    // Escape steps back out of the Sound choices or the levels
                    // first, then closes.
                    if this.sound_open {
                        this.set_sound_open(false, cx);
                    } else if this.levels_open {
                        this.show_levels(false, cx);
                    } else if this.extra_open.is_some() {
                        this.set_extra_open(None, cx);
                    } else {
                        cx.emit(DismissEvent);
                    }
                }))
        };
        root.child(menu_panel("notify-menu", leaving, out, cx))
            .children(self.extra_shown.zip(extra_sample).and_then(|(ix, sample)| {
                let parent = self.extra.get(ix)?;
                let anchor = self.extra_anchors.get(ix)?;
                let rows = self.child_rows(&parent.submenu, !sample.leaving, cx);
                Some(submenu(
                    "notify-extra-menu",
                    anchor,
                    self.probed(rows),
                    sample,
                    cx.listener(|this, _, _, cx| this.set_extra_open(None, cx)),
                    cx,
                ))
            }))
            .children(sub.zip(levels).map(|(rows, sample)| {
                submenu(
                    "notify-submenu",
                    &self.levels_row,
                    self.probed(rows),
                    sample,
                    cx.listener(|this, _, _, cx| this.show_levels(false, cx)),
                    cx,
                )
            }))
            .children(sound_sub.zip(sounds).map(|(rows, sample)| {
                submenu(
                    "notify-sound-menu",
                    &self.sound_row,
                    self.probed(rows),
                    sample,
                    cx.listener(|this, _, _, cx| this.set_sound_open(false, cx)),
                    cx,
                )
            }))
    }
}
