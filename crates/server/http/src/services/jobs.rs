//! The scheduler (spec 5.6): one loop per job class (urgent,
//! delivery, heavy, housekeeping, text), each sleeping until the earliest due time
//! of its class in the `jobs` table and woken when a job is added or the
//! clock moves. Each class runs a bounded number of jobs at once, so a long
//! export never delays a call ring. There is no tick: an idle server sleeps.
//! How the loops are woken and find the next due job is the `JobSchedule`
//! seam.
//!
//! A running job's lease is extended by a heartbeat until it ends.
//!
//! A job is claimed with a lease, run, then finished; a worker that dies
//! leaves a lapsed lease and the job is claimed again. Failures retry with a
//! growing delay and are dropped after a few attempts. Handlers are
//! idempotent, so a repeated run is harmless. Logs carry ids only.

use std::sync::Arc;
use std::time::Duration;

use parla_server_ext::{BoxFuture, HookContext, JobSchedule, OrgContext, OrgResolver};
use protocol::PostMessage;
use tokio::sync::{Notify, Semaphore};

use crate::http::ApiResult;
use crate::realtime::FanoutLive;
use crate::services::policy;
use crate::state::AppState;
use crate::store::{
    self, Delivery, KIND_REMINDER, KIND_SCHEDULED, KindFilter, LEASE_US, LiveRef, Perms, Storage,
    TrimPolicy, files_of, sql,
};

type Org = OrgContext<dyn Storage>;

const HOUR_US: u64 = 3_600_000_000;
const EVENT_LOG_MAX_AGE_US: u64 = 30 * 24 * HOUR_US;

/// Housekeeping jobs: kind, and how often each runs.
const HOUSEKEEPING: &[(&str, u64)] = &[
    ("hk_events", HOUR_US),
    ("hk_idempotency", HOUR_US),
    ("hk_orphans", HOUR_US),
    ("hk_retention", HOUR_US),
    ("hk_file_text", HOUR_US),
];

/// The class a job kind runs in; each class has its own loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobClass {
    Urgent,
    Delivery,
    Heavy,
    Housekeeping,
    /// Reading the text out of uploaded files: one at a time, so a burst of
    /// uploads never takes a slot from exports and workflow runs.
    Text,
}

/// Kinds of each class; every other kind (the `hk_*` kinds and any kind of a
/// newer binary) is housekeeping.
const URGENT: &[&str] = &[
    store::KIND_RING,
    store::KIND_IDLE,
    KIND_SCHEDULED,
    KIND_REMINDER,
    store::KIND_IDLE_AWAY,
    store::KIND_GUEST_EXPIRE,
    store::KIND_WAIT,
    store::KIND_EXPORT_SCHEDULE,
    store::KIND_SAVED_DUE,
    store::KIND_LIST_DUE,
    store::KIND_POLL_CLOSE,
];
const DELIVERY: &[&str] = &[
    store::KIND_PUSH,
    store::KIND_EMAIL,
    crate::auth::smtp::KIND_MAIL,
    store::KIND_SUB_DELIVERY,
];
const HEAVY: &[&str] = &[
    crate::archive::job::KIND,
    store::KIND_LIST_IMPORT,
    store::KIND_WF_RUN,
    store::KIND_WF_SCHEDULE,
    store::KIND_PURGE,
];
const TEXT: &[&str] = &[store::KIND_FILE_TEXT];

impl JobClass {
    pub const ALL: [JobClass; 5] = [
        JobClass::Urgent,
        JobClass::Delivery,
        JobClass::Heavy,
        JobClass::Housekeeping,
        JobClass::Text,
    ];

    pub fn of(kind: &str) -> Self {
        if URGENT.contains(&kind) {
            Self::Urgent
        } else if DELIVERY.contains(&kind) {
            Self::Delivery
        } else if HEAVY.contains(&kind) {
            Self::Heavy
        } else if TEXT.contains(&kind) {
            Self::Text
        } else {
            Self::Housekeeping
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Urgent => "urgent",
            Self::Delivery => "delivery",
            Self::Heavy => "heavy",
            Self::Housekeeping => "housekeeping",
            Self::Text => "text",
        }
    }

    pub fn from_name(n: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == n)
    }

    /// Jobs of this class that run at the same time.
    pub fn concurrency(self) -> usize {
        match self {
            Self::Urgent => 4,
            Self::Delivery => 4,
            Self::Heavy => 2,
            Self::Housekeeping => 1,
            Self::Text => 1,
        }
    }
}

/// Kinds of every class but housekeeping.
static KNOWN: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
    URGENT
        .iter()
        .chain(DELIVERY)
        .chain(HEAVY)
        .chain(TEXT)
        .copied()
        .collect()
});

impl JobClass {
    fn run_with_filter<T>(self, f: impl FnOnce(&KindFilter) -> T) -> T {
        match self {
            Self::Urgent => f(&KindFilter::In(URGENT)),
            Self::Delivery => f(&KindFilter::In(DELIVERY)),
            Self::Heavy => f(&KindFilter::In(HEAVY)),
            Self::Text => f(&KindFilter::In(TEXT)),
            Self::Housekeeping => f(&KindFilter::NotIn(&KNOWN)),
        }
    }
}

/// The wait before a failed storage lookup is repeated, doubling up to the
/// ceiling. The timer exists only after an error; an idle loop has none.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// How often a running job's lease is extended. `LEASE_US` is three times it,
/// so two beats can be missed.
const HEARTBEAT: Duration = Duration::from_secs(20);
const HEARTBEAT_US: u64 = 20_000_000;

/// What the schedule remembers of one organisation for one class.
struct OrgDue {
    /// The earliest due time of the class's jobs, as last read.
    next: Option<u64>,
    /// Must be read again (a notice, or a job of it was just picked).
    stale: bool,
    /// Counts notices: a read that began before a notice must not clear it.
    notices: u64,
    /// Its storage failed: skipped until the retry wake.
    backing_off: bool,
    delay: Duration,
}

#[derive(Default)]
struct ClassDue {
    orgs: std::collections::HashMap<String, OrgDue>,
    /// The organisation served last: the next one starts after it.
    last: Option<String>,
}

/// The built-in [`JobSchedule`]: the organisations the resolver serves (the
/// one of the data directory for the built-in resolver), their job tables, and
/// in-process wake-ups. It keeps the next due time of each organisation and
/// class in memory (one entry per organisation served), refreshed when the
/// organisation is noticed or just ran a job, so a write in one organisation
/// does not query the others. Ready organisations take turns; one whose
/// storage fails is skipped with its own backoff.
pub struct LocalSchedule {
    resolver: Arc<dyn OrgResolver<dyn Storage>>,
    clock: Arc<dyn store::Clock>,
    wakers: [Arc<Notify>; 5],
    state: Arc<std::sync::Mutex<[ClassDue; 5]>>,
    retry: std::sync::Mutex<(Duration, Duration)>,
    /// Test hook: runs after an organisation's next-due was read, before the
    /// result is stored.
    after_read: std::sync::Mutex<Option<AfterRead>>,
}

type AfterRead = Arc<dyn Fn(&str) + Send + Sync>;

impl LocalSchedule {
    #[doc(hidden)]
    pub fn set_after_read(&self, f: AfterRead) {
        *self.after_read.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
    }

    pub fn new(resolver: Arc<dyn OrgResolver<dyn Storage>>, clock: Arc<dyn store::Clock>) -> Self {
        Self {
            resolver,
            clock,
            wakers: std::array::from_fn(|_| Arc::new(Notify::new())),
            state: Arc::new(std::sync::Mutex::new(std::array::from_fn(|_| {
                ClassDue::default()
            }))),
            retry: std::sync::Mutex::new((RETRY_FIRST, RETRY_MAX)),
            after_read: std::sync::Mutex::new(None),
        }
    }

    fn stale(&self, org: &str, only: Option<JobClass>) {
        let mut g = self.state.lock().unwrap_or_else(|p| p.into_inner());
        for (i, c) in g.iter_mut().enumerate() {
            if only.is_some_and(|k| k as usize != i) {
                continue;
            }
            if let Some(e) = c.orgs.get_mut(org) {
                e.stale = true;
                e.notices += 1;
            }
        }
        drop(g);
        for (i, w) in self.wakers.iter().enumerate() {
            if only.is_none_or(|k| k as usize == i) {
                w.notify_one();
            }
        }
    }
}

impl JobSchedule for LocalSchedule {
    fn notice(&self, org: &str, _due_us: u64) {
        // Only this organisation is read again, by every class.
        self.stale(org, None);
    }

    fn notice_kind(&self, org: &str, kind: &str, _due_us: u64) {
        self.stale(org, Some(JobClass::of(kind)));
    }

    fn set_retry(&self, first: Duration, max: Duration) {
        *self.retry.lock().unwrap_or_else(|p| p.into_inner()) = (first, max);
    }

    fn next_due<'a>(
        &'a self,
        class: &'a str,
    ) -> BoxFuture<'a, Result<Option<(String, u64)>, String>> {
        Box::pin(async move {
            let Some(class) = JobClass::from_name(class) else {
                return Ok(None);
            };
            let ci = class as usize;
            let mut ids = self.resolver.org_ids();
            ids.sort();
            // Organisations to read: new or stale ones that are not backing off.
            let todo: Vec<(String, u64)> = {
                let mut g = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let c = &mut g[ci];
                c.orgs.retain(|k, _| ids.binary_search(k).is_ok());
                ids.iter()
                    .filter_map(|id| {
                        let e = c.orgs.entry(id.clone()).or_insert(OrgDue {
                            next: None,
                            stale: true,
                            notices: 0,
                            backing_off: false,
                            delay: Duration::ZERO,
                        });
                        (e.stale && !e.backing_off).then(|| (id.clone(), e.notices))
                    })
                    .collect()
            };
            for (id, notices) in todo {
                let Some(org) = self.resolver.resolve_id(&id) else {
                    let mut g = self.state.lock().unwrap_or_else(|p| p.into_inner());
                    g[ci].orgs.remove(&id);
                    continue;
                };
                let due = store::blocking(&org.storage, move |s| {
                    class.run_with_filter(|k| sql(s).next_job_due_in(k))
                })
                .await;
                let hook = self
                    .after_read
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                if let Some(h) = hook {
                    h(&id);
                }
                let mut g = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let Some(e) = g[ci].orgs.get_mut(&id) else {
                    continue;
                };
                match due {
                    Ok(d) => {
                        e.next = d;
                        // A notice that came while reading stays pending.
                        e.stale = e.notices != notices;
                        e.delay = Duration::ZERO;
                    }
                    Err(err) => {
                        // This organisation only: log, skip it, and look at it
                        // again after its own growing delay.
                        eprintln!(
                            "parla-server: the next-due lookup of organisation {id} for {} jobs failed: {err}",
                            class.name()
                        );
                        let (first, max) = *self.retry.lock().unwrap_or_else(|p| p.into_inner());
                        e.delay = if e.delay.is_zero() {
                            first
                        } else {
                            (e.delay * 2).min(max)
                        };
                        e.backing_off = true;
                        let delay = e.delay;
                        drop(g);
                        let (state, waker, id) =
                            (self.state.clone(), self.wakers[ci].clone(), id.clone());
                        tokio::spawn(async move {
                            tokio::time::sleep(delay).await;
                            let mut g = state.lock().unwrap_or_else(|p| p.into_inner());
                            if let Some(e) = g[ci].orgs.get_mut(&id) {
                                e.backing_off = false;
                            }
                            drop(g);
                            waker.notify_one();
                        });
                    }
                }
            }
            let now = self.clock.now_us();
            let mut g = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let c = &mut g[ci];
            // Ready organisations take turns, starting after the last served.
            let start = c
                .last
                .as_ref()
                .and_then(|l| ids.binary_search(l).ok().map(|i| i + 1))
                .unwrap_or(0);
            let ready = (0..ids.len())
                .map(|k| &ids[(start + k) % ids.len()])
                .find(|id| {
                    c.orgs
                        .get(*id)
                        .is_some_and(|e| !e.stale && e.next.is_some_and(|d| d <= now))
                })
                .cloned();
            if let Some(id) = ready {
                let e = c.orgs.get_mut(&id).expect("listed above");
                let due = e.next.unwrap_or(now);
                // It is about to run a job: read it again afterwards.
                e.stale = true;
                c.last = Some(id.clone());
                return Ok(Some((id, due)));
            }
            let best = c
                .orgs
                .iter()
                // An organisation backing off waits for its own retry wake, and
                // a stale one for the read its notice already asked for.
                .filter(|(_, e)| !e.backing_off && !e.stale)
                .filter_map(|(id, e)| e.next.map(|d| (id.clone(), d)))
                .min_by_key(|(_, d)| *d);
            Ok(best)
        })
    }

    fn waker(&self, class: &str) -> Arc<Notify> {
        let i = JobClass::from_name(class).map_or(3, |c| c as usize);
        self.wakers[i].clone()
    }
}

/// Wakes the scheduler loops (through the [`JobSchedule`] seam) and the
/// heartbeats of running jobs.
pub struct Jobs {
    schedule: Arc<dyn JobSchedule>,
    org_id: String,
    clock: Arc<dyn store::Clock>,
    /// Signalled when the clock moved or a job changed: a heartbeat checks
    /// whether a beat is due.
    beat: Notify,
    probe: std::sync::Mutex<Option<Probe>>,
    /// First and longest wait before a failed lookup is repeated.
    retry: std::sync::Mutex<(Duration, Duration)>,
    /// Where `file_text` jobs read files (in process unless the binary
    /// installs its child-process extractor).
    extractor: std::sync::Mutex<Arc<dyn crate::extract::isolate::Extractor>>,
}

/// Runs just before a claimed job's handler; tests use it to hold a job.
pub type Probe = Arc<dyn Fn(&str) -> BoxFuture<'static, ()> + Send + Sync>;

impl Jobs {
    pub fn new(
        schedule: Arc<dyn JobSchedule>,
        org_id: impl Into<String>,
        clock: Arc<dyn store::Clock>,
    ) -> Self {
        Self {
            schedule,
            org_id: org_id.into(),
            clock,
            beat: Notify::new(),
            probe: std::sync::Mutex::new(None),
            retry: std::sync::Mutex::new((RETRY_FIRST, RETRY_MAX)),
            extractor: std::sync::Mutex::new(Arc::new(crate::extract::isolate::InProcess)),
        }
    }

    /// Replaces where files are read for text (the server binary installs the
    /// child-process extractor).
    pub fn set_extractor(&self, e: Arc<dyn crate::extract::isolate::Extractor>) {
        *self.extractor.lock().unwrap() = e;
    }

    pub(crate) fn extractor(&self) -> Arc<dyn crate::extract::isolate::Extractor> {
        self.extractor.lock().unwrap().clone()
    }

    /// A job was added or moved, or the clock changed: look again. The
    /// schedule is told about the process's default organisation (none when
    /// the resolver has no default); prefer [`wake_org`](Self::wake_org) when
    /// the organisation is known.
    pub fn wake(&self) {
        self.wake_at(self.clock.now_us());
    }

    /// A job was added or moved in organisation `org`.
    pub fn wake_org(&self, org: &str) {
        self.schedule.notice(org, self.clock.now_us());
        self.beat.notify_waiters();
    }

    /// A job of `kind` was added or moved in organisation `org`: only the
    /// class of that kind looks again.
    pub fn wake_kind(&self, org: &str, kind: &str) {
        self.schedule.notice_kind(org, kind, self.clock.now_us());
        self.beat.notify_waiters();
    }

    /// [`wake`](Self::wake) for a job known to be due at `due_us`.
    pub fn wake_at(&self, due_us: u64) {
        self.schedule.notice(&self.org_id, due_us);
        self.beat.notify_waiters();
    }

    /// Test hook: `p(kind)` is awaited after a job is claimed, before its
    /// handler runs.
    #[doc(hidden)]
    pub fn set_probe(&self, p: Probe) {
        *self.probe.lock().unwrap() = Some(p);
    }

    /// Test hook: the first and longest wait before a failed lookup is
    /// repeated (one second and one minute otherwise).
    #[doc(hidden)]
    pub fn set_retry_backoff(&self, first: Duration, max: Duration) {
        *self.retry.lock().unwrap() = (first, max);
        self.schedule.set_retry(first, max);
    }

    fn retry_backoff(&self) -> (Duration, Duration) {
        *self.retry.lock().unwrap()
    }

    fn probe(&self) -> Option<Probe> {
        self.probe.lock().unwrap().clone()
    }
}

fn perms_with_presence(st: &AppState, org: &str, role: &str) -> Perms {
    let mut p = policy::perms_for(role);
    p.live = Some(LiveRef(Arc::new(FanoutLive {
        fanout: st.fanout.clone(),
        org: org.to_owned(),
        presence: st.people.presence.clone(),
    })));
    p
}

/// The scheduler: one loop per job class. Runs until the process stops.
pub async fn run_jobs(st: Arc<AppState>) {
    let owner = store::new_id("w_");
    let mut loops = tokio::task::JoinSet::new();
    for class in JobClass::ALL {
        loops.spawn(run_class(st.clone(), class, owner.clone()));
    }
    while loops.join_next().await.is_some() {}
}

/// The loop of one class: sleeps until the next due job of the class (or its
/// waker), claims it when a slot is free, and runs it on its own task, up to
/// the class's concurrency. A slow job of one class never holds up another.
async fn run_class(st: Arc<AppState>, class: JobClass, owner: String) {
    let waker = st.jobs.schedule.waker(class.name());
    let slots = Arc::new(Semaphore::new(class.concurrency()));
    // Organisations whose housekeeping jobs exist (housekeeping loop only).
    // Bounded by the organisations served: an id the resolver no longer knows
    // is dropped.
    let mut seeded: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut retry = st.jobs.retry_backoff().0;
    // Organisations whose seeding failed: skipped until their own delay has
    // passed (a wake then retries them); the others carry on meanwhile.
    let mut seed_retry: std::collections::HashMap<String, (Duration, tokio::time::Instant)> =
        std::collections::HashMap::new();
    loop {
        if class == JobClass::Housekeeping {
            let orgs = st.orgs();
            seeded.retain(|id| orgs.iter().any(|o| &o.org_id == id));
            seed_retry.retain(|id, _| orgs.iter().any(|o| &o.org_id == id));
            let pending: Vec<_> = orgs
                .iter()
                .filter(|o| !seeded.contains(&o.org_id))
                .filter(|o| {
                    seed_retry
                        .get(&o.org_id)
                        .is_none_or(|(_, at)| *at <= tokio::time::Instant::now())
                })
                .collect();
            for org in pending {
                let now = st.clock.now_us();
                let done = store::blocking(&org.storage, move |s| {
                    for (kind, _) in HOUSEKEEPING {
                        sql(s).enqueue_job(kind, now, &serde_json::json!({}), Some(kind))?;
                    }
                    Ok::<_, store::StoreError>(())
                })
                .await;
                match done {
                    Ok(()) => {
                        seeded.insert(org.org_id.clone());
                        seed_retry.remove(&org.org_id);
                    }
                    Err(e) => {
                        // Not seeded: try this organisation again later, the
                        // jobs would never exist. The others are not held up.
                        eprintln!(
                            "parla-server: seeding the housekeeping jobs of organisation {} failed: {e}",
                            org.org_id
                        );
                        let (first, max) = st.jobs.retry_backoff();
                        let delay = seed_retry
                            .get(&org.org_id)
                            .map_or(first, |(d, _)| (*d * 2).min(max));
                        seed_retry.insert(
                            org.org_id.clone(),
                            (delay, tokio::time::Instant::now() + delay),
                        );
                        let w = waker.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(delay).await;
                            w.notify_one();
                        });
                    }
                }
            }
        }
        let next = match st.jobs.schedule.next_due(class.name()).await {
            Ok(n) => {
                retry = st.jobs.retry_backoff().0;
                n
            }
            Err(e) => {
                // A failed lookup is not "nothing due": look again soon.
                eprintln!(
                    "parla-server: the next-due lookup for {} jobs failed: {e}",
                    class.name()
                );
                tokio::select! {
                    _ = waker.notified() => {}
                    _ = tokio::time::sleep(retry) => {}
                }
                retry = (retry * 2).min(st.jobs.retry_backoff().1);
                continue;
            }
        };
        let now = st.clock.now_us();
        match next {
            Some((org_id, t)) if t <= now => {
                // The organisation the schedule names, found through the
                // resolver by id: the job runs against its storage.
                let Some(org) = st.org_by_id(&org_id) else {
                    // Not served (any more): do not spin on it.
                    tokio::select! {
                        _ = waker.notified() => {}
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                    }
                    continue;
                };
                let Ok(slot) = slots.clone().acquire_owned().await else {
                    return;
                };
                let w = owner.clone();
                let claimed = store::blocking(&org.storage, move |s| {
                    class.run_with_filter(|k| sql(s).lease_job_in(&w, LEASE_US, k))
                })
                .await;
                match claimed {
                    Ok(Some(job)) => {
                        let st = st.clone();
                        tokio::spawn(async move {
                            let kind = job.kind.clone();
                            run_claimed(&st, &org, job).await;
                            drop(slot);
                            // Its own next job, or the one it re-armed, may be due:
                            // the organisation's next-due is read again.
                            st.jobs.wake_kind(&org.org_id, &kind);
                        });
                    }
                    Ok(None) => {
                        // Due by the schedule, nothing to claim: do not spin.
                        drop(slot);
                        tokio::select! {
                            _ = waker.notified() => {}
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        }
                    }
                    Err(_) => {
                        // The store failed; do not spin on it.
                        drop(slot);
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
            Some((_, t)) => {
                tokio::select! {
                    _ = waker.notified() => {}
                    _ = tokio::time::sleep(Duration::from_micros(t - now)) => {}
                }
            }
            None => waker.notified().await,
        }
    }
}

/// Stops its task when dropped.
struct StopOnDrop(tokio::task::JoinHandle<()>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Extends the claim on a running job about every `HEARTBEAT`, so a job that
/// outlives `LEASE_US` is not claimed a second time. Ends with the claim, and
/// tells the run (`lost`) when the claim was found to belong to someone else.
/// A failed extension is reported; the next beat tries again.
async fn heartbeat(
    st: Arc<AppState>,
    org: Org,
    id: String,
    claim: String,
    lost: tokio::sync::oneshot::Sender<()>,
) {
    let mut last = st.clock.now_us();
    loop {
        let timed = tokio::select! {
            () = tokio::time::sleep(HEARTBEAT) => true,
            () = st.jobs.beat.notified() => false,
        };
        let now = st.clock.now_us();
        // A nudge (the clock moved) counts only once a beat is due by the clock.
        if !timed && now.saturating_sub(last) < HEARTBEAT_US {
            continue;
        }
        last = now;
        let (i, c) = (id.clone(), claim.clone());
        match store::blocking(&org.storage, move |s| sql(s).extend_lease(&i, &c, LEASE_US)).await {
            Ok(true) => {}
            Ok(false) => {
                let _ = lost.send(());
                return;
            }
            Err(e) => {
                eprintln!("parla-server: job {id}: could not extend its claim: {e}");
            }
        }
    }
}

/// Runs a claimed job with its heartbeat, then finishes or fails it. When the
/// heartbeat finds the claim gone (another run took the job over), this run
/// is dropped where it stands and finalises nothing.
async fn run_claimed(st: &Arc<AppState>, org: &Org, job: store::Job) {
    let (lost_tx, lost_rx) = tokio::sync::oneshot::channel();
    let _beat = StopOnDrop(tokio::spawn(heartbeat(
        st.clone(),
        org.clone(),
        job.id.clone(),
        job.claim.clone(),
        lost_tx,
    )));
    let (id, kind) = (job.id.clone(), job.kind.clone());
    tokio::select! {
        _ = run_one(st, org, job) => {}
        Ok(()) = lost_rx => {
            eprintln!("parla-server: job {id} ({kind}) lost its claim; this run stops without finishing it");
        }
    }
}

/// Runs a claimed job. False when the store itself failed.
async fn run_one(st: &Arc<AppState>, org: &Org, job: store::Job) -> bool {
    // With outbound delivery left out of this process, its outbound job kinds
    // wait (an hour at a time) for a process that runs them.
    if matches!(
        job.kind.as_str(),
        store::KIND_SUB_DELIVERY | crate::store::KIND_PUSH
    ) && !st.seams.parts.contains(crate::seams::Part::Delivery)
    {
        let (id, claim, due) = (
            job.id.clone(),
            job.claim.clone(),
            st.clock.now_us() + HOUR_US,
        );
        return store::blocking(&org.storage, move |s| {
            sql(s).reschedule_job(&id, &claim, due)
        })
        .await
        .is_ok();
    }
    // A job of a deleted workspace waits (an hour at a time) until the
    // workspace is restored, or purged along with what the job was about.
    let (kind, payload) = (job.kind.clone(), job.payload.clone());
    let held = store::blocking(&org.storage, move |s| {
        sql(s).job_in_deleted_workspace(&kind, &payload)
    })
    .await;
    if held.unwrap_or(false) {
        let (id, claim, due) = (
            job.id.clone(),
            job.claim.clone(),
            st.clock.now_us() + HOUR_US,
        );
        return store::blocking(&org.storage, move |s| {
            sql(s).reschedule_job(&id, &claim, due)
        })
        .await
        .is_ok();
    }
    if let Some(p) = st.jobs.probe() {
        p(&job.kind).await;
    }
    let result = handle(st, org, &job).await;
    crate::ops::metrics::job_ran(result.is_err());
    let id = job.id.clone();
    match result {
        Ok(()) => {
            let claim = job.claim.clone();
            store::blocking(&org.storage, move |s| sql(s).finish_job(&id, &claim))
                .await
                .is_ok()
        }
        Err(e) => {
            eprintln!(
                "parla-server: job {} ({}) failed on attempt {}: {}",
                job.id,
                job.kind,
                job.attempts,
                e.code().as_str()
            );
            let (id, kind, payload) = (job.id.clone(), job.kind.clone(), job.payload.clone());
            let (claim, msg) = (job.claim.clone(), e.code().as_str().to_owned());
            let _ = st
                .commit(org, move |s| {
                    let out = sql(s).fail_job(&id, &claim, &msg)?;
                    if out == store::JobFailure::Dropped && kind == KIND_SCHEDULED {
                        let sid = payload["id"].as_str().unwrap_or_default().to_owned();
                        return sql(s).fail_scheduled(&sid, "sending kept failing");
                    }
                    Ok(store::Committed {
                        value: (),
                        events: vec![],
                        replayed: false,
                        job_armed: false,
                        ended_access: vec![],
                        audience: vec![],
                        actions: vec![],
                    })
                })
                .await;
            true
        }
    }
}

async fn handle(st: &Arc<AppState>, org: &Org, job: &store::Job) -> store::Result<()> {
    let org_id = org.org_id.clone();
    let payload_id = job.payload["id"].as_str().unwrap_or_default().to_owned();
    match job.kind.as_str() {
        KIND_SCHEDULED => {
            if st.has_hooks() && !scheduled_hooks(st, org, &payload_id).await? {
                // Vetoed: marked failed, the author told by `scheduled_changed`.
                return Ok(());
            }
            let st2 = st.clone();
            let r = st
                .commit(org, move |s| {
                    sql(s).deliver_scheduled(&payload_id, &|role| {
                        perms_with_presence(&st2, &org_id, role)
                    })
                })
                .await?;
            let _: Delivery = r.value;
        }
        crate::store::KIND_PUSH => {
            crate::push::run(st, org, job).await?;
        }
        store::KIND_GUEST_EXPIRE => {
            // The end date of a guest account: the person leaves the workspace.
            let (ws, user) = (
                job.payload["workspace"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                job.payload["user"].as_str().unwrap_or_default().to_owned(),
            );
            st.commit(org, move |s| sql(s).fire_guest_expiry(&ws, &user))
                .await?;
        }
        store::KIND_WAIT => {
            // An unanswered call guest is denied; its socket is told.
            let (call, guest) = (
                job.payload["call"].as_str().unwrap_or_default().to_owned(),
                job.payload["guest"].as_str().unwrap_or_default().to_owned(),
            );
            let (g, c) = (guest.clone(), call.clone());
            let denied = st
                .commit(org, move |s| sql(s).expire_waiting_guest(&c, &g))
                .await?
                .value;
            if denied.is_some() {
                st.guests.denied(&org.org_id, &call, &guest);
            }
        }
        store::KIND_EXPORT_SCHEDULE => {
            crate::archive::job::run_schedule(st, org, &job.payload).await?;
        }
        store::KIND_IDLE_AWAY => {
            // Ten minutes without an `active` frame: the person shows as away.
            let user = job.payload["user"].as_str().unwrap_or_default().to_owned();
            let u = user.clone();
            let idle = st
                .commit(org, move |s| sql(s).fire_idle_away(&u))
                .await?
                .value;
            if idle {
                st.people.presence.idle_changed(&org.org_id, &user, true);
            }
        }
        crate::store::KIND_SAVED_DUE => {
            let p = job.payload.clone();
            st.commit(org, move |s| sql(s).fire_saved_due(&p)).await?;
        }
        crate::store::KIND_LIST_DUE => {
            let p = job.payload.clone();
            st.commit(org, move |s| sql(s).fire_list_due(&p)).await?;
        }
        KIND_REMINDER => {
            st.commit(org, move |s| sql(s).fire_reminder(&payload_id))
                .await?;
        }
        store::KIND_POLL_CLOSE => {
            st.commit(org, move |s| sql(s).close_poll_due(&payload_id))
                .await?;
        }
        store::KIND_SUB_DELIVERY => {
            crate::automation::deliver::run(st, org, job).await?;
        }
        store::KIND_WF_RUN => {
            crate::workflows::run_job(st, org, &job.payload).await?;
        }
        store::KIND_WF_SCHEDULE => {
            crate::workflows::schedule_job(st, org, &job.payload).await?;
        }
        crate::archive::job::KIND => {
            crate::archive::job::run(st, org, &job.payload).await?;
        }
        store::KIND_LIST_IMPORT => {
            crate::list_import::run(st, org, &job.payload).await?;
        }
        store::KIND_PURGE => {
            let ws = job.payload["workspace"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            st.commit(org, move |s| sql(s).purge_workspace_due(&ws))
                .await?;
        }
        store::KIND_BLOB_GC => {
            // Bytes of deleted files the file store did not delete before.
            store::blocking(&org.storage, |s| {
                sql(s).collect_blobs();
                Ok(())
            })
            .await?;
        }
        store::KIND_FILE_TEXT => {
            crate::extract::job::run(st, org, &job.payload).await?;
        }
        kind @ (store::KIND_RING
        | store::KIND_IDLE
        | store::KIND_EMAIL
        | crate::auth::smtp::KIND_MAIL) => {
            crate::features::run_job(st, org, kind, &job.payload).await?;
        }
        kind => {
            // Re-arm from the time the run began: if the clock moved while it
            // ran, the next run is already due and sees the new time.
            let began = st.clock.now_us();
            housekeeping(st, org, kind).await?;
            let (id, claim) = (job.id.clone(), job.claim.clone());
            let due = began
                + HOUSEKEEPING
                    .iter()
                    .find(|(k, _)| *k == kind)
                    .map_or(HOUR_US, |(_, every)| *every);
            store::blocking(&org.storage, move |s| {
                sql(s).reschedule_job(&id, &claim, due)
            })
            .await?;
        }
    }
    Ok(())
}

/// Runs the message hooks over a scheduled message that falls due. A veto
/// marks it failed (with the hook's reason) and tells the author through
/// `scheduled_changed`; false then.
async fn scheduled_hooks(st: &Arc<AppState>, org: &Org, id: &str) -> store::Result<bool> {
    let sid = id.to_owned();
    let Some((ws, user, conv, post)) =
        store::blocking(&org.storage, move |s| sql(s).scheduled_post(&sid)).await?
    else {
        return Ok(true);
    };
    let ctx = st.hook_ctx(&org.org_id, &ws, &conv, &user);
    if let Err(e) = hook_scheduled(st, org, id, &ctx, post).await? {
        let (sid, why) = (id.to_owned(), e.body.error.message.clone());
        st.commit(org, move |s| sql(s).fail_scheduled(&sid, &why))
            .await?;
        return Ok(false);
    }
    Ok(true)
}

/// The message hooks over a scheduled message that is about to be sent, with
/// the same veto (the inner error) and rewrite as a message posted directly.
/// A rewrite is stored before the send.
pub(crate) async fn hook_scheduled(
    st: &AppState,
    org: &Org,
    id: &str,
    ctx: &HookContext,
    post: PostMessage,
) -> store::Result<ApiResult<()>> {
    let before = (post.content.clone(), post.text.clone());
    let after = match st.hook_post(ctx, post).await {
        Ok(after) => after,
        Err(e) => return Ok(Err(e)),
    };
    if (after.content.clone(), after.text.clone()) != before {
        // A rewritten text with untouched content: the text wins.
        let (content, text) = if after.content == before.0 {
            (None, after.text)
        } else {
            (after.content, None)
        };
        let sid = id.to_owned();
        store::blocking(&org.storage, move |s| {
            sql(s).set_scheduled_post(&sid, content, text)
        })
        .await?;
    }
    Ok(Ok(()))
}

async fn housekeeping(st: &Arc<AppState>, org: &Org, kind: &str) -> store::Result<()> {
    let now = st.clock.now_us();
    match kind {
        "hk_events" => {
            let max = st.config.limits.event_log;
            store::blocking(&org.storage, move |s| {
                for w in s.list_workspaces()? {
                    s.trim_events(
                        &w.id,
                        &TrimPolicy {
                            max_events: Some(max),
                            max_age_us: Some(EVENT_LOG_MAX_AGE_US),
                        },
                    )?;
                }
                Ok(())
            })
            .await
        }
        "hk_idempotency" => {
            let older = now.saturating_sub(st.config.limits.idempotency_s * 1_000_000);
            let max_s = st.auth.cfg.throttle.max_s;
            let days = st.config.actions.retention_days;
            let actions_older = now.saturating_sub(days.saturating_mul(24 * HOUR_US));
            store::blocking(&org.storage, move |s| {
                sql(s).auth_state_purge(now, max_s)?;
                sql(s).purge_email_seen(now)?;
                sql(s).purge_access_logs(now)?;
                s.trim_actions(actions_older)?;
                s.trim_idempotency(older)
            })
            .await?;
            while st.commit(org, |s| sql(s).record_throttled()).await?.value {}
            while st
                .commit(org, |s| sql(s).record_expired_pats())
                .await?
                .value
            {}
            Ok(())
        }
        "hk_orphans" => store::blocking(&org.storage, move |s| files_of(s)?.cleanup_orphans(now))
            .await
            .map(|_| ()),
        "hk_retention" => loop {
            let r = st.commit(org, |s| sql(s).purge_retention()).await?;
            if r.value < store::PURGE_BATCH {
                // Old revisions of channel documents follow the same period.
                st.commit(org, |s| sql(s).purge_document_revisions_all())
                    .await?;
                // Files have their own period.
                while st
                    .commit(org, |s| sql(s).purge_file_retention())
                    .await?
                    .value
                    >= store::PURGE_BATCH
                {}
                while st
                    .commit(org, |s| sql(s).record_retention_run())
                    .await?
                    .value
                {}
                return Ok(());
            }
        },
        "hk_file_text" => crate::extract::job::queue_batch(st, org).await,
        // An unknown kind (a job of a newer binary): nothing to do here. The
        // caller re-arms it hourly, so a binary that knows it can run it.
        _ => Ok(()),
    }
}
