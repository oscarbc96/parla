//! The message round trips: history, sends, replies, reactions, edits.

use std::sync::Arc;

use domain::{
    AppCommand, AppCommandError, ChatProvider, ClientMsgId, ConversationId, CustomEmoji, EmojiRef,
    FileId, HistoryPage, Message, MessageId, MessageTs, ProviderError, UserGroup, UserId,
};

/// One history page of `c`, older than `before` (the newest when `None`).
pub async fn history(
    p: &dyn ChatProvider,
    c: &ConversationId,
    before: Option<MessageTs>,
    page: u32,
) -> Result<HistoryPage, ProviderError> {
    p.history(c, before, page).await
}

/// Posts `text` to `c`; `id` makes the post idempotent.
pub async fn send(
    p: &dyn ChatProvider,
    c: &ConversationId,
    text: &str,
    id: ClientMsgId,
) -> Result<Message, ProviderError> {
    p.send(c, text, None, id).await
}

/// Posts a reply under `root`, optionally also to the channel.
pub async fn reply(
    p: &dyn ChatProvider,
    root: &MessageId,
    text: &str,
    broadcast: bool,
    id: ClientMsgId,
) -> Result<Message, ProviderError> {
    p.reply(&root.conversation, &root.ts, text, broadcast, id)
        .await
}

/// One page of the thread under `root`, after `after`.
pub async fn replies(
    p: &dyn ChatProvider,
    root: &MessageId,
    after: Option<MessageTs>,
    page: u32,
) -> Result<HistoryPage, ProviderError> {
    p.replies(&root.conversation, &root.ts, after, page).await
}

/// Adds or removes a reaction.
pub async fn react(
    p: &dyn ChatProvider,
    id: &MessageId,
    emoji: &EmojiRef,
    add: bool,
) -> Result<(), ProviderError> {
    p.react(id, emoji, add).await
}

/// Replaces the text of a message.
pub async fn edit(p: &dyn ChatProvider, id: &MessageId, text: &str) -> Result<(), ProviderError> {
    p.edit(id, text).await
}

/// Deletes a message.
pub async fn delete(p: &dyn ChatProvider, id: &MessageId) -> Result<(), ProviderError> {
    p.delete(id).await
}

/// Deletes an uploaded file.
pub async fn delete_file(p: &dyn ChatProvider, file: &FileId) -> Result<(), ProviderError> {
    p.delete_file(file).await
}

/// Marks the thread under `root` read up to `ts`.
pub async fn mark_thread_read(
    p: &dyn ChatProvider,
    root: &MessageId,
    ts: &MessageTs,
) -> Result<(), ProviderError> {
    p.mark_thread_read(&root.conversation, &root.ts, ts).await
}

/// The workspace's custom emoji.
pub async fn custom_emoji(p: &dyn ChatProvider) -> Result<Vec<CustomEmoji>, ProviderError> {
    p.custom_emoji().await
}

/// The workspace's app commands.
pub async fn app_commands(p: &dyn ChatProvider) -> Result<Vec<AppCommand>, ProviderError> {
    p.app_commands().await
}

/// Runs an app command. A direct call: it is never retried, because a second
/// run would repeat what the app did.
pub async fn run_app_command(
    p: &dyn ChatProvider,
    conversation: &ConversationId,
    thread: Option<&MessageTs>,
    cmd: &AppCommand,
    text: &str,
) -> Result<(), AppCommandError> {
    p.run_app_command(conversation, thread, cmd, text).await
}

/// The workspace's user groups.
pub async fn user_groups(p: &dyn ChatProvider) -> Result<Vec<UserGroup>, ProviderError> {
    p.user_groups().await
}

/// The members of user group `id`.
pub async fn user_group_members(
    p: &dyn ChatProvider,
    id: &str,
) -> Result<Vec<UserId>, ProviderError> {
    p.user_group_members(id).await
}

/// The messages strictly between `after` (the start when `None`) and `before`,
/// one catch-up page, newest first.
pub async fn between(
    p: &dyn ChatProvider,
    c: &ConversationId,
    after: Option<MessageTs>,
    before: MessageTs,
) -> Result<HistoryPage, ProviderError> {
    let after = after.unwrap_or_else(|| MessageTs(Arc::from("0.000000")));
    p.history_between(c, after, Some(before), domain::sync::CATCH_UP_PAGE)
        .await
}
