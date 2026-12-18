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

impl SyncProgress {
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
}
