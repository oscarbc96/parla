//! Which entries of a plugin's file tree are shown: the host-side filter and
//! the local collapse of folders. Pure, so it is tested without a window.

use std::collections::HashSet;

use client_plugin_view::TreeEntry;
use gpui::Pixels;
use themes::metrics::{LAYOUT_PANE_MAX, LAYOUT_PANE_MIN};

/// The key a folder keeps its collapsed state under: the labels of its
/// ancestors and its own, joined, so the state survives entries being added
/// or removed above it (an index would shift).
pub fn entry_path(entries: &[TreeEntry], index: usize) -> String {
    let Some(entry) = entries.get(index) else {
        return String::new();
    };
    let mut labels = vec![entry.label.as_str()];
    let mut depth = entry.depth;
    for e in entries[..index].iter().rev() {
        if depth == 0 {
            break;
        }
        if e.depth < depth {
            labels.push(e.label.as_str());
            depth = e.depth;
        }
    }
    labels.reverse();
    labels.join(PATH_SEPARATOR)
}

const PATH_SEPARATOR: &str = "\u{1f}";

/// The indices of `entries` to draw, in order.
///
/// A non-empty `filter` keeps the leaves whose label contains it (case
/// insensitive) and every ancestor of those; collapse is ignored so a match
/// is never hidden. An empty filter hides the descendants of every index in
/// `collapsed` (folder paths, see [`entry_path`]).
pub fn visible_entries(
    entries: &[TreeEntry],
    filter: &str,
    collapsed: &HashSet<String>,
) -> Vec<u32> {
    let needle = filter.trim().to_lowercase();
    if needle.is_empty() {
        if collapsed.is_empty() {
            return (0..entries.len() as u32).collect();
        }
        let mut hidden_below: Option<u16> = None;
        let mut out = Vec::new();
        // Labels of the open ancestors, to name a folder by its path.
        let mut stack: Vec<(u16, &str)> = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            if let Some(depth) = hidden_below {
                if e.depth > depth {
                    continue;
                }
                hidden_below = None;
            }
            out.push(i as u32);
            while stack.last().is_some_and(|(d, _)| *d >= e.depth) {
                stack.pop();
            }
            stack.push((e.depth, e.label.as_str()));
            if e.expandable {
                let labels: Vec<&str> = stack.iter().map(|(_, l)| *l).collect();
                if collapsed.contains(&labels.join(PATH_SEPARATOR)) {
                    hidden_below = Some(e.depth);
                }
            }
        }
        return out;
    }
    let mut keep = vec![false; entries.len()];
    for (i, e) in entries.iter().enumerate() {
        if e.expandable || !e.label.to_lowercase().contains(&needle) {
            continue;
        }
        keep[i] = true;
        // Walk back to the nearest shallower entry until the root.
        let mut depth = e.depth;
        for j in (0..i).rev() {
            if depth == 0 {
                break;
            }
            if entries[j].depth < depth {
                keep[j] = true;
                depth = entries[j].depth;
            }
        }
    }
    keep.iter()
        .enumerate()
        .filter_map(|(i, k)| k.then_some(i as u32))
        .collect()
}

/// A side pane's width held within `LAYOUT_PANE_MIN..=LAYOUT_PANE_MAX`.
pub fn clamp_pane(width: Pixels) -> Pixels {
    width.max(LAYOUT_PANE_MIN).min(LAYOUT_PANE_MAX)
}
