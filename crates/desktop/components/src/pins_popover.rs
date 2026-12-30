//! The pins popover under the header: message previews, unpin, click to jump.

use domain::{ConversationId, Input, MessageId};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    Subscription, Window, div, prelude::*,
};
use themes::{ActiveTheme, parla_tokens};

use crate::saved_view::{
    CollectionEvent, CollectionsSource, Preview, PreviewCache, list_note, preview, row_shell,
};

pub struct PinsPopover<S: CollectionsSource + 'static> {
    session: Entity<S>,
    conversation: ConversationId,
    focus: FocusHandle,
    previews: PreviewCache,
    _observe: Subscription,
}

impl<S: CollectionsSource + 'static> EventEmitter<CollectionEvent> for PinsPopover<S> {}

impl<S: CollectionsSource + 'static> PinsPopover<S> {
    pub fn new(session: Entity<S>, conversation: ConversationId, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |_, _, cx| cx.notify());
        let c = conversation.clone();
        session.update(cx, |s, cx| s.dispatch(Input::OpenPins(c), cx));
        Self {
            session,
            conversation,
            focus: cx.focus_handle(),
            previews: PreviewCache::default(),
            _observe: observe,
        }
    }

    pub fn conversation(&self) -> &ConversationId {
        &self.conversation
    }

    /// Newest pin first; `None` while the list loads.
    pub fn rows(&self, cx: &App) -> Option<Vec<Preview>> {
        let s = self.session.read(cx);
        let pins = s.pins(&self.conversation)?;
        let mut sorted: Vec<_> = pins.iter().collect();
        sorted.sort_by_key(|p| std::cmp::Reverse(p.at));
        Some(
            sorted
                .iter()
                .map(|p| preview(s, &p.message, &self.previews, cx))
                .collect(),
        )
    }

    pub fn unpin(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.dispatch(Input::SetPinned { id, pinned: false }, cx)
        });
    }

    /// Jumps to the message and closes the popover.
    pub fn jump(&mut self, id: MessageId, cx: &mut Context<Self>) {
        cx.emit(CollectionEvent::OpenMessage(id));
        cx.emit(CollectionEvent::Close);
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.emit(CollectionEvent::Close);
        }
    }
}

impl<S: CollectionsSource + 'static> Focusable for PinsPopover<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: CollectionsSource + 'static> Render for PinsPopover<S> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = parla_tokens(&theme);
        let hover = colors.element_hover;
        let mut body = div()
            .id("pins-list")
            .debug_selector(|| "pins-list".into())
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_4)
            .p(themes::metrics::SPACE_5)
            .max_h(themes::metrics::LAYOUT_POPOVER_MAX_HEIGHT)
            .overflow_y_scroll()
            .rounded_b(themes::metrics::radius_lg())
            .bg(colors.background);
        match self.rows(cx) {
            None => {
                body = body.child(list_note(
                    t!(cx, "collections-loading").into_owned(),
                    colors,
                ))
            }
            Some(rows) if rows.is_empty() => {
                body = body.child(
                    list_note(t!(cx, "pins-empty").into_owned(), colors)
                        .debug_selector(|| "pins-empty".into()),
                )
            }
            Some(rows) => {
                for (ix, p) in rows.into_iter().enumerate() {
                    let id = p.message.clone();
                    let unpin_id = id.clone();
                    body = body.child(
                        div()
                            .id(("pins-row", ix))
                            .debug_selector(move || format!("pins-row-{ix}"))
                            .flex()
                            .gap(themes::metrics::SPACE_4)
                            .justify_between()
                            .p(themes::metrics::SPACE_5)
                            .rounded(themes::metrics::radius_md())
                            .border(themes::metrics::border_width_hairline())
                            .border_color(tokens.border_subtle)
                            .bg(colors.surface_background)
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            // The author's 28px avatar leads the row (board
                            // `.pin`); none while the message is loading.
                            .children((!p.loading).then(|| {
                                crate::message_row::avatar_sized(
                                    &p.author,
                                    cx.theme(),
                                    themes::metrics::LAYOUT_AVATAR_MD,
                                    None,
                                )
                            }))
                            .child(div().flex_1().min_w_0().child(row_shell(
                                &p,
                                None,
                                colors,
                                tokens.text_subtle,
                            )))
                            .child({
                                // An icon button, not an accent link (board
                                // `.pin` ends with an icon-btn).
                                let this = cx.entity().downgrade();
                                crate::controls::icon_button_sized(
                                    ("pins-unpin", ix),
                                    crate::icon::IconName::Pin,
                                    t!(cx, "pins-unpin").into_owned(),
                                    crate::controls::IconButtonSize::Small,
                                    colors,
                                    move |_, cx| {
                                        cx.stop_propagation();
                                        let id = unpin_id.clone();
                                        this.update(cx, |this, cx| this.unpin(id, cx)).ok();
                                    },
                                )
                                .debug_selector(move || format!("pins-unpin-{ix}"))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.jump(id.clone(), cx))),
                    );
                }
            }
        }
        let title = {
            let label = self
                .session
                .read(cx)
                .conversation_label(&self.conversation, cx);
            if label.is_empty() {
                t!(cx, "pins-title").into_owned()
            } else {
                t!(cx, "pins-title-in", name = label).into_owned()
            }
        };
        let this = cx.entity();
        div()
            .key_context(crate::saved_view::KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .debug_selector(|| "pins-popover".into())
            .w(themes::metrics::LAYOUT_POPOVER_LG)
            .flex()
            .flex_col()
            .rounded(themes::metrics::radius_lg())
            .overflow_hidden()
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .map(crate::controls::floating)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .px(themes::metrics::SPACE_5)
                    .pl(themes::metrics::SPACE_6)
                    .pt(themes::metrics::SPACE_5)
                    .pb(themes::metrics::SPACE_4)
                    .rounded_t(themes::metrics::radius_lg())
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(
                        crate::icon::Icon::new(crate::icon::IconName::Pin)
                            .size(themes::metrics::ICON_SIZE_LG)
                            .color(tokens.signal),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(themes::metrics::font_size_lg())
                            .font_weight(themes::metrics::font_weight_semibold())
                            .child(title),
                    )
                    .child(
                        crate::controls::icon_button(
                            "pins-close",
                            crate::icon::IconName::X,
                            t!(cx, "close-label").into_owned(),
                            colors,
                            move |_, cx| {
                                this.update(cx, |_, cx| cx.emit(CollectionEvent::Close));
                            },
                        )
                        .debug_selector(|| "pins-close".into()),
                    ),
            )
            .child(body)
    }
}
