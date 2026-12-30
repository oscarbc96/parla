//! Fallbacks written for the accessibility gaps of gpui-fast 0.1.22, on which
//! there is no `aria_disabled`, so a disabled control says "unavailable" in
//! its accessible name or description instead, and no `aria_live`, so a live
//! region sets AccessKit's `live` on its node through the synthetic-children
//! hook ([`polite_live_region`], [`assertive_live_region`]). The vendored
//! 0.1.24 has `aria_disabled`, not used here yet, and still no `aria_live`.

use gpui::{
    Div, Role, SharedString, Stateful, StatefulInteractiveElement as _, Toggled,
    prelude::FluentBuilder as _,
};
use i18n::Localizer;

/// Names a control for assistive technology. `on` is
/// `Window::is_a11y_active`: `name` is only called, and nothing is
/// built (or allocated), while an assistive technology listens.
pub trait Named: Sized {
    /// A button.
    fn a11y_button<N: Into<SharedString>>(self, on: bool, name: impl FnOnce() -> N) -> Self;
    /// A button that is the current choice of a list, such as a page.
    fn a11y_tab_button<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        selected: bool,
    ) -> Self;
    /// An on/off switch or toggle button.
    fn a11y_switch<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        checked: bool,
    ) -> Self;
    /// One choice of several: a segment, a card, a swatch.
    fn a11y_radio<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        selected: bool,
    ) -> Self;
    /// A closed select: what it chooses and the value it shows.
    fn a11y_select<N: Into<SharedString>, V: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        value: impl FnOnce() -> V,
        open: bool,
    ) -> Self;
    /// One row of an open select.
    fn a11y_option<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        selected: bool,
    ) -> Self;
}

fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

impl Named for Stateful<Div> {
    fn a11y_button<N: Into<SharedString>>(self, on: bool, name: impl FnOnce() -> N) -> Self {
        self.when(on, |d| d.role(Role::Button).aria_label(name().into()))
    }

    fn a11y_tab_button<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        selected: bool,
    ) -> Self {
        self.when(on, |d| {
            d.role(Role::Tab)
                .aria_label(name().into())
                .aria_selected(selected)
        })
    }

    fn a11y_switch<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        checked: bool,
    ) -> Self {
        self.when(on, |d| {
            d.role(Role::Switch)
                .aria_label(name().into())
                .aria_toggled(toggled(checked))
        })
    }

    fn a11y_radio<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        selected: bool,
    ) -> Self {
        self.when(on, |d| {
            d.role(Role::RadioButton)
                .aria_label(name().into())
                .aria_selected(selected)
                .aria_toggled(toggled(selected))
        })
    }

    fn a11y_select<N: Into<SharedString>, V: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        value: impl FnOnce() -> V,
        open: bool,
    ) -> Self {
        self.when(on, |d| {
            d.role(Role::ComboBox)
                .aria_label(name().into())
                .aria_value(value().into())
                .aria_expanded(open)
        })
    }

    fn a11y_option<N: Into<SharedString>>(
        self,
        on: bool,
        name: impl FnOnce() -> N,
        selected: bool,
    ) -> Self {
        self.when(on, |d| {
            d.role(Role::MenuItemRadio)
                .aria_label(name().into())
                .aria_toggled(toggled(selected))
        })
    }
}

/// The accessible name of a control, marked unavailable when `disabled`.
pub fn disabled_label(
    label: impl Into<SharedString>,
    disabled: bool,
    l: &Localizer,
) -> SharedString {
    let label = label.into();
    if !disabled {
        return label;
    }
    let suffix = t!(l, "a11y-unavailable-suffix");
    format!("{label}{suffix}").into()
}

/// Accessible description of a disabled control that has no label of its own.
pub fn unavailable(l: &Localizer) -> SharedString {
    t!(l, "a11y-unavailable").into_owned().into()
}

/// Marks `node` a polite live region: assistive technology announces its
/// changes when idle. AccessKit leaves `live` off, and `Role::Status` alone
/// does not set it.
pub fn set_polite(node: &mut gpui::accesskit::Node) {
    node.set_live(gpui::accesskit::Live::Polite);
}

/// For `.a11y_synthetic_children(a11y::polite_live_region)` on an element
/// that has an id and a role (gpui has no `aria_live`): the element's own node
/// becomes a polite live region.
pub fn polite_live_region(builder: &mut gpui::A11ySubtreeBuilder) {
    set_polite(builder.parent_node());
}

/// Marks `node` an assertive live region: assistive technology announces its
/// changes at once. AccessKit leaves `live` off, and `Role::Alert` alone does
/// not set it.
pub fn set_assertive(node: &mut gpui::accesskit::Node) {
    node.set_live(gpui::accesskit::Live::Assertive);
}

/// [`polite_live_region`] for an alert: the element's own node becomes an
/// assertive live region.
pub fn assertive_live_region(builder: &mut gpui::A11ySubtreeBuilder) {
    set_assertive(builder.parent_node());
}
