//! A plugin's slash command run from the composer: what the composer hands
//! the session, and what comes back (the draft to put in the composer and an
//! optional note only the user sees, above the composer).

use std::sync::Arc;

use client_plugin_view::{ViewId, ViewTree};
use domain::{ConversationId, MessageTs};

use crate::plugin_view::LinkGate;

/// Most bytes of arguments a plugin command takes (the plugin host's limit).
pub const MAX_ARGS_BYTES: usize = 4 * 1024;

/// One run of a plugin command, from the composer's first line `/name args`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginSlashRun {
    /// The command name as typed, without the slash.
    pub command: String,
    /// The rest of the first line, trimmed.
    pub args: String,
    /// The composer text below the first line.
    pub draft: String,
    /// Byte offset of the caret in `draft`.
    pub cursor: usize,
    pub conversation: ConversationId,
    pub thread: Option<MessageTs>,
}

/// A note above the composer: the plugin's view of what the command did.
#[derive(Clone, Debug)]
pub struct PluginNote {
    /// The view the plugin owns; view events from the note go to it.
    pub view: ViewId,
    pub tree: Arc<ViewTree>,
    /// Which links of the note may open.
    pub links: LinkGate,
}

/// How a run ended well.
#[derive(Clone, Debug)]
pub struct PluginSlashDone {
    /// The draft the plugin left; empty empties the composer.
    pub draft: String,
    pub note: Option<PluginNote>,
}

/// What the plugin does to its note after the command returned
/// (`ui.update`, `ui.patch`, `ui.close` on the note's view id).
pub enum NoteOp {
    /// `ui.update`: the whole tree.
    Replace(ViewTree),
    /// `ui.patch`: the subtree at `node`.
    Patch { node: String, tree: ViewTree },
    /// `ui.close`: the plugin closed it; it is not told back.
    Close,
}

pub type NoteHandler = std::rc::Rc<dyn Fn(NoteOp, &mut gpui::App)>;

/// The notes that are showing, by view id: how a plugin's `ui` calls reach
/// the composer that shows the note. One entry per shown note; the composer
/// removes it when the note goes (dismissed, replaced, conversation switch,
/// composer dropped), so it never outgrows the composers.
#[derive(Default)]
pub struct PluginNotes(std::collections::HashMap<ViewId, NoteHandler>);

impl gpui::Global for PluginNotes {}

impl PluginNotes {
    pub fn register(view: ViewId, handler: NoteHandler, cx: &mut gpui::App) {
        cx.default_global::<Self>().0.insert(view, handler);
    }

    pub fn unregister(view: &ViewId, cx: &mut gpui::App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().0.remove(view);
        }
    }

    /// Whether `view` is a showing note.
    pub fn has(view: &ViewId, cx: &gpui::App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|n| n.0.contains_key(view))
    }

    /// Applies `op` to the note `view`; false when it is not a showing note.
    pub fn apply(view: &ViewId, op: NoteOp, cx: &mut gpui::App) -> bool {
        let Some(handler) = cx.try_global::<Self>().and_then(|n| n.0.get(view).cloned()) else {
            return false;
        };
        handler(op, cx);
        true
    }

    /// Closes every showing note of `plugin` (views are `<plugin>:<n>`), as
    /// when the plugin is disabled or gone. Answers how many.
    pub fn close_plugin(plugin: &str, cx: &mut gpui::App) -> usize {
        let views: Vec<ViewId> = cx
            .try_global::<Self>()
            .map(|n| {
                n.0.keys()
                    .filter(|v| v.split_once(':').is_some_and(|(id, _)| id == plugin))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        for v in &views {
            Self::apply(v, NoteOp::Close, cx);
        }
        views.len()
    }
}

/// `text` split as the composer's slash line: the command name, its
/// arguments (the rest of the first line, trimmed) and the draft below it,
/// with the caret `head` (a byte offset in `text`) mapped into the draft.
pub fn split_line(text: &str, head: usize) -> Option<(String, String, String, usize)> {
    text.strip_prefix('/')?;
    let (first, draft_start) = match text.find('\n') {
        Some(nl) => (&text[..nl], Some(nl + 1)),
        None => (text, None),
    };
    let first = &first[1..];
    let (name, args) = match first.find(char::is_whitespace) {
        Some(i) => (&first[..i], first[i..].trim()),
        None => (first, ""),
    };
    if name.is_empty() {
        return None;
    }
    let draft = draft_start.map_or("", |s| &text[s..]);
    let cursor = match draft_start {
        Some(s) if head >= s => (head - s).min(draft.len()),
        _ => draft.len(),
    };
    Some((name.to_owned(), args.to_owned(), draft.to_owned(), cursor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_name_args_and_draft() {
        let t = "/plug  some args \nline two\nthree";
        let (n, a, d, c) = split_line(t, t.len()).expect("a command");
        assert_eq!(
            (n.as_str(), a.as_str(), d.as_str()),
            ("plug", "some args", "line two\nthree")
        );
        assert_eq!(c, d.len());
    }

    #[test]
    fn caret_in_the_first_line_goes_to_the_draft_end() {
        let (_, _, d, c) = split_line("/plug x\nbody", 3).expect("a command");
        assert_eq!((d.as_str(), c), ("body", 4));
    }

    #[test]
    fn caret_in_the_draft_is_mapped() {
        let (_, _, _, c) = split_line("/plug x\nbody", 10).expect("a command");
        assert_eq!(c, 2);
    }

    #[test]
    fn a_bare_command_has_no_args_or_draft() {
        let (n, a, d, c) = split_line("/plug", 5).expect("a command");
        assert_eq!((n.as_str(), a.as_str(), d.as_str(), c), ("plug", "", "", 0));
        assert!(split_line("/", 1).is_none());
    }
}
