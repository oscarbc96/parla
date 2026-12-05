//! Wire frames from event rows, built from the current rows at delivery time.

use crate::store::db::Connection;
use parla_protocol::{DurableEvent, Event, MessageKind};

use super::error::Result;
use super::types::EventRow;
use super::{jobs, ops, people, reactions, threads};

fn str_of<'a>(row: &'a EventRow, key: &str) -> &'a str {
    row.payload[key].as_str().unwrap_or_default()
}

fn ts_of(row: &EventRow, key: &str) -> u64 {
    row.payload[key].as_u64().unwrap_or(0)
}

/// The event for `row` as `viewer` should see it, or `None` when there is
/// nothing to send (a message since deleted, a conversation the viewer may not
/// see, an event type this builder does not know).
pub(crate) fn build(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    row: &EventRow,
    now: u64,
) -> Result<Option<Event>> {
    let conv = str_of(row, "conversation");
    Ok(match row.kind.as_str() {
        "message_posted" | "message_updated" => {
            match ops::load_message(conn, viewer, conv, ts_of(row, "ts"))? {
                Some(m) if m.kind != MessageKind::Deleted => {
                    Some(if row.kind == "message_posted" {
                        Event::MessagePosted { message: m }
                    } else {
                        Event::MessageUpdated { message: m }
                    })
                }
                _ => None,
            }
        }
        "message_deleted" => Some(Event::MessageDeleted {
            conversation: conv.to_owned(),
            ts: ts_of(row, "ts"),
        }),
        "thread_updated" => {
            ops::load_message(conn, viewer, conv, ts_of(row, "root_ts"))?.map(|m| {
                Event::ThreadUpdated {
                    conversation: conv.to_owned(),
                    root_ts: m.ts,
                    reply_count: m.reply_count,
                    latest_reply: m.latest_reply,
                    reply_users: m.reply_users,
                }
            })
        }
        "read_marker" => {
            if !ops::is_conv_member(conn, conv, viewer)? {
                None
            } else {
                let s = ops::read_state(conn, ws, viewer, conv)?;
                Some(Event::ReadMarker {
                    conversation: conv.to_owned(),
                    ts: s.ts,
                    unread: s.unread,
                    mentions: s.mentions,
                })
            }
        }
        "reaction_changed" => {
            let ts = ts_of(row, "ts");
            match ops::load_message(conn, viewer, conv, ts)? {
                Some(m) if m.kind != MessageKind::Deleted => {
                    let emoji = str_of(row, "emoji");
                    Some(Event::ReactionChanged {
                        conversation: conv.to_owned(),
                        ts,
                        reaction: reactions::entry(conn, viewer, conv, ts, emoji)?,
                        user: str_of(row, "user").to_owned(),
                        added: row.payload["added"].as_bool().unwrap_or(false),
                    })
                }
                _ => None,
            }
        }
        "thread_inbox_changed" => Some(Event::ThreadInboxChanged {}),
        "thread_read_marker" => {
            let root = ts_of(row, "root_ts");
            if ops::is_conv_member(conn, conv, viewer)? {
                Some(Event::ThreadReadMarker {
                    conversation: conv.to_owned(),
                    root_ts: root,
                    ts: threads::read_marker(conn, conv, root, viewer)?,
                })
            } else {
                None
            }
        }
        "mentions_changed" => {
            if ops::is_conv_member(conn, conv, viewer)? {
                let s = ops::read_state(conn, ws, viewer, conv)?;
                Some(Event::MentionsChanged {
                    conversation: conv.to_owned(),
                    mentions: s.mentions,
                    ts: ts_of(row, "ts"),
                })
            } else {
                None
            }
        }
        "prefs_changed" => ops::prefs_of(conn, viewer, conv)?.map(|prefs| Event::PrefsChanged {
            conversation: conv.to_owned(),
            prefs,
        }),
        "conversation_updated" => match ops::conv_row(conn, ws, conv) {
            Ok(r)
                if ops::is_conv_member(conn, conv, viewer)?
                    || (r.kind == "channel"
                        && ops::workspace_role(conn, ws, viewer)?
                            .is_some_and(|role| role != "guest")) =>
            {
                Some(Event::ConversationUpdated {
                    conversation: ops::conversation_for(conn, viewer, &r)?,
                })
            }
            _ => None,
        },
        "conversation_removed" => Some(Event::ConversationRemoved {
            conversation: conv.to_owned(),
        }),
        "member_updated" if !guest_may_see(conn, ws, viewer, str_of(row, "user"))? => None,
        "member_updated" => match ops::member(conn, ws, str_of(row, "user"))? {
            Some(member) => Some(Event::MemberUpdated { member }),
            // Removed from the workspace: shown as deleted.
            None => super::admin::removed_member(conn, str_of(row, "user"))?
                .map(|member| Event::MemberUpdated { member }),
        },
        "policies_changed" => match ops::workspace_role(conn, ws, viewer)? {
            Some(role) => Some(Event::PoliciesChanged {
                policies: super::admin::policies_in(conn, ws, &role)?,
            }),
            None => None,
        },
        "file_deleted" => Some(Event::FileDeleted {
            file: str_of(row, "file").to_owned(),
        }),
        "file_updated" => Some(Event::FileUpdated {
            file: str_of(row, "file").to_owned(),
        }),
        "group_removed" => Some(Event::GroupRemoved {
            group: str_of(row, "group").to_owned(),
        }),
        "user_groups_changed" => Some(Event::UserGroupsChanged {}),
        "dnd_changed" => people::dnd_event(conn, ws, viewer, str_of(row, "user"), now)?,
        "workspace_updated" => Some(Event::WorkspaceUpdated {
            workspace: ops::workspace_info(conn, ws)?,
        }),
        "group_updated" => {
            ops::group(conn, str_of(row, "group"))?.map(|group| Event::GroupUpdated { group })
        }
        "pins_changed" => Some(Event::PinsChanged {
            conversation: conv.to_owned(),
        }),
        "bookmarks_changed" => Some(Event::BookmarksChanged {
            conversation: conv.to_owned(),
        }),
        "saved_changed" => Some(Event::SavedChanged {}),
        "scheduled_changed" => Some(Event::ScheduledChanged {}),
        "reminders_changed" => Some(Event::RemindersChanged {}),
        "emoji_changed" => Some(Event::EmojiChanged {}),
        "reminder_due" => jobs::reminder_by_id(conn, str_of(row, "reminder"))?
            .map(|reminder| Event::ReminderDue { reminder }),
        _ => super::extras::build(conn, ws, viewer, row)?,
    })
}

pub(crate) fn build_all(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    rows: &[EventRow],
    now: u64,
) -> Result<Vec<DurableEvent>> {
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        if let Some(event) = build(conn, ws, viewer, r, now)? {
            out.push(DurableEvent { seq: r.seq, event });
        }
    }
    Ok(out)
}

/// A guest hears about people they share a conversation with, and about
/// themselves; everyone else hears about everyone.
fn guest_may_see(conn: &Connection, ws: &str, viewer: &str, target: &str) -> Result<bool> {
    if viewer == target || ops::workspace_role(conn, ws, viewer)?.as_deref() != Some("guest") {
        return Ok(true);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_members a
           JOIN conversation_members b ON b.conversation = a.conversation
           JOIN conversations c ON c.id = a.conversation
           WHERE a.user = ?1 AND b.user = ?2 AND c.workspace = ?3)",
        [viewer, target, ws],
        |r| r.get(0),
    )?)
}
