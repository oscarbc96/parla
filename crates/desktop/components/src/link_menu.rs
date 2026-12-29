//! The menu of a link inside a message (Copy link or Copy email address, and
//! Open link), and the area over a text that opens it: a right click on a
//! link, or Shift+F10 on a focused one.
//!
//! The focusable element of each link is drawn only for the keyboard and
//! assistive technology, so a mouse user pays nothing for it on a redraw.

use std::ops::Range;
use std::rc::Rc;

use domain::links::{CopyTarget, LinkAction, copy_target, open_link};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, DispatchPhase, Element, ElementId, Entity,
    FocusHandle, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement,
    KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, Pixels, Point, SharedString, TextLayout,
    Window, div, point, prelude::*,
};
use themes::ActiveTheme as _;

use crate::motion::{self, Slide};
use crate::rich_text::{OpenUrl, open_link_external};
use crate::submenu::menu_panel;
use crate::timeline::OpenActions;

/// A link whose menu was asked for.
#[derive(Clone)]
pub struct LinkPress {
    pub url: SharedString,
    /// Where the menu opens.
    pub at: Point<Pixels>,
    /// The host's way to open it, the app's when unset.
    pub open: Option<OpenUrl>,
}

/// Opens the link menu of the view.
pub type OnLinkMenu = Rc<dyn Fn(LinkPress, &mut Window, &mut App)>;

/// One link of an area: its bytes in the laid-out text (all of the area when
/// it has no text), its address and the name assistive technology reads.
pub(crate) struct LinkSpot {
    pub range: Range<usize>,
    pub url: SharedString,
    pub label: SharedString,
    pub id: ElementId,
}

/// Whether a link may have a menu: one that may leave the app.
pub(crate) fn has_menu(url: &str) -> bool {
    matches!(open_link(url), LinkAction::OpenExternal(_))
}

#[derive(Clone)]
struct Shown {
    press: LinkPress,
    /// What had the keyboard before the menu took it.
    before: Option<FocusHandle>,
}

/// The link menu of one view: the view draws it and hands [`Self::opener`]
/// to the texts.
pub struct LinkMenu {
    shown: Option<Shown>,
    first: FocusHandle,
}

impl LinkMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            shown: None,
            first: cx.focus_handle().tab_stop(true),
        }
    }

    /// The callback that opens `menu`.
    pub fn opener(menu: &Entity<Self>) -> OnLinkMenu {
        let menu = menu.clone();
        Rc::new(move |press, window, cx| {
            menu.update(cx, |m, cx| m.show(press, window, cx));
        })
    }

    fn show(&mut self, press: LinkPress, window: &mut Window, cx: &mut Context<Self>) {
        let before = window.focused(cx);
        self.shown = Some(Shown { press, before });
        window.focus(&self.first, cx);
        cx.notify();
    }

    /// Drops the menu: what it was opened over is gone.
    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.shown.take().is_some() {
            cx.notify();
        }
    }

    /// Closes the menu, the keyboard back where it was.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<LinkPress> {
        let shown = self.shown.take()?;
        if let Some(before) = shown.before {
            window.focus(&before, cx);
        }
        cx.notify();
        Some(shown.press)
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(press) = self.close(window, cx) {
            match copy_target(&press.url) {
                CopyTarget::Link(url) => crate::Toasts::copy_link(url, cx),
                CopyTarget::EmailAddress(address) => crate::Toasts::copy_email(address, cx),
            }
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(press) = self.close(window, cx) {
            open_link_external(&press.url, &press.open, window, cx);
        }
    }
}

impl Render for LinkMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = ("message-link-motion", cx.entity_id().as_u64());
        let Some((shown, sample)) =
            motion::linger(id, self.shown.as_ref(), Slide::Below, window, cx)
        else {
            return div().into_any_element();
        };
        // A closing menu is drawn and nothing else.
        let leaving = sample.leaving;
        let at = shown.press.at;
        let l = i18n::gpui::localizer(cx);
        let copy = match copy_target(&shown.press.url) {
            CopyTarget::Link(_) => t!(l, "message-action-copy-link"),
            CopyTarget::EmailAddress(_) => t!(l, "message-link-copy-email"),
        }
        .into_owned();
        let open = t!(l, "message-link-open").into_owned();
        let colors = *cx.theme().colors();
        let hover = colors.element_hover;
        let muted = colors.text_muted;
        let row = |id: &'static str, icon, label: String| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .when(!leaving, |d| {
                    d.role(gpui::Role::MenuItem).aria_label(label.clone())
                })
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_5)
                .h(themes::metrics::text_rows(
                    themes::metrics::LAYOUT_MENU_ROW_LG,
                    &[themes::metrics::font_size_md()],
                ))
                .px(themes::metrics::SPACE_4)
                .rounded(themes::metrics::radius_sm())
                .cursor_pointer()
                .focus_visible(crate::controls::focus_style(&colors))
                .hover(move |d| d.bg(hover))
                .child(
                    crate::icon::Icon::new(icon)
                        .size(themes::metrics::ICON_SIZE_MD)
                        .color(muted),
                )
                .child(label)
        };
        let copy = row("message-link-copy", crate::icon::IconName::Copy, copy);
        let open = row("message-link-open", crate::icon::IconName::External, open);
        let rows = if leaving {
            vec![copy.into_any_element(), open.into_any_element()]
        } else {
            // In the app Enter is bound to the message's actions and the menu
            // sits inside that context: each row takes the action itself.
            let menu = cx.entity();
            let (other, by_action, other_by_action) = (menu.clone(), menu.clone(), menu.clone());
            vec![
                crate::controls::on_activate_app(copy.track_focus(&self.first), move |w, cx| {
                    menu.update(cx, |m, cx| m.copy(w, cx));
                })
                .on_action(move |_: &OpenActions, w, cx| {
                    by_action.update(cx, |m, cx| m.copy(w, cx));
                })
                .into_any_element(),
                crate::controls::on_activate_app(open.tab_stop(true).focusable(), move |w, cx| {
                    other.update(cx, |m, cx| m.open(w, cx));
                })
                .on_action(move |_: &OpenActions, w, cx| {
                    other_by_action.update(cx, |m, cx| m.open(w, cx));
                })
                .into_any_element(),
            ]
        };
        let mut panel = menu_panel("message-link-menu", leaving, rows, cx);
        if !leaving {
            panel = panel
                .aria_label(t!(l, "message-link-menu").into_owned())
                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                    this.close(window, cx);
                }))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        this.close(window, cx);
                        cx.stop_propagation();
                    }
                }));
        }
        gpui::deferred(
            gpui::anchored()
                .position(at)
                .snap_to_window_with_margin(themes::metrics::SPACE_4)
                .child(sample.wrap(panel)),
        )
        .into_any_element()
    }
}

/// A text with links (`child` draws it, laid out in `text`), or without
/// `text` a control that is one link as a whole.
pub(crate) struct LinkArea {
    pub child: AnyElement,
    pub text: Option<(SharedString, TextLayout)>,
    pub links: Vec<LinkSpot>,
    pub on_menu: OnLinkMenu,
    pub open: Option<OpenUrl>,
}

impl LinkArea {
    /// The focusable element of `link`, over `at`: Enter opens it, Shift+F10
    /// or a right click opens its menu.
    fn stop(&self, link: &LinkSpot, at: Bounds<Pixels>, cx: &App) -> AnyElement {
        let (url, open) = (link.url.clone(), self.open.clone());
        let activate = Rc::new(move |window: &mut Window, cx: &mut App| {
            open_link_external(&url, &open, window, cx);
        });
        let (url, open, on_menu) = (link.url.clone(), self.open.clone(), self.on_menu.clone());
        let show = Rc::new(
            move |at: Point<Pixels>, window: &mut Window, cx: &mut App| {
                let press = LinkPress {
                    url: url.clone(),
                    at,
                    open: open.clone(),
                };
                on_menu(press, window, cx);
            },
        );
        let (by_key, by_action, by_mouse) = (activate.clone(), activate, show.clone());
        let menu_at = point(at.left(), at.bottom());
        div()
            .id(link.id.clone())
            .debug_selector(|| "message-link".into())
            .role(gpui::Role::Link)
            .aria_label(link.label.clone())
            .w(at.size.width)
            .h(at.size.height)
            .rounded(themes::metrics::radius_xs())
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(cx.theme().colors()))
            // In the app Enter is bound to the message's actions.
            .on_action(move |_: &OpenActions, window, cx| by_action(window, cx))
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if k.key == "f10" && k.modifiers.shift {
                    show(menu_at, window, cx);
                    cx.stop_propagation();
                } else if k.key == "enter" && !k.modifiers.modified() && !ev.is_held {
                    by_key(window, cx);
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                by_mouse(ev.position, window, cx);
                cx.stop_propagation();
            })
            .into_any_element()
    }
}

impl Element for LinkArea {
    type RequestLayoutState = ();
    type PrepaintState = (Hitbox, Vec<AnyElement>);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        let mut stops = Vec::new();
        if window.is_a11y_active() || window.last_input_was_keyboard() {
            for link in &self.links {
                let at = match &self.text {
                    None => bounds,
                    Some((text, layout)) => {
                        let rows = crate::chip::row_rects(
                            text,
                            link.range.clone(),
                            |i| layout.position_for_index(i),
                            layout.bounds().left(),
                            layout.line_height(),
                        );
                        let Some(&first) = rows.first() else {
                            continue;
                        };
                        first
                    }
                };
                let mut stop = self.stop(link, at, cx);
                let room = gpui::size(
                    AvailableSpace::Definite(at.size.width),
                    AvailableSpace::Definite(at.size.height),
                );
                stop.layout_as_root(room, window, cx);
                stop.prepaint_at(at.origin, window, cx);
                stops.push(stop);
            }
        }
        (hitbox, stops)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        (hitbox, stops): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        for stop in stops {
            stop.paint(window, cx);
        }
        let layout = self.text.as_ref().map(|(_, layout)| layout.clone());
        let hitbox = hitbox.clone();
        let (on_menu, open) = (self.on_menu.clone(), self.open.clone());
        let links: Vec<_> = (self.links.iter())
            .map(|l| (l.range.clone(), l.url.clone()))
            .collect();
        // Before the message's own right click, which this one replaces.
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || ev.button != MouseButton::Right
                || !hitbox.is_hovered(window)
            {
                return;
            }
            let link = match &layout {
                None => links.first(),
                Some(layout) => (layout.index_for_position(ev.position).ok())
                    .and_then(|at| links.iter().find(|(r, _)| r.contains(&at))),
            };
            let Some((_, url)) = link else {
                return;
            };
            let press = LinkPress {
                url: url.clone(),
                at: ev.position,
                open: open.clone(),
            };
            on_menu(press, window, cx);
            cx.stop_propagation();
        });
    }
}
