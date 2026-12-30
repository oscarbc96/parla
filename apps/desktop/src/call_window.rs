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
    CallBar, CallBarEvent, CallShortcut, CallShortcutKind, Composer, InviteDialog, InviteEvent,
    SharePickerModel, ThreadPanel, ThreadPanelEvent,
};
use domain::{ComposedText, ConversationId, DraftKey, MessageId};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, Render,
    SharedString, Subscription, Window, div, prelude::*,
};
use settings::WorkspaceKey;
use themes::{ActiveTheme, metrics};

use crate::call_manager::{CallManager, CallManagerHandle};
use crate::call_video::CallVideoView;
use crate::notifications::Notifications;
use crate::root_view::thread_key;
use crate::session::{SessionEvent, WorkspaceSession};
use crate::window_state::PopOutTarget;
use crate::workspaces::WorkspacesHandle;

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
    /// Hears of the thread's draft changing elsewhere.
    _drafts: Subscription,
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

/// The Add people picker, while it is open, and what releases it.
struct InvitePicker {
    dialog: Entity<InviteDialog>,
    session: Entity<WorkspaceSession>,
    conversation: ConversationId,
    /// The workspace of the call the picker was opened for: a different call closes it.
    workspace: WorkspaceKey,
    /// Tracks the overlay: focus that leaves it (Tab past the last control) is pulled back.
    trap: FocusHandle,
    /// Move the focus into the picker on the next paint.
    focus: bool,
    _sub: Subscription,
}

/// Whether the call offers Add people and who it has rung without an answer
/// or who declined, read from the session's live call. Untracked, like
/// [`call_thread`].
fn call_invites(key: &CallKey, cx: &App) -> Option<(bool, Vec<components::CallPending>)> {
    let session = cx
        .try_global::<Notifications>()
        .and_then(|n| n.session(&key.workspace))?;
    let session = session.read(cx);
    let st = session.state();
    let call = st.live_calls.get(&key.conversation)?;
    let l = i18n::gpui::localizer(cx);
    let rung = cx
        .try_global::<CallManagerHandle>()
        .map(|h| h.0.read(cx).rung_for(key).to_vec())
        .unwrap_or_default();
    let pending = components::pending_people(call, &rung, |u| {
        components::user_name(st.members.get(u), &l)
    });
    Some((
        crate::call_invite::can_invite(st, &key.conversation),
        pending,
    ))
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
    /// The Add people picker, while it is open.
    invite: Option<InvitePicker>,
    /// The picker closed: give the focus back to the Add people button on the next paint.
    restore_focus: bool,
    /// How many times the window has rendered (a test hook: a frame or a
    /// speaking update repaints the stage or the bar, not this shell).
    renders: usize,
    /// This window, and the workspace whose images it loads: the call's.
    id: gpui::WindowId,
    bound: Option<WorkspaceKey>,
    _bar: Subscription,
    _manager: Option<Subscription>,
}

impl CallWindow {
    /// Builds the view of window `id` for the running call of `workspace`.
    pub fn new(id: gpui::WindowId, workspace: &WorkspaceKey, cx: &mut App) -> Entity<Self> {
        // Bound before the first draw: its images load through the call's
        // workspace, not the active one.
        bind_media(id, workspace, cx);
        let bound = Some(workspace.clone());
        let video = cx.new(CallVideoView::new_fill);
        let bar = cx.new(|cx| CallBar::new(empty_model(), cx));
        cx.new(|cx| {
            let bar_sub = cx.subscribe(&bar, |this: &mut Self, _, e: &CallBarEvent, cx| {
                if matches!(e, CallBarEvent::OpenChat) && this.toggle_chat(cx) {
                    return;
                }
                if matches!(e, CallBarEvent::AddPeople) {
                    this.add_people(cx);
                    return;
                }
                CallManager::bar_event(e.clone(), cx);
            });
            // The window going away releases the thread the panel holds open.
            cx.on_release(|this: &mut Self, cx: &mut App| {
                if let Some(c) = this.chat.take() {
                    release_chat(&c, cx);
                }
                crate::media::unbind_window(cx, this.id);
            })
            .detach();
            // Quit saves the text in the chat and waits for the store to have it.
            cx.on_app_quit(|this: &mut Self, cx| {
                let saved = this.chat.as_ref().map(|c| {
                    save_chat(c, cx);
                    c.thread.session.update(cx, |s, cx| s.writes_done(cx))
                });
                async move {
                    if let Some(saved) = saved {
                        saved.await;
                    }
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
                invite: None,
                restore_focus: false,
                renders: 0,
                id,
                bound,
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

    /// The draft the chat's composer holds, when the call is one of `session`.
    pub(crate) fn chat_text(
        &self,
        session: &Entity<WorkspaceSession>,
        cx: &App,
    ) -> Option<(DraftKey, ComposedText)> {
        let c = self
            .chat
            .as_ref()
            .filter(|c| c.thread.session == *session)?;
        let composer = c.panel.read(cx).composer().read(cx);
        Some((thread_key(&c.thread.root), composer.draft_text(cx)))
    }

    /// The Add people picker, while it is open (tests).
    pub fn invite_dialog(&self) -> Option<Entity<InviteDialog>> {
        self.invite.as_ref().map(|i| i.dialog.clone())
    }

    /// Add people: opens the picker with the workspace people who are not in
    /// the call and not still ringing. Nothing where the call cannot ring.
    pub fn add_people(&mut self, cx: &mut Context<Self>) {
        if self.invite.is_some() {
            return;
        }
        let Some(key) = cx
            .try_global::<CallManagerHandle>()
            .map(|h| h.0.clone())
            .and_then(|h| h.read(cx).call_key(cx))
        else {
            return;
        };
        let Some(session) = cx
            .try_global::<Notifications>()
            .and_then(|n| n.session(&key.workspace))
        else {
            return;
        };
        let rows = {
            let s = session.read(cx);
            let st = s.state();
            let Some(call) = st.live_calls.get(&key.conversation) else {
                return;
            };
            if !crate::call_invite::can_invite(st, &key.conversation) {
                return;
            }
            crate::call_invite::call_invite_rows(st, call)
        };
        let l = i18n::gpui::localizer(cx);
        let title = t!(l, "call-invite-title").into_owned();
        let dialog = cx.new(|cx| InviteDialog::new(title, rows, cx));
        let sub = cx.subscribe(&dialog, |this: &mut Self, _, ev: &InviteEvent, cx| {
            if let (InviteEvent::Invite(users), Some(i)) = (ev, this.invite.as_ref()) {
                let (c, users) = (i.conversation.clone(), users.clone());
                i.session
                    .update(cx, |s, cx| s.invite_to_live_call(c, users, cx));
            }
            this.close_invite(cx);
        });
        self.invite = Some(InvitePicker {
            dialog,
            session,
            conversation: key.conversation,
            workspace: key.workspace,
            trap: cx.focus_handle(),
            focus: true,
            _sub: sub,
        });
        cx.notify();
    }

    /// The person closed the picker: the focus returns to Add people.
    fn close_invite(&mut self, cx: &mut Context<Self>) {
        if self.invite.take().is_some() {
            self.restore_focus = true;
            cx.notify();
        }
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
            &thread_key(&thread.root),
            cx,
        );
        let sub = cx.subscribe(
            &panel,
            |this: &mut Self, _, ev: &ThreadPanelEvent, cx| match ev {
                ThreadPanelEvent::Close(_) => this.close_chat(cx),
                ThreadPanelEvent::PopOut(root) => {
                    // Saved first: the pop-out opens with the text.
                    if let Some(c) = &this.chat {
                        save_chat(c, cx);
                    }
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
        let key = thread_key(&thread.root);
        let drafts = cx.subscribe(
            &thread.session,
            move |_, session, ev: &SessionEvent, cx| match ev {
                SessionEvent::DraftChanged(d) if d.key == key => composer.update(cx, |c, cx| {
                    c.take_remote_edit(&d.baseline, &d.text, cx);
                }),
                SessionEvent::DraftDropped(d) if d.key == key => {
                    composer.update(cx, |c, cx| c.draft_dropped(d.sent.as_ref(), cx))
                }
                SessionEvent::LateEditorDraft(d) if d.key == key => {
                    session.update(cx, |s, _| s.claim_late_draft(key.clone()));
                    composer.update(cx, |c, cx| {
                        c.take_late_edit(&d.baseline, &d.text, cx);
                    })
                }
                SessionEvent::DraftDeleted(k) if *k == key => {
                    composer.update(cx, |c, cx| c.discard_draft(cx))
                }
                _ => {}
            },
        );
        self.chat = Some(ChatPanel {
            panel,
            thread,
            _sub: sub,
            _drafts: drafts,
        });
        self.push_chat(cx);
        cx.notify();
    }

    /// Hides the panel, keeps its text as the thread's draft and lets the
    /// session drop the thread it held open.
    fn close_chat(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.chat.take() {
            release_chat(&c, cx);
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
        // Another call may be another workspace's.
        let call = handle.read(cx).call_key(cx).map(|k| k.workspace);
        if let Some(ws) = call.filter(|ws| self.bound.as_ref() != Some(ws)) {
            // Unbinding first drops the cache no window shows any more.
            crate::media::unbind_window(cx, self.id);
            bind_media(self.id, &ws, cx);
            self.bound = Some(ws);
        }
        let m = handle.read(cx);
        let key = m.call_key(cx);
        let invites = key.as_ref().and_then(|k| call_invites(k, cx));
        // A picker belongs to the call it was opened for (workspace and conversation).
        let picker_stale = self.invite.as_ref().is_some_and(|i| {
            key.as_ref()
                .is_none_or(|k| k.conversation != i.conversation || k.workspace != i.workspace)
        });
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
        // Add people and who is ringing or declined. A picker open for a call
        // that can no longer ring, is gone or is another call closes.
        let (can_invite, pending) = invites.unwrap_or_default();
        let room = components::call_pending_room(!pending.is_empty());
        self.bar.update(cx, |b, cx| {
            b.set_invite(can_invite, cx);
            b.set_pending(pending, cx);
        });
        self.video.update(cx, |v, cx| v.set_bottom_room(room, cx));
        if (!can_invite || picker_stale) && self.invite.is_some() {
            self.invite = None;
            changed = true;
        }
        // The call's thread: a panel open on another thread (or on none) goes.
        let root = thread.as_ref().map(|t| &t.root);
        if let Some(c) = self.chat.take_if(|c| root != Some(&c.thread.root)) {
            release_chat(&c, cx);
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

impl CallWindow {
    /// The composer of the chat panel, when it holds the draft `key`.
    pub(crate) fn composer_of(
        &self,
        session: &Entity<WorkspaceSession>,
        key: &DraftKey,
        cx: &App,
    ) -> Option<Entity<Composer<WorkspaceSession>>> {
        let c = self.chat.as_ref()?;
        (c.thread.session == *session && thread_key(&c.thread.root) == *key)
            .then(|| c.panel.read(cx).composer().clone())
    }
}

/// The images of window `id` load through `ws`'s cache.
fn bind_media(id: gpui::WindowId, ws: &WorkspaceKey, cx: &mut App) {
    if let Some(wh) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
        wh.update(cx, |w, cx| w.bind_media_window(ws, id, cx));
    }
}

/// Saves what the user changed in the chat as the thread's draft; the panel stays.
fn save_chat(c: &ChatPanel, cx: &mut App) {
    let unsaved = c.panel.read(cx).composer().read(cx).unsaved_draft(cx);
    let key = thread_key(&c.thread.root);
    c.thread
        .session
        .update(cx, |s, cx| s.save_unsaved(key, unsaved, cx));
}

/// The panel is going away: its text is kept as the thread's draft and the
/// session drops the thread the panel held open.
fn release_chat(c: &ChatPanel, cx: &mut App) {
    let (session, root) = (&c.thread.session, c.thread.root.clone());
    let composer = c.panel.read(cx).composer().clone();
    crate::root_view::leave_composer(session, &composer, thread_key(&root), cx);
    session.update(cx, |s, cx| s.close_thread(root, cx));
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
        mic_lost: None,
        speaker_lost: None,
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
                        .text_size(metrics::font_size_md())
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
                .when(wide, |d| d.w(metrics::layout_detail_panel()))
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
        if std::mem::take(&mut self.restore_focus) && self.invite.is_none() {
            let add_people = self.bar.read(cx).add_people_focus().clone();
            window.focus(&add_people, cx);
        }
        let invite = self.invite.as_mut().map(|i| {
            // Modal: the focus starts in the search field and never rests behind the
            // overlay (Tab past the last control comes back to it).
            let focus = i.dialog.read(cx).focus_handle(cx);
            if std::mem::take(&mut i.focus) || !i.trap.contains_focused(window, cx) {
                window.focus(&focus, cx);
            }
            div()
                .id("call-window-invite")
                .debug_selector(|| "call-window-invite".to_string())
                .track_focus(&i.trap)
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                // Tight at the top: the smallest call window still shows the whole
                // dialog (its list scrolls, its buttons stay).
                .p(metrics::SPACE_6)
                .bg(themes::parla_tokens(cx.theme()).bg_overlay)
                .occlude()
                .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                    // Escape closes the picker wherever the focus is inside the overlay.
                    if ev.keystroke.key == "escape" {
                        this.close_invite(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .w_full()
                        .max_w(metrics::LAYOUT_DIALOG_SM)
                        .max_h_full()
                        .flex()
                        .flex_col()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_invite(cx)))
                        .child(i.dialog.clone()),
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
            .children(picker)
            .children(invite);
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .font_family(components::live_settings::ui_font(cx).0)
            .children(strip)
            .child(crate::titlebar::body(body))
    }
}
