//! The Forward dialog: pick a conversation, see the quoted message, add an
//! optional note, and forward. Presentation only: it emits what the person
//! chose and the host sends it. Conversations are ranked like the quick
//! switcher ranks them ([`rank`]).

use domain::{ConversationId, PersonQuery};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::channel_admin::{button, field, footer, frame, hint, single_line, title};
use crate::icon::{Icon, IconName};
use crate::quick_switcher::{SwitchItem, SwitchKind, SwitchTarget, matched_field, rank};
use crate::text_input::{TextInput, TextInputEvent};

/// Conversations the list draws at most.
pub const FORWARD_ROWS_MAX: usize = 50;

/// What the dialog asks the host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardEvent {
    /// Forward to `to` with `note` (as typed; the provider trims it).
    Confirm {
        to: ConversationId,
        note: String,
    },
    Cancel,
}

/// The message the dialog quotes.
#[derive(Clone, Debug, PartialEq)]
pub struct ForwardQuote {
    /// Empty when the author is not known (a file listed without its message).
    pub author: SharedString,
    pub time: SharedString,
    /// A capped one-line plain-text preview, or the file's name.
    pub text: SharedString,
    /// The text is a file's name (a message without text).
    pub is_file: bool,
}

/// The quote of message `id` for the dialog: its author, time and a capped
/// preview of its text, or the name of its first file when it has no text.
/// `file_name` stands in when the message is not loaded.
pub fn forward_quote<S: crate::timeline::TimelineSource>(
    s: &S,
    id: &domain::MessageId,
    file_name: Option<&str>,
    clock: settings::Clock,
    l: &i18n::Localizer,
    cx: &App,
) -> ForwardQuote {
    let found = s
        .window(&id.conversation)
        .and_then(|w| w.messages().iter().find(|m| &m.id == id));
    let Some(m) = found else {
        return ForwardQuote {
            author: SharedString::default(),
            time: SharedString::default(),
            text: file_name.unwrap_or_default().to_string().into(),
            is_file: file_name.is_some(),
        };
    };
    let none = domain::UserGroups::default();
    let groups = s.workspace_state().map_or(&none, |w| &w.user_groups);
    let author = m.author.as_ref().and_then(|u| s.member(u));
    let line = crate::message_row::preview_line(
        m,
        author,
        s.content().as_ref(),
        clock,
        &crate::time_zone(cx),
        l,
        groups,
    );
    let name = m
        .files
        .first()
        .map(|f| {
            f.title
                .as_deref()
                .filter(|t| !t.is_empty())
                .unwrap_or(&f.name)
                .to_string()
        })
        .or_else(|| file_name.map(str::to_string));
    let (text, is_file) = match name {
        Some(name) if line.text.is_empty() => (name.into(), true),
        _ => (line.text, false),
    };
    ForwardQuote {
        author: line.author,
        time: line.time,
        text,
        is_file,
    }
}

pub struct ForwardDialog {
    quote: Option<ForwardQuote>,
    items: Vec<SwitchItem>,
    /// Indices into `items`, best first, at most [`FORWARD_ROWS_MAX`].
    shown: Vec<usize>,
    chosen: Option<ConversationId>,
    search: Entity<TextInput>,
    note: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ForwardEvent> for ForwardDialog {}

impl Focusable for ForwardDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }
}

impl ForwardDialog {
    /// `items` are the conversations to offer (their `target` is a
    /// conversation; others are ignored).
    pub fn new(
        items: Vec<SwitchItem>,
        quote: Option<ForwardQuote>,
        cx: &mut Context<Self>,
    ) -> Self {
        let l = i18n::gpui::localizer(cx);
        let items: Vec<SwitchItem> = items
            .into_iter()
            .filter(|i| matches!(i.target, SwitchTarget::Conversation(_)))
            .collect();
        let search = single_line(cx, t!(l, "forward-search-placeholder").into_owned());
        let note = single_line(cx, t!(l, "forward-note-placeholder").into_owned());
        let label = t!(l, "forward-search-label").into_owned();
        search.update(cx, |t, _| t.set_aria_label(label));
        let label = t!(l, "forward-note-label").into_owned();
        note.update(cx, |t, _| t.set_aria_label(label));
        let sub = cx.subscribe(&search, |this, input, _: &TextInputEvent, cx| {
            let q = input.read(cx).text().to_string();
            this.filter(&q);
            cx.notify();
        });
        let mut d = Self {
            quote,
            items,
            shown: Vec::new(),
            chosen: None,
            search,
            note,
            _subs: vec![sub],
        };
        d.filter("");
        d
    }

    fn filter(&mut self, q: &str) {
        self.shown = rank(&self.items, q, &[])
            .into_iter()
            .take(FORWARD_ROWS_MAX)
            .collect();
        // Say why a person is listed when the name does not.
        let mut people = PersonQuery::new(q);
        for &i in &self.shown {
            self.items[i].context = matched_field(&self.items[i], &mut people);
        }
        // A choice the search no longer shows is dropped, so Submit disables
        // and Enter picks the top match. Callers notify.
        if let Some(c) = &self.chosen {
            let shown = self
                .shown
                .iter()
                .any(|&i| matches!(&self.items[i].target, SwitchTarget::Conversation(x) if x == c));
            if !shown {
                self.chosen = None;
            }
        }
    }

    pub fn set_query(&mut self, q: &str, cx: &mut Context<Self>) {
        self.search.update(cx, |t, cx| t.set_text(q, cx));
        self.filter(q);
        cx.notify();
    }

    pub fn set_note(&mut self, note: &str, cx: &mut Context<Self>) {
        self.note.update(cx, |t, cx| t.set_text(note, cx));
    }

    /// The conversations the search keeps, best first.
    pub fn shown(&self) -> Vec<&SwitchItem> {
        self.shown.iter().map(|&i| &self.items[i]).collect()
    }

    pub fn chosen(&self) -> Option<&ConversationId> {
        self.chosen.as_ref()
    }

    /// Picks the conversation of row `ix` of [`Self::shown`].
    pub fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(&i) = self.shown.get(ix) else {
            return;
        };
        if let SwitchTarget::Conversation(c) = &self.items[i].target {
            self.chosen = Some(c.clone());
            cx.notify();
        }
    }

    /// Forwards to the chosen conversation; nothing happens before one is chosen.
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some(to) = self.chosen.clone() {
            let note = self.note.read(cx).text().to_string();
            cx.emit(ForwardEvent::Confirm { to, note });
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(ForwardEvent::Cancel);
    }
}

impl Render for ForwardDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let hover = colors.element_hover;
        let heading: SharedString = t!(l, "forward-title").into_owned().into();
        let mut list = div()
            .id("forward-list")
            .role(gpui::Role::RadioGroup)
            .aria_label(t!(l, "forward-search-label").into_owned())
            .flex()
            .flex_col()
            .max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
            .overflow_y_scroll();
        for (ix, &i) in self.shown.iter().enumerate() {
            let it = &self.items[i];
            let on = matches!(&it.target, SwitchTarget::Conversation(c) if Some(c) == self.chosen.as_ref());
            let color = if on {
                tokens.accent_soft_text
            } else {
                tokens.text_subtle
            };
            let lead = match it.kind {
                SwitchKind::Channel => Icon::new(IconName::Hash)
                    .size(metrics::ICON_SIZE_MD)
                    .color(color)
                    .into_any_element(),
                SwitchKind::PrivateChannel => Icon::new(IconName::Lock)
                    .size(metrics::ICON_SIZE_MD)
                    .color(color)
                    .into_any_element(),
                SwitchKind::Group => Icon::new(IconName::Users)
                    .size(metrics::ICON_SIZE_MD)
                    .color(color)
                    .into_any_element(),
                _ => crate::message_row::avatar_sized(
                    it.label.as_ref(),
                    &theme,
                    metrics::LAYOUT_AVATAR_XS,
                    it.avatar.as_ref(),
                ),
            };
            list = list.child(crate::controls::on_activate(
                div()
                    .id(("forward-row", ix))
                    .debug_selector(move || format!("forward-row-{ix}"))
                    .role(gpui::Role::RadioButton)
                    .aria_label(match &it.context {
                        Some(field) => format!("{}, {field}", it.label).into(),
                        None => it.label.clone(),
                    })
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
                    .when(!on, |d| d.hover(move |d| d.bg(hover)))
                    .when(on, |d| {
                        d.bg(colors.accent_soft).text_color(tokens.accent_soft_text)
                    })
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors))
                    .child(div().flex_none().child(lead))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(metrics::font_size_md())
                            .truncate()
                            .child(it.label.clone()),
                    )
                    .when_some(it.context.clone(), |d, field| {
                        d.child(
                            div()
                                .debug_selector(move || format!("forward-field-{ix}"))
                                .min_w_0()
                                .text_size(metrics::font_size_xs())
                                .text_color(color)
                                .truncate()
                                .child(field),
                        )
                    }),
                cx,
                move |d, _, cx| d.choose(ix, cx),
            ));
        }
        let quote = self.quote.as_ref().map(|q| {
            div()
                .id("forward-quote")
                .debug_selector(|| "forward-quote".into())
                .role(gpui::Role::Group)
                .aria_label(t!(l, "forward-preview-label").into_owned())
                .flex_none()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_1)
                .rounded(metrics::radius_md())
                .border(metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(tokens.bg_sunken)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .when(!q.author.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(metrics::SPACE_3)
                            .child(
                                div()
                                    .text_size(metrics::font_size_sm())
                                    .font_weight(metrics::font_weight_bold())
                                    .child(q.author.clone()),
                            )
                            .child(
                                div()
                                    .text_size(metrics::font_size_xs())
                                    .text_color(tokens.text_subtle)
                                    .child(q.time.clone()),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .text_size(metrics::font_size_sm())
                        .line_clamp(3)
                        .when(q.is_file, |d| {
                            d.child(
                                Icon::new(IconName::File)
                                    .size(metrics::ICON_SIZE_SM)
                                    .color(colors.text_muted),
                            )
                        })
                        .child(q.text.clone()),
                )
        });
        let can = self.chosen.is_some();
        frame("forward-dialog", heading.clone(), &colors)
            .debug_selector(|| "forward-dialog".into())
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "escape" => this.cancel(cx),
                    // Enter in the note sends; in the search it picks the
                    // best match and moves on to the note.
                    "enter"
                        if !ev.is_held
                            && !k.modifiers.platform
                            && !k.modifiers.control
                            && !k.modifiers.alt
                            && !k.modifiers.shift =>
                    {
                        if this.note.read(cx).focus_handle(cx).is_focused(window) {
                            this.submit(cx);
                        } else if this.search.read(cx).focus_handle(cx).is_focused(window) {
                            if this.chosen.is_none() {
                                this.choose(0, cx);
                            }
                            let h = this.note.read(cx).focus_handle(cx);
                            window.focus(&h, cx);
                        } else {
                            return;
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(title(heading.to_string()))
            .children(quote)
            .child(field(&self.search, "forward-search", &theme))
            .when(self.shown.is_empty(), |d| {
                d.child(hint(t!(l, "forward-none").into_owned(), false, &theme))
            })
            .child(list)
            .child(field(&self.note, "forward-note", &theme))
            .child(
                footer()
                    .child(crate::controls::on_activate(
                        button(
                            "forward-cancel",
                            t!(l, "forward-cancel").into_owned(),
                            false,
                            true,
                            &colors,
                        ),
                        cx,
                        |d, _, cx| d.cancel(cx),
                    ))
                    .child(crate::controls::on_activate(
                        button(
                            "forward-submit",
                            t!(l, "forward-submit").into_owned(),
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
