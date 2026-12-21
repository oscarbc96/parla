//! The strip on top of a code block, the same in messages and in the composer:
//! the language and a copy button.

use std::sync::Arc;

use gpui::{App, ElementId, IntoElement, RenderOnce, SharedString, Window, div, prelude::*};
use i18n::Localizer;
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::IconButtonSize;
use crate::t;
use crate::snippet::Language;

/// The header of one code block; `key` keys its copy button's "Copied".
#[derive(IntoElement)]
pub struct CodeBlockHeader {
    key: SharedString,
    language: Option<&'static Language>,
    label: SharedString,
    copy_label: SharedString,
    text: Arc<str>,
}

impl CodeBlockHeader {
    pub fn new(
        key: impl Into<SharedString>,
        language: Option<&'static Language>,
        text: Arc<str>,
        l: &Localizer,
    ) -> Self {
        let plain = language.unwrap_or_else(crate::snippet::plain);
        CodeBlockHeader {
            key: key.into(),
            language,
            label: plain.display(l).into(),
            copy_label: t!(l, "snippet-copy").into_owned().into(),
            text,
        }
    }
}

impl RenderOnce for CodeBlockHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tokens = parla_tokens(&theme);
        let id = self.language.map_or("text", |l| l.id);
        let text = self.text;
        div()
            .flex()
            .items_center()
            .justify_between()
            .pl(metrics::SPACE_5)
            .pr(metrics::SPACE_2)
            .py(metrics::SPACE_1)
            .border_b_1()
            .border_color(tokens.code_border)
            .text_size(metrics::FONT_SIZE_2XS)
            .text_color(tokens.text_subtle)
            .child(
                div()
                    .debug_selector(move || format!("code-language-{id}"))
                    .child(self.label),
            )
            .child(
                crate::copy_feedback::copy_icon_button(
                    ElementId::Name(self.key.clone()),
                    self.key,
                    self.copy_label,
                    IconButtonSize::Small,
                    &theme,
                    cx,
                    move |_| Some(gpui::ClipboardItem::new_string(text.to_string())),
                )
                .debug_selector(|| "code-copy".into()),
            )
    }
}
