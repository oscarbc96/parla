//! The webinar signals of one call (protocol §9.5.5): from the event socket's
//! frames to the stream the call's app follows.
//!
//! `call_role` is sent once and is not in the event log, so a role change is
//! missed when the event socket is down at that moment or when the reader is
//! too far behind. The media link does not notice: it stays up. After such a
//! gap the stream asks the server for the call again (`GET /calls/{id}`,
//! which names everyone on stage) and hands the role on as the frame would
//! have been.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use domain::{CallRole, CallSignal, ProviderError};
use futures::StreamExt as _;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use tokio::sync::mpsc;

use crate::realtime::{backoff, jitter_sample};
use crate::runtime::Runtime;

/// Frames queued for one call at most; past it they are dropped.
const QUEUE: usize = 256;
/// How long one read of the role may take.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Failed reads after which the person is taken off the stage until the role
/// is known: nobody keeps a microphone or camera on for a role they may have
/// lost.
const OFF_STAGE_AFTER: u32 = 3;

/// The router's end of one call's queue. `None` only wakes the reader.
pub struct SignalTx {
    tx: mpsc::Sender<Option<(String, CallSignal)>>,
    role_missed: Arc<AtomicBool>,
}

pub struct SignalRx {
    rx: mpsc::Receiver<Option<(String, CallSignal)>>,
    role_missed: Arc<AtomicBool>,
}

pub fn queue() -> (SignalTx, SignalRx) {
    let (tx, rx) = mpsc::channel(QUEUE);
    let role_missed = Arc::new(AtomicBool::new(false));
    (
        SignalTx {
            tx,
            role_missed: role_missed.clone(),
        },
        SignalRx { rx, role_missed },
    )
}

impl SignalTx {
    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub fn send(&self, call: &str, e: &CallSignal) {
        if self
            .tx
            .try_send(Some((call.to_owned(), e.clone())))
            .is_err()
        {
            log::warn!("native calls: a webinar frame was dropped (queue full)");
            if matches!(e, CallSignal::Role { .. }) {
                self.role_missed();
            }
        }
    }

    /// A role change may have passed unseen.
    pub fn role_missed(&self) {
        self.role_missed.store(true, Ordering::Release);
        // A full queue wakes the reader by itself.
        let _ = self.tx.try_send(None);
    }
}

/// The person's role as the server has it; `None`: not a webinar.
pub type RoleAnswer = Result<Option<CallRole>, ProviderError>;
/// Asks the server for the person's role in the call.
pub type ReadRole = Arc<dyn Fn() -> BoxFuture<'static, RoleAnswer> + Send + Sync>;

/// Who follows which call, and how their role is read again.
pub struct Follower {
    pub call: String,
    pub me: String,
    pub read: ReadRole,
    pub rt: Arc<dyn Runtime>,
}

struct Following {
    who: Follower,
    queue: SignalRx,
    /// The role is being read again.
    reading: Option<BoxFuture<'static, RoleAnswer>>,
    failed: u32,
}

/// The signals of the follower's call.
pub fn signals_of(who: Follower, queue: SignalRx) -> BoxStream<'static, CallSignal> {
    let start = Following {
        who,
        queue,
        reading: None,
        failed: 0,
    };
    futures::stream::unfold(start, |mut f| async move {
        let s = f.next().await?;
        Some((s, f))
    })
    .boxed()
}

impl Following {
    async fn next(&mut self) -> Option<CallSignal> {
        loop {
            // Only once the queue is empty: what waits in it is older than
            // the answer, and must not be applied after it.
            if self.reading.is_none()
                && self.queue.rx.is_empty()
                && self.queue.role_missed.swap(false, Ordering::AcqRel)
            {
                self.failed = 0;
                self.reading = Some(self.read());
            }
            let answer = tokio::select! {
                biased;
                m = self.queue.rx.recv() => {
                    if let Some((call, s)) = m?
                        && call == self.who.call
                    {
                        if matches!(&s, CallSignal::Role { user, .. } if **user == *self.who.me) {
                            // Newer than what is being read.
                            self.reading = None;
                        }
                        return Some(s);
                    }
                    continue;
                }
                r = settled(&mut self.reading) => r,
            };
            self.reading = None;
            match answer {
                Ok(Some(role)) => return Some(self.role(role)),
                Ok(None) => {}
                Err(e) => {
                    self.failed += 1;
                    let refused = matches!(
                        e,
                        ProviderError::SessionExpired | ProviderError::NotAllowed(_)
                    );
                    if !refused {
                        self.reading = Some(self.read());
                    }
                    if refused || self.failed == OFF_STAGE_AFTER {
                        log::warn!(
                            "native calls: the webinar role is unknown ({}), off the stage",
                            e.kind()
                        );
                        return Some(self.role(CallRole::Attendee));
                    }
                }
            }
        }
    }

    fn role(&self, role: CallRole) -> CallSignal {
        CallSignal::Role {
            user: self.who.me.as_str().into(),
            role,
            by: None,
        }
    }

    /// One read, after a growing wait when the last one failed.
    fn read(&self) -> BoxFuture<'static, RoleAnswer> {
        let (read, rt, failed) = (self.who.read.clone(), self.who.rt.clone(), self.failed);
        Box::pin(async move {
            if failed > 0 {
                rt.sleep(backoff(failed - 1, jitter_sample(failed))).await;
            }
            let late = rt.sleep(READ_TIMEOUT);
            tokio::select! {
                biased;
                r = read() => r,
                () = late => Err(ProviderError::Network("no answer".into())),
            }
        })
    }
}

/// The answer of the read in progress; never, without one.
async fn settled<T>(f: &mut Option<BoxFuture<'static, T>>) -> T {
    match f {
        Some(f) => f.await,
        None => futures::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    /// Backoff waits pass at once; a read's time limit only in `hung`.
    struct Rt {
        hung: bool,
    }

    impl Runtime for Rt {
        fn spawn(&self, fut: BoxFuture<'static, ()>) {
            drop(tokio::spawn(fut));
        }
        fn sleep(&self, after: Duration) -> BoxFuture<'static, ()> {
            if after == READ_TIMEOUT && !self.hung {
                Box::pin(futures::future::pending())
            } else {
                Box::pin(async {})
            }
        }
    }

    struct Rig {
        tx: SignalTx,
        signals: BoxStream<'static, CallSignal>,
        reads: Arc<Mutex<usize>>,
    }

    /// `u3` in the webinar `k1`; the server answers `answers` in order, and
    /// then not at all.
    fn rig(answers: Vec<RoleAnswer>, hung: bool) -> Rig {
        let (tx, rx) = queue();
        let reads = Arc::new(Mutex::new(0));
        let answers = Mutex::new(VecDeque::from(answers));
        let read: ReadRole = {
            let reads = reads.clone();
            Arc::new(move || -> BoxFuture<'static, RoleAnswer> {
                *reads.lock().unwrap() += 1;
                match answers.lock().unwrap().pop_front() {
                    Some(a) => Box::pin(async move { a }),
                    None => Box::pin(futures::future::pending()),
                }
            })
        };
        let who = Follower {
            call: "k1".into(),
            me: "u3".into(),
            read,
            rt: Arc::new(Rt { hung }),
        };
        Rig {
            tx,
            signals: signals_of(who, rx),
            reads,
        }
    }

    fn role(user: &str, role: CallRole, by: Option<&str>) -> CallSignal {
        CallSignal::Role {
            user: user.into(),
            role,
            by: by.map(Into::into),
        }
    }

    impl Rig {
        async fn next(&mut self) -> CallSignal {
            tokio::time::timeout(Duration::from_secs(5), self.signals.next())
                .await
                .expect("a signal")
                .expect("the stream goes on")
        }

        async fn quiet(&mut self) {
            let n = tokio::time::timeout(Duration::from_millis(50), self.signals.next()).await;
            assert!(n.is_err(), "{n:?}");
        }
    }

    fn lost() -> RoleAnswer {
        Err(ProviderError::Network("down".into()))
    }

    #[tokio::test]
    async fn a_role_that_changed_during_a_gap_is_read_from_the_call() {
        for now in [CallRole::Attendee, CallRole::Panelist, CallRole::Host] {
            let mut r = rig(vec![Ok(Some(now))], false);
            r.tx.role_missed();
            assert_eq!(r.next().await, role("u3", now, None));
            r.quiet().await;
            assert_eq!(*r.reads.lock().unwrap(), 1, "read once per gap");
        }
    }

    #[tokio::test]
    async fn without_a_gap_nothing_is_read() {
        let mut r = rig(vec![Ok(Some(CallRole::Attendee))], false);
        let live = role("u3", CallRole::Panelist, Some("u1"));
        r.tx.send("k1", &live);
        assert_eq!(r.next().await, live);
        r.quiet().await;
        assert_eq!(*r.reads.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn frames_from_before_the_gap_come_before_the_role_read_after_it() {
        let mut r = rig(vec![Ok(Some(CallRole::Attendee))], false);
        let old = role("u3", CallRole::Host, Some("u1"));
        r.tx.send("k1", &old);
        r.tx.role_missed();
        assert_eq!(r.next().await, old);
        assert_eq!(r.next().await, role("u3", CallRole::Attendee, None));
    }

    #[tokio::test]
    async fn a_dropped_role_frame_is_made_up_for() {
        let mut r = rig(vec![Ok(Some(CallRole::Attendee))], false);
        let filler = CallSignal::Audience {
            attendees: 1,
            hands: 0,
        };
        for _ in 0..QUEUE {
            r.tx.send("k1", &filler);
        }
        r.tx.send("k1", &role("u3", CallRole::Attendee, Some("u1")));
        for _ in 0..QUEUE {
            assert_eq!(r.next().await, filler);
        }
        assert_eq!(r.next().await, role("u3", CallRole::Attendee, None));
    }

    #[tokio::test]
    async fn a_live_change_wins_over_a_read_that_has_no_answer_yet() {
        let mut r = rig(vec![], false);
        r.tx.role_missed();
        r.quiet().await;
        assert_eq!(*r.reads.lock().unwrap(), 1);
        let live = role("u3", CallRole::Panelist, Some("u1"));
        r.tx.send("k1", &live);
        assert_eq!(r.next().await, live);
        r.quiet().await;
    }

    #[tokio::test]
    async fn a_failed_read_is_tried_again() {
        let mut r = rig(vec![lost(), lost(), Ok(Some(CallRole::Host))], false);
        r.tx.role_missed();
        assert_eq!(r.next().await, role("u3", CallRole::Host, None));
        assert_eq!(*r.reads.lock().unwrap(), 3);
    }

    #[tokio::test]
    async fn a_role_that_cannot_be_read_takes_the_person_off_the_stage() {
        let mut r = rig(
            vec![lost(), lost(), lost(), lost(), Ok(Some(CallRole::Panelist))],
            false,
        );
        r.tx.role_missed();
        assert_eq!(r.next().await, role("u3", CallRole::Attendee, None));
        // It goes on asking: back on stage once the server answers.
        assert_eq!(r.next().await, role("u3", CallRole::Panelist, None));
    }

    #[tokio::test]
    async fn a_server_that_never_answers_takes_the_person_off_the_stage() {
        let mut r = rig(vec![], true);
        r.tx.role_missed();
        assert_eq!(r.next().await, role("u3", CallRole::Attendee, None));
    }

    #[tokio::test]
    async fn a_refused_read_takes_the_person_off_the_stage_at_once() {
        let mut r = rig(vec![Err(ProviderError::NotAllowed("no".into()))], false);
        r.tx.role_missed();
        assert_eq!(r.next().await, role("u3", CallRole::Attendee, None));
        r.quiet().await;
        assert_eq!(*r.reads.lock().unwrap(), 1);
    }
}
