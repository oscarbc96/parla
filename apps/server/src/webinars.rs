//! The throttled frames of webinars (P 9.5.5): `call_audience`,
//! `call_question_votes` and `call_reactions` go out at most once a second
//! per call. Nothing ticks: a change marks its call, and one task sleeps
//! until the earliest call that may send again (absent when none waits).
//! Everything lives in memory and goes with the call.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use parla_protocol::{CallGuestFrame, Ephemeral};
use tokio::sync::Notify;

use crate::realtime::{BusMessage, WsKey};
use crate::state::AppState;
use crate::store::{EventRow, sql};

/// The smallest gap between two frames of one kind of one call.
pub const THROTTLE_US: u64 = 1_000_000;
/// Distinct emoji summed per call and second; more are dropped until the
/// next frame.
pub const MAX_EMOJI: usize = 64;
/// Question ids whose counts wait per call (a call takes 200 questions).
const MAX_VOTES: usize = 256;

type Key = (String, String);

/// One kind of frame of one call: when it last went, and whether it waits.
#[derive(Clone, Copy, Debug, Default)]
struct Lane {
    last_us: Option<u64>,
    pending: bool,
}

impl Lane {
    fn due(&self, now: u64) -> u64 {
        self.last_us.map_or(now, |l| (l + THROTTLE_US).max(now))
    }
}

#[derive(Default)]
struct Buf {
    /// The workspace of the call, for the frames.
    ws: String,
    audience: Lane,
    /// The numbers the last `call_audience` carried.
    sent: Option<(u32, u32)>,
    votes: Lane,
    questions: BTreeSet<String>,
    reactions: Lane,
    counts: BTreeMap<String, u32>,
    /// The deadline this call has in the set, if any.
    armed: Option<u64>,
}

#[derive(Default)]
struct Inner {
    calls: HashMap<Key, Buf>,
    deadlines: BTreeSet<(u64, String, String)>,
}

impl Inner {
    fn arm(&mut self, key: &Key, at: u64) -> bool {
        let Some(b) = self.calls.get_mut(key) else {
            return false;
        };
        if b.armed.is_some_and(|a| a <= at) {
            return false;
        }
        if let Some(old) = b.armed.take() {
            self.deadlines.remove(&(old, key.0.clone(), key.1.clone()));
        }
        b.armed = Some(at);
        self.deadlines.insert((at, key.0.clone(), key.1.clone()));
        true
    }
}

/// What one call sends now.
#[derive(Debug, Default)]
struct Flush {
    org: String,
    ws: String,
    call: String,
    audience: bool,
    questions: Vec<String>,
    counts: BTreeMap<String, u32>,
}

/// The throttle of every webinar of the process.
#[derive(Default)]
pub struct Webinars {
    inner: Mutex<Inner>,
    wake: Notify,
    started: std::sync::Once,
    app: OnceLock<Weak<AppState>>,
    clock: OnceLock<Arc<dyn crate::store::Clock>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Webinars {
    /// Wires the server in (once, when it starts).
    pub fn attach(&self, app: Weak<AppState>, clock: Arc<dyn crate::store::Clock>) {
        let _ = self.app.set(app);
        let _ = self.clock.set(clock);
    }

    fn now(&self) -> u64 {
        self.clock.get().map_or(0, |c| c.now_us())
    }

    /// Calls waiting for a frame (for tests and the perf note).
    pub fn pending(&self) -> usize {
        lock(&self.inner).deadlines.len()
    }

    /// Calls this throttle remembers.
    pub fn tracked(&self) -> usize {
        lock(&self.inner).calls.len()
    }

    fn mark(self: &Arc<Self>, org: &str, ws: &str, call: &str, f: impl FnOnce(&mut Buf)) {
        let now = self.now();
        let key = (org.to_owned(), call.to_owned());
        let woke = {
            let mut g = lock(&self.inner);
            let b = g.calls.entry(key.clone()).or_default();
            if b.ws.is_empty() {
                b.ws = ws.to_owned();
            }
            f(b);
            let due = [&b.audience, &b.votes, &b.reactions]
                .into_iter()
                .filter(|l| l.pending)
                .map(|l| l.due(now))
                .min();
            due.is_some_and(|at| g.arm(&key, at))
        };
        self.start();
        if woke {
            self.wake.notify_one();
        }
    }

    /// The audience of a webinar may have changed (attendees came, went or
    /// raised a hand). `ws` may be empty when unknown: it is read then.
    pub fn audience(self: &Arc<Self>, org: &str, ws: &str, call: &str) {
        self.mark(org, ws, call, |b| b.audience.pending = true);
    }

    /// A question's vote count changed.
    pub fn vote(self: &Arc<Self>, org: &str, ws: &str, call: &str, question: &str) {
        self.mark(org, ws, call, |b| {
            if b.questions.len() < MAX_VOTES || b.questions.contains(question) {
                b.questions.insert(question.to_owned());
            }
            b.votes.pending = true;
        });
    }

    /// An attendee reacted: summed per emoji until the next frame.
    pub fn reaction(self: &Arc<Self>, org: &str, ws: &str, call: &str, emoji: &str) {
        self.mark(org, ws, call, |b| {
            if b.counts.len() < MAX_EMOJI || b.counts.contains_key(emoji) {
                *b.counts.entry(emoji.to_owned()).or_default() += 1;
            }
            b.reactions.pending = true;
        });
    }

    /// The call ended or went away: what it held goes.
    pub fn forget(&self, org: &str, call: &str) {
        let mut g = lock(&self.inner);
        if let Some(b) = g.calls.remove(&(org.to_owned(), call.to_owned()))
            && let Some(at) = b.armed
        {
            g.deadlines.remove(&(at, org.to_owned(), call.to_owned()));
        }
    }

    /// After a commit: webinars whose audience changed are marked, ended
    /// calls are forgotten.
    pub fn after_commit(self: &Arc<Self>, org: &str, audience: &[String], events: &[EventRow]) {
        for e in events {
            if e.kind == "call_ended"
                && let Some(call) = e.payload["call"].as_str()
            {
                self.forget(org, call);
            }
        }
        for call in audience {
            self.audience(org, "", call);
        }
    }

    /// Whether the audience numbers differ from the ones last sent; records
    /// them when they do.
    fn changed(&self, org: &str, call: &str, now: (u32, u32)) -> bool {
        let mut g = lock(&self.inner);
        let Some(b) = g.calls.get_mut(&(org.to_owned(), call.to_owned())) else {
            return true;
        };
        if b.sent == Some(now) {
            return false;
        }
        b.sent = Some(now);
        true
    }

    /// Takes what is due now and re-arms what must wait.
    fn take_due(&self) -> Vec<Flush> {
        let now = self.now();
        let mut out = vec![];
        let mut g = lock(&self.inner);
        while let Some(first) = g.deadlines.first().cloned() {
            if first.0 > now {
                break;
            }
            g.deadlines.pop_first();
            let key = (first.1, first.2);
            let Some(b) = g.calls.get_mut(&key) else {
                continue;
            };
            b.armed = None;
            let mut f = Flush {
                org: key.0.clone(),
                ws: b.ws.clone(),
                call: key.1.clone(),
                ..Flush::default()
            };
            if b.audience.pending && b.audience.due(now) <= now {
                b.audience = Lane {
                    last_us: Some(now),
                    pending: false,
                };
                f.audience = true;
            }
            if b.votes.pending && b.votes.due(now) <= now {
                b.votes = Lane {
                    last_us: Some(now),
                    pending: false,
                };
                f.questions = std::mem::take(&mut b.questions).into_iter().collect();
            }
            if b.reactions.pending && b.reactions.due(now) <= now {
                b.reactions = Lane {
                    last_us: Some(now),
                    pending: false,
                };
                f.counts = std::mem::take(&mut b.counts);
            }
            let next = [&b.audience, &b.votes, &b.reactions]
                .into_iter()
                .filter(|l| l.pending)
                .map(|l| l.due(now))
                .min();
            if let Some(at) = next {
                g.arm(&key, at);
            }
            out.push(f);
        }
        out
    }

    fn next_deadline(&self) -> Option<u64> {
        lock(&self.inner).deadlines.first().map(|d| d.0)
    }

    /// Runs the one deadline until the process ends (started on first use,
    /// inside a Tokio runtime).
    fn start(self: &Arc<Self>) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let me = self.clone();
        self.started.call_once(move || {
            rt.spawn(async move {
                loop {
                    match me.next_deadline() {
                        None => me.wake.notified().await,
                        Some(at) => {
                            let d = std::time::Duration::from_micros(at.saturating_sub(me.now()));
                            tokio::select! {
                                () = me.wake.notified() => {}
                                () = tokio::time::sleep(d) => {}
                            }
                        }
                    }
                    let due = me.take_due();
                    if due.is_empty() {
                        continue;
                    }
                    let Some(st) = me.app.get().and_then(Weak::upgrade) else {
                        continue;
                    };
                    for f in due {
                        let (st, me) = (st.clone(), me.clone());
                        tokio::spawn(async move { me.deliver(&st, f).await });
                    }
                }
            });
        });
    }

    async fn deliver(&self, st: &AppState, f: Flush) {
        let Some(ctx) = st.org_by_id(&f.org) else {
            return;
        };
        if f.audience {
            let call = f.call.clone();
            match st
                .read(&ctx, move |s| sql(s).call_audience_notice(&call))
                .await
            {
                Ok(Some(n)) => {
                    if self.changed(&f.org, &f.call, (n.attendees, n.hands)) {
                        st.bus.publish(BusMessage::Ephemeral {
                            key: WsKey {
                                org: f.org.clone(),
                                ws: n.workspace.clone(),
                            },
                            audience: n.members,
                            exclude: None,
                            event: Ephemeral::CallAudience {
                                call: f.call.clone(),
                                conversation: n.conversation,
                                attendees: n.attendees,
                                hands: n.hands,
                            },
                        });
                        st.guests.send_to_call(
                            &f.org,
                            &f.call,
                            crate::guests::frame(&CallGuestFrame::Audience {
                                call: f.call.clone(),
                                attendees: n.attendees,
                            }),
                        );
                    }
                }
                Ok(None) => {
                    self.forget(&f.org, &f.call);
                    return;
                }
                Err(_) => {}
            }
        }
        if f.questions.is_empty() && f.counts.is_empty() {
            return;
        }
        let call = f.call.clone();
        let Ok(Some((ws, _, people))) = st.read(&ctx, move |s| sql(s).call_people(&call)).await
        else {
            return;
        };
        let ws = if f.ws.is_empty() { ws } else { f.ws.clone() };
        let members: Vec<String> = people
            .all()
            .filter(|u| !u.starts_with("guest:"))
            .cloned()
            .collect();
        let key = WsKey {
            org: f.org.clone(),
            ws,
        };
        if !f.questions.is_empty() {
            let (call, ids) = (f.call.clone(), f.questions.clone());
            if let Ok(votes) = st
                .read(&ctx, move |s| sql(s).call_question_votes(&call, &ids))
                .await
                && !votes.is_empty()
            {
                st.bus.publish(BusMessage::Ephemeral {
                    key: key.clone(),
                    audience: members.clone(),
                    exclude: None,
                    event: Ephemeral::CallQuestionVotes {
                        call: f.call.clone(),
                        votes: votes.clone(),
                    },
                });
                st.guests.send_to_call(
                    &f.org,
                    &f.call,
                    crate::guests::frame(&CallGuestFrame::QuestionVotes { votes }),
                );
            }
        }
        if !f.counts.is_empty() {
            st.bus.publish(BusMessage::Ephemeral {
                key,
                audience: members,
                exclude: None,
                event: Ephemeral::CallReactions {
                    call: f.call.clone(),
                    counts: f.counts.clone(),
                    ts: st.clock.now_us(),
                },
            });
            st.guests.send_to_call(
                &f.org,
                &f.call,
                crate::guests::frame(&CallGuestFrame::Reactions { counts: f.counts }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ManualClock;

    fn hub() -> (Arc<Webinars>, Arc<ManualClock>) {
        let clock = Arc::new(ManualClock::new(10_000_000));
        let w = Arc::new(Webinars::default());
        w.attach(Weak::new(), clock.clone());
        (w, clock)
    }

    #[test]
    fn a_call_sends_at_most_once_a_second_and_sums_reactions() {
        let (w, clock) = hub();
        // The first change is due at once.
        w.reaction("o", "ws", "c", "👏");
        w.reaction("o", "ws", "c", "👏");
        w.reaction("o", "ws", "c", "🎉");
        let due = w.take_due();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].counts.get("👏"), Some(&2));
        assert_eq!(due[0].counts.get("🎉"), Some(&1));
        assert_eq!(w.pending(), 0, "nothing waits after a send");
        // Within the second: armed for its end, not sent.
        clock.advance(300_000);
        w.reaction("o", "ws", "c", "👏");
        w.audience("o", "ws", "c");
        assert!(w.take_due().iter().all(|f| f.counts.is_empty()));
        assert_eq!(w.next_deadline(), Some(10_000_000 + THROTTLE_US));
        clock.advance(700_000);
        let due = w.take_due();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].counts.get("👏"), Some(&1));
        // The audience lane had never sent: it went with the first pass.
        assert_eq!(w.pending(), 0);
    }

    #[test]
    fn votes_coalesce_and_an_ended_call_is_forgotten() {
        let (w, clock) = hub();
        w.vote("o", "ws", "c", "q1");
        let first = w.take_due();
        assert_eq!(first[0].questions, vec!["q1".to_owned()]);
        clock.advance(100_000);
        for q in ["q1", "q2", "q1"] {
            w.vote("o", "ws", "c", q);
        }
        clock.advance(900_000);
        let due = w.take_due();
        assert_eq!(due[0].questions, vec!["q1".to_owned(), "q2".to_owned()]);
        w.vote("o", "ws", "c", "q3");
        assert_eq!(w.tracked(), 1);
        w.forget("o", "c");
        assert_eq!((w.tracked(), w.pending()), (0, 0));
    }

    #[test]
    fn audience_frames_go_only_when_a_number_changed() {
        let (w, _) = hub();
        w.audience("o", "ws", "c");
        assert!(w.changed("o", "c", (3, 1)));
        assert!(!w.changed("o", "c", (3, 1)));
        assert!(w.changed("o", "c", (4, 1)));
    }
}
