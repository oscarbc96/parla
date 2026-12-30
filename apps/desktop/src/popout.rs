//! Pop-out windows: conversations and threads in their own windows, sharing
//! the same session entities as the main window.

use std::path::PathBuf;

use components::motion::{self, Slide};
use components::{BookmarksBar, Composer, ThreadPanel, ThreadPanelEvent, Timeline};
use domain::{ConversationId, DraftKey, MessageId};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, Global, IntoElement,
    KeyDownEvent, Render, Subscription, Window, WindowBounds, WindowHandle, div, prelude::*, size,
};
use settings::WorkspaceKey;
use themes::ActiveTheme;

use crate::actions::window::MoveToMainWindow;
use crate::actions::{PopOutConversation, PopOutThread};
use crate::session::WorkspaceSession;
use crate::window_state::{self, PopOutTarget, SavedWindow};
use crate::workspaces::WorkspacesHandle;

/// The thread window's header: its title over the conversation, and the rule.
fn popout_thread_header() -> gpui::Pixels {
    themes::metrics::ruled_rows(
        themes::metrics::LAYOUT_POPOUT_HEADER,
        &[
            themes::metrics::font_size_lg(),
            themes::metrics::font_size_xs(),
        ],
        1,
    )
}

#[derive(Clone)]
struct Entry {
    target: PopOutTarget,
    handle: WindowHandle<PopoutView>,
}

#[derive(Default, Clone)]
pub struct PopoutRegistry {
    entries: Vec<Entry>,
    /// Targets whose window was asked for and is still opening, with the id of
    /// the request: closing them (workspace removal, delete-all) drops the
    /// entry, and the window that appears later is removed.
    opening: Vec<(PopOutTarget, u64)>,
    next_open: u64,
    /// The message a window still opening scrolls to the top.
    tops: Vec<(PopOutTarget, MessageId)>,
    pending: Option<Vec<SavedWindow>>,
    quitting: bool,
    suppress_persist: bool,
    quit_handler_installed: bool,
    quit_handler_registrations: usize,
}

impl Global for PopoutRegistry {}

fn registry(cx: &App) -> Option<&PopoutRegistry> {
    cx.try_global::<PopoutRegistry>()
}

fn registry_mut(cx: &mut App) -> &mut PopoutRegistry {
    if !cx.has_global::<PopoutRegistry>() {
        cx.set_global(PopoutRegistry::default());
    }
    cx.global_mut::<PopoutRegistry>()
}

fn data_dir(cx: &App) -> PathBuf {
    cx.try_global::<crate::removal::AppDirs>()
        .map(|d| d.data.clone())
        .unwrap_or_else(settings::paths::data_dir)
}

fn windows_path(cx: &App) -> PathBuf {
    window_state::path_in(&data_dir(cx))
}

/// Whether window `window` is a pop-out of conversation `c` of workspace `ws`.
pub fn shows_conversation(
    window: gpui::WindowId,
    ws: &WorkspaceKey,
    c: &ConversationId,
    cx: &App,
) -> bool {
    registry(cx).is_some_and(|r| {
        r.entries.iter().any(|e| {
            e.handle.window_id() == window
                && matches!(&e.target, PopOutTarget::Conversation { ws: w, id } if w == ws && id == c)
        })
    })
}

/// Every open pop-out with its current bounds, in registry order.
fn saved_windows(cx: &mut App) -> Vec<SavedWindow> {
    let entries = registry(cx).map(|r| r.entries.clone()).unwrap_or_default();
    entries
        .into_iter()
        .map(|e| {
            let bounds = e
                .handle
                .update(cx, |_, window, _| window_bounds(window))
                .ok()
                .flatten();
            SavedWindow {
                target: e.target,
                bounds,
            }
        })
        .collect()
}

pub fn persist_now(cx: &mut App) {
    if registry(cx).is_some_and(|r| r.suppress_persist) {
        return;
    }
    let path = windows_path(cx);
    let windows = saved_windows(cx);
    let _ = window_state::save(&path, &windows);
}

/// Persists current pop-outs once for an app quit and stops later close
/// callbacks from clearing the file while windows are torn down.
pub fn prepare_for_quit(cx: &mut App) {
    if !cx.has_global::<PopoutRegistry>() {
        return;
    }
    let suppress = cx.global::<PopoutRegistry>().suppress_persist;
    cx.global_mut::<PopoutRegistry>().quitting = true;
    if suppress {
        return;
    }
    let path = windows_path(cx);
    let windows = saved_windows(cx);
    let _ = window_state::save(&path, &windows);
}

/// The registry, created on first use, with the quit handler in place.
fn ensure_registry(cx: &mut App) {
    if !cx.has_global::<PopoutRegistry>() {
        cx.set_global(PopoutRegistry::default());
    }
    install_quit_handler(cx);
}

pub fn install_quit_handler(cx: &mut App) {
    let reg = registry_mut(cx);
    if reg.quit_handler_installed {
        return;
    }
    reg.quit_handler_installed = true;
    reg.quit_handler_registrations += 1;
    cx.on_app_quit(|cx| {
        prepare_for_quit(cx);
        // Unsent text in the pop-outs is saved before the app goes.
        let handles: Vec<_> = registry(cx)
            .map(|r| r.entries.iter().map(|e| e.handle).collect())
            .unwrap_or_default();
        let tasks: Vec<_> = handles
            .into_iter()
            .filter_map(|h| h.update(cx, |view, _, cx| save_on_quit(view, cx)).ok())
            .collect();
        async move {
            futures::future::join_all(tasks).await;
        }
    })
    .detach();
}

#[doc(hidden)]
pub fn quit_handler_registrations(cx: &App) -> usize {
    registry(cx).map_or(0, |r| r.quit_handler_registrations)
}

/// Allows pop-outs to be persisted again after a delete-all removed them.
pub fn allow_persist(cx: &mut App) {
    if cx.has_global::<PopoutRegistry>() {
        let reg = cx.global_mut::<PopoutRegistry>();
        reg.suppress_persist = false;
        reg.quitting = false;
    }
}

fn window_bounds(window: &Window) -> Option<Bounds<gpui::Pixels>> {
    match window.window_bounds() {
        WindowBounds::Windowed(b) => Some(b),
        WindowBounds::Maximized(b) => Some(b),
        WindowBounds::Fullscreen(b) => Some(b),
    }
}

pub enum PopoutKind {
    Conversation {
        conversation: ConversationId,
        bookmarks: Option<Entity<BookmarksBar<WorkspaceSession>>>,
        live_call: Option<Entity<components::LiveCallBar<WorkspaceSession>>>,
        timeline: Entity<Timeline<WorkspaceSession>>,
        composer: Entity<Composer<WorkspaceSession>>,
        _subs: Vec<Subscription>,
    },
    Thread {
        root: MessageId,
        panel: Entity<ThreadPanel<WorkspaceSession>>,
        _sub: Subscription,
        released: bool,
    },
}

impl crate::forward::ForwardHost for PopoutView {
    fn forward_slot(&mut self) -> &mut Option<crate::forward::ForwardPane> {
        &mut self.forward
    }
    fn forward_return_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        match &self.kind {
            PopoutKind::Conversation { composer, .. } => Some(composer.read(cx).focus_handle(cx)),
            PopoutKind::Thread { .. } => None,
        }
    }
}

impl crate::delete_confirm::DeleteConfirmHost for PopoutView {
    fn delete_confirm_slot(&mut self) -> &mut Option<crate::delete_confirm::DeleteConfirm> {
        &mut self.delete_confirm
    }
}

pub struct PopoutView {
    target: PopOutTarget,
    workspace: WorkspaceKey,
    session: Entity<WorkspaceSession>,
    kind: PopoutKind,
    delete_confirm: Option<crate::delete_confirm::DeleteConfirm>,
    forward: Option<crate::forward::ForwardPane>,
    _session_obs: Subscription,
    /// Takes an editor result that outlived the composer of this draft, even
    /// while the main window shows another workspace.
    _late_sub: Subscription,
    /// The title last handed to the window, so renders only set it on change.
    last_title: std::cell::RefCell<String>,
    /// The thread window's More menu is open.
    thread_more: bool,
    /// Focused from the start, so the window's shortcuts work before a click.
    focus: gpui::FocusHandle,
    /// Focus for the lock screen's Unlock while the idle lock is on.
    lock_focus: Option<gpui::FocusHandle>,
    /// The conversation header's callbacks, built once (they take the
    /// conversation as an argument); only its flags change per frame.
    header: Option<components::HeaderActions>,
    /// The header bell's notification menu, open.
    notify: Option<NotifyPane>,
    /// The press that closed the bell's menu from outside, so the bell does
    /// not reopen it.
    menu_just_closed: components::menu_toggle::JustClosed,
}

/// The bell's open notification menu and where it hangs.
struct NotifyPane {
    menu: Entity<components::NotifyMenu<WorkspaceSession>>,
    at: gpui::Point<gpui::Pixels>,
    _sub: Subscription,
}

impl PopoutView {
    pub fn target(&self) -> &PopOutTarget {
        &self.target
    }

    pub fn session(&self) -> &Entity<WorkspaceSession> {
        &self.session
    }

    pub fn composer(&self) -> Option<Entity<Composer<WorkspaceSession>>> {
        match &self.kind {
            PopoutKind::Conversation { composer, .. } => Some(composer.clone()),
            PopoutKind::Thread { .. } => None,
        }
    }

    #[doc(hidden)]
    /// The open delete confirmation, if any.
    /// The open forward dialog, if any.
    pub fn forward_dialog(&self) -> Option<&Entity<components::ForwardDialog>> {
        self.forward.as_ref().map(|p| p.dialog())
    }

    pub fn delete_confirm(&self) -> Option<&crate::delete_confirm::DeleteConfirm> {
        self.delete_confirm.as_ref()
    }

    #[doc(hidden)]
    pub fn bookmarks(&self) -> Option<Entity<BookmarksBar<WorkspaceSession>>> {
        match &self.kind {
            PopoutKind::Conversation { bookmarks, .. } => bookmarks.clone(),
            PopoutKind::Thread { .. } => None,
        }
    }

    pub fn timeline(&self) -> Option<Entity<Timeline<WorkspaceSession>>> {
        match &self.kind {
            PopoutKind::Conversation { timeline, .. } => Some(timeline.clone()),
            PopoutKind::Thread { .. } => None,
        }
    }

    #[doc(hidden)]
    pub fn thread_panel(&self) -> Option<Entity<ThreadPanel<WorkspaceSession>>> {
        match &self.kind {
            PopoutKind::Thread { panel, .. } => Some(panel.clone()),
            PopoutKind::Conversation { .. } => None,
        }
    }

    fn release_thread(&mut self, cx: &mut App) {
        if let PopoutKind::Thread { root, released, .. } = &mut self.kind
            && !*released
        {
            *released = true;
            let root = root.clone();
            self.session.update(cx, |s, cx| s.close_thread(root, cx));
        }
    }

    /// The conversation header's actions for `open`, in the pop-out.
    ///
    /// Per action, what the window does (the header is the main window's own
    /// component, [`components::conversation_header`]):
    /// - works here: the star (the session's own list), the bell (opens the
    ///   notification menu under it, in this window), the live call button
    ///   (Start or Join through the one path the main header uses, drawn only
    ///   where the live call bar would offer it), topic links and the
    ///   direct message's profile button, the clock from the settings.
    /// - hidden here: the title menu (the name is plain text), the More menu,
    ///   the details button, the pins, the Files tab and the webinar button,
    ///   because they drive the main window's side panel and menus; the
    ///   member count stays as plain text.
    fn header_actions_for(
        &mut self,
        open: &ConversationId,
        cx: &mut Context<Self>,
    ) -> components::HeaderActions {
        if self.header.is_none() {
            let built = self.build_header_actions(cx);
            self.header = Some(built);
        }
        let mut a = self.header.clone().unwrap_or_default();
        a.starred = self.session.read(cx).is_starred(open);
        a.clock = cx
            .try_global::<settings::SettingsStore>()
            .map(|s| s.current().messages.clock);
        if components::live_call_action(self.session.read(cx), open, cx).is_none() {
            a.live_call = None;
        }
        a
    }

    fn build_header_actions(&self, cx: &mut Context<Self>) -> components::HeaderActions {
        let session = self.session.clone();
        let star_session = session.clone();
        let user_session = session.clone();
        let group_session = session.clone();
        let view = cx.entity().downgrade();
        let notify: components::NotifyMenuFn = std::rc::Rc::new(move |id, at, window, cx| {
            view.update(cx, |this, cx| this.press_bell(id.clone(), at, window, cx))
                .ok();
        });
        let bookmarks = match &self.kind {
            PopoutKind::Conversation {
                bookmarks: Some(bar),
                ..
            } => {
                let bar = bar.clone();
                let draw: std::rc::Rc<dyn Fn() -> gpui::AnyElement> =
                    std::rc::Rc::new(move || bar.clone().into_any_element());
                Some(draw)
            }
            _ => None,
        };
        let titlebar = cfg!(target_os = "macos").then(|| components::HeaderTitlebar {
            inset: themes::metrics::LAYOUT_TITLEBAR_LIGHTS,
            drag: std::rc::Rc::new(
                |ev: &gpui::MouseDownEvent, window: &mut Window, _: &mut App| {
                    if ev.click_count >= 2 {
                        window.titlebar_double_click();
                    } else {
                        window.start_window_move();
                    }
                },
            ),
        });
        components::HeaderActions {
            notify_menu: Some(notify),
            star: Some(std::rc::Rc::new(move |id, _, cx| {
                let id = id.clone();
                star_session.update(cx, |s, cx| {
                    let now = !s.is_starred(&id);
                    s.set_starred(id, now, cx)
                });
            })),
            live_call: Some(crate::root_view::header_live_call(&session)),
            conversation: Some(std::rc::Rc::new(move |id, _, cx| {
                session.update(cx, |s, cx| {
                    if s.state().conversations.contains_key(&id) {
                        s.open(id, cx);
                    }
                })
            })),
            user: Some(std::rc::Rc::new(move |user, _, cx| {
                user_session.update(cx, |s, cx| {
                    components::TimelineSource::open_profile(s, user, cx)
                })
            })),
            group: Some(std::rc::Rc::new(move |id, _, cx| {
                group_session.update(cx, |s, cx| {
                    components::TimelineSource::open_user_group(s, id, cx)
                })
            })),
            bookmarks,
            titlebar,
            ..Default::default()
        }
    }

    /// The bell: opens the notification menu under it. A press that has just
    /// closed it from outside leaves it closed.
    fn press_bell(
        &mut self,
        c: ConversationId,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_just_closed.take(&()) || self.notify.is_some() {
            return;
        }
        let session = self.session.clone();
        let extra = crate::root_view::notify_settings_extra(cx);
        let menu = cx.new(|cx| {
            components::NotifyMenu::new(
                session,
                components::MenuKind::Conversation(c),
                extra,
                window,
                cx,
            )
        });
        let sub = cx.subscribe_in(
            &menu,
            window,
            |this, _, _: &gpui::DismissEvent, window, cx| this.close_notify(window, cx),
        );
        self.notify = Some(NotifyPane {
            menu,
            at,
            _sub: sub,
        });
        cx.notify();
    }

    fn close_notify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notify.take().is_none() {
            return;
        }
        if let PopoutKind::Conversation { composer, .. } = &self.kind {
            let focus = composer.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Move Back: a main window takes the content and the unsent text, and
    /// this one closes. Nothing is stored here first: a pane's composer with
    /// text of its own would ignore it.
    fn move_back(&mut self, cx: &mut Context<Self>) {
        let top = match &self.kind {
            PopoutKind::Conversation { timeline, .. } => timeline.read(cx).top_message(),
            PopoutKind::Thread { panel, .. } => panel.read(cx).top_message(),
        };
        let target = self.target.clone();
        cx.defer(move |cx| crate::root_view::split_popout::take_back(target, top, cx));
    }

    pub fn send(&mut self, cx: &mut Context<Self>) {
        if let PopoutKind::Conversation {
            composer, timeline, ..
        } = &self.kind
        {
            let timeline = timeline.clone();
            composer.update(cx, |c, cx| c.send_unchecked(cx));
            timeline.update(cx, |t, cx| t.follow_latest(cx));
        }
    }

    pub fn title(&self, cx: &App) -> String {
        let conv_id = match &self.target {
            PopOutTarget::Conversation { id, .. } => id.clone(),
            PopOutTarget::Thread { conversation, .. } => conversation.clone(),
        };
        let conv_name = self
            .session
            .read(cx)
            .state()
            .conversations
            .get(&conv_id)
            .map(|c| match c.kind {
                domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel => {
                    format!("#{}", c.name)
                }
                _ => c.name.to_string(),
            })
            .unwrap_or_else(|| conv_id.0.to_string());
        let ws_name = cx
            .try_global::<WorkspacesHandle>()
            .and_then(|h| {
                h.0.read(cx)
                    .accounts()
                    .iter()
                    .find(|a| a.key == self.workspace)
                    .map(|a| a.name.to_string())
            })
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.workspace.id.0.clone());
        t!(
            cx,
            "shell-pop-out-title",
            conversation = conv_name,
            workspace = ws_name
        )
        .into_owned()
    }
}

/// One of the thread window header's buttons.
pub type HeaderAction = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// What the pop-out thread window's header buttons do.
#[derive(Clone, Default)]
pub struct ThreadHeaderActions {
    /// Back to the main window (closes this one).
    pub back: Option<HeaderAction>,
    /// Whether the thread is followed; `None` when the provider cannot follow
    /// threads (no bell, like the panel).
    pub follow: Option<bool>,
    pub toggle_follow: Option<HeaderAction>,
    /// More menu, open and its rows (label and what they run).
    pub more_open: bool,
    pub toggle_more: Option<HeaderAction>,
    pub more: Vec<(gpui::SharedString, HeaderAction)>,
}

/// The thread window's header: drag area with the traffic lights, the thread
/// mark, the "Thread" title with the conversation below it, and the back,
/// notification and more buttons (board PopoutThread).
pub fn thread_header(subtitle: &str, actions: &ThreadHeaderActions, cx: &App) -> gpui::Div {
    use components::controls::{
        ButtonKind, IconButtonSize, button_frame, icon_button, icon_button_styled, on_activate_app,
    };
    use components::icon::{Icon, IconName};
    use themes::metrics::{
        LAYOUT_MENU_ROW, LAYOUT_POPOVER_SM, LAYOUT_TITLEBAR_BUTTON, LAYOUT_TITLEBAR_LIGHTS,
        SPACE_0, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6, font_size_lg, font_size_sm,
        font_size_xs, font_weight_bold, radius_md, radius_sm,
    };
    let colors = *cx.theme().colors();
    let tokens = themes::parla_tokens(cx.theme());
    let left = if cfg!(target_os = "macos") {
        LAYOUT_TITLEBAR_LIGHTS
    } else {
        SPACE_6
    };
    let mut right = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_2)
        // The header drags the window; its buttons must not.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
    if let Some(back) = actions.back.clone() {
        right = right.child(
            on_activate_app(
                button_frame("thread-back", ButtonKind::Secondary, true, &colors)
                    .debug_selector(|| "thread-back".into())
                    .flex_none()
                    .items_center()
                    .gap(SPACE_3)
                    .h(themes::metrics::text_rows(
                        LAYOUT_TITLEBAR_BUTTON,
                        &[themes::metrics::font_size_xs()],
                    ))
                    .min_h(LAYOUT_TITLEBAR_BUTTON)
                    .px(SPACE_4)
                    .py(SPACE_0)
                    .rounded(radius_sm())
                    .text_size(font_size_xs()),
                move |window, cx| back(window, cx),
            )
            .child(
                Icon::new(IconName::ArrowLeft)
                    .size(themes::metrics::ICON_SIZE_SM)
                    .color(colors.text),
            )
            .child(t!(cx, "thread-back").into_owned()),
        );
    }
    if actions.follow.is_some() || actions.toggle_follow.is_some() {
        let followed = actions.follow.unwrap_or(false);
        let label = |key: &str| {
            i18n::gpui::localizer(cx)
                .format("components", key, None)
                .into_owned()
        };
        let (icon, label) = if followed {
            (IconName::Bell, label("thread-unfollow"))
        } else {
            (IconName::BellOff, label("thread-follow"))
        };
        let bell = match actions.toggle_follow.clone() {
            Some(toggle) => icon_button_styled(
                "thread-notify",
                icon,
                label,
                IconButtonSize::Large,
                followed.then_some(colors.text_accent),
                followed,
                &colors,
                move |window, cx| toggle(window, cx),
            )
            .into_any_element(),
            // A provider that cannot follow threads: the mark shows, the
            // control does not pretend to work.
            None => div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(LAYOUT_TITLEBAR_BUTTON)
                .child(
                    Icon::new(icon)
                        .size(themes::metrics::ICON_SIZE_LG)
                        .color(tokens.text_subtle),
                )
                .into_any_element(),
        };
        right = right.child(div().debug_selector(|| "thread-notify".into()).child(bell));
    }
    if let Some(toggle) = actions.toggle_more.clone() {
        right = right.child(
            icon_button(
                "thread-more",
                IconName::MoreV,
                t!(cx, "thread-more").into_owned(),
                &colors,
                move |window, cx| toggle(window, cx),
            )
            .debug_selector(|| "thread-more".into()),
        );
    }
    let menu = actions.more_open.then(|| {
        let mut menu = div()
            .id("thread-more-menu")
            .debug_selector(|| "thread-more-menu".into())
            .absolute()
            .top(popout_thread_header())
            .right(SPACE_5)
            .w(LAYOUT_POPOVER_SM)
            .p(SPACE_3)
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .rounded(radius_md())
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(components::controls::shadow(
                components::controls::Shadow::Md,
            ))
            .text_color(colors.text)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .occlude();
        for (i, (label, run)) in actions.more.iter().cloned().enumerate() {
            menu = menu.child(
                on_activate_app(
                    div()
                        .id(("thread-more-item", i))
                        .debug_selector(move || format!("thread-more-item-{i}"))
                        .flex()
                        .items_center()
                        .h(themes::metrics::text_rows(
                            LAYOUT_MENU_ROW,
                            &[font_size_sm()],
                        ))
                        .px(SPACE_4)
                        .rounded(radius_sm())
                        .text_size(font_size_sm())
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(move |s| s.shadow(components::controls::ring(&colors)))
                        .hover(move |d| d.bg(colors.element_hover)),
                    move |window, cx| run(window, cx),
                )
                .child(label),
            );
        }
        menu
    });
    crate::titlebar::draggable(
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(popout_thread_header())
            .debug_selector(|| "thread-window-header".into())
            .pl(left)
            .pr(SPACE_6)
            .gap(SPACE_3)
            .bg(colors.surface_background)
            .border_b_1()
            .border_color(colors.border),
    )
    .child(
        div()
            .flex()
            .flex_none()
            .text_color(colors.text_muted)
            .child(
                Icon::new(IconName::Threads)
                    .size(themes::metrics::ICON_SIZE_LG)
                    .color(colors.text_muted),
            ),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(font_size_lg())
                    .font_weight(font_weight_bold())
                    .text_color(colors.text)
                    .child(
                        i18n::gpui::localizer(cx)
                            .format("components", "thread-title", None)
                            .into_owned(),
                    ),
            )
            .child(
                div()
                    .text_size(font_size_xs())
                    .text_color(tokens.text_subtle)
                    .truncate()
                    .child(subtitle.to_string()),
            ),
    )
    .child(right)
    // Deferred: the menu hangs under the header, over the thread.
    .children(menu.map(|m| gpui::deferred(m).with_priority(1)))
}

impl Render for PopoutView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        if crate::idle_lock::is_locked(cx) {
            let focus = self
                .lock_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            return crate::idle_lock::cover(&focus, window, cx);
        }
        // keep window title in sync when names change
        let title = self.title(cx);
        if *self.last_title.borrow() != title {
            window.set_window_title(&title);
            *self.last_title.borrow_mut() = title.clone();
        }
        let body = match &self.kind {
            PopoutKind::Conversation {
                live_call,
                timeline,
                composer,
                ..
            } => {
                let mut col = div().flex().flex_col().flex_1().min_w_0().h_full();
                if let Some(h) = live_call {
                    col = col.child(h.clone());
                }
                col.child(
                    div().flex_1().min_h_0().child(
                        timeline
                            .clone()
                            .cached(gpui::StyleRefinement::default().size_full()),
                    ),
                )
                .child(components::Toasts::dock(window, cx))
                .child(composer.clone())
                .into_any_element()
            }
            PopoutKind::Thread { panel, .. } => div()
                .flex_1()
                .min_h_0()
                .child(panel.clone())
                .into_any_element(),
        };
        let content = match &self.kind {
            PopoutKind::Conversation { conversation, .. } => {
                // The conversation header is the window's titlebar.
                let conversation = conversation.clone();
                let actions = self.header_actions_for(&conversation, cx);
                let sess = self.session.read(cx);
                let header = sess.state().conversations.get(&conversation).map(|c| {
                    components::conversation_header(sess, sess.state(), c, cx.theme(), &actions, cx)
                });
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .children(header)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(div().size_full().child(body)),
                    )
                    .into_any_element()
            }
            PopoutKind::Thread { panel, .. } => {
                let toggle_view = cx.entity().downgrade();
                let follow = panel.read(cx).followed(cx);
                let toggle_panel = panel.clone();
                let close_label = t!(cx, "thread-close-window").into_owned();
                let move_label = t!(cx, "thread-move-back").into_owned();
                let move_view = cx.weak_entity();
                let move_back: HeaderAction =
                    std::rc::Rc::new(move |_: &mut Window, cx: &mut App| {
                        move_view.update(cx, |this, cx| this.move_back(cx)).ok();
                    });
                let back: HeaderAction = std::rc::Rc::new(|window: &mut Window, cx: &mut App| {
                    if let Some(main) = cx
                        .windows()
                        .into_iter()
                        .find_map(|h| h.downcast::<crate::root_view::RootView>())
                    {
                        let _ = main.update(cx, |_, w, _| w.activate_window());
                        cx.activate(true);
                    }
                    window.remove_window();
                });
                let toggle_follow: Option<HeaderAction> = if follow.is_some() {
                    Some(std::rc::Rc::new(move |_: &mut Window, cx: &mut App| {
                        toggle_panel.update(cx, |p, cx| p.toggle_follow(cx))
                    }))
                } else {
                    None
                };
                let toggle_more: HeaderAction =
                    std::rc::Rc::new(move |_: &mut Window, cx: &mut App| {
                        toggle_view
                            .update(cx, |this, cx| {
                                this.thread_more = !this.thread_more;
                                cx.notify();
                            })
                            .ok();
                    });
                let close: HeaderAction = std::rc::Rc::new(|window: &mut Window, _: &mut App| {
                    window.remove_window();
                });
                let actions = ThreadHeaderActions {
                    back: Some(back),
                    follow,
                    toggle_follow,
                    more_open: self.thread_more,
                    toggle_more: Some(toggle_more),
                    more: vec![(move_label.into(), move_back), (close_label.into(), close)],
                };
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(thread_header(&title, &actions, cx))
                    .child(body)
                    .into_any_element()
            }
        };
        let menu = motion::linger(
            "notify-menu-motion",
            self.notify
                .as_ref()
                .map(|m| (m.menu.clone(), m.at))
                .as_ref(),
            Slide::Below,
            window,
            cx,
        );
        if let Some(((menu, _), fade)) = &menu {
            menu.update(cx, |menu, cx| menu.set_fade(*fade, cx));
        }
        let (ui_font, ui_size) = components::live_settings::ui_font(cx);
        let mut root = crate::idle_lock::IdleInput::idle_input(div())
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .font_family(ui_font)
            .text_size(ui_size)
            .relative()
            .child(content)
            .children(
                self.delete_confirm
                    .as_ref()
                    .map(|p| crate::delete_confirm::render_scrim(p, cx)),
            )
            .children(
                self.forward
                    .as_ref()
                    .map(|p| crate::forward::render_scrim(p, cx)),
            )
            // Move Back: the pop-out shortcut again, or the menu.
            .track_focus(&self.focus)
            .key_context("PopOut")
            .on_action(cx.listener(|this, _: &MoveToMainWindow, _, cx| this.move_back(cx)))
            .on_action(cx.listener(|this, _: &PopOutConversation, _, cx| this.move_back(cx)))
            .on_action(cx.listener(|this, _: &PopOutThread, _, cx| this.move_back(cx)));
        if matches!(self.kind, PopoutKind::Conversation { .. }) {
            root = root
                // Painted before the menu, so this runs before its
                // press-outside: a stale mark never stops a later bell press.
                .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                    this.menu_just_closed.clear();
                }))
                .children(menu.map(|((menu, at), fade)| {
                    let host = div().debug_selector(|| "notify-menu-host".into());
                    // A menu fading out no longer closes anything.
                    let host = if fade.leaving {
                        host
                    } else {
                        host.on_mouse_down_out(cx.listener(|this, _, window, cx| {
                            this.menu_just_closed.closed(());
                            this.close_notify(window, cx)
                        }))
                    };
                    gpui::deferred(
                        gpui::anchored()
                            .position(at)
                            .snap_to_window_with_margin(themes::metrics::SPACE_4)
                            .child(host.child(fade.wrap(menu))),
                    )
                    .beyond_window()
                    .priority(1)
                }));
        }
        if matches!(self.kind, PopoutKind::Thread { .. }) {
            root = root
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.thread_more {
                            this.thread_more = false;
                            cx.notify();
                        }
                    }),
                )
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        if this.thread_more {
                            this.thread_more = false;
                            cx.notify();
                        } else {
                            this.release_thread(cx);
                            window.remove_window();
                        }
                        cx.stop_propagation();
                    }
                }));
        }
        root
    }
}

fn workspace_session(cx: &App, ws: &WorkspaceKey) -> Option<Entity<WorkspaceSession>> {
    cx.try_global::<WorkspacesHandle>()?.0.read(cx).session(ws)
}

/// Opens the pop-out of `target`, or brings the open one forward. A new window
/// appears in a later turn; [`find`] then returns it.
pub fn open(target: PopOutTarget, cx: &mut App) {
    ensure_registry(cx);
    if let Some(handle) = registry(cx).and_then(|r| {
        r.entries
            .iter()
            .find(|e| e.target == target)
            .map(|e| e.handle)
    }) {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
        return;
    }
    open_inner(target, None, OpenedBy::User, cx);
}

/// [`open`] with `top`, when given, at the top of the window's view.
pub(crate) fn open_scrolled(target: PopOutTarget, top: Option<MessageId>, cx: &mut App) {
    open(target.clone(), cx);
    let Some(top) = top else {
        return;
    };
    match find(&target, cx) {
        Some(handle) => scroll(handle, top, cx),
        None => registry_mut(cx).tops.push((target, top)),
    }
}

/// Puts `top` at the top of the window's timeline or thread.
fn scroll(handle: WindowHandle<PopoutView>, top: MessageId, cx: &mut App) {
    let _ = handle.update(cx, |view, _, cx| match &view.kind {
        PopoutKind::Conversation { timeline, .. } => {
            timeline.update(cx, |t, cx| t.scroll_to_top_message(top, cx))
        }
        PopoutKind::Thread { panel, .. } => {
            panel.update(cx, |p, cx| p.scroll_to_top_message(top, cx))
        }
    });
}

/// The text typed in the pop-out of `target` and not stored yet.
pub(crate) fn unsaved_draft(
    target: &PopOutTarget,
    cx: &mut App,
) -> Option<components::UnsavedDraft> {
    find(target, cx)?
        .update(cx, |view, _, cx| {
            draft_composer(view, cx).1.read(cx).unsaved_draft(cx)
        })
        .ok()
        .flatten()
}

/// The open pop-out of `session` whose composer holds the draft `key`.
pub(crate) fn target_showing(
    session: &Entity<WorkspaceSession>,
    key: &DraftKey,
    cx: &mut App,
) -> Option<PopOutTarget> {
    let found: Vec<_> = cx
        .try_global::<PopoutRegistry>()?
        .entries
        .iter()
        .filter(|e| e.target.draft_key() == *key)
        .map(|e| (e.target.clone(), e.handle))
        .collect();
    found.into_iter().find_map(|(target, handle)| {
        handle
            .update(cx, |view, _, _| view.session == *session)
            .unwrap_or(false)
            .then_some(target)
    })
}

/// The open pop-out of `target` takes `here`, the text of a composer of the
/// main window that lets go of it, joined to what is typed there, and stores
/// both.
pub(crate) fn join_draft(
    target: &PopOutTarget,
    here: domain::ComposedText,
    own: bool,
    cx: &mut App,
) {
    let both = match unsaved_draft(target, cx) {
        Some(typed) => crate::root_view::split_popout::merged(&here, own, typed),
        None => here.clone(),
    };
    let Some(handle) = find(target, cx) else {
        return;
    };
    let _ = handle.update(cx, |view, _, cx| {
        let (key, composer) = draft_composer(view, cx);
        composer.update(cx, |c, cx| c.take_join(&here, &both, true, cx));
        view.session.update(cx, |s, cx| s.set_draft(key, both, cx));
    });
}

/// An editor open in the pop-out of `target`, which is about to close, gets
/// `here`, the main window's text, ahead of what it saves.
pub(crate) fn join_editor(
    target: &PopOutTarget,
    here: &domain::ComposedText,
    both: &domain::ComposedText,
    cx: &mut App,
) {
    if let Some(handle) = find(target, cx) {
        let _ = handle.update(cx, |view, _, cx| {
            let composer = draft_composer(view, cx).1;
            composer.update(cx, |c, cx| c.join_external(here, both, true, cx));
        });
    }
}

/// Whether the app is quitting.
pub(crate) fn quitting(cx: &App) -> bool {
    cx.try_global::<PopoutRegistry>()
        .is_some_and(|r| r.quitting)
}

/// A closing pop-out stored `text` as the draft `key`: a composer of another
/// window with text of its own stores it after that text.
fn keep_in_other_windows(
    session: &Entity<WorkspaceSession>,
    key: &DraftKey,
    text: &domain::ComposedText,
    cx: &mut App,
) {
    for window in cx.windows() {
        if let Some(root) = window.downcast::<crate::root_view::RootView>() {
            let _ = root.update(cx, |v, _, cx| {
                for composer in v.composers_of(session, key, cx) {
                    composer.update(cx, |c, cx| c.keep_after(text, cx));
                }
            });
        } else if let Some(call) = window.downcast::<crate::call_window::CallWindow>() {
            let _ = call.update(cx, |v, _, cx| {
                if let Some(composer) = v.composer_of(session, key, cx) {
                    composer.update(cx, |c, cx| c.keep_after(text, cx));
                }
            });
        }
    }
}

/// The main window took the text of the pop-out of `target`: closing it
/// stores nothing over that.
pub(crate) fn draft_handed_over(target: &PopOutTarget, cx: &mut App) {
    if let Some(handle) = find(target, cx) {
        let _ = handle.update(cx, |view, _, cx| {
            let composer = draft_composer(view, cx).1;
            composer.update(cx, |c, cx| c.mark_stored(cx));
        });
    }
}

/// Closes the window of `target`, if one is open.
pub(crate) fn close(target: &PopOutTarget, cx: &mut App) {
    let Some(handle) = find(target, cx) else {
        return;
    };
    let _ = handle.update(cx, |view, window, cx| {
        view.release_thread(cx);
        window.remove_window();
    });
}

/// Who asked for a pop-out window.
#[derive(Clone, Copy)]
enum OpenedBy {
    User,
    /// Restored from the last session.
    Restore,
}

/// Starts opening the window of `target`; `false` when its workspace has no
/// session (nothing opens). One still opening counts as started.
fn open_inner(
    target: PopOutTarget,
    bounds: Option<Bounds<gpui::Pixels>>,
    by: OpenedBy,
    cx: &mut App,
) -> bool {
    let ws = target.workspace().clone();
    let Some(session) = workspace_session(cx, &ws) else {
        return false;
    };
    if registry(cx).is_some_and(|r| r.opening.iter().any(|(t, _)| t == &target)) {
        return true;
    }
    let bounds = bounds.unwrap_or_else(|| {
        Bounds::centered(
            None,
            size(
                themes::metrics::LAYOUT_WINDOW_POPOUT_WIDTH,
                themes::metrics::LAYOUT_WINDOW_POPOUT_HEIGHT,
            ),
            cx,
        )
    });
    let t = target.clone();
    let wsk = ws.clone();
    let sess = session.clone();
    let request = {
        let reg = registry_mut(cx);
        reg.next_open += 1;
        reg.opening.push((target.clone(), reg.next_open));
        reg.next_open
    };
    let done = target.clone();
    components::open_window::open_then(
        cx,
        crate::window_options::popout(bounds, matches!(target, PopOutTarget::Thread { .. })),
        move |window, cx| {
            // Its images load through its own workspace, not the active
            // one: bound before the first draw.
            if let Some(wh) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
                let id = window.window_handle().window_id();
                wh.update(cx, |w, cx| w.bind_media_window(&wsk, id, cx));
            }
            let view = build_view(t.clone(), wsk.clone(), sess.clone(), by, window, cx);
            let title = view.read(cx).title(cx);
            window.set_window_title(&title);
            view
        },
        move |opened, cx| {
            let wanted = cx.has_global::<PopoutRegistry>() && {
                let reg = registry_mut(cx);
                let before = reg.opening.len();
                reg.opening.retain(|(_, id)| *id != request);
                reg.opening.len() != before
            };
            if let Some(opened) = opened {
                if !wanted {
                    // Closed (its workspace went away) while it opened.
                    let _ = opened.update(cx, |_, window, _| window.remove_window());
                    return;
                }
                popout_opened(done, ws, opened, cx);
            }
        },
    );
    true
}

/// The window of `target` exists: it joins the registry and its close is
/// tracked.
fn popout_opened(
    target: PopOutTarget,
    ws: WorkspaceKey,
    opened: WindowHandle<PopoutView>,
    cx: &mut App,
) {
    registry_mut(cx).entries.push(Entry {
        target: target.clone(),
        handle: opened,
    });
    let window_id = opened.window_id();
    if let Some(wh) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
        wh.update(cx, |w, cx| w.popout_opened(&ws, cx));
    }
    persist_now(cx);
    let tops = &mut registry_mut(cx).tops;
    if let Some(i) = tops.iter().position(|(t, _)| *t == target) {
        let top = tops.remove(i).1;
        scroll(opened, top, cx);
    }

    // Track close via view release.
    if let Ok(entity) = opened.entity(cx) {
        let target_for_close = target;
        let ws_for_close = ws;
        cx.observe_release(&entity, move |view, cx| {
            let (key, composer) = draft_composer(view, cx);
            let quitting = cx
                .try_global::<PopoutRegistry>()
                .is_some_and(|r| r.quitting);
            // What it leaves stored, an open editor's draft included.
            let left = {
                let c = composer.read(cx);
                c.unsaved_draft(cx).map(|u| u.text).or_else(|| {
                    c.external_editing()
                        .then(|| view.session.read(cx).draft(&key))
                        .flatten()
                })
            };
            crate::root_view::store_composer(&view.session, &composer, key.clone(), cx);
            if let Some(left) = left.filter(|_| !quitting) {
                keep_in_other_windows(&view.session, &key, &left, cx);
            }
            view.release_thread(cx);
            crate::media::unbind_window(cx, window_id);
            if quitting {
                return;
            }
            if cx.has_global::<PopoutRegistry>() {
                let reg = cx.global_mut::<PopoutRegistry>();
                if let Some(i) = reg
                    .entries
                    .iter()
                    .position(|e| e.target == target_for_close)
                {
                    reg.entries.remove(i);
                } else {
                    return;
                }
            }
            if let Some(wh) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
                wh.update(cx, |w, cx| w.popout_closed(&ws_for_close, cx));
            }
            persist_now(cx);
        })
        .detach();
    }
}

/// Saves what the user changed in the pop-out's composer on quit; the task
/// resolves once the store has it. The composer is only read: its release
/// follows when the window closes.
fn save_on_quit(view: &PopoutView, cx: &mut App) -> gpui::Task<()> {
    let (key, composer) = draft_composer(view, cx);
    let unsaved = composer.read(cx).unsaved_draft(cx);
    view.session.update(cx, |s, cx| {
        s.save_unsaved(key, unsaved, cx);
        s.writes_done(cx)
    })
}

/// The drafts the composers of `session`'s pop-outs hold.
pub(crate) fn composer_texts_of(
    session: &Entity<WorkspaceSession>,
    cx: &mut App,
) -> Vec<(DraftKey, domain::ComposedText)> {
    let handles: Vec<_> = registry(cx)
        .map(|r| r.entries.iter().map(|e| e.handle).collect())
        .unwrap_or_default();
    handles
        .into_iter()
        .filter_map(|h| {
            h.update(cx, |view, _, cx| {
                (view.session == *session).then(|| {
                    let (key, composer) = draft_composer(view, cx);
                    (key, composer.read(cx).draft_text(cx))
                })
            })
            .ok()
            .flatten()
        })
        .collect()
}

/// The pop-out's composer and the draft it shows.
fn draft_composer(view: &PopoutView, cx: &App) -> (DraftKey, Entity<Composer<WorkspaceSession>>) {
    match &view.kind {
        PopoutKind::Conversation {
            conversation,
            composer,
            ..
        } => (
            DraftKey {
                conversation: conversation.clone(),
                thread: None,
            },
            composer.clone(),
        ),
        PopoutKind::Thread { root, panel, .. } => (
            crate::root_view::thread_key(root),
            panel.read(cx).composer().clone(),
        ),
    }
}

impl PopoutView {
    /// This window's composer takes the late editor result for its own draft
    /// (see `Composer::take_late_edit`) and claims the decision from the
    /// session.
    fn take_late_editor_draft(
        &mut self,
        session: &Entity<WorkspaceSession>,
        late: &crate::session::LateDraft,
        claim: bool,
        cx: &mut Context<Self>,
    ) {
        let (key, composer) = draft_composer(self, cx);
        if key != late.key {
            return;
        }
        if claim {
            session.update(cx, |s, _| s.claim_late_draft(key));
        }
        composer.update(cx, |c, cx| {
            // `claim` marks a late editor result; otherwise another window or device
            // changed the draft, which must not drop a pending editor result.
            if claim {
                c.take_late_edit(&late.baseline, &late.text, cx);
            } else {
                c.take_remote_edit(&late.baseline, &late.text, cx);
            }
        });
    }
}

fn build_view(
    target: PopOutTarget,
    workspace: WorkspaceKey,
    session: Entity<WorkspaceSession>,
    by: OpenedBy,
    window: &mut Window,
    cx: &mut App,
) -> Entity<PopoutView> {
    cx.new(|cx| {
        let session_obs = cx.observe(&session, |_this: &mut PopoutView, _, cx| cx.notify());
        let late_sub = cx.subscribe(
            &session,
            |this: &mut PopoutView, session, ev: &crate::session::SessionEvent, cx| {
                match ev {
                    crate::session::SessionEvent::LateEditorDraft(late) => {
                        this.take_late_editor_draft(&session, late, true, cx);
                    }
                    // Another window or device changed the draft: an untouched composer takes it.
                    crate::session::SessionEvent::DraftChanged(late) => {
                        this.take_late_editor_draft(&session, late, false, cx);
                    }
                    crate::session::SessionEvent::DraftDropped(d) => {
                        let (key, composer) = draft_composer(this, cx);
                        if key == d.key {
                            composer.update(cx, |c, cx| c.draft_dropped(d.sent.as_ref(), cx));
                        }
                    }
                    _ => {}
                }
            },
        );
        // The idle lock covers this window too.
        if let Some(h) = cx.try_global::<crate::idle_lock::IdleLockHandle>() {
            cx.observe(&h.0.clone(), |_: &mut PopoutView, _, cx| cx.notify())
                .detach();
        }
        let kind = match &target {
            PopOutTarget::Conversation { id, .. } => {
                let conversation = id.clone();
                session.update(cx, |s, cx| match by {
                    OpenedBy::User => s.open_unfocused(conversation.clone(), cx),
                    OpenedBy::Restore => s.reopen_unfocused(conversation.clone(), cx),
                });
                // Closed: the conversation's messages go with the recent ones.
                let (weak, closed) = (session.downgrade(), conversation.clone());
                cx.on_release(move |_, cx| {
                    let _ = weak.update(cx, |s, cx| s.close_unfocused(closed, cx));
                })
                .detach();
                let pane = crate::root_view::chat_pane::ChatPane::new(
                    session.clone(),
                    conversation,
                    window,
                    cx,
                    None,
                    |this, root, _, cx| {
                        open(
                            PopOutTarget::thread(
                                this.workspace.clone(),
                                root.conversation.clone(),
                                root.ts.clone(),
                            ),
                            cx,
                        );
                    },
                    |this, id, _, cx| {
                        open(
                            PopOutTarget::conversation(this.workspace.clone(), id.conversation),
                            cx,
                        );
                    },
                    // Not offered: a pop-out window is no split host.
                    |_, _, _, _| {},
                    components::ChannelIntroActions::default(),
                );
                pane.timeline.update(cx, |t, cx| t.set_popout(cx));
                PopoutKind::Conversation {
                    conversation: pane.conversation,
                    bookmarks: pane.bookmarks,
                    live_call: pane.live_call,
                    timeline: pane.timeline,
                    composer: pane.composer,
                    _subs: pane.subs,
                }
            }
            PopOutTarget::Thread {
                conversation, root, ..
            } => {
                let root_id = MessageId {
                    conversation: conversation.clone(),
                    ts: root.clone(),
                };
                if let OpenedBy::User = by {
                    let conversation = conversation.clone();
                    session.update(cx, |s, cx| s.keep_conversation(conversation, cx));
                }
                let clock = cx
                    .global::<settings::SettingsStore>()
                    .current()
                    .messages
                    .clock;
                let panel = cx.new(|cx| {
                    let mut p = ThreadPanel::new(session.clone(), root_id.clone(), clock, cx);
                    // The window header replaces the panel's own; the composer
                    // takes the window's wording and padding.
                    p.set_popout_chrome(cx);
                    p
                });
                let thread_composer = panel.read(cx).composer().clone();
                crate::root_view::restore_draft_for(
                    &session,
                    &thread_composer,
                    &crate::root_view::thread_key(&root_id),
                    cx,
                );
                let sub = cx.subscribe_in(
                    &panel,
                    window,
                    move |this, _, ev: &ThreadPanelEvent, window, cx| match ev {
                        ThreadPanelEvent::Close(_) => {
                            this.release_thread(cx);
                            window.remove_window();
                        }
                        ThreadPanelEvent::PopOut(root) => {
                            let target = PopOutTarget::thread(
                                this.workspace.clone(),
                                root.conversation.clone(),
                                root.ts.clone(),
                            );
                            open(target, cx);
                        }
                    },
                );
                PopoutKind::Thread {
                    root: root_id,
                    panel,
                    _sub: sub,
                    released: false,
                }
            }
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        PopoutView {
            target,
            workspace,
            session,
            kind,
            delete_confirm: None,
            forward: None,
            _session_obs: session_obs,
            _late_sub: late_sub,
            last_title: Default::default(),
            thread_more: false,
            focus,
            lock_focus: None,
            header: None,
            notify: None,
            menu_just_closed: Default::default(),
        }
    })
}

/// Loads saved pop-outs and opens those whose workspace is available now.
/// Targets whose workspace is gone from the saved account set are dropped.
/// Returns how many windows were opened in this pass.
pub fn restore(path: &std::path::Path, cx: &mut App) -> usize {
    // `windows.restore` off: windows start fresh, like the main window.
    if cx
        .try_global::<settings::SettingsStore>()
        .is_some_and(|s| !s.current().windows.restore)
    {
        return 0;
    }
    ensure_registry(cx);
    if registry(cx).and_then(|r| r.pending.as_ref()).is_none() {
        cx.global_mut::<PopoutRegistry>().pending = Some(window_state::load(path));
    }
    restore_pending(cx)
}

/// Try opening any pending saved windows whose sessions are now available.
pub fn restore_pending(cx: &mut App) -> usize {
    if !cx.has_global::<PopoutRegistry>() {
        return 0;
    }
    ensure_registry(cx);
    let Some(pending) = registry(cx).and_then(|r| r.pending.clone()) else {
        return 0;
    };
    let known: Option<std::collections::HashSet<WorkspaceKey>> =
        cx.try_global::<WorkspacesHandle>().map(|h| {
            h.0.read(cx)
                .accounts()
                .iter()
                .map(|a| a.key.clone())
                .collect()
        });
    let mut remaining = Vec::new();
    let mut opened = 0;
    for w in pending {
        let ws = w.target.workspace().clone();
        // If we know the account set and this workspace is gone, skip permanently.
        if let Some(known) = &known
            && !known.contains(&ws)
        {
            continue;
        }
        if workspace_session(cx, &ws).is_none() {
            remaining.push(w);
            continue;
        }
        if find(&w.target, cx).is_some() || open_inner(w.target, w.bounds, OpenedBy::Restore, cx) {
            opened += 1;
        }
    }
    cx.global_mut::<PopoutRegistry>().pending = if remaining.is_empty() {
        None
    } else {
        Some(remaining)
    };
    opened
}

/// Restore from default data dir after main window.
pub fn restore_default(cx: &mut App) -> usize {
    restore(&windows_path(cx), cx)
}

/// The open pop-out handle for `target`, if any.
pub fn find(target: &PopOutTarget, cx: &App) -> Option<WindowHandle<PopoutView>> {
    registry(cx).and_then(|r| {
        r.entries
            .iter()
            .find(|e| &e.target == target)
            .map(|e| e.handle)
    })
}

/// The composers of the pop-outs of workspace `ws` that hold the draft `key`
/// (a conversation's, or a thread's).
pub fn composers_for(
    ws: &WorkspaceKey,
    key: &domain::DraftKey,
    cx: &App,
) -> Vec<Entity<Composer<WorkspaceSession>>> {
    let Some(reg) = registry(cx) else {
        return Vec::new();
    };
    reg.entries
        .iter()
        .filter_map(|e| {
            let hit = match (&e.target, &key.thread) {
                (PopOutTarget::Conversation { ws: w, id }, None) => {
                    w == ws && *id == key.conversation
                }
                (
                    PopOutTarget::Thread {
                        ws: w,
                        conversation,
                        root,
                    },
                    Some(t),
                ) => w == ws && *conversation == key.conversation && root == t,
                _ => false,
            };
            if !hit {
                return None;
            }
            let view = e.handle.read(cx).ok()?;
            match &view.kind {
                PopoutKind::Conversation { composer, .. } => Some(composer.clone()),
                PopoutKind::Thread { panel, .. } => Some(panel.read(cx).composer().clone()),
            }
        })
        .collect()
}

pub fn open_conversation(ws: WorkspaceKey, id: ConversationId, cx: &mut App) {
    open(PopOutTarget::conversation(ws, id), cx)
}

pub fn open_thread(
    ws: WorkspaceKey,
    conversation: ConversationId,
    root: domain::MessageTs,
    cx: &mut App,
) {
    open(PopOutTarget::thread(ws, conversation, root), cx)
}

impl PopOutTarget {
    /// Whether this is the conversation or a thread of `c` in `ws`.
    fn is_in(&self, ws: &WorkspaceKey, c: &ConversationId) -> bool {
        let id = match self {
            PopOutTarget::Conversation { id, .. } => id,
            PopOutTarget::Thread { conversation, .. } => conversation,
        };
        self.workspace() == ws && id == c
    }
}

/// Whether a pop-out of `c` or of one of its threads holds something of the
/// user's: in its composer (`Composer::holds_user_content`), its forward dialog
/// or its bookmark form. Staged files and drafts are the session's to know.
pub(crate) fn holds_unsent_content(ws: &WorkspaceKey, c: &ConversationId, cx: &mut App) -> bool {
    let handles: Vec<_> = registry(cx)
        .map(|r| {
            r.entries
                .iter()
                .filter(|e| e.target.is_in(ws, c))
                .map(|e| e.handle)
                .collect()
        })
        .unwrap_or_default();
    handles.into_iter().any(|h| {
        h.update(cx, |view, _, cx| {
            let composer = match &view.kind {
                PopoutKind::Conversation { composer, .. } => composer.clone(),
                PopoutKind::Thread { panel, .. } => panel.read(cx).composer().clone(),
            };
            view.forward.is_some()
                || view.bookmarks().is_some_and(|b| b.read(cx).form_open())
                || composer.read(cx).holds_user_content(cx)
        })
        .unwrap_or(false)
    })
}

/// Closes the pop-outs of channels `ws` no longer has, open, still opening or
/// waiting to be restored. No window is brought forward.
pub(crate) fn close_gone(ws: &WorkspaceKey, gone: &[ConversationId], cx: &mut App) {
    if !cx.has_global::<PopoutRegistry>() {
        return;
    }
    let is_gone = |t: &PopOutTarget| gone.iter().any(|c| t.is_in(ws, c));
    let reg = cx.global_mut::<PopoutRegistry>();
    reg.opening.retain(|(t, _)| !is_gone(t));
    if let Some(pending) = &mut reg.pending {
        pending.retain(|w| !is_gone(&w.target));
    }
    let closing: Vec<_> = reg
        .entries
        .iter()
        .filter(|e| is_gone(&e.target))
        .map(|e| e.handle)
        .collect();
    // Each window's release takes it off the registry and `windows.json`.
    for handle in closing {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// Closes all pop-outs for `ws`, removing them from the registry and persisted
/// state. Safe to call from `App` context.
pub fn close_workspace(ws: &WorkspaceKey, cx: &mut App) {
    let Some(reg) = cx.try_global::<PopoutRegistry>().cloned() else {
        return;
    };
    let mut keep = Vec::new();
    let mut closing = Vec::new();
    for e in reg.entries {
        if e.target.workspace() == ws {
            closing.push(e);
        } else {
            keep.push(e);
        }
    }
    let reg = cx.global_mut::<PopoutRegistry>();
    reg.entries = keep;
    reg.opening.retain(|(t, _)| t.workspace() != ws);
    if let Some(wh) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
        wh.update(cx, |w, _| w.clear_popout_count(ws));
    }
    for e in closing {
        let _ = e.handle.update(cx, |_, window, _| window.remove_window());
    }
    persist_now(cx);
}

/// Closes every pop-out. When `persist` is false, no `windows.json` write
/// happens afterwards (used by delete-all before removing the data dir).
pub fn close_all(cx: &mut App, persist: bool) {
    if !cx.has_global::<PopoutRegistry>() {
        return;
    }
    let entries = std::mem::take(&mut cx.global_mut::<PopoutRegistry>().entries);
    let reg = cx.global_mut::<PopoutRegistry>();
    reg.opening.clear();
    reg.pending = None;
    if !persist {
        reg.suppress_persist = true;
        reg.quitting = false;
    }
    if let Some(wh) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
        wh.update(cx, |w, _| w.clear_all_popout_counts());
    }
    for e in entries {
        let _ = e.handle.update(cx, |_, window, _| window.remove_window());
    }
    if persist {
        persist_now(cx);
    }
}
