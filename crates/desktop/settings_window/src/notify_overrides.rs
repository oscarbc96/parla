//! Settings, Notifications: the per-conversation overrides table and the
//! default sound's tiles (the SettingsNotifications board). The table reads
//! the levels and sounds the conversation bell menu writes, from every
//! running session, and writes its edits through the same session calls, so
//! the two views always agree. Nothing here polls: the page redraws on a
//! session's `NotifyPrefs` event.

use components::a11y::Named as _;
use std::rc::Rc;

use components::controls::{IconButtonSize, icon_button_sized};
use components::icon::{Icon, IconName};
use components::settings_controls::{PILL_HEIGHT, pill_trigger, select_below, select_option};
use domain::{ConversationId, ConversationKind, ConversationPrefs, NotifyExtras, NotifyLevel};
use gpui::{App, Context, SharedString, Window, div, prelude::*};
use settings::WorkspaceKey;
use themes::{ActiveTheme as _, metrics};

use super::sound_picker::Picker;
use super::{CallsChange, NotificationsChange, SettingsView};

/// One conversation of the table: where it lives, how it is named and its
/// level, mute and sound in force.
#[derive(Clone, Debug, PartialEq)]
pub struct OverrideRow {
    pub workspace: WorkspaceKey,
    pub workspace_name: SharedString,
    pub conversation: ConversationId,
    pub kind: ConversationKind,
    pub name: SharedString,
    pub prefs: ConversationPrefs,
    pub extras: NotifyExtras,
}

/// Where the table reads its rows and writes its edits: the running
/// sessions in the app, a fixed list in the visual tests.
pub trait OverridesSource {
    /// Every conversation with a custom level, mute or sound, workspace by
    /// workspace in the manager's order, each by name.
    fn rows(&self, cx: &App) -> Vec<OverrideRow>;
    /// Gives the conversation of `row` these prefs and extras.
    fn set(&self, row: &OverrideRow, prefs: ConversationPrefs, extras: NotifyExtras, cx: &mut App);
}

/// No sessions: the table is empty (the host supplies the running ones).
pub struct NoOverrides;

impl OverridesSource for NoOverrides {
    fn rows(&self, _cx: &App) -> Vec<OverrideRow> {
        Vec::new()
    }

    fn set(&self, _: &OverrideRow, _: ConversationPrefs, _: NotifyExtras, _: &mut App) {}
}

/// Which pill's menu is open: the row's conversation and the column.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverrideMenu {
    workspace: WorkspaceKey,
    conversation: ConversationId,
    sound: bool,
}

impl OverrideMenu {
    fn of(row: &OverrideRow, sound: bool) -> Self {
        Self {
            workspace: row.workspace.clone(),
            conversation: row.conversation.clone(),
            sound,
        }
    }
}

/// A choice of the Notify pill's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotifyChoice {
    Level(NotifyLevel),
    Muted,
}

impl NotifyChoice {
    const ALL: [(NotifyChoice, &'static str); 4] = [
        (NotifyChoice::Level(NotifyLevel::All), "all"),
        (NotifyChoice::Level(NotifyLevel::Mentions), "mentions"),
        (NotifyChoice::Level(NotifyLevel::Nothing), "nothing"),
        (NotifyChoice::Muted, "muted"),
    ];

    fn of(p: &ConversationPrefs) -> Self {
        if p.muted {
            Self::Muted
        } else {
            Self::Level(p.level)
        }
    }

    /// `p` after picking this choice: a level unmutes, Muted keeps the level.
    fn apply(self, p: ConversationPrefs) -> ConversationPrefs {
        match self {
            Self::Level(level) => ConversationPrefs {
                level,
                muted: false,
            },
            Self::Muted => ConversationPrefs { muted: true, ..p },
        }
    }

    fn label(self, l: &i18n::Localizer) -> String {
        match self {
            Self::Level(level) => components::conversation_menu::level_label(level, l),
            Self::Muted => t!(l, "settings-overrides-muted").into_owned(),
        }
    }
}

impl SettingsView {
    /// Picks the message sound. An old file's `"sound": "none"` also silences
    /// mentions and the ring (`settings` load), so a pick that turns it on or
    /// off writes both of those first: it changes only the message sound.
    fn set_message_sound(&mut self, id: &str, cx: &mut Context<Self>) {
        let s = self.settings(cx);
        if id == sounds::NONE || s.notifications.sound == sounds::NONE {
            self.apply(
                NotificationsChange::MentionSound(s.notifications.mention_sound),
                cx,
            );
            self.apply(CallsChange::Ringtone(s.calls.ringtone), cx);
        }
        self.apply(NotificationsChange::Sound(id.into()), cx);
    }

    /// Reads and edits the table's rows through `source` instead of the
    /// running sessions (the visual tests).
    pub fn with_notify_overrides(mut self, source: Rc<dyn OverridesSource>) -> Self {
        self.overrides = Some(source);
        self
    }

    /// Opens the Notify menu of the table's row `index`, as a press on its
    /// pill does (the visual tests).
    pub fn open_override_notify_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.overrides_source(cx).rows(cx).get(index) {
            self.override_menu = Some(OverrideMenu::of(row, false));
            cx.notify();
        }
    }

    fn overrides_source(&self, cx: &App) -> Rc<dyn OverridesSource> {
        self.overrides
            .clone()
            .unwrap_or_else(|| crate::host(cx).overrides_source())
    }

    /// The sound pickers: one for messages and one for mentions and direct
    /// messages, each a tile per notification sound and one for None. A tile
    /// picks; its play button previews the sound once (never on its own).
    pub(super) fn sound_tiles(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let n = self.settings(cx).notifications;
        let heading = |text: std::borrow::Cow<'_, str>| {
            div()
                .text_size(metrics::font_size_sm())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text)
                .child(text.into_owned())
        };
        let preview = |_: &mut Self, id: &'static str, cx: &mut Context<Self>| {
            crate::host(cx).preview_sound(id, cx);
        };
        let messages = self.sound_grid(
            Picker {
                sounds: sounds::notification_sounds(),
                current: n.sound,
                default: sounds::DEFAULT_NOTIFICATION,
                select: "settings-sound",
                play: "settings-sound-play",
                none_label: t!(l, "settings-sound-none").into_owned(),
            },
            l,
            cx,
            |v, id, cx| v.set_message_sound(id, cx),
            preview,
        );
        let mentions = self.sound_grid(
            Picker {
                sounds: sounds::notification_sounds(),
                current: n.mention_sound,
                default: sounds::DEFAULT_NOTIFICATION,
                select: "settings-mention-sound",
                play: "settings-mention-sound-play",
                none_label: t!(l, "settings-sound-none").into_owned(),
            },
            l,
            cx,
            |v, id, cx| v.apply(NotificationsChange::MentionSound(id.into()), cx),
            preview,
        );
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .child(heading(t!(l, "settings-sound-group-messages")))
            .child(messages)
            .child(heading(t!(l, "settings-sound-group-mentions")))
            .child(mentions)
    }

    /// The overrides table, or its empty state.
    pub(super) fn overrides_table(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let source = self.overrides_source(cx);
        let rows = source.rows(cx);
        // A menu whose row went away (removed from the bell) is closed.
        if let Some(m) = &self.override_menu
            && !rows
                .iter()
                .any(|r| r.workspace == m.workspace && r.conversation == m.conversation)
        {
            self.override_menu = None;
        }
        if rows.is_empty() {
            return div()
                .debug_selector(|| "settings-overrides-empty".into())
                .py(metrics::SPACE_4)
                .text_size(metrics::font_size_sm())
                .text_color(tokens.text_subtle)
                .child(t!(l, "settings-overrides-empty").into_owned());
        }
        let head = |text: String| {
            div()
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(tokens.text_subtle)
                .child(text.to_uppercase())
        };
        let mut table = div().flex().flex_col().child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .px(metrics::SPACE_4)
                .pb(metrics::SPACE_3)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(head(t!(l, "settings-overrides-conversation").into_owned())),
                )
                .child(
                    div()
                        .flex_none()
                        .w(metrics::LAYOUT_SETTINGS_NOTIFY_COLUMN)
                        .child(head(t!(l, "settings-overrides-notify").into_owned())),
                )
                .child(
                    div()
                        .flex_none()
                        .w(metrics::LAYOUT_FIELD_XS)
                        .child(head(t!(l, "settings-overrides-sound").into_owned())),
                )
                .child(div().flex_none().w(metrics::LAYOUT_TITLEBAR_BUTTON)),
        );
        for (i, row) in rows.into_iter().enumerate() {
            let icon = match row.kind {
                ConversationKind::Channel => IconName::Hash,
                ConversationKind::PrivateChannel => IconName::Lock,
                ConversationKind::Direct => IconName::User,
                ConversationKind::Group => IconName::Users,
            };
            let conversation = div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(metrics::SPACE_3)
                .child(
                    Icon::new(icon)
                        .size(metrics::ICON_SIZE_SM)
                        .color(colors.text_muted),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(metrics::LAYOUT_FIELD_XS)
                        .truncate()
                        .text_size(metrics::font_size_sm())
                        .font_weight(metrics::font_weight_semibold())
                        .text_color(colors.text)
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(row.workspace_name.clone()),
                );
            let notify = self.notify_pill(i, &row, &source, window, l, cx);
            let sound = self.sound_pill(i, &row, &source, window, l, cx);
            let remove = {
                let (source, row) = (source.clone(), row.clone());
                let this = cx.entity();
                icon_button_sized(
                    SharedString::from(format!("settings-override-{i}-remove")),
                    IconName::X,
                    t!(l, "settings-overrides-remove").into_owned(),
                    IconButtonSize::Large,
                    &colors,
                    move |_, cx| {
                        // Back to the defaults; extras the table does not show stay.
                        let extras = NotifyExtras {
                            sound_off: false,
                            ..row.extras
                        };
                        source.set(&row, ConversationPrefs::default(), extras, cx);
                        this.update(cx, |v, cx| {
                            v.override_menu = None;
                            cx.notify();
                        });
                    },
                )
                .debug_selector(move || format!("settings-override-{i}-remove"))
            };
            table = table.child(
                div()
                    .debug_selector(move || format!("settings-override-{i}"))
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .h(metrics::LAYOUT_SETTING_ROW)
                    .px(metrics::SPACE_4)
                    .border_t(metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(conversation)
                    .child(
                        div()
                            .flex_none()
                            .w(metrics::LAYOUT_SETTINGS_NOTIFY_COLUMN)
                            .child(notify),
                    )
                    .child(div().flex_none().w(metrics::LAYOUT_FIELD_XS).child(sound))
                    .child(remove),
            );
        }
        table
    }

    /// Opens or closes the pill menu `menu`.
    fn toggle_override_menu(&mut self, menu: OverrideMenu, cx: &mut Context<Self>) {
        self.override_menu = if self.override_menu.as_ref() == Some(&menu) {
            None
        } else {
            Some(menu)
        };
        cx.notify();
    }

    fn close_override_menu(&mut self, cx: &mut Context<Self>) {
        self.override_menu = None;
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn notify_pill(
        &mut self,
        i: usize,
        row: &OverrideRow,
        source: &Rc<dyn OverridesSource>,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let id = SharedString::from(format!("settings-override-{i}-notify"));
        let menu = OverrideMenu::of(row, false);
        let open = self.override_menu.as_ref() == Some(&menu);
        let current = NotifyChoice::of(&row.prefs);
        let trigger = self.wire(
            pill_trigger(id.clone(), current.label(l), open, &colors).when(self.a11y, |el| {
                let name = format!("{}: {}", t!(l, "settings-overrides-notify"), row.name);
                el.a11y_select(true, || name, || current.label(l), open)
            }),
            cx,
            move |v, _, cx| v.toggle_override_menu(menu.clone(), cx),
        );
        let options = open.then(|| {
            NotifyChoice::ALL
                .iter()
                .map(|&(choice, suffix)| {
                    let el = select_option(
                        format!("{id}-{suffix}"),
                        choice.label(l),
                        choice == current,
                        &colors,
                    )
                    .when(self.a11y, |el| {
                        el.a11y_option(true, || choice.label(l), choice == current)
                    });
                    let (source, row) = (source.clone(), row.clone());
                    self.wire(el, cx, move |v, _, cx| {
                        source.set(&row, choice.apply(row.prefs), row.extras, cx);
                        v.close_override_menu(cx);
                    })
                })
                .collect()
        });
        let this = cx.entity();
        select_below(
            id,
            trigger,
            PILL_HEIGHT,
            options,
            &colors,
            move |_, cx| this.update(cx, |v, cx| v.close_override_menu(cx)),
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn sound_pill(
        &mut self,
        i: usize,
        row: &OverrideRow,
        source: &Rc<dyn OverridesSource>,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let id = SharedString::from(format!("settings-override-{i}-sound"));
        let menu = OverrideMenu::of(row, true);
        let open = self.override_menu.as_ref() == Some(&menu);
        // "On" plays the sound picked in Settings for this kind of
        // conversation, so the pill names that sound.
        let n = self.settings(cx).notifications;
        let picked = match row.kind {
            ConversationKind::Direct | ConversationKind::Group => n.mention_sound,
            _ => n.sound,
        };
        let none = t!(l, "settings-sound-none").into_owned();
        let on = sounds::find(super::sound_picker::effective(
            &picked,
            sounds::notification_sounds(),
            sounds::DEFAULT_NOTIFICATION,
        ))
        .map_or_else(
            || none.clone(),
            |s| l.format("parla", s.name_key, None).into_owned(),
        );
        let off = row.extras.sound_off;
        let shown = if off { none.clone() } else { on.clone() };
        let trigger = self.wire(
            pill_trigger(id.clone(), shown.clone(), open, &colors).when(self.a11y, |el| {
                let name = format!("{}: {}", t!(l, "settings-overrides-sound"), row.name);
                el.a11y_select(true, || name, || shown, open)
            }),
            cx,
            move |v, _, cx| v.toggle_override_menu(menu.clone(), cx),
        );
        let options = open.then(|| {
            [("on", on, false), ("none", none, true)]
                .into_iter()
                .map(|(suffix, label, sound_off)| {
                    let chosen = off == sound_off;
                    let el =
                        select_option(format!("{id}-{suffix}"), label.clone(), chosen, &colors)
                            .when(self.a11y, |el| el.a11y_option(true, || label, chosen));
                    let (source, row) = (source.clone(), row.clone());
                    self.wire(el, cx, move |v, _, cx| {
                        let extras = NotifyExtras {
                            sound_off,
                            ..row.extras
                        };
                        source.set(&row, row.prefs, extras, cx);
                        v.close_override_menu(cx);
                    })
                })
                .collect()
        });
        let this = cx.entity();
        select_below(
            id,
            trigger,
            PILL_HEIGHT,
            options,
            &colors,
            move |_, cx| this.update(cx, |v, cx| v.close_override_menu(cx)),
            window,
            cx,
        )
    }
}
