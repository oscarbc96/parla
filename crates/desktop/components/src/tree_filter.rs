//! Which entries of a plugin's file tree are shown: the host-side filter and
//! the local collapse of folders. Pure, so it is tested without a window.

use std::collections::HashSet;

use client_plugin_view::TreeEntry;
use gpui::Pixels;
use themes::metrics::{LAYOUT_PANE_MAX, LAYOUT_PANE_MIN};

/// The indices of `entries` to draw, in order.
///
/// A non-empty `filter` keeps the leaves whose label contains it (case
/// insensitive) and every ancestor of those; collapse is ignored so a match
/// is never hidden. An empty filter hides the descendants of every index in
/// `collapsed`.
pub fn visible_entries(entries: &[TreeEntry], filter: &str, collapsed: &HashSet<u32>) -> Vec<u32> {
    let needle = filter.trim().to_lowercase();
    if needle.is_empty() {
        let mut hidden_below: Option<u16> = None;
        let mut out = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            if let Some(depth) = hidden_below {
                if e.depth > depth {
                    continue;
                }
                hidden_below = None;
            }
            out.push(i as u32);
            if collapsed.contains(&(i as u32)) {
                hidden_below = Some(e.depth);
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
