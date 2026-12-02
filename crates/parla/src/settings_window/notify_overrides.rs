//! Settings, Notifications: the per-conversation overrides table and the
//! default sound's tiles (the SettingsNotifications board). The table reads
//! the levels and sounds the conversation bell menu writes, from every
//! running session, and writes its edits through the same session calls, so
//! the two views always agree. Nothing here polls: the page redraws on a
//! session's `NotifyPrefs` event.

use std::rc::Rc;

use components::NotifyControls as _;
use components::controls::{IconButtonSize, icon_button_sized};
use components::icon::{Icon, IconName};
use components::settings_controls::{
    PILL_HEIGHT, focus_target, pill_trigger, play_button, select_below, select_option, sound_tile,
};
use domain::{ConversationId, ConversationKind, ConversationPrefs, NotifyExtras, NotifyLevel};
use gpui::{App, Context, SharedString, Window, div, prelude::*};
use settings::WorkspaceKey;
use themes::{ActiveTheme as _, metrics};

use super::{NotificationsChange, SOUND_OFF, SOUND_ON, SettingsView};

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

/// The running sessions: the same state and calls as the bell menu.
struct Sessions;

impl OverridesSource for Sessions {
    fn rows(&self, cx: &App) -> Vec<OverrideRow> {
        let Some(h) = cx.try_global::<crate::workspaces::WorkspacesHandle>() else {
            return Vec::new();
        };
        let w = h.0.read(cx);
        let mut rows = Vec::new();
        for account in w.accounts() {
            let Some(session) = w.session(&account.key) else {
                continue;
            };
            let s = session.read(cx);
            let state = s.state();
            for o in domain::notify_overrides(state) {
                let Some(kind) = state.conversations.get(o.conversation).map(|c| c.kind) else {
                    continue;
                };
                rows.push(OverrideRow {
                    workspace: account.key.clone(),
                    workspace_name: account.name.to_string().into(),
                    conversation: o.conversation.clone(),
                    kind,
                    name: s.label_of(o.conversation, cx).into(),
                    prefs: o.prefs,
                    extras: o.extras,
                });
            }
        }
        rows
    }

    fn set(&self, row: &OverrideRow, prefs: ConversationPrefs, extras: NotifyExtras, cx: &mut App) {
        let Some(session) = cx
            .try_global::<crate::workspaces::WorkspacesHandle>()
            .and_then(|h| h.0.read(cx).session(&row.workspace))
        else {
            return;
        };
        let c = row.conversation.clone();
        session.update(cx, |s, cx| {
            if s.conversation_prefs(&c) != prefs {
                s.set_conversation_prefs(c.clone(), prefs, cx);
            }
            if s.notify_extras(&c) != extras {
                s.set_notify_extras(c, extras, cx);
            }
        });
    }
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
    /// Reads and edits the table's rows through `source` instead of the
    /// running sessions (the visual tests).
    pub fn with_notify_overrides(mut self, source: Rc<dyn OverridesSource>) -> Self {
        self.overrides = Some(source);
        self
    }

    /// Opens the Notify menu of the table's row `index`, as a press on its
    /// pill does (the visual tests).
    pub fn open_override_notify_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.overrides_source().rows(cx).get(index) {
            self.override_menu = Some(OverrideMenu::of(row, false));
            cx.notify();
        }
    }

    fn overrides_source(&self) -> Rc<dyn OverridesSource> {
        self.overrides
            .clone()
            .unwrap_or_else(|| Rc::new(Sessions) as Rc<dyn OverridesSource>)
    }

    /// The default sound: a tile per sound Parla plays and one for None. A
    /// tile picks; its play button previews the sound once (never on its own).
    pub(super) fn sound_tiles(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let on = self.settings(cx).notifications.sound != SOUND_OFF;
        let subtle = t!(l, "settings-sound-subtle").into_owned();
        let play = components::controls::on_activate_app(
            play_button(
                "settings-sound-play-subtle",
                t!(l, "settings-sound-play", sound = subtle.clone()).into_owned(),
                &colors,
                tokens.accent_soft_text,
            ),
            |_, cx| {
                if let Some(n) = cx.try_global::<crate::notifications::Notifications>() {
                    n.clone().preview_sound();
                }
            },
        );
        let pick = |this: &Self, cx: &mut Context<Self>, id: &'static str, value: &'static str| {
            this.wire(focus_target(id, &colors), cx, move |v, _, cx| {
                v.apply(NotificationsChange::Sound(value.into()), cx)
            })
        };
        div()
            .flex()
            .gap(metrics::SPACE_4)
            .child(sound_tile(
                pick(self, cx, "settings-sound-subtle", SOUND_ON),
                subtle,
                on,
                Some(play),
                &colors,
            ))
            .child(sound_tile(
                pick(self, cx, "settings-sound-none", SOUND_OFF),
                t!(l, "settings-sound-none").into_owned(),
                !on,
                None,
                &colors,
            ))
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
        let source = self.overrides_source();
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
                .text_size(metrics::FONT_SIZE_SM)
                .text_color(tokens.text_subtle)
                .child(t!(l, "settings-overrides-empty").into_owned());
        }
        let head = |text: String| {
            div()
                .text_size(metrics::FONT_SIZE_2XS)
                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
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
                        .text_size(metrics::FONT_SIZE_SM)
                        .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                        .text_color(colors.text)
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::FONT_SIZE_XS)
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
                    .border_t_1()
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
            pill_trigger(id.clone(), current.label(l), open, &colors),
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
                    );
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
        let (subtle, none) = (
            t!(l, "settings-sound-subtle").into_owned(),
            t!(l, "settings-sound-none").into_owned(),
        );
        let off = row.extras.sound_off;
        let shown = if off { none.clone() } else { subtle.clone() };
        let trigger = self.wire(
            pill_trigger(id.clone(), shown, open, &colors),
            cx,
            move |v, _, cx| v.toggle_override_menu(menu.clone(), cx),
        );
        let options = open.then(|| {
            [("subtle", subtle, false), ("none", none, true)]
                .into_iter()
                .map(|(suffix, label, sound_off)| {
                    let el =
                        select_option(format!("{id}-{suffix}"), label, off == sound_off, &colors);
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
