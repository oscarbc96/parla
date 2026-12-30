//! A month calendar to pick one day: the date control of an app message and
//! the date field of an app's form. Presentation only; the caller decides what
//! a pick does.

use std::rc::Rc;

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use jiff::civil::Date;
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{focus_style, on_activate_app};
use crate::icon::{Icon, IconName};

/// Called with the picked day.
pub type OnPick = Rc<dyn Fn(Date, &mut Window, &mut gpui::App)>;

/// A calendar showing one month at a time, the selected day on the accent.
pub struct MonthPicker {
    prefix: &'static str,
    view: (i16, i8),
    selected: Option<Date>,
    today: Date,
    on_pick: OnPick,
}

impl MonthPicker {
    /// Starts on the month of `selected`, else of `today`. The debug
    /// selectors are `<prefix>-day-YYYY-MM-DD`.
    pub fn new(prefix: &'static str, selected: Option<Date>, today: Date, on_pick: OnPick) -> Self {
        let on = selected.unwrap_or(today);
        Self {
            prefix,
            view: (on.year(), on.month()),
            selected,
            today,
            on_pick,
        }
    }

    /// The month shown, `(year, month)`.
    pub fn month(&self) -> (i16, i8) {
        self.view
    }

    pub fn shift(&mut self, delta: i8, cx: &mut Context<Self>) {
        self.view = crate::datetime_picker::shift_month(self.view.0, self.view.1, delta);
        cx.notify();
    }
}

impl Render for MonthPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let prefix = self.prefix;
        let month = crate::datetime_picker::month_name(self.view.1, &l);
        let heading = t!(
            l,
            "send-later-month",
            month = month,
            year = self.view.0.to_string()
        )
        .into_owned();
        let nav =
            |id: &'static str, icon: IconName, label: String, delta: i8, cx: &mut Context<Self>| {
                let me = cx.entity();
                on_activate_app(
                    div()
                        .id(id)
                        .debug_selector(move || id.to_string())
                        .role(Role::Button)
                        .aria_label(label)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(metrics::LAYOUT_ICON_BUTTON_SM)
                        .rounded(metrics::radius_sm())
                        .border(metrics::border_width_hairline())
                        .border_color(gpui::transparent_black())
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(focus_style(&colors))
                        .child(
                            Icon::new(icon)
                                .size(metrics::ICON_SIZE_SM)
                                .color(tokens.text_subtle),
                        ),
                    move |_, cx| me.update(cx, |this, cx| this.shift(delta, cx)),
                )
            };
        let pick = self.on_pick.clone();
        div()
            .flex()
            .flex_col()
            .py(metrics::SPACE_3)
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(metrics::SPACE_4)
                    .pb(metrics::SPACE_3)
                    .child(nav(
                        "app-date-prev-month",
                        IconName::ChevLeft,
                        t!(l, "app-date-previous-month").into_owned(),
                        -1,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(heading),
                    )
                    .child(nav(
                        "app-date-next-month",
                        IconName::ChevRight,
                        t!(l, "app-date-next-month").into_owned(),
                        1,
                        cx,
                    )),
            )
            .child(crate::datetime_picker::weekday_head(prefix, &tokens, &l))
            .child(crate::datetime_picker::calendar_days(
                prefix,
                self.view,
                self.selected,
                self.today,
                None,
                &colors,
                &tokens,
                cx,
                move |_: &mut Self, date, window, cx| pick(date, window, cx),
            ))
    }
}
