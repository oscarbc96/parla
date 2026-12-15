//! The workspace Files page (centre column, opened from the sidebar's Files
//! entry): every file the user can see, newest first, filtered by type and by
//! person. The list is a [`FilesTab`] in the workspace scope; this view adds
//! the title, the two filter menus and the close button.
//!
//! The person menu searches the workspace's members. Its index (people sorted
//! by name with a folded search key) is built when the menu opens and dropped
//! when it closes; a keystroke is one scan that stops at
//! [`MAX_PERSON_ROWS`] matches, so a 10k-member workspace costs nothing per
//! frame.

use std::rc::Rc;

use domain::{FileKind, FileListQuery, UserId};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, Window, div, prelude::*,
};
use themes::ActiveTheme;
use themes::metrics::{
    FONT_SIZE_LG, FONT_SIZE_SM, FONT_WEIGHT_MEDIUM, FONT_WEIGHT_SEMIBOLD, ICON_SIZE_SM,
    LAYOUT_FILTER_BUTTON, LAYOUT_HEADER, RADIUS_MD, SPACE_3, SPACE_4, SPACE_5, SPACE_6,
};

use crate::files_tab::{FilesScope, FilesSource, FilesTab};
use crate::icon::{Icon, IconName};
use crate::text_input::{TextInput, TextInputEvent};

/// Key context of the view.
pub const KEY_CONTEXT: &str = "FilesPage";

/// Most people the person menu lists besides "Anyone" and "You".
pub const MAX_PERSON_ROWS: usize = 8;

/// The file types the type menu offers, in order (`None` is every type).
pub const TYPE_CHOICES: [Option<FileKind>; 7] = [
    None,
    Some(FileKind::Image),
    Some(FileKind::Video),
    Some(FileKind::Audio),
    Some(FileKind::Pdf),
    Some(FileKind::Snippet),
    Some(FileKind::Other),
];

/// What the page tells its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilesPageEvent {
    Close,
}

/// Whose files are listed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PersonChoice {
    Anyone,
    Me(UserId),
    User(UserId, SharedString),
}

impl PersonChoice {
    fn author(&self) -> Option<UserId> {
        match self {
            PersonChoice::Anyone => None,
            PersonChoice::Me(u) | PersonChoice::User(u, _) => Some(u.clone()),
        }
    }
}

/// One person of the open person menu's index.
struct Person {
    id: UserId,
    name: SharedString,
    /// Folded, lower-cased name.
    key: Box<str>,
}

fn type_key(kind: Option<FileKind>) -> &'static str {
    match kind {
        None => "all",
        Some(FileKind::Image) => "image",
        Some(FileKind::Video) => "video",
        Some(FileKind::Audio) => "audio",
        Some(FileKind::Pdf) => "pdf",
        Some(FileKind::Snippet) => "snippet",
        Some(FileKind::Other) => "other",
    }
}

fn type_label(kind: Option<FileKind>, l: &i18n::Localizer) -> SharedString {
    match kind {
        None => t!(l, "files-type-all"),
        Some(FileKind::Image) => t!(l, "files-type-image"),
        Some(FileKind::Video) => t!(l, "files-type-video"),
        Some(FileKind::Audio) => t!(l, "files-type-audio"),
        Some(FileKind::Pdf) => t!(l, "files-type-pdf"),
        Some(FileKind::Snippet) => t!(l, "files-type-snippet"),
        Some(FileKind::Other) => t!(l, "files-type-other"),
    }
    .into_owned()
    .into()
}

/// The view's text, built when the language or a choice changes.
struct Texts {
    title: SharedString,
    close: SharedString,
    type_button: SharedString,
    type_aria: SharedString,
    person_button: SharedString,
    person_aria: SharedString,
    anyone: SharedString,
    me: SharedString,
    no_matches: SharedString,
}

pub struct FilesPage<S: FilesSource> {
    session: Entity<S>,
    tab: Entity<FilesTab<S>>,
    focus: FocusHandle,
    query: FileListQuery,
    person: PersonChoice,
    type_open: bool,
    person_open: bool,
    input: Entity<TextInput>,
    /// The open person menu's index; empty while it is closed.
    people: Vec<Person>,
    /// Indexes into `people` of the rows shown (at most [`MAX_PERSON_ROWS`]).
    matches: Vec<usize>,
    texts: Texts,
    _locale: Subscription,
    _input_sub: Subscription,
}

impl<S: FilesSource> EventEmitter<FilesPageEvent> for FilesPage<S> {}

impl<S: FilesSource> FilesPage<S> {
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        let query = FileListQuery::default();
        let tab = {
            let (s, q) = (session.clone(), query.clone());
            cx.new(|cx| FilesTab::new(s, FilesScope::Workspace(q), cx))
        };
        let locale = cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            this.retext(cx);
            cx.notify();
        });
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            i.set_intercept_down(true);
            i.set_placeholder(t!(cx, "files-person-search").into_owned());
            i.set_aria_label(t!(cx, "files-person-search-label").into_owned());
            i
        });
        let input_sub = cx.subscribe(&input, |this, _, _: &TextInputEvent, cx| {
            this.refilter(cx);
            cx.notify();
        });
        let person = PersonChoice::Anyone;
        let texts = Self::texts(&query, &person, cx);
        Self {
            session,
            tab,
            focus: cx.focus_handle(),
            query,
            person,
            type_open: false,
            person_open: false,
            input,
            people: Vec::new(),
            matches: Vec::new(),
            texts,
            _locale: locale,
            _input_sub: input_sub,
        }
    }

    fn texts(query: &FileListQuery, person: &PersonChoice, cx: &App) -> Texts {
        let l = i18n::gpui::localizer(cx);
        let type_now = type_label(query.kind, &l);
        let anyone: SharedString = t!(l, "files-person-anyone").into_owned().into();
        let me: SharedString = t!(l, "files-person-me").into_owned().into();
        let person_now = match person {
            PersonChoice::Anyone => anyone.clone(),
            PersonChoice::Me(_) => me.clone(),
            PersonChoice::User(_, name) => name.clone(),
        };
        Texts {
            title: t!(l, "files-page-title").into_owned().into(),
            close: t!(l, "files-page-close").into_owned().into(),
            type_aria: t!(l, "files-filter-type-label", kind = type_now.to_string())
                .into_owned()
                .into(),
            person_aria: t!(
                l,
                "files-filter-person-label",
                person = person_now.to_string()
            )
            .into_owned()
            .into(),
            type_button: type_now,
            person_button: person_now,
            anyone,
            me,
            no_matches: t!(l, "select-no-matches").into_owned().into(),
        }
    }

    fn retext(&mut self, cx: &mut Context<Self>) {
        self.texts = Self::texts(&self.query, &self.person, cx);
        let (placeholder, label) = (
            t!(cx, "files-person-search").into_owned(),
            t!(cx, "files-person-search-label").into_owned(),
        );
        self.input.update(cx, |i, _| {
            i.set_placeholder(placeholder);
            i.set_aria_label(label);
        });
    }

    /// The list under the filters.
    pub fn tab(&self) -> &Entity<FilesTab<S>> {
        &self.tab
    }

    /// What the list is asked for now.
    pub fn query(&self) -> &FileListQuery {
        &self.query
    }

    /// The list's focus (the host focuses it on open).
    pub fn list_focus(&self, cx: &App) -> FocusHandle {
        self.tab.read(cx).focus_handle()
    }

    pub fn type_menu_open(&self) -> bool {
        self.type_open
    }

    pub fn person_menu_open(&self) -> bool {
        self.person_open
    }

    /// The person menu's search field.
    pub fn person_input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// Names of the people rows the open person menu lists (a test hook).
    pub fn person_matches(&self) -> Vec<String> {
        self.matches
            .iter()
            .map(|&i| self.people[i].name.to_string())
            .collect()
    }

    pub fn toggle_type_menu(&mut self, cx: &mut Context<Self>) {
        self.close_person_menu(cx);
        self.type_open = !self.type_open;
        cx.notify();
    }

    pub fn toggle_person_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.type_open = false;
        if self.person_open {
            self.close_person_menu(cx);
        } else {
            self.person_open = true;
            self.build_people(cx);
            let field = self.input.read(cx).focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&field, cx));
        }
        cx.notify();
    }

    /// Closes both menus.
    pub fn close_menus(&mut self, cx: &mut Context<Self>) {
        self.type_open = false;
        self.close_person_menu(cx);
        cx.notify();
    }

    fn close_person_menu(&mut self, cx: &mut Context<Self>) {
        if !self.person_open {
            return;
        }
        self.person_open = false;
        self.people = Vec::new();
        self.matches.clear();
        self.input.update(cx, |i, cx| i.set_text("", cx));
    }

    /// Builds the open menu's index: the workspace's people by name, without
    /// bots, deleted people and me (who has the "You" row).
    fn build_people(&mut self, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let state = self.session.read(cx).files_state();
        let me = state.self_user.clone();
        let mut people: Vec<Person> = state
            .members
            .values()
            .filter(|m| !m.is_bot && !m.deleted && Some(&m.id) != me.as_ref())
            .map(|m| {
                let name = crate::message_row::author_name(Some(m), &l);
                Person {
                    id: m.id.clone(),
                    key: domain::fold_diacritics(&name)
                        .to_lowercase()
                        .into_boxed_str(),
                    name,
                }
            })
            .collect();
        people.sort_by(|a, b| a.key.cmp(&b.key));
        self.people = people;
        self.refilter(cx);
    }

    /// The first [`MAX_PERSON_ROWS`] people whose name holds the typed text.
    fn refilter(&mut self, cx: &App) {
        let q = domain::fold_diacritics(self.input.read(cx).text().trim()).to_lowercase();
        self.matches = (0..self.people.len())
            .filter(|&i| q.is_empty() || self.people[i].key.contains(q.as_str()))
            .take(MAX_PERSON_ROWS)
            .collect();
    }

    /// Lists only files of `kind` (`None`: every type) and closes the menu.
    pub fn set_kind(&mut self, kind: Option<FileKind>, cx: &mut Context<Self>) {
        self.type_open = false;
        self.query.kind = kind;
        self.apply(cx);
    }

    fn set_person(&mut self, person: PersonChoice, cx: &mut Context<Self>) {
        self.close_person_menu(cx);
        self.query.author = person.author();
        self.person = person;
        self.apply(cx);
    }

    /// Lists the files of the user whose menu row `n` is (a test hook and the
    /// Enter pick).
    pub fn pick_person_row(&mut self, n: usize, cx: &mut Context<Self>) {
        if let Some(&i) = self.matches.get(n) {
            let p = &self.people[i];
            let choice = PersonChoice::User(p.id.clone(), p.name.clone());
            self.set_person(choice, cx);
        }
    }

    /// Lists the files of anyone.
    pub fn pick_anyone(&mut self, cx: &mut Context<Self>) {
        self.set_person(PersonChoice::Anyone, cx);
    }

    /// Lists the files of the signed-in user.
    pub fn pick_me(&mut self, cx: &mut Context<Self>) {
        if let Some(me) = self.session.read(cx).files_state().self_user.clone() {
            self.set_person(PersonChoice::Me(me), cx);
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        self.texts = Self::texts(&self.query, &self.person, cx);
        let q = self.query.clone();
        self.tab
            .update(cx, |t, cx| t.set_scope(FilesScope::Workspace(q), cx));
        cx.notify();
    }

    fn trigger(
        &self,
        id: &'static str,
        text: SharedString,
        aria: SharedString,
        open: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let colors = *cx.theme().colors();
        let hover = colors.element_hover;
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .role(gpui::Role::Button)
            .aria_label(aria)
            .flex()
            .items_center()
            .gap(SPACE_3)
            .h(LAYOUT_FILTER_BUTTON)
            .px(SPACE_5)
            .rounded(RADIUS_MD)
            .border_1()
            .border_color(if open {
                colors.border_focused
            } else {
                colors.border_strong
            })
            .bg(colors.surface_background)
            .text_color(colors.text_muted)
            .text_size(FONT_SIZE_SM)
            .font_weight(FONT_WEIGHT_MEDIUM)
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .child(text)
            .child(
                Icon::new(IconName::ChevDown)
                    .size(ICON_SIZE_SM)
                    .color(colors.text_muted),
            )
    }

    fn type_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let trigger = crate::controls::on_activate(
            self.trigger(
                "files-filter-type",
                self.texts.type_button.clone(),
                self.texts.type_aria.clone(),
                self.type_open,
                cx,
            ),
            cx,
            |this, _, cx| this.toggle_type_menu(cx),
        );
        let options = self.type_open.then(|| {
            let l = i18n::gpui::localizer(cx);
            TYPE_CHOICES
                .into_iter()
                .map(|kind| {
                    let el = crate::settings_controls::select_option(
                        format!("files-type-{}", type_key(kind)),
                        type_label(kind, &l),
                        kind == self.query.kind,
                        &colors,
                    );
                    crate::controls::on_activate(el, cx, move |this, _, cx| this.set_kind(kind, cx))
                })
                .collect()
        });
        let this = cx.entity();
        crate::settings_controls::select_below(
            "files-filter-type",
            trigger,
            LAYOUT_FILTER_BUTTON,
            options,
            &colors,
            move |_, cx| this.update(cx, |p, cx| p.close_menus(cx)),
            window,
            cx,
        )
    }

    fn person_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let trigger = crate::controls::on_activate(
            self.trigger(
                "files-filter-person",
                self.texts.person_button.clone(),
                self.texts.person_aria.clone(),
                self.person_open,
                cx,
            ),
            cx,
            |this, window, cx| this.toggle_person_menu(window, cx),
        );
        let mut first: Option<crate::settings_controls::PickFn> = None;
        let rows = self.person_open.then(|| {
            let typed = !self.input.read(cx).text().trim().is_empty();
            let me = self.session.read(cx).files_state().self_user.is_some();
            let mut rows = Vec::with_capacity(self.matches.len() + 2);
            if !typed {
                let el = crate::settings_controls::select_option(
                    "files-person-anyone",
                    self.texts.anyone.clone(),
                    self.person == PersonChoice::Anyone,
                    &colors,
                );
                rows.push(crate::controls::on_activate(el, cx, |this, _, cx| {
                    this.pick_anyone(cx)
                }));
                if me {
                    let el = crate::settings_controls::select_option(
                        "files-person-me",
                        self.texts.me.clone(),
                        matches!(self.person, PersonChoice::Me(_)),
                        &colors,
                    );
                    rows.push(crate::controls::on_activate(el, cx, |this, _, cx| {
                        this.pick_me(cx)
                    }));
                }
            }
            for (n, &i) in self.matches.iter().enumerate() {
                let p = &self.people[i];
                let on = matches!(&self.person, PersonChoice::User(u, _) if *u == p.id);
                let el = crate::settings_controls::select_option(
                    format!("files-person-{n}"),
                    p.name.clone(),
                    on,
                    &colors,
                );
                rows.push(crate::controls::on_activate(el, cx, move |this, _, cx| {
                    this.pick_person_row(n, cx)
                }));
            }
            if typed && !self.matches.is_empty() {
                let this = cx.entity();
                first = Some(Rc::new(move |_, cx| {
                    this.update(cx, |p, cx| p.pick_person_row(0, cx))
                }));
            }
            rows
        });
        let this = cx.entity();
        crate::settings_controls::select_with_field(
            "files-filter-person",
            trigger,
            LAYOUT_FILTER_BUTTON,
            rows,
            &self.input,
            first,
            self.texts.no_matches.clone(),
            &colors,
            move |_, cx| this.update(cx, |p, cx| p.close_menus(cx)),
            window,
            cx,
        )
    }
}

impl<S: FilesSource> Focusable for FilesPage<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: FilesSource> Render for FilesPage<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let type_menu = self.type_menu(window, cx);
        let person_menu = self.person_menu(window, cx);
        div()
            .id("files-page")
            .debug_selector(|| "files-page".to_string())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if this.type_open || this.person_open {
                        this.close_menus(cx);
                    } else {
                        cx.emit(FilesPageEvent::Close);
                    }
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(SPACE_4)
                    .h(LAYOUT_HEADER)
                    .px(SPACE_6)
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .bg(colors.surface_background)
                    .child(
                        div()
                            .flex_1()
                            .text_size(FONT_SIZE_LG)
                            .font_weight(FONT_WEIGHT_SEMIBOLD)
                            .child(self.texts.title.clone()),
                    )
                    .child(crate::controls::icon_button(
                        "files-page-close",
                        IconName::X,
                        self.texts.close.clone(),
                        &colors,
                        {
                            let this = cx.entity();
                            move |_, cx| this.update(cx, |_, cx| cx.emit(FilesPageEvent::Close))
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(SPACE_4)
                    .px(SPACE_6)
                    .py(SPACE_4)
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .child(type_menu)
                    .child(person_menu),
            )
            .child(div().flex_1().min_h_0().child(self.tab.clone()))
    }
}
