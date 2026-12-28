//! Right-hand panel of a webinar's stage: the audience with raised hands
//! first, then the people on stage. A host invites, moves and removes people;
//! a panelist only reads it. A plain view over a [`AttendeePanelModel`]: the
//! host app fills it and acts on [`AttendeePanelEvent`].
//!
//! Every line is one fixed-height row of a virtualised list, so an audience of
//! hundreds costs what is on screen. "More" opens a person's actions as rows of
//! their own, so each is an ordinary tab stop.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    SharedString, UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use themes::ActiveTheme;
use themes::metrics::{
    ICON_SIZE_MD, LAYOUT_AVATAR_MD, LAYOUT_HEADER, LAYOUT_MEMBER_ROW, SPACE_3, SPACE_5, SPACE_6,
    font_size_lg, font_size_md, font_size_sm, font_weight_bold, font_weight_semibold,
};

use crate::controls::{ButtonKind, button_small, on_activate};
use crate::icon::{Icon, IconName};

/// Key context of the panel.
pub const KEY_CONTEXT: &str = "AttendeePanel";

/// One person of the webinar, in the audience or on stage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebinarPerson {
    /// A user id, or `guest:<id>`.
    pub user: SharedString,
    pub name: SharedString,
    pub guest: bool,
    pub hand: bool,
    pub on_stage: bool,
    pub host: bool,
    /// The reader: no actions on their own row.
    pub me: bool,
}

/// Where the list of the audience is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttendeeLoad {
    #[default]
    Loading,
    Failed,
    Ready,
}

/// Everything the panel shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttendeePanelModel {
    pub load: AttendeeLoad,
    /// How many are in the audience.
    pub audience: u32,
    /// The audience, raised hands first.
    pub attendees: Vec<WebinarPerson>,
    pub stage: Vec<WebinarPerson>,
    /// The reader is a host: invite, move and remove.
    pub moderate: bool,
    /// The last action was refused.
    pub refused: bool,
    /// The guest link button in the header (hosts), its words from the host.
    pub copy_link: Option<SharedString>,
}

/// What a press asks the host app to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttendeePanelEvent {
    Close,
    /// Bring this person on stage.
    Invite(SharedString),
    MakeHost(SharedString),
    /// Move this person back to the audience.
    ToAudience(SharedString),
    /// Remove this person from the call.
    Remove(SharedString),
    CopyLink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    ToStage,
    MakeHost,
    ToAudience,
    Remove,
}

#[derive(Clone, Copy, Debug)]
enum Group {
    Hands,
    Audience,
    Stage,
}

#[derive(Clone, Debug)]
enum Row {
    Heading(Group),
    Person(WebinarPerson),
    Action(SharedString, Action),
}

pub struct AttendeePanel {
    model: Arc<AttendeePanelModel>,
    rows: Arc<[Row]>,
    /// Whose actions are open.
    expanded: Option<SharedString>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<AttendeePanelEvent> for AttendeePanel {}

impl Focusable for AttendeePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AttendeePanel {
    pub fn new(model: AttendeePanelModel, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            model: Arc::new(model),
            rows: Arc::from([]),
            expanded: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        };
        this.build_rows();
        this
    }

    /// Shows `model`; repaints only when it changes.
    pub fn set_model(&mut self, model: AttendeePanelModel, cx: &mut Context<Self>) {
        if *self.model != model {
            self.model = Arc::new(model);
            self.build_rows();
            cx.notify();
        }
    }

    /// What is shown (tests).
    pub fn model(&self) -> &AttendeePanelModel {
        &self.model
    }

    /// Opens or closes the actions of `user`.
    pub fn toggle_more(&mut self, user: SharedString, cx: &mut Context<Self>) {
        self.expanded = (self.expanded.as_ref() != Some(&user)).then_some(user);
        self.build_rows();
        cx.notify();
    }

    fn build_rows(&mut self) {
        let m = self.model.clone();
        let mut rows = Vec::new();
        let mut hands: Vec<&WebinarPerson> = m.attendees.iter().filter(|p| p.hand).collect();
        let quiet = m.attendees.iter().filter(|p| !p.hand);
        let groups: [(Group, Vec<&WebinarPerson>); 3] = [
            (Group::Hands, std::mem::take(&mut hands)),
            (Group::Audience, quiet.collect()),
            (Group::Stage, m.stage.iter().collect()),
        ];
        for (heading, people) in groups {
            if people.is_empty() {
                continue;
            }
            rows.push(Row::Heading(heading));
            for p in people {
                rows.push(Row::Person(p.clone()));
                if m.moderate && !p.me && self.expanded.as_ref() == Some(&p.user) {
                    let mut actions = Vec::new();
                    if p.on_stage {
                        actions.push(Action::ToAudience);
                    } else {
                        actions.push(Action::ToStage);
                    }
                    // Guests are never hosts.
                    if !p.guest && !p.host {
                        actions.push(Action::MakeHost);
                    }
                    actions.push(Action::Remove);
                    rows.extend(actions.into_iter().map(|a| Row::Action(p.user.clone(), a)));
                }
            }
        }
        self.rows = rows.into();
    }

    fn act(&mut self, user: SharedString, action: Action, cx: &mut Context<Self>) {
        self.expanded = None;
        self.build_rows();
        cx.emit(match action {
            Action::ToStage => AttendeePanelEvent::Invite(user),
            Action::MakeHost => AttendeePanelEvent::MakeHost(user),
            Action::ToAudience => AttendeePanelEvent::ToAudience(user),
            Action::Remove => AttendeePanelEvent::Remove(user),
        });
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(AttendeePanelEvent::Close);
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => self.close(cx),
            // The host may bind no Tab of its own (the web app does not).
            "tab" if ev.keystroke.modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let l = i18n::gpui::localizer(cx).clone();
        let moderate = self.model.moderate;
        let rows = self.rows.clone();
        // Keyed by who the line is about, not by its place: a hand going up
        // moves rows, and keyboard focus stays with its person.
        let line = |key: String| {
            div()
                .id(SharedString::from(format!("attendee-line-{key}")))
                .flex()
                .items_center()
                .gap(SPACE_3)
                .w_full()
                .h(LAYOUT_MEMBER_ROW)
                .px(SPACE_6)
        };
        range
            .filter_map(|n| rows.get(n))
            .map(|row| match row {
                Row::Heading(group) => line(
                    match group {
                        Group::Hands => "hands",
                        Group::Audience => "audience",
                        Group::Stage => "stage",
                    }
                    .into(),
                )
                .text_size(font_size_sm())
                .font_weight(font_weight_semibold())
                .text_color(colors.text_muted)
                .child(
                    match group {
                        Group::Hands => t!(l, "webinar-panel-hands"),
                        Group::Audience => t!(l, "webinar-panel-audience"),
                        Group::Stage => t!(l, "webinar-panel-stage"),
                    }
                    .into_owned(),
                )
                .into_any_element(),
                Row::Action(user, action) => {
                    let (id, label) = match action {
                        Action::ToStage => ("promote", t!(l, "webinar-panel-to-stage")),
                        Action::MakeHost => ("host", t!(l, "webinar-panel-make-host")),
                        Action::ToAudience => ("demote", t!(l, "webinar-panel-to-audience")),
                        Action::Remove => ("remove", t!(l, "webinar-panel-remove")),
                    };
                    let selector = format!("attendee-{id}-{user}");
                    let button = button_small(
                        SharedString::from(selector.clone()),
                        label.into_owned(),
                        ButtonKind::Secondary,
                        &colors,
                    )
                    .debug_selector(move || selector.clone());
                    let (user, action) = (user.clone(), *action);
                    line(format!("{user}-{id}"))
                        .pl(SPACE_6 + LAYOUT_AVATAR_MD)
                        .child(on_activate(button, cx, move |this, _, cx| {
                            this.act(user.clone(), action, cx)
                        }))
                        .into_any_element()
                }
                Row::Person(p) => {
                    let user = p.user.clone();
                    let name: SharedString = if p.guest {
                        t!(l, "webinar-panel-guest", name = &*p.name)
                            .into_owned()
                            .into()
                    } else {
                        p.name.clone()
                    };
                    let selector = format!("attendee-row-{user}");
                    let mut el = line(user.to_string())
                        .debug_selector(move || selector.clone())
                        .child(crate::message_row::avatar_sized_with(
                            p.name.clone(),
                            crate::badge::initials_shared(&p.name),
                            &theme,
                            LAYOUT_AVATAR_MD,
                            None,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(font_size_md())
                                .child(name.clone()),
                        );
                    if p.hand {
                        el = el.child(
                            div()
                                .id(SharedString::from(format!("attendee-hand-{user}")))
                                .role(gpui::Role::Image)
                                .aria_label(t!(l, "webinar-panel-hand", name = &*name).into_owned())
                                .flex_none()
                                .child(
                                    Icon::new(IconName::Hand)
                                        .size(ICON_SIZE_MD)
                                        .color(colors.text),
                                ),
                        );
                    }
                    if moderate && !p.me {
                        let invite = p.hand && !p.on_stage;
                        let (id, label, kind) = if invite {
                            ("invite", t!(l, "webinar-panel-invite"), ButtonKind::Primary)
                        } else {
                            ("more", t!(l, "webinar-panel-more"), ButtonKind::Secondary)
                        };
                        let described = if invite {
                            t!(l, "webinar-panel-invite-name", name = &*name)
                        } else {
                            t!(l, "webinar-panel-more-name", name = &*name)
                        };
                        let selector = format!("attendee-{id}-{user}");
                        let open = self.expanded.as_ref() == Some(&user);
                        let button = button_small(
                            SharedString::from(selector.clone()),
                            label.into_owned(),
                            kind,
                            &colors,
                        )
                        .aria_label(described.into_owned())
                        .when(!invite, |d| d.aria_expanded(open))
                        .debug_selector(move || selector.clone());
                        el = el.child(on_activate(button, cx, move |this, _, cx| {
                            if invite {
                                this.act(user.clone(), Action::ToStage, cx)
                            } else {
                                this.toggle_more(user.clone(), cx)
                            }
                        }));
                    }
                    el.into_any_element()
                }
            })
            .collect()
    }
}

impl Render for AttendeePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx).clone();
        let model = self.model.clone();
        let note = |id: &'static str, text: String| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex_none()
                .px(SPACE_6)
                .py(SPACE_5)
                .text_size(font_size_sm())
                .text_color(colors.text_muted)
                .child(text)
        };
        let title = t!(l, "webinar-panel-title").into_owned();
        let header = div()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .flex_none()
            .h(LAYOUT_HEADER)
            .pl(SPACE_6)
            .pr(SPACE_5)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .text_size(font_size_lg())
                    .font_weight(font_weight_bold())
                    .child(title.clone()),
            )
            .child(
                div()
                    .id("attendee-count")
                    .debug_selector(|| "attendee-count".to_string())
                    .flex_1()
                    .text_size(font_size_sm())
                    .text_color(tokens.text_subtle)
                    .child(model.audience.to_string()),
            )
            .children(model.copy_link.clone().map(|label| {
                let button =
                    button_small("attendee-copy-link", label, ButtonKind::Secondary, &colors)
                        .debug_selector(|| "attendee-copy-link".to_string());
                on_activate(button, cx, |_, _, cx| cx.emit(AttendeePanelEvent::CopyLink))
            }))
            .child(
                crate::controls::icon_button(
                    "attendee-close",
                    IconName::X,
                    t!(l, "webinar-panel-close").into_owned(),
                    &colors,
                    {
                        let this = cx.entity();
                        move |_, cx| this.update(cx, |this, cx| this.close(cx))
                    },
                )
                .debug_selector(|| "attendee-close".into()),
            );
        // The audience's state, whatever the stage holds: a list not read is
        // not an empty one.
        let unread = model.attendees.is_empty();
        let state = match model.load {
            AttendeeLoad::Failed => Some(
                note("attendee-error", t!(l, "webinar-panel-error").into_owned())
                    .role(crate::load_state::LOAD_ERROR_ROLE),
            ),
            AttendeeLoad::Loading if unread => Some(note(
                "attendee-loading",
                t!(l, "webinar-panel-loading").into_owned(),
            )),
            AttendeeLoad::Ready if unread => Some(note(
                "attendee-empty",
                t!(l, "webinar-panel-empty").into_owned(),
            )),
            _ => None,
        };
        let list = (!self.rows.is_empty()).then(|| {
            div()
                .id("attendee-list")
                .role(gpui::Role::List)
                .aria_label(title)
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    uniform_list(
                        "attendee-rows",
                        self.rows.len(),
                        cx.processor(Self::render_rows),
                    )
                    .track_scroll(&self.scroll)
                    .w_full()
                    .flex_1()
                    .min_h_0(),
                )
        });
        div()
            .id("attendee-panel")
            .debug_selector(|| "attendee-panel".to_string())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.surface_background)
            .text_color(colors.text)
            .child(header)
            .children(model.refused.then(|| {
                note(
                    "attendee-refused",
                    t!(l, "webinar-panel-failed").into_owned(),
                )
                .role(gpui::Role::Alert)
            }))
            .children(state)
            .children(list)
    }
}
