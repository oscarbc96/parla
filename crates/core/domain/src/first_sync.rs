//! How far one workspace's first sync got, and the rows and texts every app
//! shows for it. No UI toolkit here, so desktop (GPUI) and mobile (UniFFI)
//! render the same steps in the same words (core `i18n` catalog).

use std::time::Duration;

use i18n::{FluentArgs, Localizer};

/// How long one start-and-bootstrap attempt may take before it fails (one
/// timer per attempt, not an idle timer). Every app uses this one.
pub const BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(20);

/// How far one workspace's first sync got, from its session's own events: the
/// local store opened, the bootstrap answered, and the catch-up jobs ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncProgress {
    pub store_ready: bool,
    /// Conversations and people the bootstrap brought.
    pub directory: Option<(usize, usize)>,
    /// Catch-up jobs done and planned, once the counts answered.
    pub catch_up: Option<(usize, usize)>,
    /// The bootstrap failed or the session could not start.
    pub failed: bool,
}

/// One row of the first-sync list, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStepKind {
    Channels,
    People,
    Messages,
    Store,
}

/// Where a step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStepState {
    Todo,
    Now,
    Done,
}

/// The coarse outcome of one workspace's first sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPhase {
    Syncing,
    Failed,
    Ready,
}

impl SyncProgress {
    /// Where the whole sync stands: failed wins over finished.
    pub fn phase(&self) -> SyncPhase {
        if self.failed {
            SyncPhase::Failed
        } else if self.done() {
            SyncPhase::Ready
        } else {
            SyncPhase::Syncing
        }
    }

    /// Whole percent: the store is a tenth, the bootstrap half, catch-up the rest.
    pub fn percent(&self) -> u8 {
        let mut p = 0usize;
        if self.store_ready {
            p += 10;
        }
        if self.directory.is_some() {
            p += 50;
        }
        if let Some((done, total)) = self.catch_up {
            p += (40 * done.min(total)).checked_div(total).unwrap_or(40);
        }
        p.min(100) as u8
    }

    /// Finished, or stopped by a failure the main window shows.
    pub fn done(&self) -> bool {
        self.failed
            || (self.directory.is_some()
                && matches!(self.catch_up, Some((done, total)) if done >= total))
    }

    /// The rows to show, in order, each with its state.
    pub fn steps(&self) -> [(SyncStepKind, SyncStepState); 4] {
        use SyncStepState::{Done, Now, Todo};
        let store = if self.store_ready { Done } else { Now };
        let directory = match (self.directory, self.store_ready && !self.failed) {
            (Some(_), _) => Done,
            (None, true) => Now,
            (None, false) => Todo,
        };
        let messages = match (self.catch_up, self.directory.is_some() && !self.failed) {
            (Some((d, t)), _) if d >= t => Done,
            (_, true) => Now,
            _ => Todo,
        };
        [
            (SyncStepKind::Channels, directory),
            (SyncStepKind::People, directory),
            (SyncStepKind::Messages, messages),
            (SyncStepKind::Store, store),
        ]
    }
}

fn text(l: &Localizer, id: &str, args: Option<&FluentArgs>) -> String {
    l.format("i18n", id, args).into_owned()
}

fn count_text(l: &Localizer, id: &str, key: &str, n: usize) -> String {
    let mut args = FluentArgs::new();
    args.set(key, n as f64);
    text(l, id, Some(&args))
}

/// The row's title.
pub fn step_label(l: &Localizer, kind: SyncStepKind) -> String {
    let id = match kind {
        SyncStepKind::Channels => "first-sync-channels",
        SyncStepKind::People => "first-sync-people",
        SyncStepKind::Messages => "first-sync-messages",
        SyncStepKind::Store => "first-sync-store",
    };
    text(l, id, None)
}

/// The words for a step's state: "Waiting", "In progress" or "Done".
pub fn state_text(l: &Localizer, state: SyncStepState) -> String {
    let id = match state {
        SyncStepState::Todo => "first-sync-waiting",
        SyncStepState::Now => "first-sync-now",
        SyncStepState::Done => "first-sync-done",
    };
    text(l, id, None)
}

/// The row's right-hand detail for `p`.
pub fn step_detail(l: &Localizer, kind: SyncStepKind, p: &SyncProgress) -> String {
    let waiting = || text(l, "first-sync-waiting", None);
    match kind {
        SyncStepKind::Store if p.store_ready => text(l, "first-sync-encrypt-detail", None),
        SyncStepKind::Store => text(l, "first-sync-store-opening", None),
        SyncStepKind::Channels => match p.directory {
            Some((c, _)) => count_text(l, "first-sync-channels-count", "count", c),
            None => waiting(),
        },
        SyncStepKind::People => match p.directory {
            Some((_, m)) => count_text(l, "first-sync-people-count", "count", m),
            None => waiting(),
        },
        SyncStepKind::Messages => match p.catch_up {
            Some((d, t)) => {
                let mut args = FluentArgs::new();
                args.set("done", d.min(t) as f64);
                args.set("total", t as f64);
                text(l, "first-sync-messages-count", Some(&args))
            }
            None => waiting(),
        },
    }
}

/// "Setting up Acme".
pub fn title(l: &Localizer, workspace: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("workspace", workspace.to_string());
    text(l, "first-sync-title", Some(&args))
}

/// The line under the title.
pub fn body(l: &Localizer) -> String {
    text(l, "first-sync-body", None)
}

/// "40%".
pub fn percent_text(l: &Localizer, percent: u8) -> String {
    count_text(l, "first-sync-percent", "percent", percent as usize)
}

/// The failure line for a workspace that did not finish.
pub fn failed_text(l: &Localizer, workspace: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("workspace", workspace.to_string());
    text(l, "first-sync-failed", Some(&args))
}

/// The label over the next workspace in line.
pub fn next_text(l: &Localizer) -> String {
    text(l, "first-sync-next", None)
}

/// "Done" for a finished workspace.
pub fn done_text(l: &Localizer) -> String {
    text(l, "first-sync-done", None)
}

/// "Waiting" for a workspace not started.
pub fn waiting_text(l: &Localizer) -> String {
    text(l, "first-sync-waiting", None)
}

/// The cache note under the list.
pub fn note_text(l: &Localizer) -> String {
    text(l, "first-sync-note", None)
}

/// One workspace in the first sync.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceSync {
    /// `<provider>/<id>`, what the host knows the workspace by.
    pub key: String,
    pub name: String,
    pub progress: SyncProgress,
}

/// The workspaces of a first sync, in order, and which one the screen shows.
/// Neutral: desktop and the mobile bridge keep one and read the same answers.
/// It holds no localized text; rows are worded on read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstSyncList {
    rows: Vec<WorkspaceSync>,
    /// The key of a workspace whose sign-in expired: the user is signing in
    /// again and the list waits for it.
    awaiting: Option<String>,
    /// Rows the user skipped (Back): done, not ready, and no failure to show.
    skipped: Vec<String>,
}

impl FirstSyncList {
    pub fn new(rows: Vec<WorkspaceSync>) -> Self {
        Self {
            rows,
            awaiting: None,
            skipped: Vec::new(),
        }
    }

    pub fn rows(&self) -> &[WorkspaceSync] {
        &self.rows
    }

    /// `w` failed and was not skipped: its failure stays marked and its Try
    /// again stays reachable.
    fn failed_unskipped(&self, w: &WorkspaceSync) -> bool {
        w.progress.failed && !self.skipped.iter().any(|k| k == &w.key)
    }

    /// Row `i` failed and was not skipped: it stays marked as failed, not
    /// done, with its Try again reachable.
    pub fn row_failed(&self, i: usize) -> bool {
        self.rows.get(i).is_some_and(|w| self.failed_unskipped(w))
    }

    /// Index of the row the screen shows: the first not done; once every row
    /// is done, the first one whose setup failed and was not skipped, so its
    /// Try again stays reachable; else the first.
    pub fn current(&self) -> usize {
        self.rows
            .iter()
            .position(|w| !w.progress.done())
            .or_else(|| self.rows.iter().position(|w| self.failed_unskipped(w)))
            .unwrap_or(0)
    }

    /// Every row is done (a failure counts), or there are none.
    pub fn can_finish(&self) -> bool {
        self.rows.iter().all(|w| w.progress.done())
    }

    /// There are rows and every one is done.
    pub fn finished(&self) -> bool {
        !self.rows.is_empty() && self.can_finish()
    }

    /// The list finished with a workspace ready, and the row `key` failed.
    pub fn moved_past(&self, key: &str) -> bool {
        let phase = |w: &WorkspaceSync| w.progress.phase();
        self.finished()
            && self.rows.iter().any(|w| phase(w) == SyncPhase::Ready)
            && self
                .rows
                .iter()
                .any(|w| w.key == key && phase(w) == SyncPhase::Failed)
    }

    /// Sets the progress of `key`; true when the row exists and changed.
    pub fn set_progress(&mut self, key: &str, progress: SyncProgress) -> bool {
        match self.rows.iter_mut().find(|w| w.key == key) {
            Some(w) if w.progress != progress => {
                w.progress = progress;
                true
            }
            _ => false,
        }
    }

    /// The user moved on from `key`: done, but not ready, and no failure left
    /// to show.
    pub fn skip(&mut self, key: &str) {
        if let Some(w) = self.rows.iter_mut().find(|w| w.key == key) {
            w.progress.failed = true;
            if !self.skipped.iter().any(|k| k == key) {
                self.skipped.push(key.to_string());
            }
        }
    }

    /// The key the list waits to be signed in again, if any.
    pub fn awaiting(&self) -> Option<&str> {
        self.awaiting.as_deref()
    }

    /// `key`'s sign-in expired: the user signs in again and the list waits.
    pub fn await_sign_in(&mut self, key: &str) {
        self.awaiting = Some(key.to_string());
    }

    /// A saved workspace whose sign-in expired before it was ever listed: it
    /// becomes a row (`name` is its saved name; a key already listed is kept
    /// as it is) and the list waits for the sign-in.
    pub fn sign_in_again(&mut self, key: &str, name: &str) {
        if self.rows.iter().all(|w| w.key != key) {
            self.rows.push(WorkspaceSync {
                key: key.to_string(),
                name: name.to_string(),
                progress: SyncProgress::default(),
            });
        }
        self.await_sign_in(key);
    }

    /// A sign-in finished with `added` (key, name) and `refreshed` keys. New
    /// workspaces go to the end (a key already listed is kept as it is); the
    /// awaited one, when refreshed, starts over, and when not (another account
    /// signed in) it is skipped: done, not ready. False, and nothing
    /// changes (the list keeps awaiting), when it brought nothing to set up.
    pub fn after_sign_in(&mut self, added: Vec<(String, String)>, refreshed: &[String]) -> bool {
        let resumed = self
            .awaiting
            .as_ref()
            .is_some_and(|k| refreshed.iter().any(|r| r == k));
        let mut fresh = Vec::new();
        for (key, name) in added {
            if self.rows.iter().all(|w| w.key != key) {
                fresh.push(key.clone());
                self.rows.push(WorkspaceSync {
                    key,
                    name,
                    progress: SyncProgress::default(),
                });
            }
        }
        if !resumed && fresh.is_empty() {
            return false;
        }
        if !resumed
            && let Some(k) = self.awaiting.take()
            && !fresh.contains(&k)
        {
            self.skip(&k);
        }
        if resumed
            && let Some(k) = self.awaiting.take()
            && let Some(w) = self.rows.iter_mut().find(|w| w.key == k)
        {
            w.progress = SyncProgress::default();
            self.skipped.retain(|s| s != &k);
        }
        self.awaiting = None;
        true
    }

    /// Names of the workspaces that finished without a failure, in order.
    pub fn ready_names(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter(|w| w.progress.phase() == SyncPhase::Ready)
            .map(|w| w.name.clone())
            .collect()
    }

    /// The status under row `i`: "Done", "Waiting" or its percent.
    pub fn row_status(&self, l: &Localizer, i: usize) -> String {
        let Some(w) = self.rows.get(i) else {
            return String::new();
        };
        if w.progress.done() {
            done_text(l)
        } else if w.progress.percent() == 0 {
            waiting_text(l)
        } else {
            percent_text(l, w.progress.percent())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_weights_each_stage() {
        let mut p = SyncProgress::default();
        assert_eq!(p.percent(), 0);
        p.store_ready = true;
        assert_eq!(p.percent(), 10);
        p.directory = Some((1, 1));
        assert_eq!(p.percent(), 60);
        p.catch_up = Some((1, 2));
        assert_eq!(p.percent(), 80);
        assert!(!p.done());
        p.catch_up = Some((2, 2));
        assert_eq!(p.percent(), 100);
        assert!(p.done());
        assert!(
            SyncProgress {
                failed: true,
                ..Default::default()
            }
            .done()
        );
    }

    #[test]
    fn steps_follow_the_stages() {
        use SyncStepKind::*;
        use SyncStepState::*;
        let p = SyncProgress::default();
        assert_eq!(
            p.steps(),
            [
                (Channels, Todo),
                (People, Todo),
                (Messages, Todo),
                (Store, Now)
            ]
        );
        let p = SyncProgress {
            store_ready: true,
            ..Default::default()
        };
        assert_eq!(
            p.steps(),
            [
                (Channels, Now),
                (People, Now),
                (Messages, Todo),
                (Store, Done)
            ]
        );
        let p = SyncProgress {
            store_ready: true,
            directory: Some((3, 4)),
            catch_up: Some((1, 2)),
            failed: false,
        };
        assert_eq!(
            p.steps(),
            [
                (Channels, Done),
                (People, Done),
                (Messages, Now),
                (Store, Done)
            ]
        );
        let p = SyncProgress {
            store_ready: true,
            directory: Some((3, 4)),
            catch_up: Some((2, 2)),
            failed: false,
        };
        assert_eq!(p.steps()[2], (Messages, Done));
    }

    fn ws(key: &str, p: SyncProgress) -> WorkspaceSync {
        WorkspaceSync {
            key: key.into(),
            name: key.to_uppercase(),
            progress: p,
        }
    }

    fn finished_p() -> SyncProgress {
        SyncProgress {
            store_ready: true,
            directory: Some((1, 1)),
            catch_up: Some((1, 1)),
            failed: false,
        }
    }

    fn failed_p() -> SyncProgress {
        SyncProgress {
            failed: true,
            ..Default::default()
        }
    }

    fn loc() -> Localizer {
        i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap()
    }

    #[test]
    fn phase_follows_progress() {
        assert_eq!(SyncProgress::default().phase(), SyncPhase::Syncing);
        assert_eq!(finished_p().phase(), SyncPhase::Ready);
        assert_eq!(failed_p().phase(), SyncPhase::Failed);
        let both = SyncProgress {
            failed: true,
            ..finished_p()
        };
        assert_eq!(both.phase(), SyncPhase::Failed);
    }

    #[test]
    fn state_text_maps_each_state() {
        let l = loc();
        assert_eq!(state_text(&l, SyncStepState::Todo), "Waiting");
        assert_eq!(state_text(&l, SyncStepState::Now), "In progress");
        assert_eq!(state_text(&l, SyncStepState::Done), "Done");
    }

    #[test]
    fn current_is_first_not_done() {
        let mut list = FirstSyncList::new(vec![
            ws("a", finished_p()),
            ws("b", SyncProgress::default()),
            ws("c", SyncProgress::default()),
        ]);
        assert_eq!(list.current(), 1);
        assert!(list.set_progress("b", finished_p()));
        assert!(!list.set_progress("b", finished_p()));
        assert!(!list.set_progress("zzz", finished_p()));
        assert_eq!(list.current(), 2);
        list.set_progress("c", finished_p());
        assert_eq!(list.current(), 0);
    }

    #[test]
    fn a_failed_row_comes_back_when_the_others_are_done() {
        let mut list = FirstSyncList::new(vec![
            ws("a", SyncProgress::default()),
            ws("b", SyncProgress::default()),
        ]);
        assert!(list.set_progress("a", finished_p()));
        assert!(list.set_progress("b", failed_p()));
        assert!(list.finished());
        assert_eq!(list.current(), 1);
    }

    #[test]
    fn row_status_done_waiting_percent() {
        let l = loc();
        let list = FirstSyncList::new(vec![
            ws("a", finished_p()),
            ws("b", SyncProgress::default()),
            ws(
                "c",
                SyncProgress {
                    store_ready: true,
                    ..Default::default()
                },
            ),
        ]);
        assert_eq!(list.row_status(&l, 0), "Done");
        assert_eq!(list.row_status(&l, 1), "Waiting");
        assert_eq!(list.row_status(&l, 2), "10%");
        assert_eq!(list.row_status(&l, 9), "");
    }

    #[test]
    fn skip_counts_done_not_ready() {
        let mut list = FirstSyncList::new(vec![
            ws("a", finished_p()),
            ws("b", SyncProgress::default()),
        ]);
        list.skip("b");
        assert!(list.can_finish());
        assert!(list.finished());
        assert_eq!(list.ready_names(), vec!["A".to_string()]);
        assert_eq!(list.rows()[1].progress.phase(), SyncPhase::Failed);
    }

    #[test]
    fn after_sign_in_appends_and_dedupes() {
        let mut list = FirstSyncList::new(vec![ws("a", finished_p())]);
        let added = vec![
            ("a".to_string(), "A".to_string()),
            ("b".to_string(), "B".to_string()),
            ("b".to_string(), "B".to_string()),
        ];
        assert!(list.after_sign_in(added, &[]));
        let keys: Vec<_> = list.rows().iter().map(|w| w.key.as_str()).collect();
        assert_eq!(keys, ["a", "b"]);
        assert_eq!(list.current(), 1);
    }

    #[test]
    fn after_sign_in_resumes_awaited_and_resets() {
        let mut list = FirstSyncList::new(vec![ws("a", failed_p()), ws("b", finished_p())]);
        list.await_sign_in("a");
        assert!(list.after_sign_in(Vec::new(), &["a".to_string()]));
        assert_eq!(list.rows()[0].progress, SyncProgress::default());
        assert_eq!(list.current(), 0);
        // Awaiting is cleared: a second refresh brings nothing.
        assert!(!list.after_sign_in(Vec::new(), &["a".to_string()]));
    }

    #[test]
    fn after_sign_in_without_news_is_false() {
        let mut list = FirstSyncList::new(vec![ws("a", failed_p())]);
        assert!(!list.after_sign_in(Vec::new(), &["a".to_string()]));
        list.await_sign_in("a");
        assert!(!list.after_sign_in(vec![("a".into(), "A".into())], &["other".to_string()]));
        assert_eq!(list.rows()[0].progress, failed_p());
        assert_eq!(list.awaiting(), Some("a"));
    }

    #[test]
    fn after_sign_in_with_nothing_new_keeps_awaiting() {
        let mut list = FirstSyncList::new(vec![ws("a", failed_p()), ws("b", failed_p())]);
        list.await_sign_in("a");
        // An empty sign-in.
        assert!(!list.after_sign_in(Vec::new(), &[]));
        assert_eq!(list.awaiting(), Some("a"));
        assert_eq!(list.rows()[0].progress, failed_p());
        // Only an account already listed.
        assert!(!list.after_sign_in(vec![("b".into(), "B".into())], &[]));
        assert_eq!(list.awaiting(), Some("a"));
        assert_eq!(list.rows().len(), 2);
        assert_eq!(list.rows()[0].progress, failed_p());
        assert_eq!(list.rows()[1].progress, failed_p());
    }

    #[test]
    fn can_finish_empty_and_all_done() {
        let mut list = FirstSyncList::default();
        assert!(list.can_finish());
        assert!(!list.finished());
        list = FirstSyncList::new(vec![
            ws("a", finished_p()),
            ws("b", SyncProgress::default()),
        ]);
        assert!(!list.can_finish());
        list.set_progress("b", failed_p());
        assert!(list.can_finish());
    }

    #[test]
    fn sign_in_again_adds_the_row_and_awaits() {
        let mut list = FirstSyncList::default();
        list.sign_in_again("a", "A");
        assert_eq!(list.rows().len(), 1);
        assert_eq!(list.rows()[0].name, "A");
        assert_eq!(list.rows()[0].progress, SyncProgress::default());
        assert_eq!(list.awaiting(), Some("a"));
        // A row already listed is kept as it is.
        let mut list = FirstSyncList::new(vec![ws("a", failed_p())]);
        list.sign_in_again("a", "Other");
        assert_eq!(list.rows().len(), 1);
        assert_eq!(list.rows()[0].name, "A");
        assert_eq!(list.awaiting(), Some("a"));
    }

    #[test]
    fn sign_in_again_resumes_when_refreshed() {
        let mut list = FirstSyncList::default();
        list.sign_in_again("a", "A");
        assert!(list.after_sign_in(Vec::new(), &["a".to_string()]));
        assert!(list.awaiting().is_none());
        assert_eq!(list.rows()[0].progress, SyncProgress::default());
        assert!(!list.can_finish());
    }

    #[test]
    fn sign_in_again_skips_the_row_when_another_account_signed_in() {
        let mut list = FirstSyncList::default();
        list.sign_in_again("a", "A");
        let took = list.after_sign_in(vec![("b".into(), "B".into())], &[]);
        assert!(took);
        assert!(list.awaiting().is_none());
        assert!(list.rows()[0].progress.failed);
        assert!(list.rows()[0].progress.done());
        assert_eq!(list.rows()[1].key, "b");
        assert!(list.ready_names().is_empty());
        assert_eq!(list.current(), 1);
    }
}
