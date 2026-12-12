//! The MCP sends of the running app, so an agent's retry never posts twice
//! while Parla runs and always gets a truthful answer.
//!
//! One ledger is owned by `Workspaces` and shared with every session, so a
//! session replaced by a re-sign-in keeps its entries. An entry exists from
//! the moment a send is enqueued, whether or not anyone waits for it: it is
//! settled by the delivery, the echo, a failure, a discard or the user's
//! Retry. A send with an idempotency key is findable by (client name without
//! version, key); a replay is compared with the stored request (workspace
//! included, never provider text) and answered from the entry.
//!
//! Limits: entries live in memory only, so a restart forgets them. An entry
//! whose row may still be in the outbox (pending, failed) is never evicted. A
//! delivered, discarded or unknown one is forgotten oldest first once more
//! than [`SETTLED_SOFT`] are kept and it is older than [`SETTLED_TTL`], or at
//! once beyond [`SETTLED_HARD`]. Reusing a key after that can send again.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use domain::{ClientMsgId, ConversationId, Message, MessageTs, ProviderError};
use futures::channel::oneshot;
use settings::WorkspaceKey;

/// Settled entries kept without question; beyond it the old ones go.
pub const SETTLED_SOFT: usize = 256;
/// Settled entries kept at most, however young.
pub const SETTLED_HARD: usize = 1024;
/// How long a settled entry is kept when over [`SETTLED_SOFT`] (the MCP slot TTL).
pub const SETTLED_TTL: Duration = Duration::from_secs(10 * 60);

/// (MCP client name without its version, idempotency key).
pub type Key = (Arc<str>, Arc<str>);

/// The key of a send and whether it may only answer, never enqueue.
#[derive(Debug, Clone)]
pub struct Keyed {
    pub key: Key,
    /// The caller was not asked because the key was known: if the entry is
    /// gone by now the send is refused with [`SendError::Forgotten`].
    pub known_only: bool,
}

/// Why an MCP send has no delivered message to return.
#[derive(Debug, Clone, PartialEq)]
pub enum SendError {
    /// The provider answered with this error.
    Provider(ProviderError),
    /// Left in the outbox to go out by itself; `offline` when the workspace
    /// is disconnected, else a network or rate limit error put it back.
    Queued { offline: bool },
    /// The key was used for a different message.
    KeyReused,
    /// An earlier send under the key failed; `maybe_sent` unless refused.
    EarlierFailed { maybe_sent: bool },
    /// The user discarded it in Parla.
    Discarded { maybe_sent: bool },
    /// Nobody can say: the session was dropped while the send was in flight.
    Lost,
    /// A known-only send found no entry: nothing was enqueued.
    Forgotten,
}

pub type Answer = Result<Message, SendError>;
type Waiter = oneshot::Sender<Answer>;

/// What a send asked for: the tuple a replay is compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub workspace: WorkspaceKey,
    pub conversation: ConversationId,
    pub thread: Option<MessageTs>,
    pub broadcast: bool,
    pub text: Arc<str>,
}

enum State {
    Pending,
    Delivered(Box<Message>),
    /// Failed in the outbox, where the user can retry or discard it.
    Failed,
    Discarded {
        maybe_sent: bool,
    },
    /// Its row is gone from the outbox without a verdict (the session was
    /// replaced or Parla restarted): it may have been sent.
    Unknown,
}

struct Entry {
    id: ClientMsgId,
    key: Option<Key>,
    request: Request,
    state: State,
    /// Sticky: a requeue or a failure that is not a refusal means the message
    /// may have reached the provider. Never cleared, not even by a Retry.
    ambiguous: bool,
    /// When it settled (a counter and a time), for evicting the oldest.
    settled: u64,
    settled_at: Instant,
    /// (session that asked, caller).
    waiters: Vec<(u64, Waiter)>,
}

impl Entry {
    fn evictable(&self) -> bool {
        matches!(
            self.state,
            State::Delivered(_) | State::Discarded { .. } | State::Unknown
        )
    }
}

/// What the ledger says about a send about to be made.
// A transient return value, never stored: boxing the answer would only make
// every caller and test unwrap it.
#[allow(clippy::large_enum_variant)]
pub enum Lookup {
    /// Nothing under this key: send it.
    New,
    /// The same send is in progress.
    Pending(ClientMsgId),
    /// Settled: the answer to give.
    Answer(Answer),
}

/// The shared handle; clone it to give it to a session.
#[derive(Clone, Default)]
pub struct SendLedger(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    entries: Vec<Entry>,
    clock: u64,
    next_owner: u64,
    /// Workspaces whose current session has loaded its outbox.
    loaded: HashSet<WorkspaceKey>,
}

fn refused(e: &ProviderError) -> bool {
    matches!(
        e,
        ProviderError::NotAllowed(_) | ProviderError::Unsupported | ProviderError::TooLarge
    )
}

impl SendLedger {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A session of `ws` starts: its outbox is not loaded yet. Returns the
    /// owner token for its waiters.
    pub fn attach(&self, ws: &WorkspaceKey) -> u64 {
        let mut g = self.lock();
        g.loaded.remove(ws);
        g.next_owner += 1;
        g.next_owner
    }

    /// The session `owner` is gone: its callers get `Lost`; entries stay.
    pub fn detach(&self, owner: u64) {
        let mut g = self.lock();
        for e in &mut g.entries {
            let (mine, rest): (Vec<_>, Vec<_>) =
                e.waiters.drain(..).partition(|(o, _)| *o == owner);
            e.waiters = rest;
            for (_, w) in mine {
                let _ = w.send(Err(SendError::Lost));
            }
        }
    }

    /// Whether the outbox of the current session of `ws` has loaded.
    pub fn is_loaded(&self, ws: &WorkspaceKey) -> bool {
        self.lock().loaded.contains(ws)
    }

    /// The outbox of `ws` has loaded; `rows` are its sends (id, failed).
    /// Pending entries without a row cannot be told apart from sent: they
    /// answer `Lost`. Pending ones whose row is failed are failed.
    pub fn reconcile(&self, ws: &WorkspaceKey, rows: &[(ClientMsgId, bool)]) {
        let mut g = self.lock();
        g.loaded.insert(ws.clone());
        let ids: Vec<ClientMsgId> = g
            .entries
            .iter()
            .filter(|e| {
                &e.request.workspace == ws && matches!(e.state, State::Pending | State::Failed)
            })
            .map(|e| e.id.clone())
            .collect();
        for id in ids {
            let row = rows.iter().find(|(r, _)| *r == id).map(|(_, f)| *f);
            let Some(e) = g.entries.iter_mut().find(|e| e.id == id) else {
                continue;
            };
            let pending = matches!(e.state, State::Pending);
            match row {
                Some(true) if pending => {
                    e.ambiguous = true;
                    e.state = State::Failed;
                }
                Some(_) => {}
                None => {
                    e.ambiguous = true;
                    g.settle(&id, State::Unknown, Err(SendError::Lost), true);
                }
            }
        }
    }

    /// `ws` was removed or signed out: its unsettled sends are `Unknown`
    /// (they may have been sent), so waiters get an answer and the entries
    /// become evictable. Not for a session replaced by a re-sign-in.
    pub fn forget_workspace(&self, ws: &WorkspaceKey) {
        let mut g = self.lock();
        g.loaded.remove(ws);
        let ids: Vec<ClientMsgId> = g
            .entries
            .iter()
            .filter(|e| {
                &e.request.workspace == ws && matches!(e.state, State::Pending | State::Failed)
            })
            .map(|e| e.id.clone())
            .collect();
        for id in ids {
            if let Some(e) = g.entries.iter_mut().find(|e| e.id == id) {
                e.ambiguous = true;
            }
            g.settle(&id, State::Unknown, Err(SendError::Lost), true);
        }
    }

    pub fn knows(&self, key: &Key) -> bool {
        self.lock()
            .entries
            .iter()
            .any(|e| e.key.as_ref() == Some(key))
    }

    pub fn lookup(&self, key: &Key, request: &Request) -> Lookup {
        let g = self.lock();
        let Some(e) = g.entries.iter().find(|e| e.key.as_ref() == Some(key)) else {
            return Lookup::New;
        };
        if &e.request != request {
            return Lookup::Answer(Err(SendError::KeyReused));
        }
        match &e.state {
            State::Pending => Lookup::Pending(e.id.clone()),
            State::Delivered(m) => Lookup::Answer(Ok((**m).clone())),
            State::Failed => Lookup::Answer(Err(SendError::EarlierFailed {
                maybe_sent: e.ambiguous,
            })),
            State::Discarded { maybe_sent } => Lookup::Answer(Err(SendError::Discarded {
                maybe_sent: *maybe_sent,
            })),
            State::Unknown => Lookup::Answer(Err(SendError::Lost)),
        }
    }

    /// Records a send just enqueued under `id`.
    pub fn begin(&self, id: ClientMsgId, key: Option<Key>, request: Request) {
        self.lock().entries.push(Entry {
            id,
            key,
            request,
            state: State::Pending,
            ambiguous: false,
            settled: 0,
            settled_at: Instant::now(),
            waiters: Vec::new(),
        });
    }

    /// Adds a caller of session `owner` waiting for `id` (callers that went
    /// away are dropped).
    pub fn wait(&self, owner: u64, id: &ClientMsgId, tx: Waiter) {
        if let Some(e) = self.lock().entries.iter_mut().find(|e| &e.id == id) {
            e.waiters.retain(|(_, w)| !w.is_canceled());
            e.waiters.push((owner, tx));
        }
    }

    /// Ids of the sends of `ws` not settled yet.
    pub fn pending(&self, ws: &WorkspaceKey) -> Vec<ClientMsgId> {
        self.ids(ws, |s| matches!(s, State::Pending))
    }

    /// Ids of the sends of `ws` that are pending or failed (still in the outbox).
    pub fn unsettled(&self, ws: &WorkspaceKey) -> Vec<ClientMsgId> {
        self.ids(ws, |s| matches!(s, State::Pending | State::Failed))
    }

    fn ids(&self, ws: &WorkspaceKey, f: impl Fn(&State) -> bool) -> Vec<ClientMsgId> {
        self.lock()
            .entries
            .iter()
            .filter(|e| &e.request.workspace == ws && f(&e.state))
            .map(|e| e.id.clone())
            .collect()
    }

    /// Answers the callers of a still pending send that it is queued. It never
    /// started (offline), so nothing is learnt about whether it was sent.
    pub fn queued(&self, id: &ClientMsgId, offline: bool) {
        self.answer_queued(id, offline, false);
    }

    /// As [`SendLedger::queued`] for a send put back after an attempt: it may
    /// have been delivered.
    pub fn requeued(&self, id: &ClientMsgId, offline: bool) {
        self.answer_queued(id, offline, true);
    }

    fn answer_queued(&self, id: &ClientMsgId, offline: bool, ambiguous: bool) {
        if let Some(e) = self.lock().entries.iter_mut().find(|e| &e.id == id) {
            e.ambiguous |= ambiguous;
            for (_, w) in e.waiters.drain(..) {
                let _ = w.send(Err(SendError::Queued { offline }));
            }
        }
    }

    pub fn delivered(&self, id: &ClientMsgId, m: &Message) {
        self.lock().settle(
            id,
            State::Delivered(Box::new(m.clone())),
            Ok(m.clone()),
            true,
        );
    }

    pub fn failed(&self, id: &ClientMsgId, e: &ProviderError) {
        let mut g = self.lock();
        let Some(entry) = g.entries.iter_mut().find(|x| &x.id == id) else {
            return;
        };
        entry.ambiguous |= !refused(e);
        let answer = if entry.ambiguous {
            SendError::EarlierFailed { maybe_sent: true }
        } else {
            SendError::Provider(e.clone())
        };
        g.settle(id, State::Failed, Err(answer), false);
    }

    /// The user discarded the send; `maybe_sent` as the outbox saw it.
    pub fn discarded(&self, id: &ClientMsgId, maybe_sent: bool) {
        let mut g = self.lock();
        let Some(entry) = g.entries.iter().find(|x| &x.id == id) else {
            return;
        };
        let maybe_sent = maybe_sent || entry.ambiguous;
        let answer = Err(SendError::Discarded { maybe_sent });
        g.settle(id, State::Discarded { maybe_sent }, answer, true);
    }

    /// The user retried a failed send: it is pending again (still ambiguous).
    pub fn retried(&self, id: &ClientMsgId) {
        if let Some(e) = self
            .lock()
            .entries
            .iter_mut()
            .find(|e| &e.id == id && matches!(e.state, State::Failed))
        {
            e.state = State::Pending;
        }
    }
}

impl Inner {
    /// Settles a pending `id`; a failed one only when `from_failed` (its echo
    /// can still arrive: the message did get out after all). A delivered,
    /// discarded or unknown entry is final.
    fn settle(&mut self, id: &ClientMsgId, state: State, answer: Answer, from_failed: bool) {
        let Some(pos) = self.entries.iter().position(|e| &e.id == id) else {
            return;
        };
        let e = &mut self.entries[pos];
        let open = match e.state {
            State::Pending => true,
            State::Failed => from_failed,
            _ => false,
        };
        if !open {
            return;
        }
        for (_, w) in e.waiters.drain(..) {
            let _ = w.send(answer.clone());
        }
        self.clock += 1;
        e.state = state;
        e.settled = self.clock;
        e.settled_at = Instant::now();
        if e.key.is_none() {
            self.entries.swap_remove(pos);
        }
        self.evict(Instant::now());
    }

    /// Forgets the oldest settled entries (see the module docs for the limits).
    fn evict(&mut self, now: Instant) {
        loop {
            let settled = self.entries.iter().filter(|e| e.evictable()).count();
            if settled <= SETTLED_SOFT {
                return;
            }
            let oldest = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.evictable())
                .min_by_key(|(_, e)| e.settled)
                .map(|(i, e)| (i, now.saturating_duration_since(e.settled_at)));
            match oldest {
                Some((i, age)) if settled > SETTLED_HARD || age >= SETTLED_TTL => {
                    self.entries.swap_remove(i);
                }
                _ => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use domain::test_support::{cid, msg};

    use super::*;

    fn ws(id: &str) -> WorkspaceKey {
        WorkspaceKey::new("fake", id)
    }

    fn key(i: usize) -> Key {
        (Arc::from("agent"), Arc::from(format!("k{i}")))
    }

    fn request(w: &str, i: usize) -> Request {
        Request {
            workspace: ws(w),
            conversation: cid("D1"),
            thread: None,
            broadcast: false,
            text: Arc::from(format!("text {i}")),
        }
    }

    fn id(s: &str) -> ClientMsgId {
        ClientMsgId(Arc::from(s))
    }

    fn deliver(l: &SendLedger, i: usize) {
        let mid = id(&format!("id{i}"));
        l.begin(mid.clone(), Some(key(i)), request("w1", i));
        l.delivered(&mid, &msg("D1", "1.000001", "t"));
    }

    fn answer(l: &SendLedger, i: usize) -> Option<Answer> {
        match l.lookup(&key(i), &request("w1", i)) {
            Lookup::Answer(a) => Some(a),
            _ => None,
        }
    }

    #[test]
    fn settled_entries_are_kept_until_the_cap_and_then_by_age() {
        let l = SendLedger::default();
        for i in 0..300 {
            deliver(&l, i);
        }
        assert!(answer(&l, 0).is_some(), "young entries are kept");
        let later = Instant::now() + SETTLED_TTL + Duration::from_secs(1);
        l.lock().evict(later);
        assert!(matches!(l.lookup(&key(0), &request("w1", 0)), Lookup::New));
        assert!(matches!(
            l.lookup(&key(43), &request("w1", 43)),
            Lookup::New
        ));
        assert!(answer(&l, 44).is_some(), "256 newest kept");
        assert!(answer(&l, 299).is_some());
    }

    #[test]
    fn beyond_the_hard_cap_the_oldest_settled_go_at_once() {
        let l = SendLedger::default();
        for i in 0..=SETTLED_HARD {
            deliver(&l, i);
        }
        assert!(matches!(l.lookup(&key(0), &request("w1", 0)), Lookup::New));
        assert!(answer(&l, 1).is_some());
    }

    #[test]
    fn a_failed_or_pending_entry_is_never_evicted() {
        let l = SendLedger::default();
        l.begin(id("failed"), Some(key(9000)), request("w1", 9000));
        l.failed(&id("failed"), &ProviderError::Other("x".into()));
        l.begin(id("pending"), Some(key(9001)), request("w1", 9001));
        for i in 0..=SETTLED_HARD + 10 {
            deliver(&l, i);
        }
        l.lock()
            .evict(Instant::now() + SETTLED_TTL + Duration::from_secs(1));
        assert!(matches!(
            l.lookup(&key(9000), &request("w1", 9000)),
            Lookup::Answer(Err(SendError::EarlierFailed { maybe_sent: true }))
        ));
        assert!(matches!(
            l.lookup(&key(9001), &request("w1", 9001)),
            Lookup::Pending(_)
        ));
    }

    #[test]
    fn one_key_in_two_workspaces_is_a_reuse() {
        let l = SendLedger::default();
        l.begin(id("a"), Some(key(1)), request("w1", 1));
        assert!(matches!(
            l.lookup(&key(1), &request("w2", 1)),
            Lookup::Answer(Err(SendError::KeyReused))
        ));
    }

    #[test]
    fn ambiguity_sticks_through_a_retry_and_a_refusal() {
        let l = SendLedger::default();
        l.begin(id("a"), Some(key(1)), request("w1", 1));
        l.requeued(&id("a"), false);
        l.failed(&id("a"), &ProviderError::NotAllowed("no".into()));
        assert!(matches!(
            l.lookup(&key(1), &request("w1", 1)),
            Lookup::Answer(Err(SendError::EarlierFailed { maybe_sent: true }))
        ));
        l.retried(&id("a"));
        l.failed(&id("a"), &ProviderError::NotAllowed("no".into()));
        l.discarded(&id("a"), false);
        assert!(matches!(
            l.lookup(&key(1), &request("w1", 1)),
            Lookup::Answer(Err(SendError::Discarded { maybe_sent: true }))
        ));
    }

    #[test]
    fn a_refusal_alone_is_not_ambiguous() {
        let l = SendLedger::default();
        l.begin(id("a"), Some(key(1)), request("w1", 1));
        l.failed(&id("a"), &ProviderError::NotAllowed("no".into()));
        assert!(matches!(
            l.lookup(&key(1), &request("w1", 1)),
            Lookup::Answer(Err(SendError::EarlierFailed { maybe_sent: false }))
        ));
    }

    #[test]
    fn a_new_session_reconciles_before_a_replay_can_act() {
        let l = SendLedger::default();
        let w = ws("w1");
        let owner = l.attach(&w);
        l.begin(id("kept"), Some(key(1)), request("w1", 1));
        l.begin(id("failed"), Some(key(2)), request("w1", 2));
        l.begin(id("gone"), Some(key(3)), request("w1", 3));
        let (tx, mut rx) = oneshot::channel();
        l.wait(owner, &id("kept"), tx);
        // The session is replaced: its callers are told, entries stay.
        l.detach(owner);
        assert!(matches!(rx.try_recv(), Ok(Some(Err(SendError::Lost)))));
        l.attach(&w);
        assert!(!l.is_loaded(&w));
        l.reconcile(&w, &[(id("kept"), false), (id("failed"), true)]);
        assert!(l.is_loaded(&w));
        assert!(matches!(
            l.lookup(&key(1), &request("w1", 1)),
            Lookup::Pending(_)
        ));
        assert!(matches!(
            l.lookup(&key(2), &request("w1", 2)),
            Lookup::Answer(Err(SendError::EarlierFailed { maybe_sent: true }))
        ));
        assert!(matches!(
            l.lookup(&key(3), &request("w1", 3)),
            Lookup::Answer(Err(SendError::Lost))
        ));
    }

    #[test]
    fn removing_a_workspace_makes_its_entries_evictable() {
        let l = SendLedger::default();
        let w = ws("w1");
        let owner = l.attach(&w);
        l.begin(id("p"), Some(key(1)), request("w1", 1));
        l.begin(id("f"), Some(key(2)), request("w1", 2));
        l.begin(id("other"), Some(key(3)), request("w2", 3));
        l.failed(&id("f"), &ProviderError::Other("net".into()));
        let (tx, mut rx) = oneshot::channel();
        l.wait(owner, &id("p"), tx);
        l.reconcile(&w, &[(id("p"), false), (id("f"), true)]);
        assert!(l.is_loaded(&w));
        l.forget_workspace(&w);
        assert!(matches!(rx.try_recv(), Ok(Some(Err(SendError::Lost)))));
        assert!(!l.is_loaded(&w));
        assert!(l.unsettled(&w).is_empty());
        assert!(matches!(
            l.lookup(&key(1), &request("w1", 1)),
            Lookup::Answer(Err(SendError::Lost))
        ));
        assert!(matches!(
            l.lookup(&key(2), &request("w1", 2)),
            Lookup::Answer(Err(SendError::Lost))
        ));
        // Another workspace is untouched.
        assert!(matches!(
            l.lookup(&key(3), &request("w2", 3)),
            Lookup::Pending(_)
        ));
        // The settled entries count towards eviction now.
        let g = l.lock();
        assert_eq!(g.entries.iter().filter(|e| e.evictable()).count(), 2);
    }
}
