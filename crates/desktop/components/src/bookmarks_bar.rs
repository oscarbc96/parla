//! The bookmarks bar under the header: link chips, add and remove.
//!
//! Only `http`, `https` and `mailto` links open (and can be added); anything
//! else stays visible but inert.

use domain::{BookmarkId, ConversationId, Input};
use gpui::{
    App, Context, Entity, Focusable, IntoElement, KeyDownEvent, Render, SharedString, Subscription,
    Window, div, prelude::*,
};
use themes::ActiveTheme;

use crate::links::{LinkAction, open_link};
use crate::saved_view::CollectionsSource;
use crate::text_input::TextInput;

/// One bookmark chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    pub id: BookmarkId,
    pub title: SharedString,
    pub link: String,
    /// The link may be opened.
    pub safe: bool,
}

pub struct BookmarksBar<S: CollectionsSource + 'static> {
    session: Entity<S>,
    conversation: ConversationId,
    adding: bool,
    /// The bookmark whose title and link the form is editing.
    editing: Option<BookmarkId>,
    invalid: bool,
    title: Entity<TextInput>,
    link: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

impl<S: CollectionsSource + 'static> BookmarksBar<S> {
    pub fn new(session: Entity<S>, conversation: ConversationId, cx: &mut Context<Self>) -> Self {
        let (title, link) = (cx.new(TextInput::new), cx.new(TextInput::new));
        let (th, lh) = (
            t!(cx, "bookmarks-add-title").into_owned(),
            t!(cx, "bookmarks-add-link").into_owned(),
        );
        for (input, ph) in [(&title, th), (&link, lh)] {
            input.update(cx, |i, _| {
                i.set_single_line(true);
                i.set_placeholder(ph);
            });
        }
        let subs = vec![
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.observe(&title, |_, _, cx| cx.notify()),
            cx.observe(&link, |_, _, cx| cx.notify()),
        ];
        let c = conversation.clone();
        session.update(cx, |s, cx| s.dispatch(Input::OpenBookmarks(c), cx));
        Self {
            session,
            conversation,
            adding: false,
            editing: None,
            invalid: false,
            title,
            link,
            _subs: subs,
        }
    }

    fn clear_inputs(&self, cx: &mut Context<Self>) {
        self.title.update(cx, |i, cx| i.set_text("", cx));
        self.link.update(cx, |i, cx| i.set_text("", cx));
    }

    /// Shows another conversation's bookmarks.
    pub fn set_conversation(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if self.conversation == c {
            return;
        }
        self.conversation = c.clone();
        self.adding = false;
        self.editing = None;
        self.invalid = false;
        self.clear_inputs(cx);
        self.session
            .update(cx, |s, cx| s.dispatch(Input::OpenBookmarks(c), cx));
        cx.notify();
    }

    /// The chips in provider order; `None` while loading.
    pub fn chips(&self, cx: &App) -> Option<Vec<Chip>> {
        let list = self.session.read(cx).bookmarks(&self.conversation)?;
        Some(
            list.iter()
                .map(|b| Chip {
                    id: b.id.clone(),
                    title: SharedString::from(b.title.to_string()),
                    link: b.link.to_string(),
                    safe: matches!(open_link(&b.link), LinkAction::OpenExternal(_)),
                })
                .collect(),
        )
    }

    /// Opens the bookmark's link; false (nothing opens) for an unsafe scheme.
    pub fn open(&mut self, id: &BookmarkId, cx: &mut Context<Self>) -> bool {
        let Some(link) = self
            .session
            .read(cx)
            .bookmarks(&self.conversation)
            .and_then(|l| l.iter().find(|b| &b.id == id))
            .map(|b| b.link.clone())
        else {
            return false;
        };
        match open_link(&link) {
            LinkAction::OpenExternal(url) => {
                self.session.update(cx, |s, cx| s.open_external(&url, cx));
                true
            }
            LinkAction::Refuse => false,
        }
    }

    pub fn remove(&mut self, id: BookmarkId, cx: &mut Context<Self>) {
        let conversation = self.conversation.clone();
        self.session.update(cx, |s, cx| {
            s.dispatch(Input::RemoveBookmark { conversation, id }, cx)
        });
    }

    /// Adds a bookmark; false (and the error shown) when the title is blank
    /// or the link is not a safe one.
    pub fn add(&mut self, title: &str, link: &str, cx: &mut Context<Self>) -> bool {
        let (title, link) = (title.trim(), link.trim());
        if title.is_empty() || !matches!(open_link(link), LinkAction::OpenExternal(_)) {
            self.invalid = true;
            cx.notify();
            return false;
        }
        self.invalid = false;
        self.adding = false;
        let conversation = self.conversation.clone();
        let (title, link) = (title.into(), link.into());
        self.session.update(cx, |s, cx| {
            s.dispatch(
                Input::AddBookmark {
                    conversation,
                    title,
                    link,
                },
                cx,
            )
        });
        self.title.update(cx, |i, cx| i.set_text("", cx));
        self.link.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
        true
    }

    /// Saves new title and link for a bookmark; false (and the error shown)
    /// under the same rules as [`Self::add`].
    pub fn edit(
        &mut self,
        id: BookmarkId,
        title: &str,
        link: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let (title, link) = (title.trim(), link.trim());
        if title.is_empty() || !matches!(open_link(link), LinkAction::OpenExternal(_)) {
            self.invalid = true;
            cx.notify();
            return false;
        }
        self.invalid = false;
        self.editing = None;
        let conversation = self.conversation.clone();
        let (title, link) = (title.into(), link.into());
        self.session.update(cx, |s, cx| {
            s.dispatch(
                Input::EditBookmark {
                    conversation,
                    id,
                    title,
                    link,
                },
                cx,
            )
        });
        self.title.update(cx, |i, cx| i.set_text("", cx));
        self.link.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
        true
    }

    /// Opens the form prefilled with the bookmark's title and link; false when
    /// the bookmark is not shown.
    pub fn start_edit(&mut self, id: BookmarkId, cx: &mut Context<Self>) -> bool {
        let Some((title, link)) = self
            .session
            .read(cx)
            .bookmarks(&self.conversation)
            .and_then(|l| l.iter().find(|b| b.id == id))
            .map(|b| (b.title.to_string(), b.link.to_string()))
        else {
            return false;
        };
        self.adding = false;
        self.invalid = false;
        self.editing = Some(id);
        self.title.update(cx, |i, cx| i.set_text(&title, cx));
        self.link.update(cx, |i, cx| i.set_text(&link, cx));
        cx.notify();
        true
    }

    /// The title and link currently typed in the form.
    pub fn input_texts(&self, cx: &App) -> (String, String) {
        (
            self.title.read(cx).text().to_string(),
            self.link.read(cx).text().to_string(),
        )
    }

    /// The bookmark being edited, if the form is open for one.
    pub fn editing(&self) -> Option<&BookmarkId> {
        self.editing.as_ref()
    }

    /// The add or edit form is open, with what the user typed in it.
    pub fn form_open(&self) -> bool {
        self.adding || self.editing.is_some()
    }

    pub fn add_invalid(&self) -> bool {
        self.invalid
    }

    pub fn toggle_add(&mut self, cx: &mut Context<Self>) {
        self.adding = !self.adding;
        self.editing = None;
        self.invalid = false;
        if self.adding {
            self.clear_inputs(cx);
        }
        cx.notify();
    }

    /// Closes the form (add or edit) without saving.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.adding = false;
        self.editing = None;
        self.invalid = false;
        self.clear_inputs(cx);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let (t, l) = (
            self.title.read(cx).text().to_string(),
            self.link.read(cx).text().to_string(),
        );
        match self.editing.clone() {
            Some(id) => self.edit(id, &t, &l, cx),
            None => self.add(&t, &l, cx),
        };
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.adding && self.editing.is_none() {
            return;
        }
        match ev.keystroke.key.as_str() {
            "escape" => self.cancel(cx),
            "enter" => self.submit(cx),
            _ => {}
        }
    }
}

impl<S: CollectionsSource + 'static> Render for BookmarksBar<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let border = themes::parla_tokens(&theme).border_control;
        // A compact bordered field that fits the tab row's height.
        let field = |input: &Entity<TextInput>, width: gpui::Pixels, cx: &App| {
            let focus = input.read(cx).focus_handle(cx);
            crate::controls::field_frame(focus.is_focused(window), colors, border)
                .flex_none()
                .w(width)
                .min_h(themes::metrics::LAYOUT_MENU_ROW)
                .py_0()
                .px(themes::metrics::SPACE_3)
                .overflow_hidden()
                .text_size(themes::metrics::font_size_xs())
                .child(input.clone())
        };
        let hover = colors.element_hover;
        let muted = colors.text_muted;
        let strong = colors.text;
        // The board's `.bm`: a plain link in the tab row, not a bordered chip.
        let link = |id: gpui::ElementId, icon: crate::icon::IconName, label: SharedString| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(themes::metrics::SPACE_3)
                .h(themes::metrics::text_rows(
                    themes::metrics::LAYOUT_MENU_ROW,
                    &[themes::metrics::font_size_xs()],
                ))
                .px(themes::metrics::SPACE_4)
                .rounded(themes::metrics::radius_sm())
                .cursor_pointer()
                .text_size(themes::metrics::font_size_xs())
                .text_color(muted)
                .hover(move |d| d.bg(hover).text_color(strong))
                .child(
                    crate::icon::Icon::new(icon)
                        .size(themes::metrics::ICON_SIZE_SM)
                        .color(muted),
                )
                .child(label)
        };
        let mut row = div()
            .debug_selector(|| "bookmarks-bar".into())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_2)
            .on_key_down(cx.listener(Self::on_key_down));
        // An open form takes the chips' place so its fields keep their width
        // in the narrow tab row.
        let form_open = self.adding || self.editing.is_some();
        let chips = if form_open {
            Vec::new()
        } else {
            self.chips(cx).unwrap_or_default()
        };
        for (ix, chip) in chips.into_iter().enumerate() {
            let (open_id, remove_id, edit_id) = (chip.id.clone(), chip.id.clone(), chip.id.clone());
            let group = SharedString::from(format!("bookmark-chip-{ix}"));
            let (edit_label, remove_label) = (
                t!(cx, "bookmarks-edit", title = chip.title.as_str()).into_owned(),
                t!(cx, "bookmarks-remove", title = chip.title.as_str()).into_owned(),
            );
            // The edit and remove buttons stay in the tree and focusable but
            // show only on hover or keyboard focus, overlaid on the chip's
            // trailing edge so they take no row width.
            let reveal = {
                let group = group.clone();
                move |b: gpui::Stateful<gpui::Div>| {
                    b.opacity(0.0)
                        .group_hover(group, |s| s.opacity(1.0))
                        .focus_visible(move |s| {
                            crate::controls::focus_style(colors)(s).opacity(1.0)
                        })
                }
            };
            row = row.child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .group(group.clone())
                    .child(
                        link(
                            gpui::ElementId::Name(format!("bookmark-{ix}").into()),
                            crate::icon::IconName::Link,
                            chip.title.clone(),
                        )
                        .debug_selector(move || format!("bookmark-{ix}"))
                        .when(chip.safe, |d| d.cursor_pointer())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open(&open_id, cx);
                        })),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .h_full()
                            .flex()
                            .items_center()
                            // Backed only while revealed, so the idle chip
                            // title stays fully visible.
                            .group_hover(group, |s| s.bg(colors.surface_background))
                            .child(
                                reveal.clone()(crate::controls::icon_button_sized(
                                    ("bookmark-edit", ix),
                                    crate::icon::IconName::Pencil,
                                    edit_label,
                                    crate::controls::IconButtonSize::Small,
                                    colors,
                                    {
                                        let this = cx.entity();
                                        move |_, cx| {
                                            this.update(cx, |this, cx| {
                                                this.start_edit(edit_id.clone(), cx);
                                            })
                                        }
                                    },
                                ))
                                .debug_selector(move || format!("bookmark-edit-{ix}")),
                            )
                            .child(
                                reveal(crate::controls::icon_button_sized(
                                    ("bookmark-remove", ix),
                                    crate::icon::IconName::X,
                                    remove_label,
                                    crate::controls::IconButtonSize::Small,
                                    colors,
                                    {
                                        let this = cx.entity();
                                        move |_, cx| {
                                            this.update(cx, |this, cx| {
                                                this.remove(remove_id.clone(), cx)
                                            })
                                        }
                                    },
                                ))
                                .debug_selector(move || format!("bookmark-remove-{ix}")),
                            ),
                    ),
            );
        }
        let editing = self.editing.is_some();
        if self.adding || editing {
            row = row
                .child(field(&self.title, themes::metrics::LAYOUT_FIELD_XS, cx))
                .child(field(&self.link, themes::metrics::LAYOUT_FIELD_MD, cx))
                .when(self.invalid, |d| {
                    d.child(
                        div()
                            .text_size(themes::metrics::text_xs())
                            .text_color(theme.status().error)
                            .child(t!(cx, "bookmarks-invalid").into_owned()),
                    )
                })
                .child(
                    div()
                        .id("bookmarks-save")
                        .debug_selector(|| "bookmarks-save".into())
                        .cursor_pointer()
                        .text_color(colors.text_accent)
                        .child(if editing {
                            t!(cx, "bookmarks-save-edit").into_owned()
                        } else {
                            t!(cx, "bookmarks-save").into_owned()
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                );
        } else {
            row = row.child(
                link(
                    gpui::ElementId::Name("bookmarks-add".into()),
                    crate::icon::IconName::Plus,
                    t!(cx, "bookmarks-add").into_owned().into(),
                )
                .debug_selector(|| "bookmarks-add".into())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_add(cx))),
            );
        }
        row
    }
}
