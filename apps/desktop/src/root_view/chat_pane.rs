//! A conversation's timeline and composer, built the same in the main window
//! and in a pop-out: the bookmarks and live_call bars when the provider has them,
//! and the subscriptions both windows need.

use components::inline_editor::{InlineEditEvent, InlineEditor};
use components::{
    BookmarksBar, ChannelIntroActions, Composer, ComposerEvent, ComposerSource, OpenUrl, Timeline,
    TimelineEvent,
};
use domain::{ConversationId, DraftKey, MessageId};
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
/// `open_window` opens a message's conversation in a window of its own.
impl ChatPane {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new<H: DeleteConfirmHost>(
        session: Entity<WorkspaceSession>,
        conversation: ConversationId,
        window: &mut Window,
        cx: &mut Context<H>,
        open_url: Option<OpenUrl>,
        open_thread: impl Fn(&mut H, MessageId, &mut Window, &mut Context<H>) + 'static,
        open_window: impl Fn(&mut H, MessageId, &mut Window, &mut Context<H>) + 'static,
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
        let composer = cx.new(|cx| {
            let mut c = Composer::new(session.clone(), conversation.clone(), cx);
            // Edits happen in the timeline row (board MessageStates).
            c.set_inline_edits(true);
            c
        });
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
        let edit_s = session.clone();
        subs.push(cx.subscribe_in(
            &timeline,
            window,
            move |this, _, ev: &TimelineEvent, window, cx| {
                // An edit opens in the row, not in the composer.
                if !matches!(ev, TimelineEvent::EditRequested { .. }) {
                    c.update(cx, |c, cx| c.handle_timeline_event(ev, cx));
                }
                match ev {
                    TimelineEvent::DeleteRequested { id, text } => crate::delete_confirm::open(
                        this,
                        t.clone(),
                        id.clone(),
                        text.clone(),
                        window,
                        cx,
                    ),
                    TimelineEvent::DeleteCancelled => {
                        crate::delete_confirm::close(this, false, window, cx);
                    }
                    TimelineEvent::OpenThread(root) => open_thread(this, root.clone(), window, cx),
                    TimelineEvent::OpenInNewWindow(id) => open_window(this, id.clone(), window, cx),
                    TimelineEvent::EditRequested { id, text } => {
                        start_inline_edit(&edit_s, &t, &c, id.clone(), text, window, cx)
                    }
                }
            },
        ));
        let s = session.clone();
        let followed = timeline.clone();
        let (edit_s, edit_c) = (session.clone(), composer.clone());
        subs.push(cx.subscribe_in(
            &composer,
            window,
            move |_, composer, ev: &ComposerEvent, window, cx| {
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
                    // Up on an empty composer edits the last message in place.
                    ComposerEvent::EditRequested { id, text } => {
                        start_inline_edit(&edit_s, &followed, &edit_c, id.clone(), text, window, cx)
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
/// the one the composer belongs to.
pub(crate) fn handle_composer_event(
    session: &Entity<WorkspaceSession>,
    conversation: &ConversationId,
    ev: &ComposerEvent,
    cx: &mut App,
) {
    let draft_key = || DraftKey {
        conversation: conversation.clone(),
        thread: None,
    };
    match ev.clone() {
        ComposerEvent::Submit { body } => {
            let key = draft_key();
            session.update(cx, |s, cx| {
                let text = ComposerSource::encode(s, &body);
                s.set_draft(key, "", cx);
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
            let key = draft_key();
            session.update(cx, |s, cx| {
                let text = ComposerSource::encode(s, &body);
                s.set_draft(key, "", cx);
                s.schedule(conversation.clone(), None, text, Vec::new(), post_at, cx)
            });
        }
        ComposerEvent::Cancel | ComposerEvent::EditRequested { .. } => {}
    }
}

/// Opens message `id` for editing in its timeline row: the inline editor
/// takes the body's place and the focus; Save sends the edit in the
/// provider's markup, and Save or Cancel gives the focus back to `composer`.
#[allow(clippy::too_many_arguments)]
fn start_inline_edit<H: 'static>(
    session: &Entity<WorkspaceSession>,
    timeline: &Entity<Timeline<WorkspaceSession>>,
    composer: &Entity<Composer<WorkspaceSession>>,
    id: MessageId,
    text: &str,
    window: &mut Window,
    cx: &mut Context<H>,
) {
    let composed = ComposerSource::decode(session.read(cx), text);
    let editor = cx.new(|cx| InlineEditor::new(id, &composed, cx));
    let (s, t, c) = (session.clone(), timeline.clone(), composer.clone());
    cx.subscribe_in(
        &editor,
        window,
        move |_, _, ev: &InlineEditEvent, window, cx| {
            if let InlineEditEvent::Save { id, body } = ev {
                s.update(cx, |s, cx| {
                    let text = ComposerSource::encode(s, body);
                    s.edit(id.clone(), text, cx)
                });
            }
            if matches!(ev, InlineEditEvent::Save { .. } | InlineEditEvent::Cancel) {
                t.update(cx, |t, cx| t.set_inline_editor(None, cx));
                let h = c.read(cx).focus_handle(cx);
                window.focus(&h, cx);
            }
        },
    )
    .detach();
    timeline.update(cx, |t, cx| t.set_inline_editor(Some(editor.clone()), cx));
    let h = editor.read(cx).focus_handle(cx);
    window.focus(&h, cx);
}
