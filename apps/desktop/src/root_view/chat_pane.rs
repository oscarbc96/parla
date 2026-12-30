//! A conversation's timeline and composer, built the same in the main window
//! and in a pop-out: the bookmarks and live_call bars when the provider has them,
//! and the subscriptions both windows need.

use components::{
    BookmarksBar, ChannelIntroActions, Composer, ComposerEvent, ComposerSource, OpenUrl, Timeline,
    TimelineEvent,
};
use domain::{ConversationId, MessageId};
use gpui::{App, AppContext as _, Context, Entity, Focusable as _, Subscription, Window};
use settings::SettingsStore;

use crate::delete_confirm::DeleteConfirmHost;
use crate::session::WorkspaceSession;

pub(crate) struct ChatPane {
    pub conversation: ConversationId,
    pub bookmarks: Option<Entity<BookmarksBar<WorkspaceSession>>>,
    pub live_call: Option<Entity<components::LiveCallBar<WorkspaceSession>>>,
    pub timeline: Entity<Timeline<WorkspaceSession>>,
    pub composer: Entity<Composer<WorkspaceSession>>,
    pub subs: Vec<Subscription>,
}

/// Builds the pane for `conversation`. `open_url` decides where links in the
/// timeline go (`None` leaves the timeline's own handling); `open_thread`
/// opens a thread the way the window shows it (a panel or a pop-out), and
/// `open_window` opens a message's conversation in a window of its own and
/// `open_split` its thread in a split pane.
impl ChatPane {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new<H: DeleteConfirmHost + crate::forward::ForwardHost>(
        session: Entity<WorkspaceSession>,
        conversation: ConversationId,
        window: &mut Window,
        cx: &mut Context<H>,
        open_url: Option<OpenUrl>,
        open_thread: impl Fn(&mut H, MessageId, &mut Window, &mut Context<H>) + 'static,
        open_window: impl Fn(&mut H, MessageId, &mut Window, &mut Context<H>) + 'static,
        open_split: impl Fn(&mut H, MessageId, &mut Window, &mut Context<H>) + 'static,
        channel_intro: ChannelIntroActions,
    ) -> ChatPane {
        let clock = cx.global::<SettingsStore>().current().messages.clock;
        let timeline = cx.new(|cx| Timeline::new(session.clone(), conversation.clone(), clock, cx));
        timeline.update(cx, |t, cx| t.set_channel_intro_actions(channel_intro, cx));
        if let Some(open_url) = open_url {
            timeline.update(cx, |t, _| t.set_open_url(open_url));
        }
        let inline = cx
            .global::<SettingsStore>()
            .current()
            .messages
            .inline_images;
        timeline.update(cx, |t, cx| t.set_inline_images(inline, cx));
        let composer = cx.new(|cx| Composer::new(session.clone(), conversation.clone(), cx));
        crate::root_view::restore_draft(&session, &composer, &conversation, cx);
        let bookmarks = session
            .read(cx)
            .state()
            .caps
            .bookmarks
            .then(|| cx.new(|cx| BookmarksBar::new(session.clone(), conversation.clone(), cx)));
        let live_call = session.read(cx).state().caps.live_calls.then(|| {
            cx.new(|cx| components::LiveCallBar::new(session.clone(), conversation.clone(), cx))
        });
        let mut subs = Vec::new();
        let c = composer.clone();
        let t = timeline.clone();
        let forward_session = session.clone();
        subs.push(cx.subscribe_in(
            &timeline,
            window,
            move |this, _, ev: &TimelineEvent, window, cx| {
                // The menu's Edit loads the message into the composer.
                c.update(cx, |c, cx| c.handle_timeline_event(ev, cx));
                match ev {
                    TimelineEvent::DeleteRequested { id, text } => crate::delete_confirm::open(
                        this,
                        t.clone(),
                        id.clone(),
                        text.clone(),
                        window,
                        cx,
                    ),
                    TimelineEvent::DeleteFileRequested { id, file: _, name } => {
                        crate::delete_confirm::open_file(
                            this,
                            t.clone(),
                            id.clone(),
                            name.clone(),
                            window,
                            cx,
                        )
                    }
                    TimelineEvent::ForwardRequested { id } => crate::forward::open(
                        this,
                        forward_session.clone(),
                        id.clone(),
                        None,
                        window,
                        cx,
                    ),
                    TimelineEvent::ControlConfirmRequested { confirm, danger } => {
                        crate::delete_confirm::open_control(
                            this,
                            t.clone(),
                            confirm,
                            *danger,
                            window,
                            cx,
                        )
                    }
                    TimelineEvent::DeleteCancelled => {
                        crate::delete_confirm::close(this, false, window, cx);
                    }
                    TimelineEvent::OpenThread(root) => open_thread(this, root.clone(), window, cx),
                    TimelineEvent::OpenInNewWindow(id) => open_window(this, id.clone(), window, cx),
                    TimelineEvent::OpenThreadInSplit(id) => {
                        open_split(this, id.clone(), window, cx)
                    }
                    TimelineEvent::EditRequested { .. } => {
                        let h = c.read(cx).focus_handle(cx);
                        window.focus(&h, cx);
                    }
                }
            },
        ));
        let s = session.clone();
        let followed = timeline.clone();
        subs.push(cx.subscribe_in(
            &composer,
            window,
            move |_, composer, ev: &ComposerEvent, _, cx| {
                // The main window reuses this pane when the user switches
                // conversations; send to the composer's conversation now, not
                // the one the pane was opened on.
                let sent = composer.read(cx).conversation().clone();
                handle_composer_event(&s, &sent, ev, cx);
                match ev {
                    // The user's own message scrolls the timeline to it.
                    ComposerEvent::Submit { .. } => {
                        followed.update(cx, |t, cx| t.follow_latest(cx));
                    }
                    // The message being edited is marked and scrolled into view.
                    ComposerEvent::EditingChanged(id) => {
                        followed.update(cx, |t, cx| t.set_editing(id.clone(), cx));
                    }
                    _ => {}
                }
            },
        ));
        ChatPane {
            conversation,
            bookmarks,
            live_call,
            timeline,
            composer,
            subs,
        }
    }
}

/// Sends, edits, replies or schedules from the composer. `conversation` is
/// the one the composer belongs to. The stored draft is not touched here: the
/// composer says when its own text went out (`ComposerSource::draft_sent`), a
/// GIF sent as a link does not.
pub(crate) fn handle_composer_event(
    session: &Entity<WorkspaceSession>,
    conversation: &ConversationId,
    ev: &ComposerEvent,
    cx: &mut App,
) {
    match ev.clone() {
        ComposerEvent::Submit { body } => {
            session.update(cx, |s, cx| {
                let text = ComposerSource::encode(s, &body);
                s.send(conversation.clone(), text, cx)
            });
        }
        ComposerEvent::SubmitEdit { id, body } => {
            session.update(cx, |s, cx| {
                let text = ComposerSource::encode(s, &body);
                s.edit(id, text, cx)
            });
        }
        ComposerEvent::SubmitReply {
            root,
            body,
            broadcast,
        } => {
            session.update(cx, |s, cx| {
                let text = ComposerSource::encode(s, &body);
                s.reply(root, text, broadcast, cx)
            });
        }
        ComposerEvent::Schedule { body, post_at } => {
            session.update(cx, |s, cx| {
                let text = ComposerSource::encode(s, &body);
                s.schedule(conversation.clone(), None, text, Vec::new(), post_at, cx)
            });
        }
        ComposerEvent::Cancel | ComposerEvent::EditingChanged(_) => {}
    }
}
