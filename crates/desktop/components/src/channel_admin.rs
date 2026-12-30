//! Channel admin dialogs: create a channel, browse and join channels, edit a
//! channel's name, topic and description, invite people, and the in-app
//! confirm for leave and archive. Presentation only: each dialog emits what
//! the person asked for and the host runs it (the session, the provider).

use std::collections::HashSet;
use std::rc::Rc;

use domain::{ChannelName, ConversationId, NameProblem, UserId};
use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    Render, SharedString, Stateful, Subscription, Window, div, prelude::*,
};
use i18n::Localizer;
use themes::{ActiveTheme as _, ThemeColors, metrics, parla_tokens};

use crate::controls::{ButtonKind, check_box, field_frame};
use crate::text_input::{TextInput, TextInputEvent};

/// Key context shared by the dialogs.
pub const KEY_CONTEXT: &str = "ChannelAdminDialog";

/// The provider's rule for a typed channel name
/// (`ChatProvider::check_channel_name`): what it would store and what is wrong
/// with it.
pub type NameCheck = Rc<dyn Fn(&str) -> ChannelName>;

/// People rows the invite dialog draws at most (a workspace can hold thousands).
pub const INVITE_ROWS_MAX: usize = 50;

pub(crate) fn single_line(cx: &mut App, placeholder: String) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut i = TextInput::new(cx);
        i.set_single_line(true);
        i.set_placeholder(placeholder);
        i
    })
}

/// The raised card every dialog sits in, a labelled dialog for assistive
/// technology.
pub(crate) fn frame(id: &'static str, label: SharedString, colors: &ThemeColors) -> Stateful<Div> {
    div()
        .id(id)
        .role(gpui::Role::Dialog)
        .aria_label(label)
        .key_context(KEY_CONTEXT)
        .flex()
        .flex_col()
        .gap(metrics::SPACE_5)
        .p(metrics::SPACE_6)
        .bg(colors.elevated_surface_background)
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .rounded(metrics::radius_lg())
        .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
        .text_color(colors.text)
}

pub(crate) fn title(text: String) -> Div {
    div()
        .font_weight(metrics::font_weight_bold())
        .text_size(metrics::font_size_2xl())
        .child(text)
}

pub(crate) fn label(text: String, colors: &ThemeColors) -> Div {
    div()
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_semibold())
        .text_color(colors.text_muted)
        .child(text)
}

pub(crate) fn field(input: &Entity<TextInput>, sel: &'static str, theme: &themes::Theme) -> Div {
    field_frame(false, theme.colors(), parla_tokens(theme).border_control)
        .debug_selector(move || sel.to_string())
        .child(input.clone())
}

/// A one-line note under a field; an error reads in the danger colour
/// (`status.error`, the `danger` token).
pub(crate) fn hint(text: String, error: bool, theme: &themes::Theme) -> Div {
    div()
        .text_size(metrics::font_size_xs())
        .text_color(if error {
            theme.status().error
        } else {
            parla_tokens(theme).text_subtle
        })
        .child(text)
}

pub(crate) fn button(
    id: &'static str,
    label: String,
    primary: bool,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let kind = if primary {
        ButtonKind::Primary
    } else {
        ButtonKind::Secondary
    };
    crate::controls::no_focus_on_click(
        crate::controls::button(id, label, kind, enabled, colors)
            .debug_selector(move || id.to_string()),
    )
}

/// The filled danger button (Archive, Leave a private channel).
fn danger(id: &'static str, label: String, enabled: bool, theme: &themes::Theme) -> Stateful<Div> {
    crate::controls::no_focus_on_click(
        crate::controls::danger_button(id, label, enabled, theme)
            .debug_selector(move || id.to_string()),
    )
}

/// A dialog button in the small size (board `btn-sm`), as
/// [`crate::controls::button_small`] draws it.
fn small(b: Stateful<Div>) -> Stateful<Div> {
    b.min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_0)
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
}

pub(crate) fn footer() -> Div {
    div().flex().flex_none().gap(metrics::SPACE_4).justify_end()
}

/// Why a name cannot be used, in the active language.
pub fn name_problem_text(p: NameProblem, l: &Localizer) -> String {
    match p {
        NameProblem::Empty => t!(l, "channel-name-empty"),
        NameProblem::TooLong { max } => t!(l, "channel-name-too-long", max = max),
        NameProblem::Characters => t!(l, "channel-name-characters"),
    }
    .into_owned()
}

// ---- Create -------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreateChannelEvent {
    /// Create `name` (normalized and checked); `private` makes it invite-only.
    /// `purpose` is the optional description, set once the channel exists;
    /// the host then offers to add people (step 2).
    Create {
        name: String,
        private: bool,
        purpose: Option<String>,
    },
    Cancel,
}

pub struct CreateChannelDialog {
    name: Entity<TextInput>,
    /// The optional description (board CreateChannel).
    purpose: Entity<TextInput>,
    check: NameCheck,
    private: bool,
    /// The provider's answer to the last try (a taken name, ...).
    error: Option<String>,
    /// A create is on its way; the button waits for the answer.
    pending: bool,
    _sub: Subscription,
}

impl EventEmitter<CreateChannelEvent> for CreateChannelDialog {}

impl Focusable for CreateChannelDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl CreateChannelDialog {
    pub fn new(check: NameCheck, cx: &mut Context<Self>) -> Self {
        let l = i18n::gpui::localizer(cx);
        let name = single_line(cx, t!(l, "channel-create-name-placeholder").into_owned());
        let sub = cx.subscribe(&name, |this, _, _: &TextInputEvent, cx| {
            this.error = None;
            cx.notify();
        });
        let purpose = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_placeholder(t!(l, "channel-edit-purpose-placeholder").into_owned());
            i
        });
        Self {
            name,
            purpose,
            check,
            private: false,
            error: None,
            pending: false,
            _sub: sub,
        }
    }

    pub fn set_name(&mut self, text: &str, cx: &mut Context<Self>) {
        self.name.update(cx, |t, cx| t.set_text(text, cx));
        self.error = None;
        cx.notify();
    }

    pub fn set_private(&mut self, private: bool, cx: &mut Context<Self>) {
        self.private = private;
        cx.notify();
    }

    pub fn private(&self) -> bool {
        self.private
    }

    /// The name as it will be created.
    pub fn name(&self, cx: &App) -> String {
        (self.check)(self.name.read(cx).text()).name
    }

    /// What is wrong with the typed name, if anything.
    pub fn problem(&self, cx: &App) -> Option<NameProblem> {
        (self.check)(self.name.read(cx).text()).problem
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Sets the description (the field is typed into in the app).
    pub fn set_purpose(&mut self, text: &str, cx: &mut Context<Self>) {
        self.purpose.update(cx, |t, cx| t.set_text(text, cx));
    }

    /// The description as it will be set; `None` when blank.
    pub fn purpose(&self, cx: &App) -> Option<String> {
        Some(self.purpose.read(cx).text().trim().to_string()).filter(|p| !p.is_empty())
    }

    /// The provider refused the name (`Some`) or the host clears the wait.
    pub fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.error = error;
        self.pending = false;
        cx.notify();
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if self.pending || self.problem(cx).is_some() {
            return;
        }
        self.pending = true;
        self.error = None;
        let name = self.name(cx);
        let purpose = self.purpose(cx);
        cx.emit(CreateChannelEvent::Create {
            name,
            private: self.private,
            purpose,
        });
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(CreateChannelEvent::Cancel);
    }
}

/// A visibility card (the board's `.radio-card`): a radio, an icon and the
/// title over one line; the chosen one has the accent ring on the soft accent.
fn visibility_card(
    id: &'static str,
    icon: crate::icon::IconName,
    title: String,
    desc: String,
    on: bool,
    theme: &themes::Theme,
) -> Stateful<Div> {
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let radio = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .mt(metrics::SPACE_1)
        .size(metrics::SPACE_6)
        .rounded(metrics::radius_full())
        .map(|d| {
            if on {
                // The ring: an accent disc with the card's ground inside.
                d.bg(colors.element_background).child(
                    div()
                        .size(metrics::SPACE_3)
                        .rounded(metrics::radius_full())
                        .bg(colors.surface_background),
                )
            } else {
                d.border(metrics::border_width_hairline())
                    .border_color(colors.border_strong)
                    .bg(colors.surface_background)
            }
        });
    let aria = SharedString::from(title.clone());
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .role(gpui::Role::RadioButton)
        .aria_label(aria)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .flex()
        .flex_1()
        .min_w_0()
        .gap(metrics::SPACE_5)
        .p(metrics::SPACE_5)
        .rounded(metrics::radius_md())
        .border(metrics::border_width_hairline())
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(colors))
        .map(|d| {
            if on {
                d.border_color(colors.element_background)
                    .bg(colors.accent_soft)
                    .shadow(vec![crate::controls::ring_band(
                        colors.element_background,
                        gpui::px(1.0),
                        false,
                    )])
            } else {
                d.border_color(colors.border_strong)
                    .bg(colors.surface_background)
            }
        })
        .child(radio)
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(metrics::SPACE_1)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .text_size(metrics::font_size_md())
                        .font_weight(metrics::font_weight_semibold())
                        .text_color(if on {
                            tokens.accent_soft_text
                        } else {
                            colors.text
                        })
                        .child(
                            crate::icon::Icon::new(icon)
                                .size(metrics::ICON_SIZE_BASE)
                                .color(if on {
                                    tokens.accent_soft_text
                                } else {
                                    colors.text
                                }),
                        )
                        .child(title),
                )
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(desc),
                ),
        )
}

/// One step of the stepper: a numbered disc and its name, the current one
/// on the accent.
fn step(n: &'static str, name: String, on: bool, theme: &themes::Theme) -> Div {
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    div()
        .flex()
        .items_center()
        .gap(metrics::SPACE_3)
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_semibold())
        .text_color(if on { colors.text } else { tokens.text_subtle })
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::text_rows(
                    metrics::SPACE_7,
                    &[metrics::font_size_2xs()],
                ))
                .rounded(metrics::radius_full())
                .text_size(metrics::font_size_2xs())
                .map(|d| {
                    if on {
                        d.bg(colors.element_background)
                            .text_color(colors.text_on_accent)
                    } else {
                        d.bg(tokens.bg_sunken)
                            .border(metrics::border_width_hairline())
                            .border_color(colors.border)
                    }
                })
                .child(n),
        )
        .child(name)
}

impl Render for CreateChannelDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let typed = self.name.read(cx).text().to_string();
        let ChannelName { name, problem } = (self.check)(&typed);
        // Say what is wrong only once something is typed; a name the rules
        // can fix is offered as a suggestion to take.
        let suggestion = (!name.is_empty() && name != typed).then(|| name.clone());
        let line = match (&self.error, problem) {
            (Some(e), _) => Some((e.clone(), true, None)),
            (None, Some(p)) if !typed.trim().is_empty() => {
                Some((name_problem_text(p, &l), true, None))
            }
            (None, None) if suggestion.is_some() => Some((
                t!(l, "channel-create-as", name = name.clone()).into_owned(),
                false,
                suggestion,
            )),
            _ => None,
        };
        let can = problem.is_none() && !self.pending;
        let error = line.as_ref().is_some_and(|(_, e, _)| *e);
        let kind = |id: &'static str,
                    private: bool,
                    icon: crate::icon::IconName,
                    title: String,
                    desc: String| {
            let on = self.private == private;
            crate::controls::on_activate(
                visibility_card(id, icon, title, desc, on, &theme),
                cx,
                move |d: &mut Self, _, cx| d.set_private(private, cx),
            )
        };
        let visibility = t!(l, "channel-create-visibility").into_owned();
        let this = cx.entity();
        // The name field: a hash before the name, red while it is wrong.
        let name_field = field_frame(
            false,
            &colors,
            if error {
                theme.status().error
            } else {
                tokens.border_control
            },
        )
        .debug_selector(|| "create-channel-name".into())
        .gap(metrics::SPACE_3)
        .child(
            crate::icon::Icon::new(crate::icon::IconName::Hash)
                .size(metrics::ICON_SIZE_MD)
                .color(tokens.text_subtle),
        )
        .child(div().flex_1().min_w_0().child(self.name.clone()));
        let hint_line = line.map(|(text, err, take)| {
            let colour = if err {
                theme.status().error
            } else {
                tokens.text_subtle
            };
            div()
                .debug_selector(|| "create-channel-hint".into())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(metrics::SPACE_3)
                .text_size(metrics::font_size_xs())
                .text_color(colour)
                .when(err, |d| {
                    d.child(
                        crate::icon::Icon::new(crate::icon::IconName::Alert)
                            .size(metrics::ICON_SIZE_SM)
                            .color(colour),
                    )
                })
                .child(text)
                .when_some(take, |d, take| {
                    let v = this.clone();
                    let fill = take.clone();
                    d.child(crate::controls::on_activate_app(
                        crate::controls::no_focus_on_click(
                            crate::controls::button_small(
                                "create-channel-suggestion",
                                take,
                                ButtonKind::Secondary,
                                &colors,
                            )
                            .debug_selector(|| "create-channel-suggestion".into()),
                        ),
                        move |_, cx| v.update(cx, |d, cx| d.set_name(&fill, cx)),
                    ))
                })
        });
        let v = this.clone();
        frame(
            "create-channel",
            t!(l, "channel-create-title").into_owned().into(),
            &colors,
        )
        .debug_selector(|| "create-channel".into())
        .p(metrics::SPACE_0)
        .gap(metrics::SPACE_0)
        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
            match ev.keystroke.key.as_str() {
                "escape" => this.cancel(cx),
                // Enter is Next; Shift+Enter starts a new line in the
                // description.
                "enter" if !ev.keystroke.modifiers.shift => this.submit(cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
        .child(
            div()
                .flex()
                .items_start()
                .gap(metrics::SPACE_5)
                .pt(metrics::SPACE_7)
                .pl(metrics::SPACE_8)
                .pr(metrics::SPACE_7)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(metrics::SPACE_2)
                        .child(title(t!(l, "channel-create-title").into_owned()))
                        .child(
                            div()
                                .text_size(metrics::font_size_sm())
                                .text_color(colors.text_muted)
                                .child(t!(l, "channel-create-subtitle").into_owned()),
                        ),
                )
                .child(
                    crate::controls::icon_button(
                        "create-channel-close",
                        crate::icon::IconName::X,
                        t!(l, "channel-close").into_owned(),
                        &colors,
                        move |_, cx| v.update(cx, |d, cx| d.cancel(cx)),
                    )
                    .debug_selector(|| "create-channel-close".into()),
                ),
        )
        .child(
            div()
                .debug_selector(|| "create-channel-steps".into())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .pt(metrics::SPACE_6)
                .px(metrics::SPACE_8)
                .child(step(
                    "1",
                    t!(l, "channel-create-step-details").into_owned(),
                    true,
                    &theme,
                ))
                .child(
                    div()
                        .w(metrics::SPACE_8)
                        .h(themes::metrics::border_width_hairline())
                        .bg(colors.border),
                )
                .child(step(
                    "2",
                    t!(l, "channel-create-step-people").into_owned(),
                    false,
                    &theme,
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_6)
                .pt(metrics::SPACE_6)
                .px(metrics::SPACE_8)
                .pb(metrics::SPACE_4)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_3)
                        .child(label(t!(l, "channel-field-name").into_owned(), &colors))
                        .child(name_field)
                        .children(hint_line),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_3)
                        .child(label(t!(l, "channel-create-purpose").into_owned(), &colors))
                        .child(
                            field_frame(false, &colors, tokens.border_control)
                                .debug_selector(|| "create-channel-purpose".into())
                                .items_start()
                                // One line at the design's text size, two once it
                                // grows: the 4 px padding twice and the border.
                                .h(metrics::ruled_rows(
                                    metrics::SPACE_12,
                                    &[metrics::font_size_md(), metrics::font_size_md()],
                                    metrics::SPACE_2 * 2.0 + metrics::border_width_hairline() * 2.0,
                                ))
                                .child(div().flex_1().min_w_0().child(self.purpose.clone())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_4)
                        .id("create-channel-visibility")
                        .role(gpui::Role::RadioGroup)
                        .aria_label(SharedString::from(visibility.clone()))
                        .child(label(visibility, &colors))
                        .child(
                            div()
                                .flex()
                                .gap(metrics::SPACE_4)
                                .child(kind(
                                    "create-channel-public",
                                    false,
                                    crate::icon::IconName::Hash,
                                    t!(l, "channel-create-public").into_owned(),
                                    t!(l, "channel-create-public-hint").into_owned(),
                                ))
                                .child(kind(
                                    "create-channel-private",
                                    true,
                                    crate::icon::IconName::Lock,
                                    t!(l, "channel-create-private").into_owned(),
                                    t!(l, "channel-create-private-hint").into_owned(),
                                )),
                        ),
                ),
        )
        .child(
            footer()
                .items_center()
                .mt(metrics::SPACE_4)
                .pt(metrics::SPACE_5)
                .px(metrics::SPACE_8)
                .pb(metrics::SPACE_7)
                .border_t(metrics::border_width_hairline())
                .border_color(tokens.border_subtle)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(t!(l, "channel-create-next-hint").into_owned()),
                )
                .child(crate::controls::on_activate(
                    button(
                        "create-channel-cancel",
                        t!(l, "channel-cancel").into_owned(),
                        false,
                        true,
                        &colors,
                    ),
                    cx,
                    |d, _, cx| d.cancel(cx),
                ))
                .child(crate::controls::on_activate(
                    button(
                        "create-channel-submit",
                        t!(l, "channel-create-next").into_owned(),
                        true,
                        can,
                        &colors,
                    ),
                    cx,
                    |d, _, cx| d.submit(cx),
                )),
        )
    }
}

// ---- Browse -------------------------------------------------------------

/// One channel in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowseRow {
    pub id: ConversationId,
    pub name: SharedString,
    pub private: bool,
    pub purpose: SharedString,
    pub members: Option<u32>,
    pub is_member: bool,
    /// The channel is archived (listed under the Archived chip).
    pub archived: bool,
}

/// A browser row's words, built when the rows or the join change, not per frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowseRowText {
    /// "12 members".
    pub meta: SharedString,
    /// The button's text: Join, Joining…, Open, Unarchive or Unarchiving….
    pub action: SharedString,
    /// The button's accessible name: "Join #design".
    pub action_label: SharedString,
}

/// Which channels the browser shows (its chips). The provider pages by
/// query only, so a filter applies to the pages loaded; Archived is the
/// exception: it changes what the provider is asked for ([`ChannelBrowserEvent::Archived`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowseFilter {
    #[default]
    All,
    Joined,
    NotJoined,
    /// Only the archived channels; the others show only the active ones.
    Archived,
}

impl BrowseFilter {
    pub const ALL: [BrowseFilter; 4] = [
        BrowseFilter::All,
        BrowseFilter::Joined,
        BrowseFilter::NotJoined,
        BrowseFilter::Archived,
    ];

    fn keeps(self, r: &BrowseRow) -> bool {
        match self {
            BrowseFilter::All => !r.archived,
            BrowseFilter::Joined => !r.archived && r.is_member,
            BrowseFilter::NotJoined => !r.archived && !r.is_member,
            BrowseFilter::Archived => r.archived,
        }
    }

    fn key(self) -> &'static str {
        match self {
            BrowseFilter::All => "all",
            BrowseFilter::Joined => "joined",
            BrowseFilter::NotJoined => "not-joined",
            BrowseFilter::Archived => "archived",
        }
    }

    fn label(self, l: &Localizer) -> String {
        match self {
            BrowseFilter::All => t!(l, "channel-browse-filter-all").into_owned(),
            BrowseFilter::Joined => t!(l, "channel-browse-filter-joined").into_owned(),
            BrowseFilter::NotJoined => t!(l, "channel-browse-filter-not-joined").into_owned(),
            BrowseFilter::Archived => t!(l, "channel-browse-filter-archived").into_owned(),
        }
    }
}

/// The browser's order. The provider answers in its own recommended order
/// only, so any other applies to the pages loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowseSort {
    /// As the provider answered.
    #[default]
    Recommended,
    Name,
    /// Most members first; unknown counts last.
    Members,
}

impl BrowseSort {
    pub const ALL: [BrowseSort; 3] = [
        BrowseSort::Recommended,
        BrowseSort::Name,
        BrowseSort::Members,
    ];

    fn key(self) -> &'static str {
        match self {
            BrowseSort::Recommended => "recommended",
            BrowseSort::Name => "name",
            BrowseSort::Members => "members",
        }
    }

    fn label(self, l: &Localizer) -> String {
        match self {
            BrowseSort::Recommended => t!(l, "channel-browse-sort-recommended").into_owned(),
            BrowseSort::Name => t!(l, "channel-browse-sort-name").into_owned(),
            BrowseSort::Members => t!(l, "channel-browse-sort-members").into_owned(),
        }
    }
}

/// Indexes of the `rows` that `filter` keeps, in `sort` order.
fn browse_order(rows: &[BrowseRow], filter: BrowseFilter, sort: BrowseSort) -> Vec<usize> {
    let mut shown: Vec<usize> = (0..rows.len())
        .filter(|&i| filter.keeps(&rows[i]))
        .collect();
    match sort {
        BrowseSort::Recommended => {}
        BrowseSort::Name => shown.sort_by(|&a, &b| {
            rows[a]
                .name
                .to_lowercase()
                .cmp(&rows[b].name.to_lowercase())
        }),
        BrowseSort::Members => shown.sort_by(|&a, &b| rows[b].members.cmp(&rows[a].members)),
    }
    shown
}

/// Wait after the last keystroke before the browser asks for a new page.
pub const BROWSE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelBrowserEvent {
    /// The search text settled ([`BROWSE_DEBOUNCE`] after the last
    /// keystroke); the host drops any page on its way and loads the first
    /// one for it.
    Query(String),
    /// The next page for the current text.
    More,
    Join(ConversationId),
    /// Bring an archived channel back.
    Unarchive(ConversationId),
    /// The Archived chip went on or off: the host drops any page on its way
    /// and loads the first one of the archived (or the active) channels.
    Archived(bool),
    /// A channel the user is in already: go to it.
    Open(ConversationId),
    /// Create a channel instead.
    Create,
    Cancel,
}

pub struct ChannelBrowser {
    query: Entity<TextInput>,
    rows: Vec<BrowseRow>,
    texts: Vec<BrowseRowText>,
    /// The timer for the typed query; a new keystroke drops (cancels) it.
    pending: Option<gpui::Task<()>>,
    private_label: SharedString,
    /// "Joined", beside the name of a channel the user is in.
    joined_label: SharedString,
    /// "Archived", beside the name of an archived channel.
    archived_label: SharedString,
    loading: bool,
    has_more: bool,
    error: Option<String>,
    /// The channel a join or an unarchive is on its way for.
    joining: Option<ConversationId>,
    filter: BrowseFilter,
    sort: BrowseSort,
    /// The sort menu is open.
    sort_open: bool,
    /// The rows shown, as indexes into `rows`: those `filter` keeps in
    /// `sort` order, rebuilt when the rows, filter or sort change.
    shown: Vec<usize>,
    _sub: Subscription,
}

impl EventEmitter<ChannelBrowserEvent> for ChannelBrowser {}

impl Focusable for ChannelBrowser {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.read(cx).focus_handle(cx)
    }
}

impl ChannelBrowser {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let l = i18n::gpui::localizer(cx);
        let query = single_line(cx, t!(l, "channel-browse-placeholder").into_owned());
        let sub = cx.subscribe(&query, |this, input, _: &TextInputEvent, cx| {
            let text = input.read(cx).text().to_string();
            this.loading = true;
            this.pending = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BROWSE_DEBOUNCE).await;
                this.update(cx, |this, cx| {
                    this.pending = None;
                    cx.emit(ChannelBrowserEvent::Query(text));
                })
                .ok();
            }));
            cx.notify();
        });
        Self {
            query,
            rows: Vec::new(),
            texts: Vec::new(),
            pending: None,
            private_label: t!(l, "channel-create-private").into_owned().into(),
            joined_label: t!(l, "channel-browse-joined").into_owned().into(),
            archived_label: t!(l, "channel-browse-archived").into_owned().into(),
            loading: true,
            has_more: false,
            error: None,
            joining: None,
            filter: BrowseFilter::default(),
            sort: BrowseSort::default(),
            sort_open: false,
            shown: Vec::new(),
            _sub: sub,
        }
    }

    pub fn filter(&self) -> BrowseFilter {
        self.filter
    }

    pub fn sort(&self) -> BrowseSort {
        self.sort
    }

    /// A filter chip: shows the loaded channels it keeps; later pages
    /// ("Show more", a new query) go through it too.
    /// Going into or out of Archived asks the provider for another list: the
    /// rows are dropped, the browser waits, and the host is told.
    pub fn set_filter(&mut self, filter: BrowseFilter, cx: &mut Context<Self>) {
        let was = self.filter == BrowseFilter::Archived;
        let now = filter == BrowseFilter::Archived;
        self.filter = filter;
        if was != now {
            self.rows.clear();
            self.texts.clear();
            self.shown.clear();
            self.has_more = false;
            self.loading = true;
            self.error = None;
            self.joining = None;
            cx.emit(ChannelBrowserEvent::Archived(now));
        } else {
            self.reshow();
        }
        cx.notify();
    }

    /// A pick in the sort menu: orders the loaded channels, later pages too.
    pub fn set_sort(&mut self, sort: BrowseSort, cx: &mut Context<Self>) {
        self.sort = sort;
        self.sort_open = false;
        self.reshow();
        cx.notify();
    }

    fn toggle_sort_menu(&mut self, cx: &mut Context<Self>) {
        self.sort_open = !self.sort_open;
        cx.notify();
    }

    /// The rows shown, in the order shown.
    pub fn shown_rows(&self) -> impl Iterator<Item = &BrowseRow> {
        self.shown.iter().filter_map(|&i| self.rows.get(i))
    }

    /// Whether the filter or the order hides something of what the provider
    /// has not sent yet, so the browser says it applies to the loaded pages.
    pub fn within_loaded(&self) -> bool {
        self.has_more
            && (matches!(self.filter, BrowseFilter::Joined | BrowseFilter::NotJoined)
                || self.sort != BrowseSort::Recommended)
    }

    fn reshow(&mut self) {
        self.shown = browse_order(&self.rows, self.filter, self.sort);
    }

    pub fn query(&self, cx: &App) -> String {
        self.query.read(cx).text().to_string()
    }

    pub fn set_query(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query.update(cx, |t, cx| t.set_text(text, cx));
    }

    pub fn rows(&self) -> &[BrowseRow] {
        &self.rows
    }

    pub fn row_texts(&self) -> &[BrowseRowText] {
        &self.texts
    }

    /// Rebuilds the rows' words (rows, language or the join changed).
    fn relabel(&mut self, cx: &App) {
        let l = i18n::gpui::localizer(cx);
        self.texts = self
            .rows
            .iter()
            .map(|r| {
                let mut meta = String::new();
                // "Joined" is a mark beside the name, not part of this line.
                if let Some(n) = r.members {
                    meta.push_str(&t!(l, "channel-browse-members", count = n));
                }
                let name = r.name.to_string();
                let (action, action_label) = if r.archived {
                    (
                        if self.joining.as_ref() == Some(&r.id) {
                            t!(l, "channel-browse-unarchiving")
                        } else {
                            t!(l, "channel-browse-unarchive")
                        },
                        t!(l, "channel-browse-unarchive-label", name = name),
                    )
                } else if r.is_member {
                    (
                        t!(l, "channel-browse-open"),
                        t!(l, "channel-browse-open-label", name = name),
                    )
                } else if self.joining.as_ref() == Some(&r.id) {
                    (
                        t!(l, "channel-browse-joining"),
                        t!(l, "channel-browse-join-label", name = name),
                    )
                } else {
                    (
                        t!(l, "channel-browse-join"),
                        t!(l, "channel-browse-join-label", name = name),
                    )
                };
                BrowseRowText {
                    meta: meta.into(),
                    action: action.into_owned().into(),
                    action_label: action_label.into_owned().into(),
                }
            })
            .collect();
    }

    /// A page arrived: the first replaces the list, a later one extends it.
    pub fn set_page(
        &mut self,
        rows: Vec<BrowseRow>,
        first: bool,
        has_more: bool,
        cx: &mut Context<Self>,
    ) {
        if first {
            self.rows = rows;
        } else {
            self.rows.extend(rows);
        }
        self.has_more = has_more;
        self.loading = false;
        self.relabel(cx);
        self.reshow();
        self.error = None;
        cx.notify();
    }

    pub fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.error = error;
        self.loading = false;
        self.joining = None;
        self.relabel(cx);
        cx.notify();
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Join (or open) the `ix`th row shown.
    fn join(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(r) = self.shown.get(ix).and_then(|&i| self.rows.get(i)) else {
            return;
        };
        if r.archived {
            if self.joining.is_none() {
                let id = r.id.clone();
                self.joining = Some(id.clone());
                self.relabel(cx);
                cx.emit(ChannelBrowserEvent::Unarchive(id));
                cx.notify();
            }
        } else if r.is_member {
            cx.emit(ChannelBrowserEvent::Open(r.id.clone()));
        } else if self.joining.is_none() {
            let id = r.id.clone();
            self.joining = Some(id.clone());
            self.relabel(cx);
            cx.emit(ChannelBrowserEvent::Join(id));
            cx.notify();
        }
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        if self.has_more && !self.loading {
            self.loading = true;
            cx.emit(ChannelBrowserEvent::More);
            cx.notify();
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(ChannelBrowserEvent::Cancel);
    }
}

impl Render for ChannelBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let controls = self.render_controls(window, cx);
        let mut list = div()
            .id("browse-list")
            .debug_selector(|| "browse-list".into())
            .role(gpui::Role::List)
            .flex()
            .flex_col()
            .max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
            // In a short window the list gives up height first, so the
            // footer stays on screen.
            .min_h_0()
            .overflow_y_scroll();
        let shown = self
            .shown
            .iter()
            .filter_map(|&i| Some((self.rows.get(i)?, self.texts.get(i)?)));
        for (ix, (r, text)) in shown.enumerate() {
            let busy = self.joining.as_ref() == Some(&r.id);
            let sel = if r.archived {
                format!("browse-unarchive-{ix}")
            } else if r.is_member {
                format!("browse-open-{ix}")
            } else {
                format!("browse-join-{ix}")
            };
            let meta = text.meta.clone();
            let action = crate::controls::compact(
                crate::controls::button(
                    ("browse-action", ix),
                    text.action.clone(),
                    if r.is_member || r.archived {
                        ButtonKind::Secondary
                    } else {
                        ButtonKind::Primary
                    },
                    !busy,
                    &colors,
                )
                .debug_selector(move || sel.clone())
                .role(gpui::Role::Button)
                .aria_label(text.action_label.clone()),
            );
            // The board's 36 px tile with the channel's hash or lock.
            let tile = div()
                .id(("browse-kind", ix))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::LAYOUT_MSG_AVATAR)
                .rounded(metrics::radius_md())
                .bg(tokens.bg_sunken)
                .border(metrics::border_width_hairline())
                .border_color(colors.border)
                .when(r.private, |d| {
                    d.role(gpui::Role::Image)
                        .aria_label(self.private_label.clone())
                })
                .child(
                    crate::icon::Icon::new(if r.private {
                        crate::icon::IconName::Lock
                    } else {
                        crate::icon::IconName::Hash
                    })
                    .size(metrics::ICON_SIZE_MD)
                    .color(colors.text_muted),
                );
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .px(metrics::SPACE_2)
                    .py(metrics::SPACE_5)
                    .when(ix > 0, |d| {
                        d.border_t(metrics::border_width_hairline())
                            .border_color(tokens.border_subtle)
                    })
                    .child(tile)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(metrics::SPACE_1)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(metrics::SPACE_2)
                                    .min_w_0()
                                    .text_size(metrics::font_size_md())
                                    .font_weight(metrics::font_weight_semibold())
                                    .child(div().min_w_0().truncate().child(r.name.clone()))
                                    .when(r.archived, |d| {
                                        d.child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("browse-archived-{ix}")
                                                })
                                                .flex()
                                                .flex_none()
                                                .items_center()
                                                .gap(metrics::SPACE_1)
                                                .text_size(metrics::font_size_xs())
                                                .font_weight(metrics::font_weight_semibold())
                                                .text_color(colors.text_muted)
                                                .child(
                                                    crate::icon::Icon::new(
                                                        crate::icon::IconName::Archive,
                                                    )
                                                    .size(metrics::ICON_SIZE_SM)
                                                    .color(colors.text_muted),
                                                )
                                                .child(self.archived_label.clone()),
                                        )
                                    })
                                    .when(r.is_member && !r.archived, |d| {
                                        d.child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("browse-joined-{ix}")
                                                })
                                                .flex()
                                                .flex_none()
                                                .items_center()
                                                .gap(metrics::SPACE_1)
                                                .text_size(metrics::font_size_xs())
                                                .font_weight(metrics::font_weight_semibold())
                                                .text_color(theme.status().success)
                                                .child(
                                                    crate::icon::Icon::new(
                                                        crate::icon::IconName::Check,
                                                    )
                                                    .size(metrics::ICON_SIZE_SM)
                                                    .color(theme.status().success),
                                                )
                                                .child(self.joined_label.clone()),
                                        )
                                    }),
                            )
                            .when(!meta.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(metrics::font_size_xs())
                                        .text_color(tokens.text_subtle)
                                        .child(meta),
                                )
                            })
                            .when(!r.purpose.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(metrics::font_size_sm())
                                        .text_color(colors.text_muted)
                                        .truncate()
                                        .child(r.purpose.clone()),
                                )
                            }),
                    )
                    .child(crate::controls::on_activate(action, cx, move |d, _, cx| {
                        d.join(ix, cx)
                    })),
            );
        }
        // "6 results for “design”" once a search has rows.
        let query = self.query.read(cx).text().trim().to_string();
        let results =
            (!query.is_empty() && !self.shown.is_empty() && self.error.is_none()).then(|| {
                t!(
                    l,
                    "channel-browse-results",
                    count = self.shown.len(),
                    query = query.clone()
                )
                .into_owned()
            });
        let within = (self.within_loaded() && self.error.is_none())
            .then(|| t!(l, "channel-browse-within-loaded").into_owned());
        let status = if let Some(e) = &self.error {
            Some(hint(e.clone(), true, &theme))
        } else if self.loading && self.rows.is_empty() {
            Some(hint(
                t!(l, "channel-browse-loading").into_owned(),
                false,
                &theme,
            ))
        } else if self.rows.is_empty() {
            Some(hint(
                t!(l, "channel-browse-empty").into_owned(),
                false,
                &theme,
            ))
        } else if self.shown.is_empty() {
            Some(hint(
                t!(l, "channel-browse-filtered-empty").into_owned(),
                false,
                &theme,
            ))
        } else {
            None
        };
        frame(
            "channel-browser",
            t!(l, "channel-browse-title").into_owned().into(),
            &colors,
        )
        .debug_selector(|| "channel-browser".into())
        // Shrinks to the host's height (the window); the list scrolls.
        .min_h_0()
        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
            if ev.keystroke.key == "escape" {
                this.cancel(cx);
                cx.stop_propagation();
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(metrics::SPACE_4)
                .child(title(t!(l, "channel-browse-title").into_owned()))
                .child(crate::controls::on_activate(
                    crate::controls::no_focus_on_click(
                        crate::controls::button_frame(
                            "browse-create",
                            ButtonKind::Primary,
                            true,
                            &colors,
                        )
                        .debug_selector(|| "browse-create".into())
                        .gap(metrics::SPACE_3)
                        .child(
                            crate::icon::Icon::new(crate::icon::IconName::Plus)
                                .size(metrics::ICON_SIZE_MD)
                                .color(colors.text_on_accent),
                        )
                        .child(t!(l, "channel-browse-create").into_owned()),
                    ),
                    cx,
                    |_, _, cx| cx.emit(ChannelBrowserEvent::Create),
                )),
        )
        .child(
            field_frame(false, &colors, tokens.border_control)
                .debug_selector(|| "browse-query".into())
                .gap(metrics::SPACE_4)
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::Search)
                        .size(metrics::ICON_SIZE_MD)
                        .color(tokens.text_subtle),
                )
                .child(div().flex_1().min_w_0().child(self.query.clone())),
        )
        .child(controls)
        .children(results.map(|r| {
            div()
                .debug_selector(|| "browse-count".into())
                .text_size(metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(r)
        }))
        .children(within.map(|w| {
            div()
                .debug_selector(|| "browse-within-loaded".into())
                .text_size(metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(w)
        }))
        .children(status.map(|s| s.debug_selector(|| "browse-status".into())))
        .child(list)
        .child(
            footer()
                .when(self.has_more, |d| {
                    d.child(crate::controls::on_activate(
                        button(
                            "browse-more",
                            t!(l, "channel-browse-more").into_owned(),
                            false,
                            !self.loading,
                            &colors,
                        ),
                        cx,
                        |d, _, cx| d.more(cx),
                    ))
                })
                .child(crate::controls::on_activate(
                    button(
                        "browse-close",
                        t!(l, "channel-close").into_owned(),
                        false,
                        true,
                        &colors,
                    ),
                    cx,
                    |d, _, cx| d.cancel(cx),
                )),
        )
    }
}

impl ChannelBrowser {
    /// The filter chips and the sort (board CreateChannel's browser:
    /// "All channels  Joined  Not joined ... Sort  Most members ⌄").
    fn render_controls(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_4);
        for f in BrowseFilter::ALL {
            let on = self.filter == f;
            let fg = if on {
                tokens.accent_soft_text
            } else {
                colors.text_muted
            };
            let chip = crate::settings_controls::chip(
                format!("browse-filter-{}", f.key()),
                f.label(&l),
                on,
                &colors,
                tokens.accent_soft_text,
            )
            .gap(metrics::SPACE_2)
            .role(gpui::Role::RadioButton)
            .aria_selected(on)
            .when(f == BrowseFilter::All, |d| {
                // The board's All chip leads with the channel hash; the
                // label is added first, so the row is reversed.
                d.flex_row_reverse().child(
                    crate::icon::Icon::new(crate::icon::IconName::Hash)
                        .size(metrics::ICON_SIZE_SM)
                        .color(fg),
                )
            });
            row = row.child(crate::controls::on_activate(chip, cx, move |b, _, cx| {
                b.set_filter(f, cx)
            }));
        }
        let current = self.sort.label(&l);
        let trigger = crate::settings_controls::pill_trigger(
            "browse-sort",
            current.clone(),
            self.sort_open,
            &colors,
        )
        .role(gpui::Role::Button)
        .aria_label(t!(l, "channel-browse-sort-label", sort = current).into_owned());
        let trigger = crate::controls::on_activate(trigger, cx, |b, _, cx| b.toggle_sort_menu(cx));
        let options = self.sort_open.then(|| {
            BrowseSort::ALL
                .into_iter()
                .map(|s| {
                    let el = crate::settings_controls::select_option(
                        format!("browse-sort-{}", s.key()),
                        s.label(&l),
                        s == self.sort,
                        &colors,
                    );
                    crate::controls::on_activate(el, cx, move |b, _, cx| b.set_sort(s, cx))
                })
                .collect()
        });
        let this = cx.entity();
        let select = crate::settings_controls::select_below(
            "browse-sort",
            trigger,
            crate::settings_controls::PILL_HEIGHT,
            options,
            &colors,
            move |_, cx| {
                this.update(cx, |b, cx| {
                    b.sort_open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        );
        // "Sort" and its menu stay together at the end of the row; when the
        // chips leave no room they wrap to the next line as one.
        row.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_4)
                .ml_auto()
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(t!(l, "channel-browse-sort").into_owned()),
                )
                .child(select),
        )
    }
}

// ---- Edit ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditField {
    Name,
    Topic,
    /// The description: what the channel is for.
    Purpose,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditChannelEvent {
    /// The fields that changed (`None`: unchanged); the name normalized.
    Save {
        name: Option<String>,
        topic: Option<String>,
        purpose: Option<String>,
    },
    Cancel,
}

pub struct EditChannelDialog {
    name: Entity<TextInput>,
    topic: Entity<TextInput>,
    purpose: Entity<TextInput>,
    initial: [String; 3],
    /// Channels can be renamed; a group or direct message cannot.
    can_rename: bool,
    /// The name field was typed in: only then is a rename sent, so a stored
    /// name the rules would spell differently is never rewritten unasked.
    name_dirty: bool,
    check: NameCheck,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditChannelEvent> for EditChannelDialog {}

impl Focusable for EditChannelDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let first = if self.can_rename {
            &self.name
        } else {
            &self.topic
        };
        first.read(cx).focus_handle(cx)
    }
}

impl EditChannelDialog {
    pub fn new(
        name: &str,
        topic: &str,
        purpose: &str,
        can_rename: bool,
        check: NameCheck,
        cx: &mut Context<Self>,
    ) -> Self {
        let l = i18n::gpui::localizer(cx);
        let make = |cx: &mut Context<Self>, ph: String, text: &str| {
            let i = single_line(cx, ph);
            i.update(cx, |t, cx| t.set_text(text, cx));
            i
        };
        let n = make(
            cx,
            t!(l, "channel-create-name-placeholder").into_owned(),
            name,
        );
        let t = make(
            cx,
            t!(l, "channel-edit-topic-placeholder").into_owned(),
            topic,
        );
        let p = make(
            cx,
            t!(l, "channel-edit-purpose-placeholder").into_owned(),
            purpose,
        );
        let mut subs: Vec<Subscription> = [&t, &p]
            .into_iter()
            .map(|i| cx.subscribe(i, |_, _, _: &TextInputEvent, cx| cx.notify()))
            .collect();
        subs.push(cx.subscribe(&n, |this, _, _: &TextInputEvent, cx| {
            this.name_dirty = true;
            cx.notify();
        }));
        Self {
            name: n,
            topic: t,
            purpose: p,
            initial: [name.to_string(), topic.to_string(), purpose.to_string()],
            can_rename,
            name_dirty: false,
            check,
            _subs: subs,
        }
    }

    fn input(&self, f: EditField) -> &Entity<TextInput> {
        match f {
            EditField::Name => &self.name,
            EditField::Topic => &self.topic,
            EditField::Purpose => &self.purpose,
        }
    }

    pub fn set_field(&mut self, f: EditField, text: &str, cx: &mut Context<Self>) {
        self.input(f).update(cx, |t, cx| t.set_text(text, cx));
        if f == EditField::Name {
            self.name_dirty = true;
        }
        cx.notify();
    }

    /// The typed name, when the person changed it.
    fn new_name(&self, cx: &App) -> Option<ChannelName> {
        if !self.can_rename || !self.name_dirty {
            return None;
        }
        let n = (self.check)(self.name.read(cx).text());
        (n.name != self.initial[0]).then_some(n)
    }

    /// What is wrong with a changed name, if anything.
    pub fn problem(&self, cx: &App) -> Option<NameProblem> {
        self.new_name(cx).and_then(|n| n.problem)
    }

    fn changes(&self, cx: &App) -> (Option<String>, Option<String>, Option<String>) {
        let topic = self.topic.read(cx).text().trim().to_string();
        let purpose = self.purpose.read(cx).text().trim().to_string();
        (
            self.new_name(cx).map(|n| n.name),
            (topic != self.initial[1].trim()).then_some(topic),
            (purpose != self.initial[2].trim()).then_some(purpose),
        )
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.problem(cx).is_some() {
            return;
        }
        let (name, topic, purpose) = self.changes(cx);
        if name.is_none() && topic.is_none() && purpose.is_none() {
            cx.emit(EditChannelEvent::Cancel);
            return;
        }
        cx.emit(EditChannelEvent::Save {
            name,
            topic,
            purpose,
        });
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(EditChannelEvent::Cancel);
    }
}

impl Render for EditChannelDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let l = i18n::gpui::localizer(cx);
        let problem = self.problem(cx);
        let section = |text: String, input: &Entity<TextInput>, sel: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_2)
                .child(label(text, &colors))
                .child(field(input, sel, &theme))
        };
        frame(
            "edit-channel",
            t!(l, "channel-edit-title").into_owned().into(),
            &colors,
        )
        .debug_selector(|| "edit-channel".into())
        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
            match ev.keystroke.key.as_str() {
                "escape" => this.cancel(cx),
                "enter" => this.save(cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
        .child(title(t!(l, "channel-edit-title").into_owned()))
        .when(self.can_rename, |d| {
            d.child(
                section(
                    t!(l, "channel-field-name").into_owned(),
                    &self.name,
                    "edit-channel-name",
                )
                .children(problem.map(|p| hint(name_problem_text(p, &l), true, &theme))),
            )
        })
        .child(section(
            t!(l, "channel-field-topic").into_owned(),
            &self.topic,
            "edit-channel-topic",
        ))
        .child(section(
            t!(l, "channel-field-purpose").into_owned(),
            &self.purpose,
            "edit-channel-purpose",
        ))
        .child(
            footer()
                .child(crate::controls::on_activate(
                    button(
                        "edit-channel-cancel",
                        t!(l, "channel-cancel").into_owned(),
                        false,
                        true,
                        &colors,
                    ),
                    cx,
                    |d, _, cx| d.cancel(cx),
                ))
                .child(crate::controls::on_activate(
                    button(
                        "edit-channel-save",
                        t!(l, "channel-edit-save").into_owned(),
                        true,
                        problem.is_none(),
                        &colors,
                    ),
                    cx,
                    |d, _, cx| d.save(cx),
                )),
        )
    }
}

// ---- Confirm ------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmEvent {
    Confirm,
    Cancel,
    /// The extra button left of Cancel (Export settings first); the dialog
    /// stays open.
    Extra,
}

/// One row of a confirm's checklist: what the step removes. A fixed row is
/// always ticked; an optional one toggles and starts as `ticked` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecklistRow {
    pub label: SharedString,
    pub ticked: bool,
    pub optional: bool,
}

impl ChecklistRow {
    /// A row that is always removed.
    pub fn fixed(label: String) -> Self {
        Self {
            label: label.into(),
            ticked: true,
            optional: false,
        }
    }

    /// A row the person may tick.
    pub fn optional(label: String, ticked: bool) -> Self {
        Self {
            label: label.into(),
            ticked,
            optional: true,
        }
    }
}

/// The message a delete confirmation shows: its author, time, picture and
/// text, and the channel it is in (board MessageStates).
#[derive(Clone, Debug, PartialEq)]
pub struct DeletePreview {
    pub author: SharedString,
    pub time: SharedString,
    pub avatar: Option<domain::ImageRef>,
    pub text: SharedString,
    /// "#design-system" for a channel; `None` for a direct message.
    pub channel: Option<SharedString>,
}

/// "Leave #x?" and "Archive #x?", and the app's other destructive confirms
/// (remove a workspace, delete all data): a title, one line and two buttons.
pub struct ConfirmDialog {
    title: SharedString,
    body: SharedString,
    ok: SharedString,
    /// The other button's label, when it is not "Cancel".
    cancel: Option<SharedString>,
    /// Archive and leaving a private channel are filled in the danger colour.
    danger: bool,
    /// A quoted preview of the message, used by the message-delete prompt.
    preview: Option<SharedString>,
    /// The message card of the delete prompt: author, time and text.
    message: Option<DeletePreview>,
    /// The Delete key (and Cmd-Backspace on macOS) confirms as well; the
    /// message-delete prompt.
    delete_confirms: bool,
    /// A 34px tile beside the title (board `.ico`): on the danger soft ground
    /// for a danger dialog, the accent soft ground otherwise.
    icon: Option<crate::icon::IconName>,
    /// What the step removes, listed with check boxes under the body (the
    /// board's removal checklists); optional rows toggle.
    checklist: Vec<ChecklistRow>,
    /// A muted line under the title (board ErrorStates `.t-xs.t-muted`).
    subtitle: Option<SharedString>,
    /// A secondary button left of Cancel that emits [`ConfirmEvent::Extra`].
    extra: Option<SharedString>,
    /// A line above the buttons the host sets (an export's result); `true`
    /// reads it as an error.
    status: Option<(SharedString, bool)>,
    /// The name to type before the confirm button wakes, with its field
    /// (the board's remove-workspace confirm).
    typed: Option<(SharedString, Entity<TextInput>, Subscription)>,
    /// The dialog opens on Cancel: a stray Enter never confirms.
    cancel_focus: FocusHandle,
    ok_focus: FocusHandle,
}

impl EventEmitter<ConfirmEvent> for ConfirmDialog {}

impl Focusable for ConfirmDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        // With a name to type, the dialog opens in its field.
        match &self.typed {
            Some((_, input, _)) => input.read(cx).focus_handle(cx),
            None => self.cancel_focus.clone(),
        }
    }
}

impl ConfirmDialog {
    pub fn new(title: String, body: String, ok: String, cx: &mut Context<Self>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            ok: ok.into(),
            cancel: None,
            danger: false,
            preview: None,
            message: None,
            delete_confirms: false,
            icon: None,
            checklist: Vec::new(),
            subtitle: None,
            extra: None,
            status: None,
            typed: None,
            cancel_focus: cx.focus_handle().tab_stop(true),
            ok_focus: cx.focus_handle().tab_stop(true),
        }
    }

    /// Leads the title with `icon` in a tile (board `.ico`).
    pub fn icon(mut self, icon: Option<crate::icon::IconName>) -> Self {
        self.icon = icon;
        self
    }

    /// Lists what the step removes, each row with a ticked box.
    pub fn checklist(mut self, rows: Vec<String>) -> Self {
        self.checklist = rows.into_iter().map(ChecklistRow::fixed).collect();
        self
    }

    /// Lists what the step removes; optional rows toggle on a click.
    pub fn checklist_rows(mut self, rows: Vec<ChecklistRow>) -> Self {
        self.checklist = rows;
        self
    }

    /// The labels of the checklist rows, in order.
    pub fn row_labels(&self) -> Vec<String> {
        self.checklist.iter().map(|r| r.label.to_string()).collect()
    }

    /// Whether each checklist row is ticked, in order.
    pub fn ticked(&self) -> Vec<bool> {
        self.checklist.iter().map(|r| r.ticked).collect()
    }

    /// Flips optional row `ix`; a fixed row stays ticked.
    pub fn toggle_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.checklist.get_mut(ix).filter(|r| r.optional) {
            r.ticked = !r.ticked;
            cx.notify();
        }
    }

    /// A muted line under the title.
    pub fn subtitle(mut self, text: String) -> Self {
        self.subtitle = (!text.is_empty()).then(|| text.into());
        self
    }

    /// A secondary button left of Cancel, labelled `label`.
    pub fn extra(mut self, label: String) -> Self {
        self.extra = Some(label.into());
        self
    }

    /// Shows `text` above the buttons (`error` in the danger colour), or
    /// clears it.
    pub fn set_status(&mut self, text: Option<String>, error: bool, cx: &mut Context<Self>) {
        self.status = text.map(|t| (t.into(), error));
        cx.notify();
    }

    /// The status line, when set.
    pub fn status(&self) -> Option<&str> {
        self.status.as_ref().map(|(t, _)| t.as_ref())
    }

    /// Keeps the confirm button off until `name` is typed in a field above
    /// the buttons (case and surrounding spaces ignored).
    pub fn require_typed(mut self, name: String, cx: &mut Context<Self>) -> Self {
        let input = single_line(cx, name.clone());
        let sub = cx.subscribe(&input, |_, _, _: &TextInputEvent, cx| cx.notify());
        self.typed = Some((name.into(), input, sub));
        self
    }

    /// Whether the confirm button is on: always, unless a typed name is
    /// required and does not match yet.
    pub fn can_confirm(&self, cx: &App) -> bool {
        self.typed.as_ref().is_none_or(|(name, input, _)| {
            input
                .read(cx)
                .text()
                .trim()
                .eq_ignore_ascii_case(name.trim())
        })
    }

    /// The "Delete file?" question for the uploaded file `name`: danger, with
    /// the Delete key confirming. The host focuses [`confirm_focus`](Self::confirm_focus).
    pub fn delete_file(name: &str, l: &i18n::Localizer, cx: &mut Context<Self>) -> Self {
        Self::new(
            t!(l, "file-delete-title").into_owned(),
            t!(l, "file-delete-body", name = name).into_owned(),
            t!(l, "file-delete-confirm").into_owned(),
            cx,
        )
        .danger(true)
        .delete_confirms()
    }

    /// The question an app's control asks before it is pressed. Texts the app
    /// leaves out are the client's own.
    pub fn app_control(
        q: &domain::ControlConfirm,
        danger: bool,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = match &*q.title {
            "" => t!(l, "app-control-confirm-title").into_owned(),
            title => title.to_string(),
        };
        let ok = q.ok.as_deref().map_or_else(
            || t!(l, "app-control-confirm-ok").into_owned(),
            str::to_string,
        );
        let mut d = Self::new(title, q.text.to_string(), ok, cx).danger(danger);
        d.cancel = q.dismiss.as_deref().map(|s| s.to_string().into());
        d
    }

    /// Fills the confirm button in the danger colour.
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// Shows `text` in a quoted frame between the title and the body.
    pub fn preview(mut self, text: String) -> Self {
        self.preview = (!text.is_empty()).then(|| text.into());
        self
    }

    /// Shows the message being deleted as a card: avatar, author and time over
    /// its text (board MessageStates).
    pub fn message_preview(mut self, preview: DeletePreview) -> Self {
        self.message = Some(preview);
        self
    }

    /// The message card's data, when the dialog has one.
    pub fn message_preview_data(&self) -> Option<&DeletePreview> {
        self.message.as_ref()
    }

    /// Lets the Delete key (Cmd-Backspace on macOS) confirm. The host focuses
    /// the confirm button so Enter confirms too; Escape and Cancel still
    /// decline.
    pub fn delete_confirms(mut self) -> Self {
        self.delete_confirms = true;
        self
    }

    pub fn is_danger(&self) -> bool {
        self.danger
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Focus handle of the confirm button, for hosts that open on Delete.
    pub fn confirm_focus(&self) -> FocusHandle {
        self.ok_focus.clone()
    }

    /// The quoted preview, when the dialog has one.
    pub fn preview_str(&self) -> Option<&str> {
        self.preview.as_deref()
    }
}

/// Delete, or Cmd-Backspace on macOS (the shortcut that opens the prompt).
fn is_delete_key(k: &gpui::Keystroke) -> bool {
    let m = &k.modifiers;
    (k.key == "delete" && !m.modified())
        || (cfg!(target_os = "macos")
            && k.key == "backspace"
            && m.platform
            && !m.control
            && !m.alt
            && !m.shift)
}

impl Render for ConfirmDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let l = i18n::gpui::localizer(cx);
        let enabled = self.can_confirm(cx);
        // Three buttons (with the extra one) take the board's small size so
        // they fit one row.
        let compact = self.extra.is_some();
        let ok = if self.danger {
            danger("confirm-ok", self.ok.to_string(), enabled, &theme)
        } else {
            button("confirm-ok", self.ok.to_string(), true, enabled, &colors)
        }
        .when(compact, small);
        let typed = self.typed.as_ref().map(|(name, input, _)| {
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_3)
                .child(label(
                    t!(l, "confirm-type-name", name = name.to_string()).into_owned(),
                    &colors,
                ))
                .child(field(input, "confirm-type-field", &theme))
        });
        // Enter reaches only the focused button (Cancel first); held and
        // modified Enter are ignored there.
        let preview = if let Some(m) = &self.message {
            let tokens = themes::parla_tokens(&theme);
            Some(
                div()
                    .debug_selector(|| "confirm-preview".into())
                    .flex_none()
                    .flex()
                    .gap(metrics::LAYOUT_MSG_PAD_COZY)
                    .rounded(metrics::radius_md())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(tokens.bg_sunken)
                    .px(metrics::SPACE_5)
                    .py(metrics::LAYOUT_MSG_PAD_COZY)
                    .text_color(colors.text)
                    .child(crate::message_row::avatar_sized(
                        &m.author,
                        &theme,
                        metrics::LAYOUT_AVATAR_MD,
                        m.avatar.as_ref(),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::SPACE_1)
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(metrics::SPACE_3)
                                    .child(
                                        div()
                                            .text_size(metrics::font_size_sm())
                                            .font_weight(metrics::font_weight_bold())
                                            .child(m.author.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(metrics::font_size_xs())
                                            .text_color(tokens.text_subtle)
                                            .child(m.time.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(metrics::font_size_sm())
                                    .text_color(colors.text)
                                    .line_clamp(3)
                                    .child(m.text.clone()),
                            ),
                    ),
            )
        } else {
            self.preview.as_ref().map(|text| {
                div()
                    .debug_selector(|| "confirm-preview".into())
                    .flex_none()
                    .rounded(metrics::radius_md())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(colors.surface_background)
                    .p(metrics::SPACE_4)
                    .text_size(metrics::font_size_md())
                    .text_color(colors.text)
                    .line_clamp(3)
                    .child(text.clone())
            })
        };
        let card = self.message.is_some();
        let body = || {
            (!self.body.is_empty()).then(|| {
                div()
                    .text_size(if card {
                        metrics::font_size_sm()
                    } else {
                        metrics::font_size_md()
                    })
                    .text_color(colors.text_muted)
                    .child(self.body.clone())
            })
        };
        let checklist = (!self.checklist.is_empty()).then(|| {
            let tokens = themes::parla_tokens(&theme);
            div()
                .debug_selector(|| "confirm-checklist".into())
                .flex_none()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .rounded(metrics::radius_md())
                .border(metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(tokens.bg_sunken)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .text_size(metrics::font_size_sm())
                .text_color(colors.text)
                .children(self.checklist.iter().enumerate().map(|(i, row)| {
                    let line = div()
                        .id(("confirm-checklist", i))
                        .debug_selector(move || format!("confirm-checklist-{i}"))
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_4)
                        .child(crate::controls::check_box_small(
                            "check",
                            row.ticked,
                            &colors,
                            tokens.border_control,
                        ))
                        .child(div().flex_1().min_w_0().child(row.label.clone()));
                    if !row.optional {
                        return line.into_any_element();
                    }
                    crate::controls::on_activate(
                        line.role(gpui::Role::CheckBox)
                            .aria_label(row.label.clone())
                            .aria_toggled(if row.ticked {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .cursor_pointer()
                            .rounded(metrics::radius_sm())
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(crate::controls::focus_style(&colors)),
                        cx,
                        move |this, _, cx| this.toggle_row(i, cx),
                    )
                    .into_any_element()
                }))
        });
        let status = self.status.as_ref().map(|(text, error)| {
            div()
                .debug_selector(|| "confirm-status".into())
                .text_size(metrics::font_size_xs())
                .text_color(if *error {
                    theme.status().error
                } else {
                    colors.text_muted
                })
                .child(text.clone())
        });
        let extra = self.extra.clone().map(|label| {
            crate::controls::on_activate(
                small(button(
                    "confirm-extra",
                    label.to_string(),
                    false,
                    true,
                    &colors,
                )),
                cx,
                |_, _, cx| cx.emit(ConfirmEvent::Extra),
            )
        });
        frame("confirm-dialog", self.title.clone(), &colors)
            .debug_selector(|| "confirm-dialog".into())
            .role(gpui::Role::AlertDialog)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(ConfirmEvent::Cancel);
                    cx.stop_propagation();
                } else if this.delete_confirms && !ev.is_held && is_delete_key(&ev.keystroke) {
                    cx.emit(ConfirmEvent::Confirm);
                    cx.stop_propagation();
                }
            }))
            // The message delete prompt's title is 17 px (board MessageStates);
            // the other confirmations keep the dialogs' 20 px.
            .child({
                let heading = title(self.title.to_string())
                    .when(card, |d| d.text_size(metrics::font_size_xl()));
                let heading = match &self.subtitle {
                    Some(sub) => div()
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_1)
                        .child(heading)
                        .child(
                            div()
                                .debug_selector(|| "confirm-subtitle".into())
                                .text_size(metrics::font_size_xs())
                                .text_color(colors.text_muted)
                                .child(sub.clone()),
                        ),
                    None => heading,
                };
                match self.icon.filter(|_| !card) {
                    Some(icon) => {
                        let tokens = themes::parla_tokens(&theme);
                        let (ground, glyph) = if self.danger {
                            (tokens.danger_soft, theme.status().error)
                        } else {
                            (colors.accent_soft, tokens.accent_soft_text)
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_5)
                            .child(
                                div()
                                    .debug_selector(|| "confirm-icon".into())
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(metrics::LAYOUT_SUGGESTION_TILE)
                                    .rounded(metrics::radius_md())
                                    .bg(ground)
                                    .child(
                                        crate::icon::Icon::new(icon)
                                            .size(metrics::ICON_SIZE_MD)
                                            .color(glyph),
                                    ),
                            )
                            .child(div().flex_1().min_w_0().child(heading))
                            .into_any_element()
                    }
                    None => heading.into_any_element(),
                }
            })
            // The delete prompt reads its body before the message card, in
            // 13 px (board MessageStates); the others put the body last.
            .when(card, |d| d.children(body()))
            .children(preview)
            .when(!card, |d| d.children(body()))
            .children(checklist)
            .children(typed)
            .children(status)
            .child(
                footer()
                    .flex_wrap()
                    .children(extra)
                    .child(crate::controls::on_activate(
                        button(
                            "confirm-cancel",
                            self.cancel.as_ref().map_or_else(
                                || t!(l, "channel-cancel").into_owned(),
                                |c| c.to_string(),
                            ),
                            false,
                            true,
                            &colors,
                        )
                        .when(compact, small)
                        .track_focus(&self.cancel_focus),
                        cx,
                        |_, _, cx| cx.emit(ConfirmEvent::Cancel),
                    ))
                    .child(crate::controls::on_activate(
                        ok.track_focus(&self.ok_focus),
                        cx,
                        |this, _, cx| {
                            if this.can_confirm(cx) {
                                cx.emit(ConfirmEvent::Confirm)
                            }
                        },
                    )),
            )
    }
}

// ---- Invite -------------------------------------------------------------

/// One person who can be invited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteRow {
    pub id: UserId,
    pub name: SharedString,
    /// A second line: the handle, when it differs from the name.
    pub detail: SharedString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InviteEvent {
    Invite(Vec<UserId>),
    Cancel,
}

pub struct InviteDialog {
    title: SharedString,
    query: Entity<TextInput>,
    all: Vec<InviteRow>,
    /// Indices into `all` the filter keeps, at most [`INVITE_ROWS_MAX`].
    shown: Vec<usize>,
    picked: Vec<UserId>,
    /// The confirm button's text; the channel invite wording when unset.
    submit_label: Option<SharedString>,
    /// A line under the title, when set.
    note: Option<SharedString>,
    _sub: Subscription,
}

impl EventEmitter<InviteEvent> for InviteDialog {}

impl Focusable for InviteDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.read(cx).focus_handle(cx)
    }
}

impl InviteDialog {
    /// `people` are those not in the channel yet, in the order to show them.
    pub fn new(title: String, people: Vec<InviteRow>, cx: &mut Context<Self>) -> Self {
        let l = i18n::gpui::localizer(cx);
        let query = single_line(cx, t!(l, "channel-invite-placeholder").into_owned());
        let sub = cx.subscribe(&query, |this, input, _: &TextInputEvent, cx| {
            let q = input.read(cx).text().to_string();
            this.filter(&q);
            cx.notify();
        });
        let mut d = Self {
            title: title.into(),
            query,
            all: people,
            shown: Vec::new(),
            picked: Vec::new(),
            submit_label: None,
            note: None,
            _sub: sub,
        };
        d.filter("");
        d
    }

    /// Replaces the confirm button's text (it keeps no count).
    pub fn with_submit_label(mut self, label: impl Into<SharedString>) -> Self {
        self.submit_label = Some(label.into());
        self
    }

    /// Shows a line of explanation under the title.
    pub fn with_note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    fn filter(&mut self, q: &str) {
        let q = q.trim().to_lowercase();
        self.shown = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                q.is_empty()
                    || r.name.to_lowercase().contains(&q)
                    || r.detail.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .take(INVITE_ROWS_MAX)
            .collect();
    }

    pub fn set_query(&mut self, q: &str, cx: &mut Context<Self>) {
        self.query.update(cx, |t, cx| t.set_text(q, cx));
        self.filter(q);
        cx.notify();
    }

    /// The people the filter keeps.
    pub fn shown(&self) -> Vec<&InviteRow> {
        self.shown.iter().map(|&i| &self.all[i]).collect()
    }

    pub fn picked(&self) -> &[UserId] {
        &self.picked
    }

    pub fn toggle(&mut self, id: &UserId, cx: &mut Context<Self>) {
        match self.picked.iter().position(|u| u == id) {
            Some(i) => {
                self.picked.remove(i);
            }
            None => self.picked.push(id.clone()),
        }
        cx.notify();
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.picked.is_empty() {
            cx.emit(InviteEvent::Invite(self.picked.clone()));
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(InviteEvent::Cancel);
    }
}

impl Render for InviteDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let picked: HashSet<&UserId> = self.picked.iter().collect();
        let hover = colors.element_hover;
        let mut list = div()
            .id("invite-list")
            .role(gpui::Role::List)
            .flex()
            .flex_col()
            .min_h_0()
            .max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
            .overflow_y_scroll();
        for (ix, &i) in self.shown.iter().enumerate() {
            let r = &self.all[i];
            let on = picked.contains(&r.id);
            let id = r.id.clone();
            list = list.child(crate::controls::on_activate(
                div()
                    .id(("invite-row", ix))
                    .debug_selector(move || format!("invite-row-{ix}"))
                    .role(gpui::Role::CheckBox)
                    .aria_label(r.name.clone())
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .px(metrics::SPACE_3)
                    .py(metrics::SPACE_3)
                    .rounded(metrics::radius_md())
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors))
                    .child(check_box("check", on, &colors, tokens.border_control))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(metrics::font_size_md())
                                    .truncate()
                                    .child(r.name.clone()),
                            )
                            .when(!r.detail.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(metrics::font_size_xs())
                                        .text_color(tokens.text_subtle)
                                        .child(r.detail.clone()),
                                )
                            }),
                    ),
                cx,
                move |d, _, cx| d.toggle(&id, cx),
            ));
        }
        let n = self.picked.len();
        frame("invite-dialog", self.title.clone(), &colors)
            // In a short parent the list scrolls and the buttons stay.
            .min_h_0()
            .debug_selector(|| "invite-dialog".into())
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "escape" => this.cancel(cx),
                    // Enter in the search field sends the picked people.
                    "enter"
                        if !ev.is_held
                            && !k.modifiers.platform
                            && !k.modifiers.control
                            && !k.modifiers.alt
                            && !k.modifiers.shift =>
                    {
                        this.submit(cx)
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(title(self.title.to_string()))
            .when_some(self.note.clone(), |d, note| {
                d.child(hint(note.to_string(), false, &theme))
            })
            .child(field(&self.query, "invite-query", &theme))
            .when(self.shown.is_empty(), |d| {
                d.child(hint(
                    t!(l, "channel-invite-none").into_owned(),
                    false,
                    &theme,
                ))
            })
            .child(list)
            .child(
                footer()
                    .child(crate::controls::on_activate(
                        button(
                            "invite-cancel",
                            t!(l, "channel-cancel").into_owned(),
                            false,
                            true,
                            &colors,
                        ),
                        cx,
                        |d, _, cx| d.cancel(cx),
                    ))
                    .child(crate::controls::on_activate(
                        button(
                            "invite-submit",
                            match &self.submit_label {
                                Some(label) => label.to_string(),
                                None => t!(l, "channel-invite-submit", count = n).into_owned(),
                            },
                            true,
                            n > 0,
                            &colors,
                        ),
                        cx,
                        |d, _, cx| d.submit(cx),
                    )),
            )
    }
}
