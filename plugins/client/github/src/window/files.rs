//! The Files changed tab: the file tree beside one diff per file.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, DiffHunk, DiffLineKind, DiffNote, Tone, button, callout, caption, column,
    diff, label, split, tree_block, tree_entry,
};

use super::WindowState;
use crate::cards::n;
use crate::panel::{self, DiffFile, PanelData, clip, diff_cost, place};
use crate::target::Repo;
use crate::{ids, strings, time};

/// What the diffs of the tab may take, by `diff_cost`: the tree limit is
/// 256 KiB and the rest of the window needs room.
const DIFF_BYTES: usize = 100_000;
const DIFF_LINES: usize = 1_500;

fn changed(file: &DiffFile) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for line in file.hunks.iter().flat_map(|h| &h.lines) {
        match line.kind {
            DiffLineKind::Added => added += 1,
            DiffLineKind::Removed => removed += 1,
            _ => {}
        }
    }
    (added, removed)
}

/// `full` draws every file's diff that fits, the chosen one first; without
/// it only the chosen file is drawn.
pub fn body(
    data: &PanelData,
    repo: &Repo,
    number: &str,
    url: &str,
    full: bool,
    state: &WindowState,
) -> Builder {
    let Some(files) = data.diff.as_deref() else {
        return column().child(callout(Tone::Info, strings::t("diff-unavailable")));
    };
    if files.is_empty() {
        return column().child(caption(strings::t("pr-no-files")));
    }
    let shown = data.file_count();
    let selected = state.selected_file.unwrap_or(0).min(shown - 1);

    let entries = files.iter().take(shown).enumerate().map(|(i, file)| {
        let mut entry = tree_entry(clip(&file.path, 200), 0);
        entry.selected = i == selected;
        entry.checked = Some(state.is_viewed(data, &file.path));
        if !file.binary {
            let (added, removed) = changed(file);
            entry.note = Some(format!("+{added} \u{2212}{removed}"));
        }
        entry
    });
    let side = tree_block(ids::FILES_TREE, entries).filter(strings::t("pr-filter-files"));

    let placed = place(files, &data.comments);
    let mut main = column();
    let total = n(&data.pr, "changedFiles") as usize;
    if total > shown {
        main = main.child(caption(strings::ta(
            "pr-files-capped",
            &[("shown", &shown.to_string()), ("total", &total.to_string())],
        )));
    }
    let now = time::now();
    let order = std::iter::once(selected).chain((0..shown).filter(|i| *i != selected));
    let mut bytes = 0;
    for i in order {
        if !full && i != selected {
            break;
        }
        let file = &files[i];
        if file.binary || file.hunks.is_empty() {
            main = main
                .child(label(clip(&file.path, 300)))
                .child(caption(strings::t("binary-diff")));
            continue;
        }
        let (cost, lines) = diff_cost(file);
        let mut hunks: Vec<DiffHunk> = file.hunks.clone();
        let mut notes = 0;
        for (f, h, line, c) in &placed.placed {
            if *f != i {
                continue;
            }
            let comment = &data.comments[*c];
            notes += 16 + comment.body.len().min(panel::MAX_NOTE_CHARS);
            hunks[*h].notes.push(DiffNote {
                line: *line,
                author: comment.author.clone(),
                body: comment.body.chars().take(panel::MAX_NOTE_CHARS).collect(),
                when: time::relative(now, &comment.created),
            });
        }
        let cost = cost + notes + 64 + file.path.len();
        if lines > DIFF_LINES || bytes + cost > DIFF_BYTES {
            main = main
                .child(label(clip(&file.path, 300)))
                .child(caption(strings::t("pr-file-too-large")));
            if i == selected {
                main = main.child(
                    button(ids::open(url), strings::t("pr-open-in-browser"))
                        .look(ButtonLook::Ghost),
                );
            }
            continue;
        }
        bytes += cost;
        main = main.child(
            diff(ids::viewed(repo, number, &file.path), hunks)
                .title(clip(&file.path, 300))
                .viewed(state.is_viewed(data, &file.path))
                .split(state.diff_split),
        );
    }
    column().child(
        split(ids::FILES_SPLIT)
            .side_start()
            .resizable()
            .child(main)
            .child(side),
    )
}
