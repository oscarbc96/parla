//! The message actions menu: which actions a message offers.
//!
//! Each action shows only when the provider has the capability and, for
//! edit and delete, when the message is the user's own. A message that is
//! still sending or failed offers none.

use domain::{Capabilities, DeliveryState, Message};

use crate::icon::IconName;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageAction {
    ReplyInThread,
    /// Open the thread in a split pane of its own.
    OpenThreadInSplit,
    AddReaction,
    Save,
    RemoveSaved,
    /// Remind me about this message (Parla keeps the reminder).
    RemindMe,
    Pin,
    Unpin,
    /// Copy all the text of the message.
    CopyText,
    CopyLink,
    /// Send the message to another conversation.
    Forward,
    MarkUnread,
    /// Open the conversation in a window of its own, at this message.
    OpenInNewWindow,
    /// Ask a previewer plugin to draw the links that show no card yet.
    PreviewLinks,
    /// Open the GitHub plugin's issue form filled in from the message.
    CreateIssue,
    /// A plugin's own message action: the index into the source's
    /// [`PluginMenuAction`] list for the message.
    Plugin(u8),
    /// An app's message shortcut: the index into the source's
    /// [`TimelineSource::message_shortcuts`](crate::TimelineSource) for the
    /// message.
    AppShortcut(u8),
    Edit,
    /// Delete one file of the message (the user's own upload): the index into
    /// the message's files. The menu names the file when there are several.
    DeleteFile(u8),
    Delete,
}

/// Most files one message's menu offers to delete.
pub const MAX_FILE_ACTIONS: usize = 16;

/// The menu label of [`MessageAction::DeleteFile`] for file `ix` of `m`:
/// "Delete file" when it is the only file left to delete, else "Delete" and
/// the file's name.
pub fn delete_file_label(m: &Message, ix: u8, l: &i18n::Localizer) -> String {
    let left = m.files.iter().filter(|f| !f.tombstone).count();
    match m.files.get(usize::from(ix)) {
        Some(f) if left > 1 => {
            let name = f.title.as_deref().unwrap_or(&f.name);
            t!(l, "message-action-delete-named-file", name = name).into_owned()
        }
        _ => t!(l, "message-action-delete-file").into_owned(),
    }
}

impl MessageAction {
    /// The action's label in the active language.
    pub fn label(self, l: &i18n::Localizer) -> String {
        match self {
            MessageAction::ReplyInThread => t!(l, "message-action-reply"),
            MessageAction::OpenThreadInSplit => t!(l, "message-action-open-thread-split"),
            MessageAction::AddReaction => t!(l, "message-action-react"),
            MessageAction::Save => t!(l, "message-action-save"),
            MessageAction::RemoveSaved => t!(l, "message-action-unsave"),
            MessageAction::RemindMe => t!(l, "message-action-remind"),
            MessageAction::Pin => t!(l, "message-action-pin"),
            MessageAction::Unpin => t!(l, "message-action-unpin"),
            MessageAction::CopyText => t!(l, "message-action-copy-text"),
            MessageAction::CopyLink => t!(l, "message-action-copy-link"),
            MessageAction::Forward => t!(l, "message-action-forward"),
            MessageAction::MarkUnread => t!(l, "message-action-mark-unread"),
            MessageAction::OpenInNewWindow => t!(l, "message-action-open-window"),
            MessageAction::PreviewLinks => t!(l, "message-action-preview-links"),
            MessageAction::CreateIssue => t!(l, "message-action-create-issue"),
            // The menu shows the plugin's own title (see `PluginMenuAction`).
            MessageAction::Plugin(_) => t!(l, "message-actions-plugins"),
            // The menu shows the shortcut's own name.
            MessageAction::AppShortcut(_) => t!(l, "message-actions-app-shortcuts"),
            MessageAction::Edit => t!(l, "message-action-edit"),
            MessageAction::Delete => t!(l, "message-action-delete"),
            // The menu names the file (see [`delete_file_label`]).
            MessageAction::DeleteFile(_) => t!(l, "message-action-delete-file"),
        }
        .into_owned()
    }

    /// The icon of the action in the menu and the hover bar.
    pub fn icon(self) -> IconName {
        match self {
            MessageAction::ReplyInThread => IconName::Threads,
            MessageAction::OpenThreadInSplit => IconName::PanelRight,
            MessageAction::AddReaction => IconName::Smile,
            MessageAction::Save | MessageAction::RemoveSaved => IconName::Bookmark,
            MessageAction::RemindMe => IconName::Bell,
            MessageAction::Pin | MessageAction::Unpin => IconName::Pin,
            MessageAction::CopyText => IconName::Copy,
            MessageAction::CopyLink => IconName::Link,
            MessageAction::Forward => IconName::Forward,
            MessageAction::MarkUnread => IconName::Inbox,
            MessageAction::OpenInNewWindow => IconName::External,
            MessageAction::PreviewLinks => IconName::Eye,
            MessageAction::CreateIssue => IconName::Plus,
            MessageAction::Plugin(_) => IconName::Plug,
            MessageAction::AppShortcut(_) => IconName::Zap,
            MessageAction::Edit => IconName::Pencil,
            MessageAction::Delete | MessageAction::DeleteFile(_) => IconName::Trash,
        }
    }

    /// The group of the menu the action belongs to; a divider goes between
    /// groups (the board's Reply/React/Save/Remind, link/unread/pin/window,
    /// edit/delete).
    pub fn group(self) -> u8 {
        match self {
            MessageAction::ReplyInThread
            | MessageAction::OpenThreadInSplit
            | MessageAction::AddReaction
            | MessageAction::Save
            | MessageAction::RemoveSaved
            | MessageAction::RemindMe => 0,
            MessageAction::CopyText
            | MessageAction::CopyLink
            | MessageAction::Forward
            | MessageAction::MarkUnread
            | MessageAction::Pin
            | MessageAction::Unpin
            | MessageAction::OpenInNewWindow => 1,
            MessageAction::Edit | MessageAction::DeleteFile(_) | MessageAction::Delete => 2,
            MessageAction::PreviewLinks | MessageAction::CreateIssue | MessageAction::Plugin(_) => {
                3
            }
            MessageAction::AppShortcut(_) => 4,
        }
    }

    /// A small number unique to the action, for element ids.
    pub fn ordinal(self) -> usize {
        match self {
            MessageAction::ReplyInThread => 0,
            MessageAction::AddReaction => 1,
            MessageAction::Save => 2,
            MessageAction::RemoveSaved => 3,
            MessageAction::RemindMe => 4,
            MessageAction::Pin => 5,
            MessageAction::Unpin => 6,
            MessageAction::CopyLink => 7,
            MessageAction::MarkUnread => 8,
            MessageAction::OpenInNewWindow => 9,
            MessageAction::PreviewLinks => 10,
            MessageAction::CreateIssue => 11,
            MessageAction::Edit => 12,
            MessageAction::Delete => 13,
            MessageAction::Forward => 14,
            MessageAction::CopyText => 15,
            MessageAction::OpenThreadInSplit => 16,
            MessageAction::Plugin(ix) => 17 + usize::from(ix),
            MessageAction::DeleteFile(ix) => 17 + MAX_PLUGIN_ACTIONS + usize::from(ix),
            MessageAction::AppShortcut(ix) => {
                17 + MAX_PLUGIN_ACTIONS + MAX_FILE_ACTIONS + usize::from(ix)
            }
        }
    }

    /// A step that cannot easily be undone (Delete): danger text.
    pub fn danger(self) -> bool {
        matches!(self, MessageAction::Delete | MessageAction::DeleteFile(_))
    }
}

/// One message action a plugin adds (its manifest's `[[message_actions]]`),
/// as the menu shows it in the plugins' group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginMenuAction {
    /// The plugin's name, on the entry's tag.
    pub plugin: gpui::SharedString,
    /// The entry's title, as the plugin's manifest gives it.
    pub label: gpui::SharedString,
}

/// Most plugin actions one message's menu lists.
pub const MAX_PLUGIN_ACTIONS: usize = 16;

/// Most app shortcuts one message's menu lists.
pub const MAX_APP_SHORTCUTS: usize = 16;

/// The actions of `m`, in menu order. `own` is whether the user wrote it and
/// `has_link` whether the provider can make a link to it.
pub fn actions_for(
    m: &Message,
    caps: &Capabilities,
    own: bool,
    has_link: bool,
) -> Vec<MessageAction> {
    if m.state != DeliveryState::Delivered {
        return Vec::new();
    }
    let mut out = Vec::new();
    if caps.threads {
        out.push(MessageAction::ReplyInThread);
        out.push(MessageAction::OpenThreadInSplit);
    }
    out.push(MessageAction::AddReaction);
    if caps.saved {
        out.push(if m.saved {
            MessageAction::RemoveSaved
        } else {
            MessageAction::Save
        });
    }
    if !(m.text.is_empty() && m.plain.is_empty()) {
        out.push(MessageAction::CopyText);
    }
    if has_link {
        out.push(MessageAction::CopyLink);
    }
    if caps.forward {
        out.push(MessageAction::Forward);
    }
    out.push(MessageAction::MarkUnread);
    if caps.pins {
        out.push(if m.pinned {
            MessageAction::Unpin
        } else {
            MessageAction::Pin
        });
    }
    out.push(MessageAction::OpenInNewWindow);
    if own && caps.edit {
        out.push(MessageAction::Edit);
    }
    if own && caps.delete_files {
        // One entry per file still there; a deleted one has no entry.
        for (ix, f) in m.files.iter().enumerate().take(MAX_FILE_ACTIONS) {
            if !f.tombstone {
                out.push(MessageAction::DeleteFile(ix as u8));
            }
        }
    }
    if own && caps.delete {
        out.push(MessageAction::Delete);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::test_support::{msg, uid};

    fn caps() -> Capabilities {
        Capabilities {
            threads: true,
            edit: true,
            delete: true,
            pins: true,
            saved: true,
            ..Default::default()
        }
    }

    fn mine() -> Message {
        let mut m = msg("C1", "1000.000001", "hello");
        m.author = Some(uid("u1"));
        m
    }

    fn theirs() -> Message {
        let mut m = msg("C1", "1000.000001", "hello");
        m.author = Some(uid("u2"));
        m
    }

    /// The board's menu order, grouped the way its dividers split it.
    #[test]
    fn own_messages_offer_the_board_order_in_three_groups() {
        assert_eq!(
            actions_for(&mine(), &caps(), true, true),
            [
                MessageAction::ReplyInThread,
                MessageAction::OpenThreadInSplit,
                MessageAction::AddReaction,
                MessageAction::Save,
                MessageAction::CopyText,
                MessageAction::CopyLink,
                MessageAction::MarkUnread,
                MessageAction::Pin,
                MessageAction::OpenInNewWindow,
                MessageAction::Edit,
                MessageAction::Delete,
            ]
        );
        let groups: Vec<u8> = actions_for(&mine(), &caps(), true, true)
            .into_iter()
            .map(MessageAction::group)
            .collect();
        assert_eq!(groups, [0, 0, 0, 0, 1, 1, 1, 1, 1, 2, 2]);
    }

    /// Others' messages never offer edit or delete, and the window entry is
    /// not a provider capability.
    #[test]
    fn others_messages_offer_no_edit_or_delete() {
        let acts = actions_for(&theirs(), &caps(), false, true);
        assert!(!acts.contains(&MessageAction::Edit));
        assert!(!acts.contains(&MessageAction::Delete));
        assert!(acts.contains(&MessageAction::OpenInNewWindow));

        let bare = actions_for(&theirs(), &Capabilities::default(), false, false);
        assert_eq!(
            bare,
            [
                MessageAction::AddReaction,
                MessageAction::CopyText,
                MessageAction::MarkUnread,
                MessageAction::OpenInNewWindow,
            ]
        );
    }

    /// A message with no text (only files) has nothing to copy.
    #[test]
    fn copy_text_needs_text() {
        let mut m = theirs();
        assert!(actions_for(&m, &caps(), false, true).contains(&MessageAction::CopyText));
        m.text = "".into();
        m.plain = "".into();
        assert!(!actions_for(&m, &caps(), false, true).contains(&MessageAction::CopyText));
    }

    fn file(id: &str, name: &str, tombstone: bool) -> domain::FileRef {
        domain::FileRef {
            id: domain::FileId(std::sync::Arc::from(id)),
            name: std::sync::Arc::from(name),
            title: None,
            mime: std::sync::Arc::from("text/plain"),
            size: 1,
            kind: domain::FileKind::Other,
            thumbs: std::sync::Arc::from([]),
            animated: std::sync::Arc::from([]),
            download: None,
            preview: None,
            lines: None,
            video: None,
            tombstone,
            ext: domain::ProviderExt::none(),
        }
    }

    fn files_caps() -> Capabilities {
        Capabilities {
            delete_files: true,
            ..caps()
        }
    }

    /// Delete file shows only on the user's own message, for a file that is
    /// still there, when the provider can delete files; it sits before
    /// Delete message.
    #[test]
    fn delete_file_is_offered_for_own_live_files_with_the_capability() {
        let mut m = mine();
        m.files = std::sync::Arc::from([file("F1", "a.txt", false), file("F2", "b.txt", true)]);
        let acts = actions_for(&m, &files_caps(), true, true);
        assert_eq!(
            &acts[acts.len() - 3..],
            [
                MessageAction::Edit,
                MessageAction::DeleteFile(0),
                MessageAction::Delete
            ]
        );
        assert!(!acts.contains(&MessageAction::DeleteFile(1)));
        assert!(!actions_for(&m, &caps(), true, true).contains(&MessageAction::DeleteFile(0)));
        assert!(
            !actions_for(&m, &files_caps(), false, true).contains(&MessageAction::DeleteFile(0))
        );
        assert!(
            !actions_for(&mine(), &files_caps(), true, true)
                .iter()
                .any(|a| matches!(a, MessageAction::DeleteFile(_)))
        );
    }

    #[test]
    fn several_files_get_one_entry_each_named_by_file() {
        let mut m = mine();
        m.files = std::sync::Arc::from([file("F1", "a.txt", false), file("F2", "b.txt", false)]);
        let acts = actions_for(&m, &files_caps(), true, true);
        assert!(acts.contains(&MessageAction::DeleteFile(0)));
        assert!(acts.contains(&MessageAction::DeleteFile(1)));
        assert!(MessageAction::DeleteFile(1).danger());
        let pref = i18n::LocalePref::Code("en".parse().unwrap());
        let l = i18n::Localizer::new(
            i18n::chain(&pref, &[], i18n::LocaleSet::embedded()),
            &[crate::catalog()],
        )
        .unwrap();
        let named = delete_file_label(&m, 1, &l);
        assert!(
            named.starts_with("Delete ") && named.contains("b.txt"),
            "{named}"
        );
        m.files = std::sync::Arc::from([file("F1", "a.txt", false)]);
        assert_eq!(delete_file_label(&m, 0, &l), "Delete file");
    }

    #[test]
    fn every_action_has_an_icon_and_only_delete_is_dangerous() {
        for a in [
            MessageAction::ReplyInThread,
            MessageAction::OpenThreadInSplit,
            MessageAction::AddReaction,
            MessageAction::Save,
            MessageAction::RemoveSaved,
            MessageAction::RemindMe,
            MessageAction::Pin,
            MessageAction::Unpin,
            MessageAction::CopyText,
            MessageAction::CopyLink,
            MessageAction::MarkUnread,
            MessageAction::OpenInNewWindow,
            MessageAction::PreviewLinks,
            MessageAction::CreateIssue,
            MessageAction::Edit,
            MessageAction::Delete,
        ] {
            let _ = a.icon();
            assert_eq!(a.danger(), a == MessageAction::Delete);
        }
    }
}
