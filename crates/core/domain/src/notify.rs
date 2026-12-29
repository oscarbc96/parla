//! Notification decision: pure and deterministic (time is injected).
//!
//! Callers only ask for a decision on live posts (`Effect::MaybeNotify`);
//! catch-up and history never notify.

use std::sync::Arc;

use jiff::civil::{Time, Weekday};
use settings::{DesktopNotifications, NotificationSettings, QuietHours, WorkspaceKey};

use crate::people::{ConversationPrefs, DndStatus, NotifyExtras, NotifyLevel};
use crate::rich::{Block, Broadcast, ContextItem, Inline, RichText};
use crate::unread::{direct_mention, mentions_self};
use crate::{
    Conversation, ConversationId, ConversationKind, Message, MessageId, MessageTs, UserId,
};

/// Longest notification body, in characters, ellipsis included.
pub const BODY_MAX_CHARS: usize = 200;

pub struct NotifyContext<'a> {
    pub settings: &'a NotificationSettings,
    pub self_user: &'a UserId,
    pub now: Time,
    /// The local weekday of `now`, for the quiet-hours days.
    pub weekday: Weekday,
    /// Wall clock in unix seconds, so the DND window check stays pure.
    pub now_unix: i64,
    /// The user's own do-not-disturb status, when known.
    pub dnd: Option<&'a DndStatus>,
    /// The conversation's notification level and mute flag, when loaded.
    pub prefs: Option<&'a ConversationPrefs>,
    /// Parla's own extras for the conversation (thread replies, sound, timed mute).
    pub extras: Option<&'a NotifyExtras>,
    /// The message is a reply in a thread the user follows (their own, or one
    /// they took part in); the shell knows, the decision stays pure.
    pub thread_followed: bool,
    /// The message is a reply in a thread the user started (their message is
    /// the root): it notifies even with thread replies off.
    pub thread_started_by_me: bool,
    pub focused: Option<&'a ConversationId>,
    pub window_active: bool,
    /// The workspace's user groups, so a mention of one the user is in counts.
    pub user_groups: Option<&'a crate::user_groups::UserGroups>,
    /// Highlight keywords the provider keeps; matched like `settings.keywords`.
    pub provider_keywords: &'a [Arc<str>],
    /// Builds the message as readable text ([`readable_text`] of its parsed
    /// rich text); called only for a notification that shows its preview.
    /// `None` falls back to the provider's plain text.
    pub readable: Option<&'a dyn Fn() -> String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub workspace: WorkspaceKey,
    pub conversation: ConversationId,
    pub message: MessageId,
    pub thread: Option<MessageTs>,
    /// Who wrote the message (user content, never translated).
    pub author: Arc<str>,
    /// The channel name, for a channel message; `None` for a direct or group
    /// conversation. The shell builds the localised title from these.
    pub channel: Option<Arc<str>>,
    /// The message text, cut to a notification-sized prefix; empty when the
    /// message only carries files.
    pub text: Arc<str>,
    /// Number of attached files (the body when `text` is empty).
    pub file_count: usize,
    /// The first file's title (or name), for a files-only body; `None` when
    /// the preview is hidden or there are no files.
    pub file_name: Option<Arc<str>>,
    /// The id of the sound to play (`mention_sound` for a mention or a direct
    /// or group conversation, else `sound`); `None` is silent (the setting is
    /// `none`, or the conversation's sound is off).
    pub sound: Option<Arc<str>>,
}

/// The names a notification body resolves mentions through: the same member,
/// conversation and user-group lookups the timeline uses.
pub trait NotifyNames {
    fn user(&self, id: &UserId) -> Option<Arc<str>>;
    fn conversation(&self, id: &ConversationId) -> Option<Arc<str>>;
    /// A user group's handle.
    fn group(&self, id: &str) -> Option<Arc<str>>;
}

/// The message as one readable plain text, the way the timeline reads it:
/// mentions by name (`unknown_user` for a member nobody knows, never an id),
/// links by label, styles dropped, quotes and lists flattened to lines,
/// whitespace collapsed. Cards (unfurls) count only when nothing else does.
pub fn readable_text(rich: &RichText, names: &dyn NotifyNames, unknown_user: &str) -> String {
    let r = Reader {
        names,
        unknown_user,
    };
    let mut lines = Vec::new();
    for b in rich.blocks.iter().filter(|b| !matches!(b, Block::Card(_))) {
        r.block(b, &mut lines);
    }
    if lines.iter().all(|l| l.trim().is_empty()) {
        for b in rich.blocks.iter() {
            r.block(b, &mut lines);
        }
    }
    let mut out = String::new();
    for line in lines.iter().flat_map(|l| l.split('\n')) {
        let mut words = line.split_whitespace().peekable();
        if words.peek().is_none() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        for (i, w) in words.enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    out
}

/// `text` cut to [`BODY_MAX_CHARS`], ending with an ellipsis when cut.
pub fn cut_body(text: &str) -> String {
    if text.chars().count() <= BODY_MAX_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(BODY_MAX_CHARS - 1).collect();
    out.truncate(out.trim_end().len());
    out.push('\u{2026}');
    out
}

struct Reader<'a> {
    names: &'a dyn NotifyNames,
    unknown_user: &'a str,
}

impl Reader<'_> {
    fn inlines(&self, items: &[Inline]) -> String {
        let mut out = String::new();
        for i in items {
            match i {
                Inline::Text { text, .. } | Inline::Code(text) => out.push_str(text),
                Inline::Link { url, label, .. } => {
                    out.push_str(label.as_deref().filter(|l| !l.is_empty()).unwrap_or(url))
                }
                Inline::User { id, label } => {
                    out.push('@');
                    match self.names.user(id) {
                        Some(n) => out.push_str(&n),
                        None => out.push_str(
                            label
                                .as_deref()
                                .filter(|l| !l.is_empty())
                                .unwrap_or(self.unknown_user),
                        ),
                    }
                }
                Inline::Conversation { id, label } => {
                    out.push('#');
                    match self.names.conversation(id).filter(|n| !n.is_empty()) {
                        Some(n) => out.push_str(&n),
                        None => out.push_str(label.as_deref().unwrap_or(&id.0)),
                    }
                }
                Inline::Group { id, label } => {
                    let handle = self.names.group(id).filter(|h| !h.is_empty());
                    let l = handle.as_deref().or(label.as_deref()).unwrap_or(id);
                    if !l.starts_with('@') {
                        out.push('@');
                    }
                    out.push_str(l);
                }
                Inline::Broadcast(b) => out.push_str(match b {
                    Broadcast::Here => "@here",
                    Broadcast::Channel => "@channel",
                    Broadcast::Everyone => "@everyone",
                }),
                Inline::Emoji(e) => match &e.unicode {
                    Some(u) => out.push_str(u),
                    None => {
                        out.push(':');
                        out.push_str(&e.shortcode);
                        out.push(':');
                    }
                },
                Inline::Date { fallback, .. } => out.push_str(fallback),
                Inline::LineBreak => out.push('\n'),
            }
        }
        out
    }

    fn block(&self, b: &Block, out: &mut Vec<String>) {
        match b {
            Block::Paragraph(i) | Block::Heading(i) => out.push(self.inlines(i)),
            Block::Quote(bs) => bs.iter().for_each(|b| self.block(b, out)),
            Block::Code { text, .. } => out.push(text.to_string()),
            Block::List { items, .. } => items.iter().for_each(|i| out.push(self.inlines(i))),
            // Calls and controls carry no message text of their own.
            Block::Divider | Block::Actions(_) | Block::Call(_) => {}
            Block::Image { alt, .. } => out.push(alt.to_string()),
            Block::Context(items) => {
                for i in items {
                    match i {
                        ContextItem::Text(t) => out.push(self.inlines(t)),
                        ContextItem::Image { alt, .. } => out.push(alt.to_string()),
                    }
                }
            }
            Block::Section {
                text,
                fields,
                accessory,
            } => {
                text.iter().for_each(|b| self.block(b, out));
                fields.iter().for_each(|f| out.push(self.inlines(f)));
                if let Some(a) = accessory {
                    self.block(a, out);
                }
            }
            Block::Table { rows, .. } => {
                for r in rows {
                    let cells: Vec<String> = r.iter().map(|c| self.inlines(c)).collect();
                    out.push(cells.join(" "));
                }
            }
            Block::Card(c) => {
                if let Some(t) = &c.title {
                    out.push(self.inlines(std::slice::from_ref(t)));
                }
                c.body.iter().for_each(|b| self.block(b, out));
            }
            Block::Columns(c) => {
                out.extend(c.label.as_deref().map(str::to_string));
                for c in c.rows.iter().flatten() {
                    c.blocks.iter().for_each(|b| self.block(b, out));
                }
            }
            Block::Tiles(tiles) => {
                for t in tiles {
                    out.extend(t.picture.as_ref().map(|p| p.alt.to_string()));
                    out.push(self.inlines(&t.title));
                    out.push(self.inlines(&t.subtitle));
                    t.body.iter().for_each(|b| self.block(b, out));
                }
            }
            // The numbers say nothing on one line.
            Block::Chart(c) => out.push(c.title.to_string()),
            Block::Unsupported { fallback } => out.push(fallback.to_string()),
        }
    }
}

fn parse_hm(s: &str) -> Option<Time> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (i8, i8) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    Time::new(h, m, 0, 0).ok()
}

fn same_day(day: settings::Weekday, wd: Weekday) -> bool {
    use settings::Weekday as S;
    matches!(
        (day, wd),
        (S::Mon, Weekday::Monday)
            | (S::Tue, Weekday::Tuesday)
            | (S::Wed, Weekday::Wednesday)
            | (S::Thu, Weekday::Thursday)
            | (S::Fri, Weekday::Friday)
            | (S::Sat, Weekday::Saturday)
            | (S::Sun, Weekday::Sunday)
    )
}

/// Window may wrap midnight; malformed times or an empty window never match.
/// `q.days` are the days a window starts on (empty: every day), so the part
/// after midnight belongs to the previous day.
fn in_quiet_hours(q: &QuietHours, now: Time, weekday: Weekday) -> bool {
    let (Some(from), Some(to)) = (parse_hm(&q.from), parse_hm(&q.to)) else {
        return false;
    };
    let on = |wd: Weekday| q.days.is_empty() || q.days.iter().any(|d| same_day(*d, wd));
    if from == to {
        false
    } else if from < to {
        now >= from && now < to && on(weekday)
    } else if now >= from {
        on(weekday)
    } else {
        now < to && on(weekday.wrapping_sub(1))
    }
}

/// Whether a local reminder's desktop alert may show: not when desktop
/// notifications are off, nor inside quiet hours. Pause is held by the caller.
pub fn reminder_alert_allowed(s: &NotificationSettings, now: Time, weekday: Weekday) -> bool {
    s.desktop != DesktopNotifications::None
        && !s
            .quiet_hours
            .as_ref()
            .is_some_and(|q| in_quiet_hours(q, now, weekday))
}

/// Neutral description of an account problem the shell reports with a native
/// notification. The shell builds the localised title/body and routes a click
/// back to sign-in. No provider names or types live here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionExpiredNotice {
    pub workspace: WorkspaceKey,
    /// The workspace's own name (user content, never translated).
    pub workspace_name: Arc<str>,
}

/// Case-insensitive whole-word match.
fn has_keyword<K: AsRef<str>>(text: &str, keywords: &[K]) -> bool {
    let text = text.to_lowercase();
    keywords.iter().any(|k| {
        let k = k.as_ref().trim().to_lowercase();
        if k.is_empty() {
            return false;
        }
        text.match_indices(&k).any(|(i, _)| {
            let before = text[..i].chars().next_back();
            let after = text[i + k.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    })
}

pub fn decide(
    ctx: &NotifyContext,
    ws: &WorkspaceKey,
    conv: &Conversation,
    m: &Message,
    author: &str,
) -> Option<Notification> {
    let s = ctx.settings;
    // M3: the user's own do-not-disturb suppresses everything first, and a
    // per-conversation level and mute flag replace the conversation's own.
    if ctx.dnd.is_some_and(|d| d.active(ctx.now_unix)) {
        return None;
    }
    let muted = ctx.prefs.map(|p| p.muted).unwrap_or(conv.is_muted)
        || ctx.extras.is_some_and(|e| e.muted_at(ctx.now_unix));
    let desktop = match ctx.prefs.map(|p| p.level) {
        Some(NotifyLevel::Nothing) => return None,
        Some(NotifyLevel::All) => DesktopNotifications::All,
        Some(NotifyLevel::Mentions) => DesktopNotifications::Mentions,
        Some(NotifyLevel::Default) | None => s.desktop,
    };
    if desktop == DesktopNotifications::None
        || m.author.as_ref() == Some(ctx.self_user)
        || (ctx.window_active && ctx.focused == Some(&conv.id))
        || s.quiet_hours
            .as_ref()
            .is_some_and(|q| in_quiet_hours(q, ctx.now, ctx.weekday))
    {
        return None;
    }
    // A label-less group token reads as its id; show (and match) the handle.
    let plain = match ctx.user_groups {
        Some(g) => std::borrow::Cow::Owned(crate::user_groups::resolve_group_text(
            &m.plain,
            &m.mentions,
            g,
        )),
        None => std::borrow::Cow::Borrowed(&*m.plain),
    };
    let direct = matches!(
        conv.kind,
        ConversationKind::Direct | ConversationKind::Group
    );
    let mention = mentions_self(m, ctx.self_user, conv.kind, ctx.user_groups);
    let threads_off = ctx.extras.is_some_and(|e| e.threads_off);
    let wanted = if muted {
        direct_mention(m, ctx.self_user)
    } else if m.thread_root.is_some() && threads_off {
        // The option off: a reply gets through by naming the user, or in a
        // thread the user started.
        mention || ctx.thread_started_by_me
    } else if m.thread_root.is_some() && ctx.thread_followed {
        true
    } else {
        match desktop {
            DesktopNotifications::None => false,
            DesktopNotifications::All => {
                conv.is_member
                    && (m.thread_root.is_none()
                        || mentions_self(m, ctx.self_user, conv.kind, ctx.user_groups))
            }
            DesktopNotifications::Mentions => {
                (conv.kind == ConversationKind::Direct && conv.is_member)
                    || mentions_self(m, ctx.self_user, conv.kind, ctx.user_groups)
                    || has_keyword(&plain, &s.keywords)
                    || has_keyword(&plain, ctx.provider_keywords)
            }
        }
    };
    if !wanted {
        return None;
    }
    let channel: Option<Arc<str>> = (!direct).then(|| conv.name.clone());
    // Preview off: sender and channel only, no text and no file count.
    let preview = s.show_preview;
    let text: Arc<str> = if preview {
        Arc::from(cut_body(
            &ctx.readable.map_or_else(|| plain.to_string(), |r| r()),
        ))
    } else {
        Arc::from("")
    };
    let file_name = m.files.first().filter(|_| preview).map(|f| {
        f.title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| f.name.clone())
    });
    let sound_id = if mention || direct {
        &s.mention_sound
    } else {
        &s.sound
    };
    let silent = sound_id == "none" || ctx.extras.is_some_and(|e| e.sound_off);
    Some(Notification {
        workspace: ws.clone(),
        conversation: conv.id.clone(),
        message: m.id.clone(),
        thread: m.thread_root.clone(),
        author: Arc::from(author),
        channel,
        text,
        file_count: if preview { m.files.len() } else { 0 },
        file_name,
        sound: (!silent).then(|| Arc::from(sound_id.as_str())),
    })
}
