//! The "Set your status" dialog: an emoji, a text and when to clear it.

use domain::{EmojiRef, Status};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Window, div,
    prelude::*,
};
use i18n::Localizer;
use jiff::ZonedDateTime;
use themes::ActiveTheme as _;

use crate::controls::ButtonKind;
use crate::dnd_menu::parse_custom_minutes;
use crate::emoji_picker::{EmojiPicked, EmojiPicker, PickerDismissed};
use crate::motion::{self, Slide};
use crate::text_input::TextInput;

/// Key context of the dialog.
pub const KEY_CONTEXT: &str = "StatusDialog";

/// When the status clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpiryChoice {
    Never,
    Minutes(u32),
    /// The end of the day, in the viewer's zone.
    Today,
    /// The end of the week (Sunday), in the viewer's zone.
    ThisWeek,
    /// Minutes typed in the dialog's field.
    Custom,
}

/// One row of the "clear after" list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpiryRow {
    pub choice: ExpiryChoice,
    pub label: String,
}

/// The choices in menu order.
pub fn expiry_rows(l: &Localizer) -> Vec<ExpiryRow> {
    let row = |choice, label: std::borrow::Cow<'_, str>| ExpiryRow {
        choice,
        label: label.into_owned(),
    };
    vec![
        row(ExpiryChoice::Never, t!(l, "status-expiry-never")),
        row(ExpiryChoice::Minutes(30), t!(l, "status-expiry-30m")),
        row(ExpiryChoice::Minutes(60), t!(l, "status-expiry-1h")),
        row(ExpiryChoice::Minutes(240), t!(l, "status-expiry-4h")),
        row(ExpiryChoice::Today, t!(l, "status-expiry-today")),
        row(ExpiryChoice::ThisWeek, t!(l, "status-expiry-week")),
        row(ExpiryChoice::Custom, t!(l, "status-expiry-custom")),
    ]
}

/// A ready-made status: an emoji, a text and when it clears.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusPreset {
    pub emoji: EmojiRef,
    pub text: String,
    pub choice: ExpiryChoice,
}

/// The presets in dialog order. "In a meeting" clears after an hour: Parla
/// reads no calendar.
pub fn status_presets(l: &Localizer) -> Vec<StatusPreset> {
    let p =
        |shortcode: &str, unicode: &str, text: std::borrow::Cow<'_, str>, choice| StatusPreset {
            emoji: EmojiRef {
                shortcode: shortcode.into(),
                unicode: Some(unicode.into()),
                skin_tone: None,
            },
            text: text.into_owned(),
            choice,
        };
    vec![
        p(
            "headphones",
            "\u{1f3a7}",
            t!(l, "status-preset-focusing"),
            ExpiryChoice::Minutes(60),
        ),
        p(
            "calendar",
            "\u{1f4c5}",
            t!(l, "status-preset-meeting"),
            ExpiryChoice::Minutes(60),
        ),
        p(
            "bus",
            "\u{1f68c}",
            t!(l, "status-preset-commuting"),
            ExpiryChoice::Minutes(30),
        ),
        p(
            "face_with_thermometer",
            "\u{1f912}",
            t!(l, "status-preset-sick"),
            ExpiryChoice::Today,
        ),
        p(
            "palm_tree",
            "\u{1f334}",
            t!(l, "status-preset-holiday"),
            ExpiryChoice::Never,
        ),
    ]
}

/// Midnight at the end of the civil day `days` after today, in the zone of `now`.
fn midnight_after(now: &ZonedDateTime, days: i64) -> Option<i64> {
    let date = now.date().checked_add(jiff::Span::new().days(days)).ok()?;
    let at = date
        .to_datetime(jiff::civil::Time::midnight())
        .to_zoned_datetime(now.time_zone().clone())
        .ok()?;
    Some(at.timestamp().as_second())
}

/// When `choice` clears, from `now` (unix seconds). The outer `None` is an
/// invalid choice (a custom duration that does not parse).
pub fn expiry_at(
    choice: ExpiryChoice,
    now: &ZonedDateTime,
    custom: Option<u32>,
) -> Option<Option<i64>> {
    let secs = now.timestamp().as_second();
    match choice {
        ExpiryChoice::Never => Some(None),
        ExpiryChoice::Minutes(m) => Some(Some(secs + i64::from(m) * 60)),
        ExpiryChoice::Today => midnight_after(now, 1).map(Some),
        ExpiryChoice::ThisWeek => {
            // Monday is 1 and Sunday 7: the week ends at the end of Sunday.
            let left = 7 - i64::from(now.weekday().to_monday_one_offset());
            midnight_after(now, left + 1).map(Some)
        }
        ExpiryChoice::Custom => custom
            .filter(|m| *m > 0)
            .map(|m| Some(secs + i64::from(m) * 60)),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StatusDialogEvent {
    /// Save this status (`None` clears it).
    Save(Option<Status>),
    Cancel,
}

pub struct StatusDialog {
    text: Entity<TextInput>,
    custom: Entity<TextInput>,
    emoji: Option<EmojiRef>,
    choice: ExpiryChoice,
    picker: Option<Entity<EmojiPicker>>,
    _picker_subs: Vec<gpui::Subscription>,
    /// The "Clear after" dropdown is open.
    expiry_open: bool,
    /// The dropdown closed on this mouse press, so the button's click that
    /// follows does not open it again.
    expiry_just_closed: crate::menu_toggle::JustClosed,
    focus: FocusHandle,
    /// The workspace whose presets the dialog lists, for the caps heading.
    workspace: Option<gpui::SharedString>,
    /// The workspace can pause notifications: the "Pause notifications"
    /// choice shows (board ProfileStatus).
    can_pause: bool,
    /// Whether saving also pauses notifications, and for how long.
    pause: PauseChoice,
    /// Minutes typed for a "Custom…" pause.
    pause_custom: Entity<TextInput>,
}

/// The "Pause notifications" choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PauseChoice {
    Off,
    /// From now to the status's expiry.
    UntilClears,
    /// For the minutes typed in the field.
    Custom,
}

impl EventEmitter<StatusDialogEvent> for StatusDialog {}

impl Focusable for StatusDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl StatusDialog {
    /// `current` prefills the emoji, text and any running expiry.
    pub fn new(current: Option<&Status>, cx: &mut Context<Self>) -> Self {
        let text = cx.new(TextInput::new);
        let custom = cx.new(TextInput::new);
        let pause_custom = cx.new(TextInput::new);
        let l = i18n::gpui::localizer(cx);
        let ph = t!(l, "status-custom-placeholder").into_owned();
        custom.update(cx, |t, _| t.set_placeholder(ph));
        let ph = t!(l, "status-text-placeholder").into_owned();
        text.update(cx, |t, _| t.set_placeholder(ph));
        let ph = t!(l, "status-custom-placeholder").into_owned();
        pause_custom.update(cx, |t, _| t.set_placeholder(ph));
        let mut choice = ExpiryChoice::Never;
        if let Some(s) = current {
            text.update(cx, |t, cx| t.set_text(&s.text, cx));
            // Keep a running expiry as a custom number of minutes (rounded up).
            if let Some(left) = s
                .expires
                .map(|e| e - crate::now_secs(cx))
                .filter(|l| *l > 0)
            {
                choice = ExpiryChoice::Custom;
                let minutes = (left + 59) / 60;
                custom.update(cx, |t, cx| t.set_text(&minutes.to_string(), cx));
            }
        }
        Self {
            text,
            custom,
            emoji: current.and_then(|s| s.emoji.clone()),
            choice,
            picker: None,
            _picker_subs: Vec::new(),
            expiry_open: false,
            expiry_just_closed: Default::default(),
            focus: cx.focus_handle(),
            workspace: None,
            can_pause: false,
            pause: PauseChoice::Off,
            pause_custom,
        }
    }

    /// Names the workspace above the presets ("For Northwind Studio").
    /// Offers "Pause notifications ... until status clears".
    pub fn with_pause(mut self, can_pause: bool) -> Self {
        self.can_pause = can_pause;
        self
    }

    /// Chooses whether saving also pauses notifications until the status
    /// clears; only with an expiry to clear at.
    pub fn set_pause(&mut self, on: bool, cx: &mut Context<Self>) {
        self.pause = if on && self.choice != ExpiryChoice::Never {
            PauseChoice::UntilClears
        } else {
            PauseChoice::Off
        };
        cx.notify();
    }

    /// Minutes to pause notifications for, when the user chose to pause
    /// until the status clears: from now to the status's expiry.
    /// Types `minutes` into the "Custom…" pause field and chooses it.
    pub fn set_pause_custom_minutes(&mut self, minutes: &str, cx: &mut Context<Self>) {
        self.pause = PauseChoice::Custom;
        self.pause_custom
            .update(cx, |t, cx| t.set_text(minutes, cx));
        cx.notify();
    }

    /// Chooses "Custom…" and puts the caret in its minutes field.
    fn choose_pause_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pause = PauseChoice::Custom;
        let focus = self.pause_custom.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn pause_minutes(&self, now: i64, cx: &App) -> Option<u32> {
        if !self.can_pause {
            return None;
        }
        match self.pause {
            PauseChoice::Off => return None,
            PauseChoice::Custom => {
                return self
                    .pause_custom
                    .read(cx)
                    .text()
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|m| *m > 0);
            }
            PauseChoice::UntilClears => {}
        }
        let until = self.status(cx)?.expires?;
        u32::try_from((until - now).max(60) / 60).ok()
    }

    pub fn with_workspace(mut self, name: impl Into<gpui::SharedString>) -> Self {
        self.workspace = Some(name.into());
        self
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text.update(cx, |t, cx| t.set_text(text, cx));
    }

    pub fn set_emoji(&mut self, e: Option<EmojiRef>, cx: &mut Context<Self>) {
        self.emoji = e;
        cx.notify();
    }

    pub fn choose(&mut self, c: ExpiryChoice, cx: &mut Context<Self>) {
        if c == ExpiryChoice::Never && self.pause == PauseChoice::UntilClears {
            self.pause = PauseChoice::Off;
        }
        self.choice = c;
        self.expiry_open = false;
        cx.notify();
    }

    /// Whether the "Clear after" dropdown is open.
    pub fn expiry_menu_open(&self) -> bool {
        self.expiry_open
    }

    /// Opens or closes the "Clear after" dropdown.
    pub fn toggle_expiry_menu(&mut self, cx: &mut Context<Self>) {
        if self.expiry_just_closed.take(&()) {
            return;
        }
        self.expiry_open = !self.expiry_open;
        cx.notify();
    }

    /// Empties the status field (emoji and text); Save then clears the status.
    pub fn clear_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text.update(cx, |t, cx| t.set_text("", cx));
        self.emoji = None;
        let f = self.text.read(cx).focus_handle(cx);
        window.focus(&f, cx);
        cx.notify();
    }

    /// Fills the emoji, the text and the expiry from the `ix`th preset.
    pub fn apply_preset(&mut self, ix: usize, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let Some(p) = status_presets(&l).into_iter().nth(ix) else {
            return;
        };
        self.text.update(cx, |t, cx| t.set_text(&p.text, cx));
        self.emoji = Some(p.emoji);
        self.choice = p.choice;
        cx.notify();
    }

    pub fn set_custom(&mut self, text: &str, cx: &mut Context<Self>) {
        self.custom.update(cx, |t, cx| t.set_text(text, cx));
    }

    /// The status the dialog would save; `None` when it has no text and no emoji.
    pub fn status(&self, cx: &App) -> Option<Status> {
        let text = self.text.read(cx).text().trim().to_string();
        if text.is_empty() && self.emoji.is_none() {
            return None;
        }
        Some(Status {
            emoji: self.emoji.clone(),
            text: text.into(),
            expires: self.expires(cx).flatten(),
        })
    }

    /// When the chosen duration ends; the outer `None` while it is invalid.
    fn expires(&self, cx: &App) -> Option<Option<i64>> {
        let now = crate::now(cx).to_zoned_datetime(crate::time_zone(cx));
        let custom = parse_custom_minutes(self.custom.read(cx).text());
        expiry_at(self.choice, &now, custom)
    }

    /// Whether the chosen duration can be saved.
    pub fn valid(&self, cx: &App) -> bool {
        self.expires(cx).is_some()
    }

    /// Saves the status; does nothing while the chosen duration is invalid.
    /// No text and no emoji clears the status.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !self.valid(cx) {
            return;
        }
        let s = self.status(cx);
        cx.emit(StatusDialogEvent::Save(s));
    }

    /// Clears the status.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        cx.emit(StatusDialogEvent::Save(None));
    }

    /// Opens or closes the emoji picker.
    pub fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            self.close_picker(window, cx);
            return;
        }
        let picker = cx.new(|cx| EmojiPicker::new(Vec::new(), false, cx));
        let focus = picker.read(cx).focus_handle(cx);
        self._picker_subs = vec![
            cx.subscribe_in(&picker, window, |this, _, ev: &EmojiPicked, window, cx| {
                this.emoji = Some(ev.0.clone());
                this.close_picker(window, cx);
            }),
            cx.subscribe_in(
                &picker,
                window,
                |this, _, _: &PickerDismissed, window, cx| {
                    this.close_picker(window, cx);
                },
            ),
        ];
        self.picker = Some(picker);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Drops the picker, which may still be fading out: it must hear and say
    /// nothing more, so the keyboard comes back to the dialog.
    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self._picker_subs.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(StatusDialogEvent::Cancel);
    }
}

impl StatusDialog {
    /// The "Clear after" dropdown list, floated under its button.
    fn expiry_menu(
        &self,
        l: &Localizer,
        colors: &themes::ThemeColors,
        tokens: &themes::ParlaTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = colors.element_active;
        let mut menu = div()
            .id("status-expiry-menu")
            .debug_selector(|| "status-expiry-menu".into())
            .mt(themes::metrics::SPACE_2)
            .p(themes::metrics::SPACE_2)
            .min_w(themes::metrics::LAYOUT_FIELD_MD)
            .flex()
            .flex_col()
            .rounded(themes::metrics::radius_md())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .text_size(themes::metrics::font_size_md())
            .text_color(colors.text)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.expiry_open = false;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // Kept until the dropdown button's click: the root clears it
                // at the start of every press (`render`).
                if std::mem::take(&mut this.expiry_open) {
                    this.expiry_just_closed.closed(());
                    cx.notify();
                }
            }));
        for (ix, r) in expiry_rows(l).into_iter().enumerate() {
            let on = self.choice == r.choice;
            let choice = r.choice;
            menu = menu.child(crate::controls::on_activate(
                div()
                    .id(("status-expiry", ix))
                    .debug_selector(move || format!("status-expiry-{ix}"))
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .h(themes::metrics::text_rows(
                        themes::metrics::layout_row_compact(),
                        &[themes::metrics::font_size_md()],
                    ))
                    .px(themes::metrics::SPACE_4)
                    .rounded(themes::metrics::radius_sm())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors))
                    .when(!on, |d| d.hover(move |d| d.bg(hover)))
                    .when(on, |d| {
                        d.bg(colors.accent_soft)
                            .text_color(tokens.accent_soft_text)
                            .font_weight(themes::metrics::font_weight_semibold())
                    })
                    .child(div().w(themes::metrics::SPACE_5).children(on.then(|| {
                        crate::icon::Icon::new(crate::icon::IconName::Check)
                            .size(themes::metrics::ICON_SIZE_SM)
                            .color(tokens.accent_soft_text)
                    })))
                    .child(r.label),
                cx,
                move |d, _, cx| d.choose(choice, cx),
            ));
        }
        gpui::deferred(
            gpui::anchored()
                .snap_to_window_with_margin(themes::metrics::SPACE_2)
                .child(menu),
        )
        .beyond_window()
        .priority(1)
    }
}

impl Render for StatusDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The host puts the dialog `LAYOUT_DIALOG_TOP` below the window top;
        // it ends a margin above the bottom, its body scrolling between the
        // pinned title and footer.
        let max_h = (window.viewport_size().height
            - themes::metrics::LAYOUT_DIALOG_TOP
            - themes::metrics::SPACE_9)
            .max(themes::metrics::LAYOUT_DIALOG_TOP);
        let picker = motion::linger(
            "status-picker",
            self.picker.as_ref(),
            Slide::Above,
            window,
            cx,
        );
        if let Some((picker, fade)) = &picker {
            picker.update(cx, |p, cx| p.set_leaving(fade.leaving, cx));
        }
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let l = i18n::gpui::localizer(cx);
        let invalid = !self.valid(cx);
        let tokens = themes::parla_tokens(&theme);
        // `element_hover` equals the raised ground in Parla Dark, and
        // `element_selected` equals `accent_soft` in Parla Light.
        let hover = colors.element_active;
        let this = cx.entity();
        let text_focused = self.text.read(cx).focus_handle(cx).is_focused(window);
        // The board's status input: one field holding the emoji, the text and
        // a clear button, with the focus border while the text has the focus.
        let emoji_glyph = self.emoji.as_ref().map(crate::reactions::glyph);
        let v = this.clone();
        let emoji_button = crate::controls::no_focus_on_click(
            div()
                .id("status-emoji")
                .debug_selector(|| "status-emoji".into())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(themes::metrics::text_rows(
                    themes::metrics::LAYOUT_TITLEBAR_BUTTON,
                    &[themes::metrics::font_size_xl()],
                ))
                .rounded(themes::metrics::radius_sm())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(&colors))
                .hover(move |d| d.bg(hover))
                .tooltip(crate::reactions::tooltip_shared(
                    t!(l, "status-emoji-pick").into_owned().into(),
                ))
                .text_size(themes::metrics::font_size_xl())
                .map(|d| match emoji_glyph {
                    Some(g) => d.child(g),
                    None => d.child(
                        crate::icon::Icon::new(crate::icon::IconName::Smile)
                            .size(themes::metrics::ICON_SIZE_LG)
                            .color(colors.text_muted),
                    ),
                }),
        );
        let emoji_button =
            crate::controls::on_activate(emoji_button, cx, |d, w, cx| d.toggle_picker(w, cx));
        let v2 = v.clone();
        let status_field = div()
            .id("status-field")
            .debug_selector(|| "status-field".into())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_4)
            .h(themes::metrics::LAYOUT_FIELD_LG)
            .pl(themes::metrics::SPACE_3)
            .pr(themes::metrics::SPACE_3)
            .rounded(themes::metrics::radius_md())
            .bg(colors.surface_background)
            .text_size(themes::metrics::font_size_md())
            .border(themes::metrics::border_width_hairline())
            .border_color(tokens.border_control)
            // The focus border is the 2px inset ring, so the field keeps its size.
            .when(text_focused, |d| {
                d.border_color(gpui::transparent_black())
                    .shadow(crate::controls::ring(&colors))
            })
            .child(emoji_button)
            .child(
                div()
                    .debug_selector(|| "status-text".into())
                    .flex_1()
                    .min_w_0()
                    .child(self.text.clone()),
            )
            .child(
                crate::controls::icon_button_sized(
                    "status-field-clear",
                    crate::icon::IconName::X,
                    t!(l, "status-field-clear").into_owned(),
                    crate::controls::IconButtonSize::Small,
                    &colors,
                    move |w, cx| v2.update(cx, |d, cx| d.clear_field(w, cx)),
                )
                .debug_selector(|| "status-field-clear".into()),
            );
        let current = self.status(cx);
        let expiry_label = |c: ExpiryChoice| {
            expiry_rows(&l)
                .into_iter()
                .find(|r| r.choice == c)
                .map(|r| r.label)
                .unwrap_or_default()
        };
        let mut presets = div()
            .debug_selector(|| "status-presets".into())
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_1);
        for (ix, p) in status_presets(&l).into_iter().enumerate() {
            let on = current
                .as_ref()
                .is_some_and(|s| s.emoji.as_ref() == Some(&p.emoji) && *s.text == *p.text)
                && self.choice == p.choice;
            let v = this.clone();
            presets = presets.child(crate::controls::on_activate_app(
                div()
                    .id(("status-preset", ix))
                    .debug_selector(move || format!("status-preset-{ix}"))
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_5)
                    .h(themes::metrics::LAYOUT_PRESET_ROW)
                    .px(themes::metrics::SPACE_5)
                    .rounded(themes::metrics::radius_md())
                    .cursor_pointer()
                    .text_size(themes::metrics::font_size_md())
                    .when(!on, |d| d.hover(move |d| d.bg(hover)))
                    .when(on, |d| {
                        d.bg(colors.accent_soft).text_color(tokens.accent_soft_text)
                    })
                    .child(
                        div()
                            .w(themes::metrics::SPACE_8)
                            .flex()
                            .justify_center()
                            .text_size(themes::metrics::font_size_lg())
                            .child(crate::reactions::glyph(&p.emoji)),
                    )
                    .child(div().flex_1().min_w_0().child(p.text))
                    .child(
                        div()
                            .text_size(themes::metrics::font_size_xs())
                            .text_color(if on {
                                tokens.accent_soft_text
                            } else {
                                tokens.text_subtle
                            })
                            .child(expiry_label(p.choice)),
                    )
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors)),
                move |_, cx| v.update(cx, |d, cx| d.apply_preset(ix, cx)),
            ));
        }
        let field_label = |text: String| {
            div()
                .text_size(themes::metrics::font_size_xs())
                .font_weight(themes::metrics::font_weight_semibold())
                .text_color(colors.text_muted)
                .child(text)
        };
        // "Clear after": a dropdown button, the list floated under it.
        let open = self.expiry_open;
        let dropdown = crate::controls::on_activate(
            crate::controls::button_frame(
                "status-expiry-button",
                ButtonKind::Secondary,
                true,
                &colors,
            )
            .debug_selector(|| "status-expiry-button".into())
            .justify_between()
            .gap(themes::metrics::SPACE_4)
            .child(expiry_label(self.choice))
            .child(
                crate::icon::Icon::new(crate::icon::IconName::ChevDown)
                    .size(themes::metrics::ICON_SIZE_SM)
                    .color(colors.text_muted),
            ),
            cx,
            |d, _, cx| d.toggle_expiry_menu(cx),
        );
        let menu = open.then(|| self.expiry_menu(&l, &colors, &tokens, cx));
        let clear_after = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(themes::metrics::SPACE_3)
            .child(field_label(t!(l, "status-clear-after").into_owned()))
            .child(dropdown)
            .children(menu);
        let custom = (self.choice == ExpiryChoice::Custom).then(|| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(themes::metrics::SPACE_3)
                .child(field_label(t!(l, "status-custom-label").into_owned()))
                .child(
                    crate::controls::field_frame(false, &colors, tokens.border_control)
                        .debug_selector(|| "status-custom".into())
                        .child(self.custom.clone()),
                )
                .when(invalid, |d| {
                    d.child(
                        div()
                            .text_size(themes::metrics::text_xs())
                            .text_color(theme.status().error)
                            .child(t!(l, "status-custom-hint").into_owned()),
                    )
                })
        });
        // "Pause notifications": Off, or until the status clears (only with
        // an expiry to clear at).
        let pause_section = self.can_pause.then(|| {
            let clears = self.choice != ExpiryChoice::Never;
            let off = crate::controls::on_activate(
                crate::notify_menu::radio_item(
                    "status-pause-off",
                    t!(l, "status-pause-off").into_owned(),
                    self.pause == PauseChoice::Off,
                    None,
                    true,
                    cx,
                ),
                cx,
                |d: &mut Self, _, cx| d.set_pause(false, cx),
            );
            let until = crate::controls::on_activate(
                crate::notify_menu::radio_item(
                    "status-pause-until",
                    t!(l, "status-pause-until-clears").into_owned(),
                    self.pause == PauseChoice::UntilClears,
                    (!clears).then(|| t!(l, "status-pause-needs-expiry").into_owned()),
                    true,
                    cx,
                )
                .when(!clears, |d| {
                    d.opacity(colors.opacity.disabled.unwrap_or(0.5))
                        .cursor_default()
                }),
                cx,
                |d: &mut Self, _, cx| d.set_pause(true, cx),
            );
            let custom_pause = crate::controls::on_activate(
                crate::notify_menu::radio_item(
                    "status-pause-custom",
                    t!(l, "status-pause-custom").into_owned(),
                    self.pause == PauseChoice::Custom,
                    None,
                    true,
                    cx,
                ),
                cx,
                |d: &mut Self, window, cx| d.choose_pause_custom(window, cx),
            );
            let pause_field = (self.pause == PauseChoice::Custom).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(themes::metrics::SPACE_2)
                    .pl(themes::metrics::SPACE_9)
                    .child(field_label(t!(l, "status-pause-minutes").into_owned()))
                    .child(
                        crate::controls::field_frame(false, &colors, tokens.border_control)
                            .debug_selector(|| "status-pause-minutes".into())
                            .child(self.pause_custom.clone()),
                    )
            });
            div()
                .debug_selector(|| "status-pause".into())
                .flex()
                .flex_col()
                .gap(themes::metrics::SPACE_2)
                .px(themes::metrics::SPACE_7)
                .pb(themes::metrics::SPACE_6)
                .child(field_label(t!(l, "status-pause-label").into_owned()))
                .child(off)
                .child(until)
                .child(custom_pause)
                .children(pause_field)
        });
        let button = |id: &'static str, label: String, accent: bool| {
            let kind = if accent {
                ButtonKind::Primary
            } else {
                ButtonKind::Secondary
            };
            crate::controls::no_focus_on_click(
                crate::controls::button(id, label, kind, true, &colors)
                    .debug_selector(move || id.to_string()),
            )
        };
        let v = this.clone();
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            // Runs before the expiry list's press-outside (crate::menu_toggle).
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.expiry_just_closed.clear();
            }))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.cancel(cx),
                    "enter" => this.save(cx),
                    _ => {}
                }
            }))
            .flex()
            .flex_col()
            .max_h(max_h)
            .bg(colors.elevated_surface_background)
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .rounded(themes::metrics::radius_lg())
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .pt(themes::metrics::SPACE_7)
                    .px(themes::metrics::SPACE_7)
                    .pb(themes::metrics::SPACE_5)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(themes::metrics::font_weight_semibold())
                            .text_size(themes::metrics::font_size_2xl())
                            .child(t!(l, "status-title").into_owned()),
                    )
                    .child(
                        crate::controls::icon_button(
                            "status-close",
                            crate::icon::IconName::X,
                            t!(l, "status-close").into_owned(),
                            &colors,
                            move |_, cx| v.update(cx, |d, cx| d.cancel(cx)),
                        )
                        .debug_selector(|| "status-close".into()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(themes::metrics::SPACE_7)
                    .child(status_field),
            )
            .children(picker.map(|(p, fade)| fade.wrap(p)))
            .child(
                div()
                    .id("status-body")
                    .debug_selector(|| "status-body".into())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(themes::metrics::SPACE_3)
                            .px(themes::metrics::SPACE_7)
                            .pt(themes::metrics::SPACE_6)
                            .children(self.workspace.as_ref().map(|w| {
                                div()
                                    .debug_selector(|| "status-presets-heading".into())
                                    .text_size(themes::metrics::font_size_2xs())
                                    .font_weight(themes::metrics::font_weight_semibold())
                                    .text_color(tokens.text_subtle)
                                    .child(
                                        t!(l, "status-presets-for", workspace = w.to_string())
                                            .to_uppercase(),
                                    )
                            }))
                            .child(presets),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(themes::metrics::SPACE_6)
                            .mt(themes::metrics::SPACE_4)
                            .px(themes::metrics::SPACE_7)
                            .py(themes::metrics::SPACE_6)
                            .border_t(themes::metrics::border_width_hairline())
                            .border_color(tokens.border_subtle)
                            .child(clear_after)
                            // The second column holds the custom minutes, or
                            // keeps the dropdown at half the width.
                            .child(custom.unwrap_or_else(|| div().flex_1())),
                    )
                    .children(pause_section),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .px(themes::metrics::SPACE_7)
                    .py(themes::metrics::SPACE_5)
                    .bg(tokens.bg_sunken)
                    .border_t(themes::metrics::border_width_hairline())
                    .border_color(colors.border)
                    .rounded_b(themes::metrics::radius_lg())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(themes::metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(t!(l, "status-footer-hint").into_owned()),
                    )
                    .child(crate::controls::on_activate(
                        button("status-cancel", t!(l, "status-cancel").into_owned(), false),
                        cx,
                        |d, _, cx| d.cancel(cx),
                    ))
                    .child(crate::controls::on_activate(
                        button("status-save", t!(l, "status-save").into_owned(), true),
                        cx,
                        |d, _, cx| d.save(cx),
                    )),
            )
    }
}
