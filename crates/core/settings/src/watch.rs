use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    time::Duration,
};
use web_time::Instant;

use notify::{Event, EventKind, RecursiveMode, Watcher};

use crate::{ConfigPaths, WorkspaceKey};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangedFile {
    Settings,
    Keymap,
    Theme(PathBuf),
    Workspace(WorkspaceKey),
}

/// Keeps the watcher alive; drop to stop watching.
pub struct WatchHandle {
    _watcher: notify::RecommendedWatcher,
}

const QUIET: Duration = Duration::from_millis(100);
/// Longest a batch stays open after its first event, however busy the root is.
const MAX_BATCH: Duration = Duration::from_millis(500);

/// Blocks until an event arrives, then collects events until none arrives for
/// `quiet` or `max` has passed since the first one, whichever comes first.
/// Each event is classified on receipt and only distinct results are kept, so
/// a steady writer under the root (a plugin log, say) can neither hold a batch
/// open nor grow it. Returns `None` once the sender is gone. The wait for the
/// first event has no timeout, so an idle watcher never wakes its thread (the
/// `notify-debouncer-full` tick loop woke ~40 times a second).
fn next_batch<T: PartialEq>(
    rx: &Receiver<notify::Result<Event>>,
    quiet: Duration,
    max: Duration,
    mut classify: impl FnMut(&Path) -> Option<T>,
) -> Option<Vec<T>> {
    let mut batch = Vec::new();
    let mut take = |res: notify::Result<Event>| {
        if let Ok(ev) = res
            && !matches!(ev.kind, EventKind::Access(_))
        {
            for p in &ev.paths {
                if let Some(c) = classify(p)
                    && !batch.contains(&c)
                {
                    batch.push(c);
                }
            }
        }
    };
    take(rx.recv().ok()?);
    let deadline = Instant::now() + max;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(quiet.min(left)) {
            Ok(res) => take(res),
            Err(_) => break,
        }
    }
    Some(batch)
}

fn is_temp(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_none_or(|n| n.ends_with('~') || n.ends_with(".swp") || n.ends_with(".tmp"))
}

/// Map an event path (already relative to the config root) to a changed file.
fn classify(paths: &ConfigPaths, rel: &Path) -> Option<ChangedFile> {
    if is_temp(rel) {
        return None;
    }
    let comps: Vec<_> = rel.components().map(|c| c.as_os_str()).collect();
    match comps.as_slice() {
        [f] if *f == "settings.json" => Some(ChangedFile::Settings),
        [f] if *f == "keymap.json" => Some(ChangedFile::Keymap),
        [d, f] if *d == "themes" && Path::new(f).extension().is_some_and(|e| e == "json") => {
            Some(ChangedFile::Theme(paths.themes_dir.join(f)))
        }
        [d, provider, f] if *d == "workspaces" => {
            let p = Path::new(f);
            if p.extension().is_some_and(|e| e == "json") {
                let stem = p.file_stem()?.to_str()?;
                Some(ChangedFile::Workspace(WorkspaceKey::new(
                    provider.to_str()?,
                    stem,
                )))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// `settings.json` and `keymap.json` kept as symlinks into a dotfiles repo
/// change under the link's target, outside the root, so the root watch never
/// sees them (an in-app write goes through the link too). Watches each such
/// target's folder (non-recursive, at most two) and returns the canonical
/// target paths with what they mean. Targets inside the root are already seen.
fn watch_link_targets(
    watcher: &mut notify::RecommendedWatcher,
    paths: &ConfigPaths,
    canon_root: &Path,
) -> Vec<(PathBuf, ChangedFile)> {
    let mut out: Vec<(PathBuf, ChangedFile)> = Vec::new();
    for (file, changed) in [
        (&paths.settings, ChangedFile::Settings),
        (&paths.keymap, ChangedFile::Keymap),
    ] {
        let is_link = std::fs::symlink_metadata(file).is_ok_and(|m| m.is_symlink());
        let Ok(target) = std::fs::canonicalize(file) else {
            continue;
        };
        if !is_link || target.starts_with(canon_root) {
            continue;
        }
        if let Some(dir) = target.parent()
            && watcher.watch(dir, RecursiveMode::NonRecursive).is_ok()
        {
            out.push((target, changed));
        }
    }
    out
}

/// Watch the config root (not individual files, so atomic renames are seen),
/// debounced to 100 ms of quiet and at most 500 ms per batch. The root is
/// created if missing. A symlinked `settings.json` or `keymap.json` pointing
/// outside the root is also watched at its target (resolved once, at start).
pub fn watch(
    paths: &ConfigPaths,
    on_change: impl Fn(ChangedFile) + Send + 'static,
) -> notify::Result<WatchHandle> {
    std::fs::create_dir_all(&paths.root)?;
    // Events carry canonical paths (e.g. /private/var on macOS).
    let canon = std::fs::canonicalize(&paths.root).unwrap_or_else(|_| paths.root.clone());
    let cfg = paths.clone();
    let (tx, rx) = channel();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })?;
    watcher.watch(&paths.root, RecursiveMode::Recursive)?;
    let linked = watch_link_targets(&mut watcher, paths, &canon);
    std::thread::Builder::new()
        .name("parla-settings-watch".into())
        .spawn(move || {
            let relevant = |p: &Path| {
                if let Some((_, c)) = linked.iter().find(|(t, _)| t == p) {
                    return Some(c.clone());
                }
                let rel = p
                    .strip_prefix(&canon)
                    .or_else(|_| p.strip_prefix(&cfg.root))
                    .ok()?;
                classify(&cfg, rel)
            };
            while let Some(changed) = next_batch(&rx, QUIET, MAX_BATCH, relevant) {
                for c in changed {
                    on_change(c);
                }
            }
        })
        .map_err(notify::Error::io)?;
    Ok(WatchHandle { _watcher: watcher })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(name: &str) -> notify::Result<Event> {
        Ok(Event::new(EventKind::Any).add_path(PathBuf::from(name)))
    }

    fn raw(p: &Path) -> Option<PathBuf> {
        Some(p.to_path_buf())
    }

    #[test]
    fn next_batch_blocks_without_a_timer_and_groups_bursts() {
        let (tx, rx) = channel();
        let h = std::thread::spawn(move || {
            let first = next_batch(&rx, Duration::from_millis(50), MAX_BATCH, raw);
            let second = next_batch(&rx, Duration::from_millis(50), MAX_BATCH, raw);
            (first, second)
        });
        // Idle longer than the quiet window: nothing may be returned yet.
        std::thread::sleep(Duration::from_millis(200));
        assert!(!h.is_finished());
        tx.send(ev("a")).unwrap();
        tx.send(ev("b")).unwrap();
        drop(tx);
        let (first, second) = h.join().unwrap();
        assert_eq!(first.unwrap().len(), 2);
        assert!(second.is_none());
    }

    #[test]
    fn next_batch_flushes_by_a_deadline_under_a_steady_stream_of_irrelevant_events() {
        let (tx, rx) = channel();
        let writer_done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = writer_done.clone();
        let writer = std::thread::spawn(move || {
            // The relevant event opens the batch, so a slow runner (a gap over
            // the quiet window between writes) cannot close an empty batch first.
            let _ = tx.send(ev("settings.json"));
            for _ in 0..100 {
                if tx.send(ev("plugins/x/log")).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            done.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let paths = ConfigPaths::at("/cfg");
        let batch = next_batch(&rx, QUIET, MAX_BATCH, |p| classify(&paths, p)).unwrap();
        // The deadline closed the batch while the stream was still running.
        // That is independent of machine load, unlike a wall-clock limit:
        // the stream never goes quiet, so only the deadline can end it.
        let stream_over = writer_done.load(std::sync::atomic::Ordering::SeqCst);
        drop(rx);
        writer.join().unwrap();
        assert!(!stream_over, "the batch only ended with the stream");
        assert_eq!(batch, vec![ChangedFile::Settings]);
    }

    #[test]
    fn classifies_workspace_files_by_provider_and_id() {
        let paths = ConfigPaths::at("/cfg");
        assert_eq!(
            classify(&paths, Path::new("workspaces/fake/W1.json")),
            Some(ChangedFile::Workspace(WorkspaceKey::new("fake", "W1")))
        );
        assert_eq!(classify(&paths, Path::new("workspaces/W1.json")), None);
        assert_eq!(
            classify(&paths, Path::new("workspaces/fake/W1.json~")),
            None
        );
        assert_eq!(
            classify(&paths, Path::new("settings.json")),
            Some(ChangedFile::Settings)
        );
    }
}
