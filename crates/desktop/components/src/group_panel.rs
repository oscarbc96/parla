//! Right-hand panel showing one user group: `@handle`, name, description,
//! the member count and the members, one row each (avatar and name). A row
//! opens that person's profile. Read-only: managing a group stays in the
//! provider.
//!
//! The text is built when the data changes (the session's members revision
//! or the language), not per frame. The member list is a virtualised list,
//! since a group can hold thousands of people.

use std::ops::Range;
use std::sync::Arc;

use domain::{ImageRef, UserId, WorkspaceState};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use i18n::Localizer;
use themes::ActiveTheme;
use themes::metrics::{
    ICON_SIZE_MD, LAYOUT_AVATAR_MD, LAYOUT_HEADER, LAYOUT_MEMBER_ROW, SPACE_1, SPACE_5, SPACE_6,
    SPACE_8, font_size_2xl, font_size_lg, font_size_md, font_size_sm, font_weight_bold,
    font_weight_semibold,
};

/// Key context of the panel.
pub const KEY_CONTEXT: &str = "GroupPanel";

/// What the panel needs from the session, so `components` does not depend on
/// `parla`.
pub trait GroupSource {
    /// The workspace: groups, the member list on show, members.
    fn group_state(&self) -> &WorkspaceState;
    /// Changes whenever the groups or the members change.
    fn members_revision(&self) -> u64;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupPanelEvent {
    /// The panel was closed; the host removes it.
    Close,
    /// Show this person's profile.
    ViewProfile(UserId),
}

/// What the body shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupBody {
    /// The group is not in the workspace (removed).
    Gone,
    /// The member list is on its way.
    Loading,
    /// The member list could not be loaded.
    Failed,
    /// The members, possibly none.
    Ready,
}

/// One member row, as drawn.
#[derive(Clone, Debug)]
pub struct GroupMemberRow {
    pub id: UserId,
    pub name: SharedString,
    pub initials: SharedString,
    pub avatar: Option<ImageRef>,
    /// "Open profile of Ana", for assistive technology.
    pub label: SharedString,
}

/// Everything the panel shows, as text and rows.
#[derive(Clone, Debug)]
pub struct GroupModel {
    pub body: GroupBody,
    /// "@eng"; empty when the group is unknown.
    pub handle: SharedString,
    pub name: SharedString,
    /// Empty when the group has none (the line is not drawn).
    pub description: SharedString,
    /// "3 members".
    pub count: SharedString,
    pub members: Arc<[GroupMemberRow]>,
}

/// The model of group `id` in `state`.
pub fn group_model(state: &WorkspaceState, id: &str, l: &Localizer) -> GroupModel {
    let Some(g) = state.user_groups.get(id) else {
        return GroupModel {
            body: GroupBody::Gone,
            handle: SharedString::default(),
            name: SharedString::default(),
            description: SharedString::default(),
            count: SharedString::default(),
            members: Arc::from([]),
        };
    };
    let handle = if g.handle.is_empty() {
        SharedString::default()
    } else {
        format!("@{}", g.handle).into()
    };
    let slot = state.user_group_members.as_ref().filter(|m| &*m.id == id);
    let (body, members) = match slot {
        None => (GroupBody::Loading, Vec::new()),
        Some(s) if s.failed => (GroupBody::Failed, Vec::new()),
        Some(s) => match &s.members {
            None => (GroupBody::Loading, Vec::new()),
            Some(list) => {
                let mut rows: Vec<(String, GroupMemberRow)> = list
                    .iter()
                    .map(|u| {
                        let m = state.members.get(u);
                        let name: Arc<str> = m
                            .and_then(crate::sidebar::best_name)
                            .unwrap_or_else(|| u.0.clone());
                        let label = t!(l, "group-panel-member", name = &*name).into_owned();
                        let row = GroupMemberRow {
                            id: u.clone(),
                            initials: crate::badge::initials(&name).into(),
                            avatar: m
                                .and_then(|m| m.avatar_for(LAYOUT_AVATAR_MD.as_f32()))
                                .cloned(),
                            name: SharedString::from(name.to_string()),
                            label: label.into(),
                        };
                        (name.to_lowercase(), row)
                    })
                    .collect();
                rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
                (GroupBody::Ready, rows.into_iter().map(|(_, r)| r).collect())
            }
        },
    };
    GroupModel {
        body,
        handle,
        name: SharedString::from(g.name.to_string()),
        description: SharedString::from(g.description.trim().to_string()),
        count: t!(l, "people-group-members", count = g.member_count as usize)
            .into_owned()
            .into(),
        members: members.into(),
    }
}

pub struct GroupPanel<S: GroupSource + 'static> {
    session: Entity<S>,
    id: Arc<str>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// The model and the revision it was built for.
    built: Option<(u64, Arc<GroupModel>)>,
    close_label: SharedString,
    title: SharedString,
    builds: usize,
    _observe: Subscription,
    _locale: Subscription,
}

impl<S: GroupSource + 'static> EventEmitter<GroupPanelEvent> for GroupPanel<S> {}

impl<S: GroupSource + 'static> Focusable for GroupPanel<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: GroupSource + 'static> GroupPanel<S> {
    pub fn new(session: Entity<S>, id: Arc<str>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |_, _, cx| cx.notify());
        let locale = cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            this.built = None;
            this.relabel(cx);
            cx.notify();
        });
        Self {
            session,
            id,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            built: None,
            close_label: SharedString::from(t!(cx, "group-panel-close").into_owned()),
            title: SharedString::from(t!(cx, "group-panel-title").into_owned()),
            builds: 0,
            _observe: observe,
            _locale: locale,
        }
    }

    fn relabel(&mut self, cx: &App) {
        self.close_label = SharedString::from(t!(cx, "group-panel-close").into_owned());
        self.title = SharedString::from(t!(cx, "group-panel-title").into_owned());
    }

    /// The group on show.
    pub fn group_id(&self) -> &Arc<str> {
        &self.id
    }

    /// How often the model was built (a test hook: redraws add none).
    pub fn builds(&self) -> usize {
        self.builds
    }

    /// What is shown now, rebuilt only when the revision or language changed.
    pub fn model(&mut self, cx: &App) -> Arc<GroupModel> {
        let src = self.session.read(cx);
        let rev = src.members_revision();
        if let Some((r, m)) = &self.built
            && *r == rev
        {
            return m.clone();
        }
        let l = i18n::Translate::localizer(cx);
        let model = Arc::new(group_model(src.group_state(), &self.id, l));
        self.builds += 1;
        self.built = Some((rev, model.clone()));
        model
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(GroupPanelEvent::Close);
    }

    /// Opens the profile of the member in row `n`.
    pub fn open_member(&mut self, n: usize, cx: &mut Context<Self>) {
        let model = self.model(cx);
        if let Some(r) = model.members.get(n) {
            cx.emit(GroupPanelEvent::ViewProfile(r.id.clone()));
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.stop_propagation();
            self.close(cx);
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let model = self.model(cx);
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        range
            .filter_map(|n| model.members.get(n).map(|r| (n, r)))
            .map(|(n, r)| {
                let row = div()
                    .id(("group-member", n))
                    .debug_selector(move || format!("group-member-{n}"))
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .w_full()
                    .h(LAYOUT_MEMBER_ROW)
                    .px(SPACE_6)
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors))
                    .hover(|d| d.bg(colors.element_hover))
                    .role(gpui::Role::Link)
                    .aria_label(r.label.clone())
                    .child(crate::message_row::avatar_sized_with(
                        r.name.clone(),
                        r.initials.clone(),
                        &theme,
                        LAYOUT_AVATAR_MD,
                        r.avatar.as_ref(),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(font_size_md())
                            .text_color(colors.text)
                            .child(r.name.clone()),
                    );
                crate::controls::on_activate(row, cx, move |this, _, cx| this.open_member(n, cx))
                    .into_any_element()
            })
            .collect()
    }
}

impl<S: GroupSource + 'static> Render for GroupPanel<S> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let model = self.model(cx);
        let l = i18n::gpui::localizer(cx);
        let centred = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
        };
        let body = match model.body {
            GroupBody::Loading => centred("group-loading")
                .child(crate::spinner::Spinner::new(
                    "group-loading-spinner",
                    t!(l, "group-panel-loading").into_owned(),
                    ICON_SIZE_MD,
                ))
                .into_any_element(),
            GroupBody::Failed => centred("group-error")
                .role(crate::load_state::LOAD_ERROR_ROLE)
                .child(crate::controls::empty_state(
                    t!(l, "group-panel-error-title").into_owned(),
                    t!(l, "group-panel-error-hint").into_owned(),
                    &colors,
                ))
                .into_any_element(),
            GroupBody::Gone => centred("group-gone")
                .child(crate::controls::empty_state(
                    t!(l, "group-panel-gone-title").into_owned(),
                    t!(l, "group-panel-gone-hint").into_owned(),
                    &colors,
                ))
                .into_any_element(),
            GroupBody::Ready if model.members.is_empty() => centred("group-empty")
                .text_size(font_size_sm())
                .text_color(colors.text_muted)
                .child(t!(l, "group-panel-empty").into_owned())
                .into_any_element(),
            GroupBody::Ready => div()
                .id("group-members")
                .debug_selector(|| "group-members".to_string())
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    uniform_list(
                        "group-members-list",
                        model.members.len(),
                        cx.processor(Self::render_rows),
                    )
                    .track_scroll(&self.scroll)
                    .w_full()
                    .flex_1()
                    .min_h_0(),
                )
                .into_any_element(),
        };
        let known = model.body != GroupBody::Gone;
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.surface_background)
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .flex_none()
                    .h(LAYOUT_HEADER)
                    .pl(SPACE_6)
                    .pr(SPACE_5)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(
                        div()
                            .text_size(font_size_lg())
                            .font_weight(font_weight_bold())
                            .child(self.title.clone()),
                    )
                    .child(
                        crate::controls::icon_button(
                            "group-close",
                            crate::icon::IconName::X,
                            self.close_label.clone(),
                            &colors,
                            {
                                let this = cx.entity();
                                move |_, cx| this.update(cx, |this, cx| this.close(cx))
                            },
                        )
                        .debug_selector(|| "group-close".into()),
                    ),
            )
            .when(known, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap(SPACE_1)
                        .px(SPACE_8)
                        .py(SPACE_6)
                        .border_b(themes::metrics::border_width_hairline())
                        .border_color(tokens.border_subtle)
                        .child(
                            div()
                                .id("group-handle")
                                .debug_selector(|| "group-handle".into())
                                .text_size(font_size_sm())
                                .text_color(tokens.text_subtle)
                                .child(model.handle.clone()),
                        )
                        .child(
                            div()
                                .id("group-name")
                                .debug_selector(|| "group-name".into())
                                .text_size(font_size_2xl())
                                .font_weight(font_weight_semibold())
                                .child(model.name.clone()),
                        )
                        .when(!model.description.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("group-description")
                                    .debug_selector(|| "group-description".into())
                                    .text_size(font_size_md())
                                    .text_color(colors.text_muted)
                                    .child(model.description.clone()),
                            )
                        })
                        .child(
                            div()
                                .id("group-count")
                                .debug_selector(|| "group-count".into())
                                .text_size(font_size_sm())
                                .text_color(tokens.text_subtle)
                                .child(model.count.clone()),
                        ),
                )
            })
            .child(body)
    }
}
