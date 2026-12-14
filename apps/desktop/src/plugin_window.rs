//! A plugin's view in a window of its own.
//!
//! The user pops a panel out with the button in its header: the same
//! [`PluginPanel`] entity moves from the main window's right column into a
//! new window, so what the plugin sends (`ui.update`, `ui.patch`) keeps
//! reaching it, and what the user does in it goes back to the plugin as view
//! events. Closing the window tells the plugin `Closed`, once, as closing
//! the panel does. This is the user's doing with a view that is already
//! open, so it needs no capability of the plugin.
//!
//! One window per view; nothing here is timed or polled.

use client_plugin_view::{ViewEvent, ViewId};
use components::plugin_panel::{PluginPanel, PluginPanelEvent, WindowChrome};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, Global, IntoElement,
    Render, SharedString, Subscription, WeakEntity, Window, WindowHandle, div, prelude::*, size,
};
use themes::ActiveTheme as _;

use crate::plugins::ui::{PluginUiEvent, PluginUiHandle};
use crate::session::WorkspaceSession;

/// The root view of a plugin window: the view's panel and this window's
/// toasts.
pub struct PluginWindow {
    view: ViewId,
    panel: Entity<PluginPanel>,
    session: WeakEntity<WorkspaceSession>,
    notify: crate::plugins::previews::Notify,
    /// The plugin closed the view itself: it is not told what it knows.
    closed_by_plugin: bool,
    last_title: SharedString,
    lock_focus: Option<FocusHandle>,
    _subs: Vec<Subscription>,
}

impl PluginWindow {
    fn new(
        view: ViewId,
        panel: Entity<PluginPanel>,
        session: WeakEntity<WorkspaceSession>,
        notify: crate::plugins::previews::Notify,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subs = Vec::new();
        // The page of a web panel is drawn by this window and no other: its
        // native view is made here, and the docked copy never draws again.
        if let Some(web) = panel.read(cx).web() {
            web.bind(window.window_handle().window_id());
        }
        // Both callbacks run inside an update of this view: they use `this`,
        // never a second update through a handle.
        subs.push(cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &PluginPanelEvent, window, cx| match event {
                PluginPanelEvent::Close => window.remove_window(),
                PluginPanelEvent::View(event) => {
                    let ticket = this.panel.read(cx).event_ticket();
                    let done = panel_done(this.panel.downgrade(), ticket);
                    deliver_then(
                        &this.view,
                        event.clone(),
                        &this.session,
                        &this.notify,
                        Some(done),
                        cx,
                    );
                }
                PluginPanelEvent::Cancel => cancel_view(&this.view, cx),
                // It is already in its window.
                PluginPanelEvent::PopOut => {}
                PluginPanelEvent::Permissions => {
                    crate::app_state::open_settings_page(cx, crate::settings_window::Page::Plugins)
                }
            },
        ));
        if let Some(ui) = cx.try_global::<PluginUiHandle>().map(|h| h.0.clone()) {
            subs.push(cx.subscribe_in(
                &ui,
                window,
                |this, _, event: &PluginUiEvent, window, cx| {
                    if matches!(event, PluginUiEvent::Closed(view) if view == &this.view) {
                        this.closed_by_plugin = true;
                        window.remove_window();
                    }
                    let _ = cx;
                },
            ));
        }
        // The cover goes up and comes down with the idle lock.
        if let Some(lock) = cx.try_global::<crate::idle_lock::IdleLockHandle>() {
            let lock = lock.0.clone();
            subs.push(cx.observe(&lock, |_, _, cx| cx.notify()));
        }
        // The title follows the view's and the language.
        subs.push(cx.observe(&panel, |_, _, cx| cx.notify()));
        subs.push(cx.observe_global::<i18n::gpui::I18n>(|_, cx| cx.notify()));
        Self {
            view,
            panel,
            session,
            notify,
            closed_by_plugin: false,
            last_title: SharedString::default(),
            lock_focus: None,
            _subs: subs,
        }
    }

    /// The id of the view this window shows.
    pub fn view_id(&self) -> &ViewId {
        &self.view
    }

    pub fn panel(&self) -> &Entity<PluginPanel> {
        &self.panel
    }

    /// The window's title: the view's title and the plugin's name.
    pub fn title(&self, cx: &App) -> SharedString {
        title_of(&self.panel, cx)
    }
}

fn title_of(panel: &Entity<PluginPanel>, cx: &App) -> SharedString {
    let panel = panel.read(cx);
    let plugin = panel.plugin().to_string();
    if panel.title().is_empty() {
        return plugin.into();
    }
    t!(
        cx,
        "plugin-window-title",
        title = panel.title().to_string(),
        plugin = plugin
    )
    .into_owned()
    .into()
}

impl Focusable for PluginWindow {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.panel.focus_handle(cx)
    }
}

impl Render for PluginWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::idle_lock::is_locked(cx) {
            let focus = self
                .lock_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            return crate::idle_lock::cover(&focus, window, cx);
        }
        let title = self.title(cx);
        if self.last_title != title {
            window.set_window_title(&title);
            self.last_title = title;
        }
        let colors = *cx.theme().colors();
        let (ui_font, ui_size) = components::live_settings::ui_font(cx);
        crate::idle_lock::IdleInput::idle_input(div())
            .size_full()
            .relative()
            .bg(colors.surface_background)
            .text_color(colors.text)
            .font_family(ui_font)
            .text_size(ui_size)
            .child(self.panel.clone())
            // A toast pushed while this window is the active one (the
            // plugin's "Reply posted") shows here.
            .child(components::Toasts::overlay(window, cx))
    }
}

/// The open plugin windows, by view.
#[derive(Default)]
struct PluginWindows {
    open: Vec<(ViewId, WindowHandle<PluginWindow>)>,
    /// Views whose window is being opened (it opens in a later turn): a
    /// second request for the same view, from another main window, waits
    /// for the first.
    opening: Vec<ViewId>,
}

impl Global for PluginWindows {}

/// The window that shows `view`, if it was popped out.
pub fn find(view: &ViewId, cx: &App) -> Option<WindowHandle<PluginWindow>> {
    cx.try_global::<PluginWindows>()?
        .open
        .iter()
        .find(|(v, _)| v == view)
        .map(|(_, handle)| *handle)
}

/// How many plugin windows are open.
pub fn count(cx: &App) -> usize {
    cx.try_global::<PluginWindows>().map_or(0, |w| w.open.len())
}

/// Hands a view event to the view's plugin: through the workspace's session
/// while it lives (it repaints when the plugin answered), else directly.
fn deliver(
    view: &ViewId,
    event: ViewEvent,
    session: &WeakEntity<WorkspaceSession>,
    notify: &crate::plugins::previews::Notify,
    cx: &mut App,
) {
    deliver_then(view, event, session, notify, None, cx);
}

/// [`deliver`], then `done` runs once with how the call ended.
fn deliver_then(
    view: &ViewId,
    event: ViewEvent,
    session: &WeakEntity<WorkspaceSession>,
    notify: &crate::plugins::previews::Notify,
    done: Option<crate::plugins::previews::EventDone>,
    cx: &mut App,
) {
    if let Some(session) = session.upgrade() {
        session.update(cx, |s, cx| s.plugin_view_event_then(view, event, done, cx));
        return;
    }
    let (Some(manager), Some(previews)) = (
        cx.try_global::<crate::plugins::PluginManager>().cloned(),
        cx.try_global::<crate::plugins::previews::LinkPreviews>()
            .cloned(),
    ) else {
        // Nothing can take the event: the panel must not stay busy.
        if let Some(done) = done {
            cx.defer(move |cx| done(Ok(()), cx));
        }
        return;
    };
    let plugins = cx
        .try_global::<settings::SettingsStore>()
        .map(|s| s.current().plugins.clone())
        .unwrap_or_default();
    previews.event_then(&manager, &plugins, view, event, notify.clone(), done, cx);
}

/// What runs when a view event's call ended: the panel frees its busy button,
/// or shows its error with Retry. `ticket` is the panel's
/// [`PluginPanel::event_ticket`] taken when the event was emitted: a call that
/// was not a tracked action, or that a later one superseded, changes nothing.
pub(crate) fn panel_done(
    panel: WeakEntity<PluginPanel>,
    ticket: Option<u64>,
) -> crate::plugins::previews::EventDone {
    Box::new(move |result, cx| {
        panel
            .update(cx, |panel, cx| panel.finish_event_for(ticket, result, cx))
            .ok();
    })
}

/// The user pressed Cancel in the panel of `view`: the plugin's read requests
/// (GET, HEAD) in flight end with `cancelled`; writes are never aborted.
/// The signal is per plugin, not per view: a plugin's HTTP calls carry no
/// view, so Cancel in one of its panels also ends the reads another of its
/// panels has in flight.
pub(crate) fn cancel_view(view: &ViewId, cx: &App) {
    let Some((plugin, _)) = view.split_once(':') else {
        return;
    };
    if let Some(manager) = cx.try_global::<crate::plugins::PluginManager>() {
        manager.cancel(plugin);
    }
}

/// Moves the panel of `view` into a window of its own and tells its plugin
/// (`PoppedOut`). A view that already has a window gets that window in
/// front instead ([`PopOut::Existing`]). With no such panel nothing happens
/// ([`PopOut::Nothing`]). Otherwise the window opens in a later turn
/// ([`PopOut::Opening`]) and `done` then gets its handle, or `None` when it
/// could not open: the caller then leaves the panel where it is.
pub fn pop_out(
    view: &ViewId,
    session: &Entity<WorkspaceSession>,
    cx: &mut App,
    done: impl FnOnce(Option<WindowHandle<PluginWindow>>, &mut App) + 'static,
) -> PopOut {
    if let Some(handle) = find(view, cx) {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
        return PopOut::Existing(handle);
    }
    let Some(ui) = cx.try_global::<PluginUiHandle>().map(|h| h.0.clone()) else {
        return PopOut::Nothing;
    };
    let Some(panel) = ui.read(cx).panel(view).cloned() else {
        return PopOut::Nothing;
    };
    let bounds = Bounds::centered(
        None,
        size(
            themes::metrics::LAYOUT_WINDOW_POPOUT_WIDTH,
            themes::metrics::LAYOUT_WINDOW_POPOUT_HEIGHT,
        ),
        cx,
    );
    let (view, shown) = (view.clone(), panel.clone());
    show_panel(
        &view,
        panel,
        session,
        bounds,
        true,
        cx,
        move |opened, cx| {
            if opened.is_none() {
                shown.update(cx, |p, cx| p.set_window_chrome(None, cx));
            }
            done(opened, cx);
        },
    );
    PopOut::Opening
}

/// The size of a window a plugin opens: what it asked for, kept between the
/// pop-out size and the plugin window tokens (also the default).
pub fn plugin_window_size(width: Option<u32>, height: Option<u32>) -> gpui::Size<gpui::Pixels> {
    use themes::metrics::{
        LAYOUT_WINDOW_PLUGIN_HEIGHT as MAX_H, LAYOUT_WINDOW_PLUGIN_WIDTH as MAX_W,
        LAYOUT_WINDOW_POPOUT_HEIGHT as MIN_H, LAYOUT_WINDOW_POPOUT_WIDTH as MIN_W,
    };
    let clamp = |wish: Option<u32>, min: gpui::Pixels, max: gpui::Pixels| {
        wish.map_or(max, |w| gpui::px(w as f32).clamp(min, max))
    };
    size(clamp(width, MIN_W, MAX_W), clamp(height, MIN_H, MAX_H))
}

/// Opens the window a plugin asked for with `ui.open-window`: the view's
/// panel (made by the plugin UI) in a window of its own, with the same
/// chrome as a popped-out panel. The plugin is not told `PoppedOut`; if the
/// window cannot open (no session, no panel, the window failed), the view is
/// closed and the plugin told `Closed`. Every main window hears the request,
/// so only the first one opens the window; the others find it opening.
pub fn open_plugin_window(
    view: &ViewId,
    width: Option<u32>,
    height: Option<u32>,
    session: Option<&Entity<WorkspaceSession>>,
    cx: &mut App,
) {
    if find(view, cx).is_some()
        || cx
            .try_global::<PluginWindows>()
            .is_some_and(|w| w.opening.contains(view))
    {
        return;
    }
    let weak = session.map_or_else(WeakEntity::new_invalid, |s| s.downgrade());
    let notify = crate::session::session_notifier(weak.clone());
    let ui = cx.try_global::<PluginUiHandle>().map(|h| h.0.clone());
    let panel = ui.as_ref().and_then(|ui| ui.read(cx).panel(view).cloned());
    let (Some(session), Some(ui), Some(panel)) = (session, ui.clone(), panel) else {
        refuse(view, &weak, &notify, ui.as_ref(), cx);
        return;
    };
    let bounds = Bounds::centered(None, plugin_window_size(width, height), cx);
    let id = view.clone();
    cx.default_global::<PluginWindows>()
        .opening
        .push(view.clone());
    show_panel(
        view,
        panel,
        session,
        bounds,
        false,
        cx,
        move |opened, cx| {
            cx.default_global::<PluginWindows>()
                .opening
                .retain(|v| v != &id);
            if opened.is_none() {
                refuse(&id, &weak, &notify, Some(&ui), cx);
            }
        },
    );
}

/// A window that will not open: the plugin is told `Closed` and the view is
/// closed (when the plugin UI is there to close it).
fn refuse(
    view: &ViewId,
    session: &WeakEntity<WorkspaceSession>,
    notify: &crate::plugins::previews::Notify,
    ui: Option<&Entity<crate::plugins::ui::PluginUi>>,
    cx: &mut App,
) {
    deliver(view, ViewEvent::Closed, session, notify, cx);
    if let Some(ui) = ui {
        ui.update(cx, |ui, cx| ui.close(view, cx));
    }
}

/// What [`pop_out`] found.
pub enum PopOut {
    /// The view already had a window; it is in front now.
    Existing(WindowHandle<PluginWindow>),
    /// The window is opening; `done` runs when it exists.
    Opening,
    /// There is no such panel.
    Nothing,
}

/// Puts `panel` (the view's) in a new window at `bounds` with the window
/// chrome (traffic lights on macOS); `done` gets the handle, or `None` when
/// the window could not open. `popped` tells the plugin `PoppedOut`.
fn show_panel(
    view: &ViewId,
    panel: Entity<PluginPanel>,
    session: &Entity<WorkspaceSession>,
    bounds: Bounds<gpui::Pixels>,
    popped: bool,
    cx: &mut App,
    done: impl FnOnce(Option<WindowHandle<PluginWindow>>, &mut App) + 'static,
) {
    let workspace: SharedString = session.read(cx).state().name.to_string().into();
    panel.update(cx, |p, cx| {
        p.set_window_chrome(
            Some(WindowChrome {
                workspace,
                lights: cfg!(target_os = "macos"),
            }),
            cx,
        )
    });
    let (id, shown, weak) = (view.clone(), panel, session.downgrade());
    let notify = crate::session::session_notifier(weak.clone());
    let first = notify.clone();
    let view = view.clone();
    let session = session.downgrade();
    components::open_window::open_then(
        cx,
        crate::window_options::plugin(bounds),
        move |window, cx| {
            window.set_window_title(&title_of(&shown, cx));
            let root = cx.new(|cx| PluginWindow::new(id, shown.clone(), weak, notify, window, cx));
            let focus = shown.focus_handle(cx);
            window.focus(&focus, cx);
            root
        },
        move |opened, cx| {
            let Some(handle) = opened else {
                crate::log::warn("plugin window could not open");
                done(None, cx);
                return;
            };
            plugin_window_opened(&view, &session, &first, handle, popped, cx);
            done(Some(handle), cx);
        },
    );
}

fn plugin_window_opened(
    view: &ViewId,
    session: &WeakEntity<WorkspaceSession>,
    first: &crate::plugins::previews::Notify,
    handle: WindowHandle<PluginWindow>,
    popped: bool,
    cx: &mut App,
) {
    cx.default_global::<PluginWindows>()
        .open
        .push((view.clone(), handle));
    if let Ok(root) = handle.entity(cx) {
        // The window is gone, however it went: the plugin is told `Closed`
        // once (unless it closed the view itself) and the panel is dropped.
        cx.observe_release(&root, |root, cx| {
            if cx.has_global::<PluginWindows>() {
                cx.global_mut::<PluginWindows>()
                    .open
                    .retain(|(view, _)| view != &root.view);
            }
            if root.closed_by_plugin {
                return;
            }
            deliver(
                &root.view,
                ViewEvent::Closed,
                &root.session,
                &root.notify,
                cx,
            );
            if let Some(ui) = cx.try_global::<PluginUiHandle>().map(|h| h.0.clone()) {
                let view = root.view.clone();
                ui.update(cx, |ui, cx| ui.close(&view, cx));
            }
        })
        .detach();
    }
    if popped {
        deliver(view, ViewEvent::PoppedOut, session, first, cx);
    }
}
