//! Notifications and the tab title for the signed-in session. The decision is
//! `domain::notify::decide`, the same one the desktop app asks; this builds its
//! context from the session and hands the answer to the page's notifier.
//! Event-driven: a live post, a change of the counts or a click; no timers.

use std::rc::Rc;

use domain::notify::{Notification, NotifyContext, decide};
use domain::{ConversationId, Message, MessageId};
use futures::StreamExt as _;
use gpui::{App, Context};
use i18n::LocalizedText;

use super::{Input, ProviderEvent, WebSession};
use crate::notify::{NotifierHandle, PageNotifier, Permission, Shown, tab_title};
use crate::settings_state::SettingsState;

/// Live messages remembered for the timeline to fade in.
const ARRIVALS_MAX: usize = 32;

/// What the session keeps for the page's notifier.
pub(super) struct NotifyState {
    page: Option<Rc<dyn PageNotifier>>,
    /// The live post being reduced, for `MaybeNotify` to read.
    live_post: Option<Message>,
    /// The last messages that arrived by a live event, oldest first and at
    /// most [`ARRIVALS_MAX`]: their rows may fade in.
    arrivals: std::collections::VecDeque<MessageId>,
    /// The title last set, so an unchanged one is not written again.
    title: Option<String>,
    /// The one wake at the end (or start) of the user's pause, with the unix
    /// second it is armed for. Dropping the task cancels it.
    pause_wake: Option<(i64, gpui::Task<()>)>,
}

impl NotifyState {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            page: cx.try_global::<NotifierHandle>().map(|n| n.0.clone()),
            live_post: None,
            arrivals: Default::default(),
            title: None,
            pause_wake: None,
        }
    }
}

impl Drop for NotifyState {
    /// The session is over (signed out): the plain title again, and nothing of
    /// the previous account stays on screen.
    fn drop(&mut self) {
        if let Some(page) = &self.page {
            page.clear();
            if self.title.is_some() {
                page.set_title(&tab_title(0, false));
            }
        }
    }
}

impl WebSession {
    /// Whether `id` arrived by a live event lately.
    pub(super) fn is_arrival(&self, id: &MessageId) -> bool {
        self.notify.arrivals.contains(id)
    }

    /// Before the reducer runs: remembers a live post for `MaybeNotify`.
    pub(super) fn note_live_post(&mut self, input: &Input) {
        if let Input::Provider(ProviderEvent::MessagePosted(m)) = input {
            self.notify.live_post = Some(m.clone());
            if self.notify.arrivals.len() == ARRIVALS_MAX {
                self.notify.arrivals.pop_front();
            }
            self.notify.arrivals.push_back(m.id.clone());
        }
    }

    /// `Effect::NotifyHeld`: a post from before the first bootstrap.
    pub(super) fn notify_held(&mut self, m: Message, cx: &mut Context<Self>) {
        let (conversation, message) = (m.id.conversation.clone(), m.id.clone());
        self.notify.live_post = Some(m);
        self.maybe_notify(&conversation, &message, cx);
        self.notify.live_post = None;
    }

    /// After the reducer ran: forgets the live post.
    pub(super) fn sync_notify(&mut self) {
        self.notify.live_post = None;
    }

    /// A change the notifier follows, like the desktop's `sync_notifications`
    /// and pause wake: only the conversation list and the pause move the
    /// title and the notifications still showing.
    pub(super) fn notify_changed(&mut self, c: &domain::Changed, cx: &mut Context<Self>) {
        match c {
            domain::Changed::Conversations => {
                if let Some(page) = &self.notify.page {
                    // Read here or elsewhere: nothing left to show for it.
                    page.close_where(&|c| {
                        self.state
                            .conversations
                            .get(c)
                            .is_none_or(|c| !c.unread && c.mentions == 0)
                    });
                }
                self.sync_title(cx);
            }
            domain::Changed::Dnd => {
                self.sync_title(cx);
                self.arm_pause_wake(cx);
            }
            _ => {}
        }
    }

    /// Puts the counts in the tab title (written only when it changed).
    fn sync_title(&mut self, cx: &App) {
        let Some(page) = self.notify.page.clone() else {
            return;
        };
        let title = tab_title(self.state.totals().mentions, self.paused(cx));
        if self.notify.title.as_deref() != Some(title.as_str()) {
            page.set_title(&title);
            self.notify.title = Some(title);
        }
    }

    /// One wake at the next start or end of the user's pause, so the title
    /// gets its count back (or loses it) without waiting for an input. Armed
    /// again when the pause changes; no polling.
    fn arm_pause_wake(&mut self, cx: &mut Context<Self>) {
        let now = components::now_secs(cx);
        let end = self
            .state
            .self_user
            .as_ref()
            .and_then(|me| self.state.dnd.get(me))
            .and_then(|d| {
                let schedule_end = d.enabled.then_some(d.next_end).flatten();
                [domain::dnd_starts(d, now), schedule_end, d.snooze_until]
                    .into_iter()
                    .flatten()
                    .filter(|&at| at > now)
                    .min()
            });
        if self.notify.pause_wake.as_ref().map(|(at, _)| *at) == end {
            return;
        }
        self.notify.pause_wake = None;
        let Some(end) = end else { return };
        let wait = std::time::Duration::from_secs((end - now) as u64);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |s, cx| {
                s.notify.pause_wake = None;
                s.sync_title(cx);
                s.arm_pause_wake(cx);
            })
            .ok();
        });
        self.notify.pause_wake = Some((end, task));
    }

    /// The user's pause is on, as the desktop's paused badge reads it.
    fn paused(&self, cx: &App) -> bool {
        self.provider.capabilities().dnd
            && self
                .state
                .self_user
                .as_ref()
                .and_then(|me| self.state.dnd.get(me))
                .is_some_and(|d| d.active(components::now(cx).as_second()))
    }

    /// Opens the conversation of every clicked notification.
    pub(super) fn watch_clicks(&self, cx: &mut Context<Self>) {
        let Some(page) = self.notify.page.clone() else {
            return;
        };
        let mut clicks = page.clicks();
        cx.spawn(async move |this, cx| {
            while let Some(c) = clicks.next().await {
                if this
                    .update(cx, |s, cx| s.open_from_notification(c, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn open_from_notification(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if self.knows(&c) {
            self.open(c, cx);
        }
    }

    /// Asks `decide` about a live post and shows the answer.
    pub(super) fn maybe_notify(
        &self,
        conversation: &ConversationId,
        message: &MessageId,
        cx: &mut App,
    ) {
        let Some(page) = self.notify.page.as_ref() else {
            return;
        };
        // Quiet without the permission: no decision to make.
        if page.permission() != Permission::Granted {
            return;
        }
        let Some(m) = self.notify.live_post.as_ref().filter(|m| m.id == *message) else {
            return;
        };
        let (Some(conv), Some(me)) = (
            self.state.conversations.get(conversation),
            self.state.self_user.as_ref(),
        ) else {
            return;
        };
        let settings = SettingsState::current(cx).notifications;
        let l = cx
            .try_global::<i18n::gpui::I18n>()
            .map(|_| i18n::gpui::localizer(cx));
        let unknown = l
            .as_ref()
            .map(|l| domain::sidebar::unknown_name(l))
            .unwrap_or_default();
        // Named like the timeline names people: never a raw id.
        let author = m
            .author
            .as_ref()
            .and_then(|u| self.state.members.get(u))
            .and_then(components::best_name)
            .map_or_else(|| unknown.clone(), |n| n.to_string());
        let now = components::now(cx);
        let local = now.to_zoned_datetime(components::time_zone(cx));
        let focused = self.selected.as_ref();
        // Parsed only for a notification that shows its body.
        let readable =
            || domain::notify::readable_text(&self.parser.parse(m), &Names(&self.state), &unknown);
        let ctx = NotifyContext {
            settings: &settings,
            self_user: me,
            now: local.time(),
            weekday: local.weekday(),
            now_unix: now.as_second(),
            dnd: self.state.dnd.get(me),
            prefs: self.state.prefs_for(conversation),
            extras: self.state.local_notify_extras.get(conversation),
            thread_started_by_me: m
                .thread_root
                .as_ref()
                .is_some_and(|root| self.state.thread_started_by_self(conversation, root)),
            thread_followed: m.thread_root.as_ref().is_some_and(|root| {
                self.state.thread_followed(&MessageId {
                    conversation: conversation.clone(),
                    ts: root.clone(),
                })
            }),
            focused,
            window_active: page.tab_active(),
            user_groups: Some(&self.state.user_groups),
            provider_keywords: &self.state.provider_keywords,
            readable: Some(&readable),
        };
        let Some(n) = decide(&ctx, &self.state.workspace, conv, m, &author) else {
            return;
        };
        let Some(l) = l else {
            return;
        };
        page.show(&shown(&n, &l));
    }
}

/// The timeline's lookups, for a notification body's mentions.
struct Names<'a>(&'a domain::WorkspaceState);

impl domain::notify::NotifyNames for Names<'_> {
    fn user(&self, id: &domain::UserId) -> Option<std::sync::Arc<str>> {
        self.0.members.get(id).and_then(components::best_name)
    }
    fn conversation(&self, id: &ConversationId) -> Option<std::sync::Arc<str>> {
        self.0.conversations.get(id).map(|c| c.name.clone())
    }
    fn group(&self, id: &str) -> Option<std::sync::Arc<str>> {
        self.0.user_groups.get(id).map(|g| g.handle.clone())
    }
}

/// `n` in words: the author (and channel) as the title, the text or the
/// file as the body.
fn shown(n: &Notification, l: &i18n::Localizer) -> Shown {
    let title = match &n.channel {
        Some(channel) => l
            .text(
                &LocalizedText::new("web", "notification-title-channel")
                    .with("author", &*n.author)
                    .with("channel", &**channel),
            )
            .into_owned(),
        None => n.author.to_string(),
    };
    let body = if !n.text.is_empty() {
        n.text.to_string()
    } else {
        match (n.file_count, n.file_name.as_deref()) {
            (0, _) => String::new(),
            (1, Some(name)) => l
                .text(&LocalizedText::new("web", "notification-body-file").with("name", name))
                .into_owned(),
            (count, _) => l
                .text(&LocalizedText::new("web", "notification-body-files").with("count", count))
                .into_owned(),
        }
    };
    Shown {
        title,
        body,
        conversation: n.conversation.clone(),
        silent: n.sound.is_none(),
    }
}
