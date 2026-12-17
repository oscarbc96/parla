//! The generic provider writes and reads (`Effect::Call`, `Effect::Load`).

use domain::{AdminCall, CallOutput, ChatProvider, Load, Loaded, ProviderCall, ProviderError};

/// Runs one provider write; the answer is what `Input::CallFinished` carries.
pub async fn call(p: &dyn ChatProvider, c: ProviderCall) -> Result<CallOutput, ProviderError> {
    match c {
        ProviderCall::Schedule {
            conversation,
            thread,
            text,
            post_at,
        } => p
            .schedule(&conversation, thread, &text, post_at)
            .await
            .map(CallOutput::Scheduled),
        ProviderCall::DeleteScheduled(s) => p.delete_scheduled(&s).await.map(|()| CallOutput::None),
        ProviderCall::AddReminder {
            text,
            when,
            due,
            user,
        } => p
            .add_reminder(&text, &when, due.as_ref(), user.as_ref())
            .await
            .map(CallOutput::Reminder),
        ProviderCall::SnoozeReminder { id, until } => p
            .snooze_reminder(&id, until)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::RemindMessage { message, due, .. } => p
            .remind_message(&message, due)
            .await
            .map(CallOutput::Reminder),
        ProviderCall::MigrateReminder { call: inner, .. } => Box::pin(call(p, *inner)).await,
        ProviderCall::CompleteReminder(id) => {
            p.complete_reminder(&id).await.map(|()| CallOutput::None)
        }
        ProviderCall::DeleteReminder(id) => p.delete_reminder(&id).await.map(|()| CallOutput::None),
        ProviderCall::SetStatus(s) => p.set_status(s).await.map(|()| CallOutput::None),
        ProviderCall::SetProfile(e) => p.set_profile(e).await.map(|()| CallOutput::None),
        ProviderCall::SetPhoto(path) => p.set_photo(path).await.map(|()| CallOutput::None),
        ProviderCall::RemovePhoto => p.remove_photo().await.map(|()| CallOutput::None),
        ProviderCall::SetPresence(s) => p.set_presence(s).await.map(|()| CallOutput::None),
        ProviderCall::WatchPresence(users) => {
            p.watch_presence(&users).await.map(|()| CallOutput::None)
        }
        ProviderCall::OpenDirect(u) => p.open_direct(&u).await.map(CallOutput::Conversation),
        ProviderCall::OpenGroup(users) => p.open_group(&users).await.map(CallOutput::Conversation),
        ProviderCall::CloseConversation(c) => {
            p.close_conversation(&c).await.map(|()| CallOutput::None)
        }
        ProviderCall::Snooze(m) => p.snooze(m).await.map(CallOutput::Dnd),
        ProviderCall::EndSnooze => p.end_snooze().await.map(CallOutput::Dnd),
        ProviderCall::SetNotifyPrefs {
            conversation,
            prefs,
        } => p
            .set_notify_prefs(&conversation, prefs)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::DeclineLiveCall { conversation, id } => p
            .decline_live_call(&conversation, &id)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::InviteToLiveCall {
            conversation,
            id,
            users,
        } => p
            .invite_to_live_call(&conversation, &id, &users)
            .await
            .map(CallOutput::Invite),
        ProviderCall::SetPinned { id, pinned } => {
            p.set_pinned(&id, pinned).await.map(|()| CallOutput::None)
        }
        ProviderCall::UpdateSaved { id, change } => {
            p.update_saved(&id, change).await.map(|()| CallOutput::None)
        }
        ProviderCall::SetSaved { id, saved } => {
            p.set_saved(&id, saved).await.map(|()| CallOutput::None)
        }
        ProviderCall::MarkActivityRead(item) => {
            p.mark_activity_read(&item).await.map(|()| CallOutput::None)
        }
        ProviderCall::SetThreadFollowed {
            root,
            follow,
            last_read,
        } => p
            .set_thread_followed(&root, follow, last_read.as_ref())
            .await
            .map(|()| CallOutput::None),
        ProviderCall::AddBookmark {
            conversation,
            title,
            link,
        } => p
            .add_bookmark(&conversation, &title, &link)
            .await
            .map(CallOutput::Bookmark),
        ProviderCall::EditBookmark {
            conversation,
            id,
            title,
            link,
        } => p
            .edit_bookmark(&conversation, &id, &title, &link)
            .await
            .map(CallOutput::Bookmark),
        ProviderCall::RemoveBookmark { conversation, id } => p
            .remove_bookmark(&conversation, &id)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::SetConversationStarred {
            conversation,
            starred,
        } => p
            .set_conversation_starred(&conversation, starred)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::SendMe { conversation, text } => p
            .send_me(&conversation, &text)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::Forward { message, to, note } => p
            .forward(&message, &to, &note)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::PressControl {
            message,
            control,
            input,
        } => p
            .press_control(&message, &control, &input)
            .await
            .map(|()| CallOutput::None),
        ProviderCall::SubmitForm { form, values } => {
            p.submit_form(&form, &values).await.map(CallOutput::Form)
        }
        ProviderCall::RunShortcut {
            shortcut,
            conversation,
            message,
        } => p
            .run_shortcut(&shortcut, &conversation, message.as_ref())
            .await
            .map(|()| CallOutput::None),
        ProviderCall::Admin(a) => admin(p, a).await,
    }
}

/// Runs one provider read; the answer is what `Input::Loaded` carries.
pub async fn load(p: &dyn ChatProvider, l: Load) -> Result<Loaded, ProviderError> {
    match l {
        Load::Scheduled => p.scheduled().await.map(Loaded::Scheduled),
        Load::Reminders => p.reminders().await.map(Loaded::Reminders),
        Load::Dnd => p.dnd().await.map(Loaded::Dnd),
        Load::DndUsers(users) => p.dnd_users(&users).await.map(Loaded::DndUsers),
        Load::NotifyPrefs => p.notify_prefs().await.map(Loaded::NotifyPrefs),
        Load::Starred => p.starred_conversations().await.map(Loaded::Starred),
        Load::AppShortcuts => p.app_shortcuts().await.map(Loaded::AppShortcuts),
        Load::Profile(u) => p.profile(&u).await.map(Loaded::Profile),
        Load::ProfileFields => p.profile_fields().await.map(Loaded::ProfileFields),
        Load::LiveCalls => p.live_calls().await.map(Loaded::LiveCalls),
        Load::Pins(c) => p.pins(&c).await.map(|v| Loaded::Pins(c, v)),
        Load::Bookmarks(c) => p.bookmarks(&c).await.map(|v| Loaded::Bookmarks(c, v)),
        Load::Saved { filter, cursor } => p
            .saved(filter, cursor)
            .await
            .map(|page| Loaded::Saved(filter, page)),
        Load::ThreadInbox { cursor } => p.thread_inbox(cursor).await.map(Loaded::ThreadInbox),
        Load::Activity { cursor } => p.activity(cursor).await.map(Loaded::Activity),
        Load::Message(id) => p.message(&id).await.map(Loaded::Message),
        Load::Conversation(id) => p.conversation(&id).await.map(Loaded::Conversation),
        Load::Members(ids) => p
            .members(&ids)
            .await
            .map(|found| Loaded::Members { asked: ids, found }),
        Load::ConversationMembers(c) => {
            p.conversation_members(&c)
                .await
                .map(|members| Loaded::ConversationMembers {
                    conversation: c,
                    members,
                })
        }
    }
}

/// Runs one channel admin write; `Create` and `Join` answer the conversation.
async fn admin(p: &dyn ChatProvider, a: AdminCall) -> Result<CallOutput, ProviderError> {
    let none = |r: Result<(), ProviderError>| r.map(|()| CallOutput::None);
    match a {
        AdminCall::Create { name, private } => p
            .create_channel(&name, private)
            .await
            .map(CallOutput::Conversation),
        AdminCall::Join(c) => p.join_conversation(&c).await.map(CallOutput::Conversation),
        AdminCall::Leave(c) => none(p.leave_conversation(&c).await),
        AdminCall::Archive(c) => none(p.archive_conversation(&c).await),
        AdminCall::Unarchive(c) => none(p.unarchive_conversation(&c).await),
        AdminCall::Rename { conversation, name } => {
            none(p.rename_conversation(&conversation, &name).await)
        }
        AdminCall::SetTopic {
            conversation,
            topic,
        } => none(p.set_topic(&conversation, &topic).await),
        AdminCall::SetPurpose {
            conversation,
            purpose,
        } => none(p.set_purpose(&conversation, &purpose).await),
        AdminCall::Invite {
            conversation,
            users,
        } => p
            .invite(&conversation, &users)
            .await
            .map(CallOutput::Invite),
        AdminCall::Remove { conversation, user } => {
            none(p.remove_member(&conversation, &user).await)
        }
    }
}
