//! The call window: a native call's video in a window of its own, the call's
//! title ("#general call") centred in the top strip that drags it and the
//! call's control row under the video (board CallWindows). The stage fills the
//! window; when nobody shows a camera a muted line says so. Opened and raised from the call bar's Show
//! window or `call::ToggleVideoWindow`; it closes with the call. The top
//! strip also holds Keep on top (the window floats above other apps) and Mini
//! window (swaps it for the mini call window). The manager
//! owns it (one per app) and the inline stage under the bar gives it the frame
//! slots while it is open.
//!
//! Sharing a screen also happens here (board ScreenShare): Share screen opens
//! this window with the share picker over it, and while this person shares
//! a pill at the top of the stage says what and offers Stop.
//!
//! Board LiveCall adds: how many people are in the call at the right of the top
//! strip, a mute badge on the tile of anyone the call reports muted, Chat in
//! the control row and the bound call shortcuts at the row's right. Chat shows
//! or hides a panel at the right of the stage with the call's thread (read and
//! reply without leaving the call; its Close hides it, its pop-out opens the
//! thread in a window of its own); in a window narrower than
//! `LAYOUT_CALL_WINDOW_WIDTH` the panel takes the stage's whole width. A call
//! with no known thread has no panel: Chat opens the live_call's conversation
//! in the main window. Only what the call reports is shown: it reports no
//! recording.
//!
//! A call whose service has raised hands and reactions adds Raise hand (a
//! toggle, pressed while this person's hand is up) and React (a popover of six
//! reactions) to the control row; without them neither button is drawn. A raised
//! hand is a badge on that person's tile and a reaction an emoji on it for a few
//! seconds (see `call_video`).

use calls::CallKey;
use components::{
    CallBar, CallBarEvent, CallShortcut, CallShortcutKind, SharePickerModel, ThreadPanel,
    ThreadPanelEvent,
};
use domain::MessageId;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, IntoElement, Render, SharedString,
    Subscription, Window, div, prelude::*,
};
use settings::WorkspaceKey;
use themes::{ActiveTheme, metrics};

use crate::call_manager::{CallManager, CallManagerHandle};
use crate::call_video::CallVideoView;
use crate::notifications::Notifications;
use crate::session::WorkspaceSession;
use crate::window_state::PopOutTarget;

/// The thread of the running call's message, where the session knows one.
#[derive(Clone)]
struct CallThread {
    session: Entity<WorkspaceSession>,
    workspace: WorkspaceKey,
    root: MessageId,
}

/// The open chat panel and what releases it.
struct ChatPanel {
    panel: Entity<ThreadPanel<WorkspaceSession>>,
    thread: CallThread,
    _sub: Subscription,
}

/// The call's thread: the root its live call carries in the session's state.
/// Read untracked by the caller's observer, so a session change repaints
/// nothing here.
fn call_thread(key: &CallKey, cx: &App) -> Option<CallThread> {
    let session = cx
        .try_global::<Notifications>()
        .and_then(|n| n.session(&key.workspace))?;
    let ts = session
        .read(cx)
        .state()
        .live_calls
        .get(&key.conversation)?
        .thread
        .clone()?;
    Some(CallThread {
        session,
        workspace: key.workspace.clone(),
        root: MessageId {
            conversation: key.conversation.clone(),
            ts,
        },
    })
}

pub struct CallWindow {
    video: Entity<CallVideoView>,
    bar: Entity<CallBar>,
    /// The stage has no tile: the window says so instead.
    empty: bool,
    /// The call's title for the top strip; it changes only with the call.
    title: SharedString,
    /// The header's Keep on top is on.
    keep_on_top: bool,
    /// The share picker, while it is open.
    picker: Option<SharePickerModel>,
    /// Takes the picker's keys (Escape); focused when the picker opens.
    picker_focus: FocusHandle,
    picker_focused: bool,
    /// How many people the call reports, for the top strip.
    people: u32,
    /// What this person shares, for the pill.
    sharing: Option<SharedString>,
    /// The share is a region of a display: the pill offers Change region.
    sharing_region: bool,
    /// The running call's thread, when the session knows one (Chat toggles the
    /// panel; without it Chat opens the conversation in the main window).
    thread: Option<CallThread>,
    /// The chat panel, while it is open.
    chat: Option<ChatPanel>,
    /// How many times the window has rendered (a test hook: a frame or a
    /// speaking update repaints the stage or the bar, not this shell).
    renders: usize,
    _bar: Subscription,
    _manager: Option<Subscription>,
}

impl CallWindow {
    /// Builds the window's view for the running call.
    pub fn new(cx: &mut App) -> Entity<Self> {
        let video = cx.new(CallVideoView::new_fill);
        let bar = cx.new(|cx| CallBar::new(empty_model(), cx));
        cx.new(|cx| {
            let bar_sub = cx.subscribe(&bar, |this: &mut Self, _, e: &CallBarEvent, cx| {
                if matches!(e, CallBarEvent::OpenChat) && this.toggle_chat(cx) {
                    return;
                }
                CallManager::bar_event(e.clone(), cx);
            });
            // The window going away releases the thread the panel holds open.
            cx.on_release(|this: &mut Self, cx: &mut App| {
                if let Some(c) = this.chat.take() {
                    release_thread(&c.thread, cx);
                }
            })
            .detach();
            let manager = cx
                .try_global::<CallManagerHandle>()
                .map(|h| h.0.clone())
                .map(|m| cx.observe(&m, |this: &mut Self, _, cx| this.sync(cx)));
            Self {
                video,
                bar,
                empty: true,
                title: SharedString::default(),
                keep_on_top: false,
                picker: None,
                picker_focus: cx.focus_handle(),
                picker_focused: false,
                people: 0,
                sharing: None,
                sharing_region: false,
                thread: None,
                chat: None,
                renders: 0,
                _bar: bar_sub,
                _manager: manager,
            }
        })
    }

    /// The stage that fills the window (tests).
    pub fn video(&self) -> &Entity<CallVideoView> {
        &self.video
    }

    /// How many times the window has rendered (tests).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// The chat panel, while it is open (tests).
    pub fn chat_panel(&self) -> Option<Entity<ThreadPanel<WorkspaceSession>>> {
        self.chat.as_ref().map(|c| c.panel.clone())
    }

    /// Chat: toggles the panel when the call has a known thread; `false` when
    /// it has none (the caller falls back to the main window).
    fn toggle_chat(&mut self, cx: &mut Context<Self>) -> bool {
        // The session may have learnt the thread since the last sync.
        if self.thread.is_none() {
            let key = cx
                .try_global::<CallManagerHandle>()
                .map(|h| h.0.clone())
                .and_then(|h| h.read(cx).call_key(cx));
            self.thread = key.and_then(|k| call_thread(&k, cx));
        }
        let Some(thread) = self.thread.clone() else {
            return false;
        };
        if self.chat.is_some() {
            self.close_chat(cx);
        } else {
            self.open_chat(thread, cx);
        }
        true
    }

    fn open_chat(&mut self, thread: CallThread, cx: &mut Context<Self>) {
        let clock = cx
            .global::<settings::SettingsStore>()
            .current()
            .messages
            .clock;
        let (session, root) = (thread.session.clone(), thread.root.clone());
        let panel = cx.new(|cx| ThreadPanel::new(session.clone(), root.clone(), clock, cx));
        let composer = panel.read(cx).composer().clone();
        crate::root_view::restore_draft_for(
            &thread.session,
            &composer,
            &crate::root_view::thread_key(&thread.root),
            cx,
        );
        let sub = cx.subscribe(
            &panel,
            |this: &mut Self, _, ev: &ThreadPanelEvent, cx| match ev {
                ThreadPanelEvent::Close(_) => this.close_chat(cx),
                ThreadPanelEvent::PopOut(root) => {
                    if let Some(t) = &this.thread {
                        crate::popout::open(
                            PopOutTarget::thread(
                                t.workspace.clone(),
                                root.conversation.clone(),
                                root.ts.clone(),
                            ),
                            cx,
                        );
                    }
                    // One composer per thread: the pop-out takes it over.
                    this.close_chat(cx);
                }
            },
        );
        self.chat = Some(ChatPanel {
            panel,
            thread,
            _sub: sub,
        });
        self.push_chat(cx);
        cx.notify();
    }

    /// Hides the panel and lets the session drop the thread it held open.
    fn close_chat(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.chat.take() {
            release_thread(&c.thread, cx);
            self.push_chat(cx);
            cx.notify();
        }
    }

    /// The bar's Chat control follows what is known and open.
    fn push_chat(&self, cx: &mut Context<Self>) {
        let state = self.thread.as_ref().map(|_| self.chat.is_some());
        self.bar.update(cx, |b, cx| b.set_chat(state, cx));
    }

    /// The call changed: the bar takes the new model, and the window repaints
    /// only when its own content changed (the stage is an entity of its own and
    /// repaints itself as frames arrive).
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            if !self.empty {
                self.empty = true;
                cx.notify();
            }
            return;
        };
        let m = handle.read(cx);
        let key = m.call_key(cx);
        let thread = key.and_then(|k| call_thread(&k, cx));
        let empty = m.video_stage_empty();
        let mut changed = empty != self.empty || m.keep_on_top() != self.keep_on_top;
        self.empty = empty;
        self.keep_on_top = m.keep_on_top();
        let picker = m.share_picker().cloned();
        if picker != self.picker {
            if picker.is_none() {
                self.picker_focused = false;
            }
            self.picker = picker;
            changed = true;
        }
        let sharing = m.sharing();
        if sharing != self.sharing {
            self.sharing = sharing;
            changed = true;
        }
        let gestures = m.gestures_supported().then(|| m.hand_up());
        let region = m.region_sharing().is_some();
        if region != self.sharing_region {
            self.sharing_region = region;
            changed = true;
        }
        if let Some(model) = m.call_window_model(cx) {
            let title = SharedString::from(components::call_title(&model, cx));
            if title != self.title {
                self.title = title;
                changed = true;
            }
            if model.participants != self.people {
                self.people = model.participants;
                changed = true;
            }
            let shortcuts = call_shortcuts(cx);
            self.bar.update(cx, |b, cx| {
                b.set_model(model, cx);
                b.set_shortcuts(shortcuts, cx);
            });
        }
        // The call's thread: a panel open on another thread (or on none) goes.
        let root = thread.as_ref().map(|t| &t.root);
        if let Some(c) = self.chat.take_if(|c| root != Some(&c.thread.root)) {
            release_thread(&c.thread, cx);
            changed = true;
        }
        if thread.as_ref().map(|t| &t.root) != self.thread.as_ref().map(|t| &t.root) {
            self.thread = thread;
        }
        self.bar.update(cx, |b, cx| b.set_gestures(gestures, cx));
        self.push_chat(cx);
        if changed {
            cx.notify();
        }
    }
}

/// Lets the session drop the thread the panel held open.
fn release_thread(t: &CallThread, cx: &mut App) {
    let root = t.root.clone();
    t.session.update(cx, |s, cx| s.close_thread(root, cx));
}

/// The call shortcuts the keymap binds now, for the control row's hint: the
/// last binding of each wins, as menus show it. Unbound actions are left out.
pub fn call_shortcuts(cx: &App) -> Vec<CallShortcut> {
    use gpui::Action;
    let os = cx.platform_info().os;
    let mac = cfg!(target_os = "macos");
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let actions: [(&dyn Action, CallShortcutKind); 2] = [
        (&crate::actions::ToggleMute, CallShortcutKind::Mute),
        (&crate::actions::Leave, CallShortcutKind::Leave),
    ];
    actions
        .into_iter()
        .filter_map(|(action, kind)| {
            let b = keymap.bindings_for_action(action).next_back()?;
            let binding: Vec<String> = b.keystrokes().iter().map(|k| k.unparse(os)).collect();
            let caps = crate::shortcuts::key_caps(&binding.join(" "), mac);
            Some(CallShortcut {
                keys: caps.join(if mac { "" } else { "+" }).into(),
                kind,
            })
        })
        .collect()
}

/// The bar's model before the first sync (the window only opens with a call).
fn empty_model() -> components::CallBarModel {
    use components::{CallBarPhase, MediaState};
    components::CallBarModel {
        title: "".into(),
        phase: CallBarPhase::Loading,
        mic: MediaState::Inactive,
        camera: MediaState::Unsupported,
        participants: 0,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: false,
        people: Vec::new(),
        devices: None,
        video: None,
        started: None,
        channel: false,
        in_window: true,
    }
}

impl Render for CallWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let colors = *cx.theme().colors();
        let l = i18n::gpui::localizer(cx);
        let empty = self.empty;
        let area = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(empty, |d| {
                d.items_center().justify_center().child(
                    div()
                        .debug_selector(|| "call-window-empty".to_string())
                        .text_size(metrics::FONT_SIZE_MD)
                        .text_color(colors.text_muted)
                        .child(t!(l, "call-window-empty").into_owned()),
                )
            })
            .children((!empty).then(|| self.video.clone()));
        // The chat panel sits at the right of the stage; in a narrow window it
        // takes the stage's whole width instead.
        let wide = components::call_window_wide(window);
        let chat = self.chat.as_ref().map(|c| {
            div()
                .debug_selector(|| "call-window-chat".to_string())
                .flex_none()
                .min_w_0()
                .h_full()
                .when(wide, |d| d.w(metrics::LAYOUT_DETAIL_PANEL))
                .when(!wide, |d| d.flex_1())
                .bg(colors.panel_background)
                .border_l_1()
                .border_color(colors.border)
                .child(c.panel.clone())
        });
        let stage_shown = wide || chat.is_none();
        let stage = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .when(stage_shown, |d| d.child(area.min_w_0()))
            .children(chat);
        // On macOS the top strip is the window's titlebar: it shows the call's
        // title and drags the window. Elsewhere the native titlebar stays.
        let strip = cfg!(target_os = "macos").then(|| {
            let tools = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_4)
                .when(components::call_window_wide(window), |d| {
                    d.children(components::call_window_people(self.people, cx))
                })
                .child(components::call_window_tools(
                    self.keep_on_top,
                    |_, cx| CallManager::toggle_keep_on_top(cx),
                    |_, cx| CallManager::show_mini_window(cx),
                    cx,
                ));
            crate::titlebar::draggable(components::call_title_strip(
                self.title.clone(),
                Some(tools.into_any_element()),
                cx,
            ))
        });
        // While sharing: the pill over the top of the stage.
        let pill = self.sharing.as_ref().map(|name| {
            div()
                .absolute()
                .top(themes::metrics::SPACE_5)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .px(themes::metrics::SPACE_5)
                .child(if self.sharing_region {
                    components::share_pill_region(
                        name,
                        |_, cx| CallManager::change_region(cx),
                        |_, cx| CallManager::toggle_screen(cx),
                        cx,
                    )
                } else {
                    components::share_pill(name, |_, cx| CallManager::toggle_screen(cx), cx)
                })
        });
        let picker = self.picker.as_ref().map(|p| {
            if !self.picker_focused {
                self.picker_focused = true;
                self.picker_focus.focus(window, cx);
            }
            components::share_picker(
                p,
                &self.picker_focus,
                |e, _, cx| CallManager::share_picker_event(e, cx),
                cx,
            )
        });
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .child(stage)
            .child(self.bar.clone())
            .children(pill)
            .children(picker);
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .children(strip)
            .child(crate::titlebar::body(body))
    }
}
