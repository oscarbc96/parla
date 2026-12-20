//! The composer of a conversation or thread, as the mobile apps use it. The
//! app holds the text field and nothing else: this module owns the draft, the
//! send rules and the texts around them.
//!
//! A draft lives in two places. While the user types it is only in memory
//! (`Composer::pending`, the keys touched since the last flush); the store gets
//! it when the composer is left, the session pauses or ends, never on a timer
//! (the desktop's rule, `domain::draft_write`). A sent message clears and
//! deletes its draft.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use domain::{
    ClientMsgId, ComposedText, ContentEncoder, ConversationId, DraftKey, Input, MessageId,
    MessageTs, WorkspaceState, can_send, draft_write, parse_slash, placeholder_conversation,
};
use settings::WorkspaceKey;
use store::Store;

/// The composer of a conversation, or of the thread under `thread` (the root's
/// ts) in it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ComposerRequest {
    pub conversation: String,
    pub thread: Option<String>,
}

/// What the app shows in a composer.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ComposerView {
    /// The text to start the field with: the draft, as plain text.
    pub draft: String,
    /// The field's hint, in the current language.
    pub placeholder: String,
    /// The draft can be sent (it is not blank).
    pub can_send: bool,
}

/// What the app shows after a change of the text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ComposerState {
    /// The text can be sent (it is not blank).
    pub can_send: bool,
}

/// How a send ended.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SendOutcome {
    /// The message is in the outbox and shows in the timeline (as `Sending`);
    /// `client_id` is what its row carries (`MessageRow.client_id`). The
    /// draft is gone.
    Sent { client_id: String },
    /// Nothing was sent and the draft stays: `text` says why, in the current
    /// language.
    Rejected { text: String },
}

pub(crate) fn draft_key(req: &ComposerRequest) -> DraftKey {
    DraftKey {
        conversation: ConversationId(Arc::from(req.conversation.as_str())),
        thread: req.thread.as_deref().map(|t| MessageTs(Arc::from(t))),
    }
}

/// The unsaved drafts of one session, over the store that keeps the saved
/// ones.
pub(crate) struct Composer {
    store: Arc<dyn Store>,
    workspace: WorkspaceKey,
    encoder: Arc<dyn ContentEncoder>,
    /// The latest text of each composer touched since its last flush. Bounded
    /// by the composers the user typed in; flushing empties it.
    pending: Mutex<HashMap<DraftKey, String>>,
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_secs() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl Composer {
    pub(crate) fn new(
        store: Arc<dyn Store>,
        workspace: WorkspaceKey,
        encoder: Arc<dyn ContentEncoder>,
    ) -> Self {
        Self {
            store,
            workspace,
            encoder,
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// The saved draft of `key` and its edit time.
    fn saved(&self, key: &DraftKey) -> Option<(ComposedText, i64)> {
        let all = futures::executor::block_on(self.store.drafts(&self.workspace)).ok()?;
        all.into_iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, body, at)| (body, at))
    }

    /// What the field starts with: the unsaved text, else the saved draft.
    pub(crate) fn draft(&self, key: &DraftKey) -> String {
        if let Some(t) = locked(&self.pending).get(key) {
            return t.clone();
        }
        self.saved(key)
            .map(|(b, _)| b.text.to_string())
            .unwrap_or_default()
    }

    /// Keeps `text` as the latest of `key`; true when it differs from what the
    /// composer held before.
    pub(crate) fn set(&self, key: &DraftKey, text: &str) -> bool {
        let before = self.draft(key);
        if before == text {
            return false;
        }
        locked(&self.pending).insert(key.clone(), text.to_string());
        true
    }

    /// Writes the unsaved text of `key` to the store and forgets it.
    pub(crate) fn flush(&self, key: &DraftKey) {
        let Some(text) = locked(&self.pending).remove(key) else {
            return;
        };
        self.write(key, &text);
    }

    /// Writes every unsaved draft.
    pub(crate) fn flush_all(&self) {
        let all: Vec<(DraftKey, String)> = locked(&self.pending).drain().collect();
        for (key, text) in all {
            self.write(&key, &text);
        }
    }

    fn write(&self, key: &DraftKey, text: &str) {
        let saved = self.saved(key);
        let w = draft_write(
            saved.as_ref().map(|(b, at)| (b, *at)),
            ComposedText::plain(text),
            now_secs(),
        );
        if !w.changed {
            return;
        }
        let _ = futures::executor::block_on(self.store.draft_put(
            &self.workspace,
            key.clone(),
            w.body,
            w.edited,
        ));
    }

    /// Forgets the draft of `key`, in memory and in the store.
    pub(crate) fn clear(&self, key: &DraftKey) {
        locked(&self.pending).remove(key);
        let _ = futures::executor::block_on(self.store.draft_put(
            &self.workspace,
            key.clone(),
            None,
            0,
        ));
    }

    /// The input that sends `text` under `key`, or why it cannot be sent.
    /// `text` is trimmed and encoded as the provider writes messages.
    pub(crate) fn input(&self, key: &DraftKey, text: &str) -> Result<(Input, String), Refusal> {
        if !can_send(text) {
            return Err(Refusal::Blank);
        }
        if let Some(parsed) = parse_slash(text) {
            // The mobile bridge runs none of the commands yet (they need the
            // provider calls it does not serve): every one is refused.
            let name = match parsed {
                Err(domain::SlashError::Unknown(n)) => n,
                _ => text
                    .trim()
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            };
            return Err(Refusal::Slash(name));
        }
        let encoded = self.encoder.encode(&ComposedText::plain(text.trim()));
        let id = ClientMsgId(Arc::from(uuid::Uuid::new_v4().hyphenated().to_string()));
        let (now, now_ms) = now_pair();
        let client_id = id.0.to_string();
        let text: Arc<str> = Arc::from(encoded);
        let input = match &key.thread {
            Some(ts) => Input::Reply {
                root: MessageId {
                    conversation: key.conversation.clone(),
                    ts: ts.clone(),
                },
                text,
                broadcast: false,
                id,
                now,
                now_ms,
            },
            None => Input::Send {
                conversation: key.conversation.clone(),
                text,
                thread: None,
                id,
                now,
                now_ms,
            },
        };
        Ok((input, client_id))
    }
}

/// Why a send is refused.
pub(crate) enum Refusal {
    Blank,
    /// A slash command, by its name.
    Slash(String),
}

/// The placeholder of the composer `key`.
pub(crate) fn placeholder(state: &WorkspaceState, key: &DraftKey, l: &i18n::Localizer) -> String {
    if key.thread.is_some() {
        return l
            .format("mobile", "mobile-composer-placeholder-reply", None)
            .into_owned();
    }
    let name = state
        .conversations
        .get(&key.conversation)
        .and_then(|c| placeholder_conversation(c.kind, &c.name));
    match name {
        Some(name) => {
            let mut a = i18n::FluentArgs::new();
            a.set("conversation", name);
            l.format(
                "mobile",
                "mobile-composer-placeholder-conversation",
                Some(&a),
            )
            .into_owned()
        }
        None => l
            .format("mobile", "mobile-composer-placeholder", None)
            .into_owned(),
    }
}

/// The line that says why `refusal` stopped a send.
pub(crate) fn refusal_text(refusal: &Refusal, l: &i18n::Localizer) -> String {
    match refusal {
        Refusal::Blank => l
            .format("mobile", "mobile-composer-blank", None)
            .into_owned(),
        Refusal::Slash(name) => {
            let mut a = i18n::FluentArgs::new();
            a.set("name", name.clone());
            l.format("mobile", "mobile-composer-slash-unsupported", Some(&a))
                .into_owned()
        }
    }
}

/// The send time as the reducer wants it: a `secs.micros` ts and milliseconds.
fn now_pair() -> (MessageTs, i64) {
    let us = jiff::Timestamp::now().as_microsecond();
    let ts = MessageTs(Arc::from(format!(
        "{}.{:06}",
        us.div_euclid(1_000_000),
        us.rem_euclid(1_000_000)
    )));
    (ts, us.div_euclid(1000))
}
