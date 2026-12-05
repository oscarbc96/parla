//! The checks, one module per area of the protocol document.

mod admin;
mod apps;
mod bootstrap;
mod caps;
mod control;
mod conventions;
mod convs;
mod discovery;
mod documents;
mod e2ee;
mod files;
mod interactive;
mod kept;
mod messages;
mod notifications;
mod people;
mod readstate;
mod realtime;
mod search;
mod threads;

/// The named scopes the checks give a bot token that reads and posts: every
/// read but email, and the writes that change no files and no user groups.
pub(crate) const BOT_SCOPES: [&str; 21] = [
    "history_read",
    "channels_read",
    "channels_manage",
    "chat_write",
    "reactions_read",
    "reactions_write",
    "pins_read",
    "pins_write",
    "users_read",
    "usergroups_read",
    "files_read",
    "reminders_write",
    "emoji_read",
    "dnd_read",
    "views_write",
    "workflow_steps",
    "lists_read",
    "lists_write",
    "documents_write",
    "emoji_write",
    "profile_write",
];
mod webinars;

use crate::Check;

pub fn register(v: &mut Vec<Check>) {
    discovery::reg(v);
    conventions::reg(v);
    bootstrap::reg(v);
    messages::reg(v);
    threads::reg(v);
    readstate::reg(v);
    convs::reg(v);
    people::reg(v);
    files::reg(v);
    search::reg(v);
    kept::reg(v);
    admin::reg(v);
    interactive::reg(v);
    apps::reg(v);
    notifications::reg(v);
    documents::reg(v);
    realtime::reg(v);
    caps::reg(v);
    e2ee::reg(v);
    control::reg(v);
    webinars::reg(v);
}
