//! Slack types into the neutral `domain` model. No Slack type leaves this crate.

use std::collections::HashMap;
use std::sync::Arc;

use domain::{
    Conversation, ConversationCounts, ConversationId, ConversationKind, ConversationPrefs,
    DeliveryState, DndStatus, ImageRef, Member, Message, MessageId, MessageTs, NotifyLevel,
    ProviderError, ProviderEvent, ProviderExt, Reaction, RemoteUrl, Status, UserId,
};
use slack_api::{ApiError, ChannelCount, DndRaw, NotifyPrefsRaw, ProfileRaw, ThreadCounts, types};
use slack_realtime::event::{Presence, SlackEvent};

use crate::ext::{SlackConversationExt, SlackMessageExt};

pub(crate) fn ts_of(s: &str) -> MessageTs {
    MessageTs(Arc::from(s))
}

/// `None` for empty text and for Slack's "never" value (`0000000000.000000`).
pub(crate) fn ts_opt(s: &str) -> Option<MessageTs> {
    let secs = s.split('.').next().unwrap_or("");
    if secs.is_empty() || secs.bytes().all(|b| b == b'0') {
        return None;
    }
    Some(ts_of(s))
}

pub(crate) fn user_id(s: &str) -> UserId {
    UserId(Arc::from(s))
}

/// The user names inside a group DM's internal name (`mpdm-a--b--c-1`).
fn mpdm_handles(name: &str) -> Arc<[Arc<str>]> {
    let Some(body) = name.strip_prefix("mpdm-") else {
        return Arc::from([]);
    };
    let body = match body.rsplit_once('-') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => body,
    };
    body.split("--")
        .filter(|h| !h.is_empty())
        .map(Arc::from)
        .collect()
}

/// How long a group DM without an open flag counts as open after its last message.
const GROUP_DM_RECENT_SECS: i64 = 30 * 86_400;

/// Group DMs carry no `is_open` in what the web client loads, so openness is
/// inferred: open when unread, or when `client.counts` (which lists only
/// conversations with recent state) shows a message in the last 30 days.
/// `None` when the payload has the flag or the conversation is not a group DM.
pub fn group_dm_fallback_open(
    c: &types::Conversation,
    count: Option<&ChannelCount>,
    now_secs: i64,
) -> Option<bool> {
    if !c.is_mpim || c.is_open.is_some() {
        return None;
    }
    let Some(n) = count else { return Some(false) };
    let latest = n
        .latest
        .split('.')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    Some(n.has_unreads || now_secs - latest <= GROUP_DM_RECENT_SECS)
}

pub fn map_conversation(
    c: &types::Conversation,
    count: Option<&ChannelCount>,
    names: &impl Fn(&str) -> Option<Arc<str>>,
) -> Conversation {
    let kind = if c.is_im {
        ConversationKind::Direct
    } else if c.is_mpim {
        ConversationKind::Group
    } else if c.is_private || c.is_group {
        ConversationKind::PrivateChannel
    } else {
        ConversationKind::Channel
    };
    let name: Arc<str> = match (kind, c.user.as_deref()) {
        (ConversationKind::Direct, Some(u)) => names(u).unwrap_or_else(|| Arc::from("")),
        _ => Arc::from(c.name.as_deref().unwrap_or(&c.id)),
    };
    Conversation {
        id: ConversationId(Arc::from(c.id.as_str())),
        kind,
        name,
        peer: c.user.as_deref().filter(|_| c.is_im).map(user_id),
        is_member: c.is_member || c.is_im || c.is_mpim,
        is_archived: c.is_archived,
        is_open: c.is_open.unwrap_or(true),
        is_muted: false,
        last_read: count.and_then(|n| ts_opt(&n.last_read)),
        latest: count.and_then(|n| ts_opt(&n.latest)),
        unread: count.is_some_and(|n| n.has_unreads),
        mentions: count.map_or(0, |n| n.mention_count),
        thread_mentions: 0,
        participants: if kind == ConversationKind::Group {
            mpdm_handles(&c.name.clone().unwrap_or_default())
        } else {
            Arc::from([])
        },
        member_ids: if kind == ConversationKind::Group {
            c.members.iter().flatten().map(|u| user_id(u)).collect()
        } else {
            Arc::from([])
        },
        topic: Arc::from(c.topic.as_ref().map_or("", |t| t.value.as_str())),
        member_count: c.num_members,
        purpose: Arc::from(c.purpose.as_ref().map_or("", |t| t.value.as_str())),
        // Slack Connect only: `is_org_shared` is the same organisation's Grid.
        external: c.is_ext_shared == Some(true),
        ext: ProviderExt::new(SlackConversationExt {
            updated: c.updated,
            shared: [c.is_shared, c.is_ext_shared, c.is_org_shared]
                .into_iter()
                .flatten()
                .reduce(|a, b| a || b),
        }),
    }
}

fn reactions(m: &types::Message, me: Option<&str>) -> Arc<[Reaction]> {
    // Two Slack names for one emoji (`thumbsup` and `+1`) are one chip: users are
    // united and nobody is counted twice.
    let mut out: Vec<(Reaction, Vec<domain::UserId>)> = Vec::new();
    for r in m.reactions_typed() {
        let emoji = slack_markup::reaction_ref(&r.name);
        let count = r.count.max(r.users.len() as u32);
        let mine = me.is_some_and(|me| r.users.iter().any(|u| u == me));
        let users: Vec<domain::UserId> = r.users.iter().map(|u| user_id(u)).collect();
        match out.iter_mut().find(|(x, _)| x.emoji == emoji) {
            Some((x, all)) => {
                let fresh: Vec<_> = users.into_iter().filter(|u| !all.contains(u)).collect();
                let overlap = (r.users.len() - fresh.len()) as u32;
                x.count += count.saturating_sub(overlap);
                x.me |= mine;
                all.extend(fresh);
            }
            None => out.push((
                Reaction {
                    emoji,
                    count,
                    me: mine,
                    users: Arc::from([]),
                },
                users,
            )),
        }
    }
    out.into_iter()
        .map(|(mut r, users)| {
            r.users = users.into();
            r
        })
        .collect()
}

/// The files of the original message inside a forward (`is_share`
/// attachments carry them in `files`). The substring test keeps the common
/// message, with no forward, from parsing its attachments.
fn shared_files(attachments: Option<&serde_json::value::RawValue>) -> Vec<types::File> {
    let Some(raw) = attachments.filter(|a| a.get().contains("\"is_share\"")) else {
        return Vec::new();
    };
    #[derive(serde::Deserialize)]
    struct Att {
        #[serde(default)]
        is_share: bool,
        #[serde(default)]
        files: Vec<Box<serde_json::value::RawValue>>,
    }
    serde_json::from_str::<Vec<Att>>(raw.get())
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.is_share)
        .flat_map(|a| a.files)
        .filter_map(|f| serde_json::from_str(f.get()).ok())
        .collect()
}

/// `me`: the signed-in user, to flag own reactions.
pub fn map_message_as(channel: &str, m: types::Message, me: Option<&str>) -> Message {
    let text = slack_markup::ParsedText::new(&m.text);
    map_message_parsed(channel, m, me, text)
}

/// [`map_message_as`] for a caller that already parsed `m.text` into `text`.
pub(crate) fn map_message_parsed(
    channel: &str,
    m: types::Message,
    me: Option<&str>,
    text: slack_markup::ParsedText,
) -> Message {
    let thread_root = m.thread_ts.as_deref().filter(|t| *t != m.ts).map(ts_of);
    // The mentions come from the text even when the blocks replace it.
    let mentions: Arc<[_]> = text.mentions().into();
    let rich = text.into_message_from(
        m.blocks.as_deref(),
        m.attachments.as_deref(),
        m.room.as_deref(),
        m.bot_id.as_deref(),
        m.bot_profile.as_ref().and_then(|b| b.team_id.as_deref()),
    );
    let reactions = reactions(&m, me);
    // Only your own messages can be edited: rebuild their text from the blocks in the
    // composer's form (the server's `text` loses underline and writes styles in other
    // shapes), and spare everyone else's messages that work.
    let own = me.is_none_or(|me| m.user.as_deref() == Some(me));
    let edit_text = own
        .then(|| slack_markup::edit_text(m.blocks.as_deref()))
        .flatten();
    let files: Arc<[domain::FileRef]> = m
        .files_typed()
        .iter()
        .chain(shared_files(m.attachments.as_deref()).iter())
        .map(crate::files::map_file)
        .collect();
    Message {
        id: MessageId {
            conversation: ConversationId(Arc::from(channel)),
            ts: ts_of(&m.ts),
        },
        author: m.user.as_deref().or(m.bot_id.as_deref()).map(user_id),
        plain: Arc::from(rich.plain_text()),
        text: Arc::from(edit_text.as_deref().unwrap_or(&m.text)),
        thread_root,
        reply_count: m.reply_count.unwrap_or(0),
        edited: m.edited.as_ref().map(|e| ts_of(&e.ts)),
        client_msg_id: m
            .client_msg_id
            .as_deref()
            .map(|c| domain::ClientMsgId(Arc::from(c))),
        state: DeliveryState::Delivered,
        mentions,
        reactions,
        files,
        latest_reply: m.latest_reply.as_deref().and_then(ts_opt),
        reply_users: m.reply_users.iter().flatten().map(|u| user_id(u)).collect(),
        broadcast: m.subtype.as_deref() == Some("thread_broadcast"),
        pinned: m.pinned_to.iter().flatten().any(|c| c == channel),
        saved: m.is_starred.unwrap_or(false),
        notice: false,
        ephemeral: m.is_ephemeral.unwrap_or(false),
        ext: ProviderExt::new(SlackMessageExt {
            subtype: m.subtype,
            bot_id: m.bot_id,
            app_id: m.app_id,
            bot_team_id: m.bot_profile.and_then(|b| b.team_id),
            blocks: m.blocks,
            files: m.files,
            attachments: m.attachments,
            reactions: m.reactions,
            room: m.room,
        }),
    }
}

pub(crate) fn map_pin(channel: &str, p: slack_api::PinRaw) -> domain::Pin {
    domain::Pin {
        message: MessageId {
            conversation: ConversationId(Arc::from(channel)),
            ts: ts_of(&p.ts),
        },
        by: p.by.as_deref().map(user_id),
        at: p.at,
    }
}

pub(crate) fn map_bookmark(b: slack_api::BookmarkRaw) -> domain::Bookmark {
    domain::Bookmark {
        id: domain::BookmarkId(Arc::from(b.id.as_str())),
        conversation: ConversationId(Arc::from(b.channel.as_str())),
        title: Arc::from(b.title.as_str()),
        link: Arc::from(b.link.as_str()),
        emoji: b
            .emoji
            .as_deref()
            .filter(|e| !e.trim_matches(':').is_empty())
            .map(slack_markup::emoji_ref),
    }
}

pub(crate) fn map_saved(r: slack_api::SavedRaw) -> domain::SavedItem {
    domain::SavedItem {
        message: MessageId {
            conversation: ConversationId(Arc::from(r.channel.as_str())),
            ts: ts_of(&r.ts),
        },
        saved_at: r.saved_at,
        due: r.due,
        done: r.done,
        archived: r.archived,
    }
}

/// The kind a Slack activity item type stands for.
fn activity_kind(t: &str) -> domain::ActivityKind {
    use domain::ActivityKind as K;
    match t {
        "at_user"
        | "at_user_group"
        | "at_channel"
        | "at_everyone"
        | "keyword"
        | "unjoined_channel_mention"
        | "code_review_requested" => K::Mention,
        "message_reaction" => K::Reaction,
        "internal_channel_invite"
        | "external_channel_invite"
        | "external_dm_invite"
        | "quietly_added_to_channel" => K::Invite,
        "thread_v2" => K::Thread,
        "dm" => K::DirectMessage,
        "channel" => K::Channel,
        "bot_dm_bundle" => K::App,
        "saved_reminder" => K::Reminder,
        _ => K::Other,
    }
}

/// One activity feed item. `None` for an archived item and for one that points at no
/// conversation (the web client shows nothing for those either).
pub(crate) fn map_activity(r: slack_api::ActivityRaw) -> Option<domain::ActivityItem> {
    if r.archived {
        return None;
    }
    let kind = activity_kind(&r.kind);
    // The payload that is there says where the item points: a thread bundle, a message
    // (mention, reaction, invitation) or the newest message of a DM or channel bundle.
    let (channel, message_ts, thread, count) = if let Some(t) = &r.thread {
        (
            t.channel.as_str(),
            t.latest_ts.as_str(),
            Some(t.thread_ts.as_str()),
            t.unread,
        )
    } else if let Some(m) = &r.message {
        (m.channel.as_str(), m.ts.as_str(), m.thread_ts.as_deref(), 0)
    } else {
        let l = r.dm.as_ref().or(r.channel.as_ref())?;
        (l.channel.as_str(), l.ts.as_str(), None, l.unread)
    };
    if channel.is_empty() {
        return None;
    }
    let conversation = ConversationId(Arc::from(channel));
    let actor = match (&r.reaction, &r.message) {
        (Some(re), _) if kind == domain::ActivityKind::Reaction => Some(re.user.as_str()),
        (_, Some(m)) => m.author.as_deref(),
        _ => None,
    }
    .filter(|u| !u.is_empty())
    .map(user_id);
    Some(domain::ActivityItem {
        key: Arc::from(r.key.as_str()),
        kind,
        at: ts_of(&r.feed_ts),
        unread: r.unread,
        message: ts_opt(message_ts).map(|ts| MessageId {
            conversation: conversation.clone(),
            ts,
        }),
        conversation,
        thread: thread.and_then(ts_opt),
        actor,
        reaction: r
            .reaction
            .filter(|_| kind == domain::ActivityKind::Reaction)
            .map(|re| Arc::from(re.name.as_str())),
        count,
    })
}

/// Unread replies are counted as sent; a mention is a reply that names `me`.
pub(crate) fn map_inbox(t: slack_api::InboxRaw, me: &str) -> domain::InboxThread {
    let mentions = t
        .unread_replies
        .iter()
        .filter(|m| {
            slack_markup::mentions(&m.text)
                .iter()
                .any(|x| matches!(x, domain::Mention::User(u) if &*u.0 == me))
        })
        .count() as u32;
    domain::InboxThread {
        root: MessageId {
            conversation: ConversationId(Arc::from(t.channel.as_str())),
            ts: ts_of(&t.root_ts),
        },
        unread_replies: t.unread_replies.len() as u32,
        mentions,
        latest: ts_of(&t.latest),
    }
}

pub fn map_message(channel: &str, m: types::Message) -> Message {
    map_message_as(channel, m, None)
}

/// The signed-in user's own team and organisation, to tell people from
/// another organisation from the own ones.
#[derive(Clone, Debug, Default)]
pub struct Home {
    /// The signed-in workspace's team id; empty when not known (nobody is
    /// then external).
    pub team: String,
    /// Its Enterprise Grid organisation, if any.
    pub enterprise: Option<String>,
    /// Whether `enterprise` has been read yet. Until then a user that has an
    /// organisation of their own is not called external (it may be a sibling
    /// workspace of ours).
    pub enterprise_known: bool,
}

impl Home {
    pub fn new(team: impl Into<String>, enterprise: Option<String>) -> Self {
        Self {
            team: team.into(),
            enterprise,
            enterprise_known: true,
        }
    }

    /// The team is known, its organisation is not yet.
    pub fn unknown_enterprise(team: impl Into<String>) -> Self {
        Self {
            team: team.into(),
            enterprise: None,
            enterprise_known: false,
        }
    }

    /// Whether `u` belongs to another organisation than ours: a team id that
    /// is not ours and, on Grid, an organisation that is not ours either (a
    /// user without `enterprise_user` is not external when we are on Grid).
    pub fn is_external(&self, u: &types::User) -> bool {
        if self.team.is_empty() || u.team_id.is_empty() || u.team_id == self.team {
            return false;
        }
        match u
            .enterprise_user
            .as_ref()
            .map(|e| e.enterprise_id.as_str())
            .filter(|e| !e.is_empty())
        {
            // On Grid a payload without `enterprise_user` (search results,
            // `user_change` frames) is not proof of another organisation.
            None => self.enterprise.is_none(),
            Some(e) if self.enterprise.as_deref() == Some(e) => false,
            Some(_) => self.enterprise_known,
        }
    }
}

pub fn map_user(u: types::User) -> Member {
    map_user_in(u, &Home::default())
}

pub fn map_user_in(u: types::User, home: &Home) -> Member {
    let external = home.is_external(&u);
    let display = if u.profile.display_name.is_empty() {
        if u.profile.real_name.is_empty() {
            u.name.as_str()
        } else {
            u.profile.real_name.as_str()
        }
    } else {
        u.profile.display_name.as_str()
    };
    Member {
        id: user_id(&u.id),
        display_name: Arc::from(display),
        real_name: Arc::from(u.profile.real_name.as_str()),
        handle: Arc::from(u.name.as_str()),
        // The built-in bot comes as a user without `is_bot`.
        is_bot: u.is_bot || u.id == "USLACKBOT",
        deleted: u.deleted,
        status: status_of(
            &u.profile.status_text,
            &u.profile.status_emoji,
            u.profile.status_expiration,
        ),
        title: Some(u.profile.title.as_str())
            .filter(|t| !t.trim().is_empty())
            .map(Arc::from),
        tz: u.tz.as_deref().filter(|t| !t.is_empty()).map(Arc::from),
        avatar: domain::Avatar::new(
            avatar_ref([
                u.profile.image_72.as_deref(),
                u.profile.image_48.as_deref(),
                u.profile.image_192.as_deref(),
                u.profile.image_512.as_deref(),
            ]),
            avatar_ref([
                u.profile.image_192.as_deref(),
                u.profile.image_512.as_deref(),
                u.profile.image_72.as_deref(),
                u.profile.image_48.as_deref(),
            ]),
        ),
        external,
        org: None,
        details: details_of(&u.profile),
        ext: ProviderExt::none(),
    }
}

/// What else the directory says about a person, one value per line.
fn details_of(p: &types::Profile) -> Option<Arc<str>> {
    let lines: Vec<String> = [&p.email, &p.phone, &p.pronouns]
        .into_iter()
        .chain(&p.fields)
        .map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|v| !v.is_empty())
        .collect();
    (!lines.is_empty()).then(|| Arc::from(lines.join("\n")))
}

/// The first usable picture URL: `https` only. A Slack host is fetched through
/// the session (`Provider`); any other (a gravatar) without credentials (`Web`).
/// Callers list the sizes nearest 2x the row avatar first.
pub(crate) fn avatar_ref<'a>(urls: impl IntoIterator<Item = Option<&'a str>>) -> Option<ImageRef> {
    let u = urls
        .into_iter()
        .flatten()
        .find(|u| u.starts_with("https://"))?;
    let on_slack = url::Url::parse(u)
        .map(|p| slack_api::is_file_host(&p))
        .unwrap_or(false);
    Some(if on_slack {
        ImageRef::Provider(RemoteUrl(Arc::from(u)))
    } else {
        ImageRef::Web(Arc::from(u))
    })
}

/// A status from the text, `:emoji:` and expiry; `None` when both text and emoji are empty.
pub(crate) fn status_of(text: &str, emoji: &str, expiration: i64) -> Option<Status> {
    let (text, emoji) = (text.trim(), emoji.trim());
    if text.is_empty() && emoji.is_empty() {
        return None;
    }
    Some(Status {
        emoji: (!emoji.trim_matches(':').is_empty()).then(|| slack_markup::reaction_ref(emoji)),
        text: Arc::from(text),
        expires: (expiration > 0).then_some(expiration),
    })
}

/// `0` and negative stamps mean "none".
fn stamp(ts: i64) -> Option<i64> {
    (ts > 0).then_some(ts)
}

pub(crate) fn map_dnd(d: &DndRaw) -> DndStatus {
    DndStatus {
        enabled: d.dnd_enabled,
        next_start: stamp(d.next_dnd_start_ts),
        next_end: stamp(d.next_dnd_end_ts),
        snooze_until: if d.snooze_enabled {
            stamp(d.snooze_endtime)
        } else {
            None
        },
    }
}

pub(crate) fn map_profile(p: ProfileRaw) -> domain::Profile {
    let opt = |s: &str| (!s.is_empty()).then(|| Arc::<str>::from(s));
    let display: &str = if !p.display_name.is_empty() {
        &p.display_name
    } else {
        &p.real_name
    };
    domain::Profile {
        user: user_id(&p.id),
        display_name: Arc::from(display),
        own_display_name: Arc::from(p.display_name.as_str()),
        real_name: Arc::from(p.real_name.as_str()),
        title: opt(&p.title),
        pronouns: opt(&p.pronouns),
        tz: p.tz.as_deref().and_then(opt),
        status: status_of(&p.status_text, &p.status_emoji, p.status_expiration),
        email: opt(&p.email),
        phone: opt(&p.phone),
        fields: p
            .fields
            .iter()
            .map(|(id, l, v)| domain::ProfileField {
                id: Arc::from(id.as_str()),
                label: Arc::from(l.as_str()),
                value: Arc::from(v.as_str()),
            })
            .collect(),
        image: avatar_ref([p.image.as_deref()]),
        is_bot: p.is_bot,
        deleted: p.deleted,
    }
}

pub(crate) fn map_notify_prefs(p: &NotifyPrefsRaw) -> HashMap<ConversationId, ConversationPrefs> {
    p.channels
        .iter()
        .filter(|c| !c.id.is_empty())
        .map(|c| {
            let level = match c.desktop.as_deref() {
                Some("everything") => NotifyLevel::All,
                // The web client writes `mentions_dms`; `mentions` is the older spelling.
                Some("mentions_dms" | "mentions") => NotifyLevel::Mentions,
                Some("nothing") => NotifyLevel::Nothing,
                _ => NotifyLevel::Default,
            };
            (
                ConversationId(Arc::from(c.id.as_str())),
                ConversationPrefs {
                    level,
                    muted: c.muted,
                },
            )
        })
        .collect()
}

/// The `desktop` value sent for a level. `everything` and `mentions_dms` are captured;
/// `nothing` and `default` are unverified.
pub(crate) fn level_value(l: NotifyLevel) -> &'static str {
    match l {
        NotifyLevel::Default => "default",
        NotifyLevel::All => "everything",
        NotifyLevel::Mentions => "mentions_dms",
        NotifyLevel::Nothing => "nothing",
    }
}

/// The provider's highlight keywords as the event payload.
pub(crate) fn map_keywords(p: &NotifyPrefsRaw) -> Vec<Arc<str>> {
    p.keywords.iter().map(|k| Arc::from(k.as_str())).collect()
}

pub(crate) fn map_counts(c: &ChannelCount, threads: &ThreadCounts) -> ConversationCounts {
    ConversationCounts {
        conversation: ConversationId(Arc::from(c.id.as_str())),
        latest: ts_opt(&c.latest),
        last_read: ts_opt(&c.last_read),
        unread: c.has_unreads,
        mentions: c.mention_count,
        thread_mentions: thread_mentions_of(threads, &c.id),
    }
}

/// Unread thread mentions under `id`; none when the map leaves it out.
pub(crate) fn thread_mentions_of(threads: &ThreadCounts, id: &str) -> u32 {
    threads
        .mention_count_by_channel
        .get(id)
        .copied()
        .unwrap_or(0)
}

/// The whole thread mention state, by conversation.
fn thread_mentions_by(t: &ThreadCounts) -> std::collections::HashMap<ConversationId, u32> {
    t.mention_count_by_channel
        .iter()
        .map(|(c, n)| (ConversationId(Arc::from(c.as_str())), *n))
        .collect()
}

fn reaction_event(
    user: &str,
    reaction: &str,
    channel: &str,
    ts: &str,
    added: bool,
) -> ProviderEvent {
    ProviderEvent::ReactionChanged {
        id: MessageId {
            conversation: ConversationId(Arc::from(channel)),
            ts: ts_of(ts),
        },
        emoji: slack_markup::reaction_ref(reaction),
        user: user_id(user),
        added,
    }
}

/// A pin or unpin of one message.
fn pin_event(channel: &str, ts: &str, pinned: bool) -> ProviderEvent {
    ProviderEvent::PinChanged {
        id: MessageId {
            conversation: ConversationId(Arc::from(channel)),
            ts: ts_of(ts),
        },
        pinned,
    }
}

/// All neutral events a frame stands for (a batched presence change is several).
/// `me` is the signed-in user, who a huddle join may ring.
pub fn map_events_as(e: SlackEvent, me: Option<&str>) -> Vec<ProviderEvent> {
    match e {
        SlackEvent::Message { channel, message } => {
            let m = *message;
            vec![ProviderEvent::MessagePosted(map_message_as(&channel, m, me))]
        }
        // The inner message is the whole edited message (text, blocks, files, unfurls,
        // `edited` only when a person edited it), so it replaces every held copy.
        SlackEvent::MessageChanged { channel, message } => {
            let m = *message;
            vec![ProviderEvent::MessageUpdated(map_message_as(
                &channel, m, me,
            ))]
        }
        SlackEvent::MessageDeleted {
            channel,
            deleted_ts,
        } => {
            vec![ProviderEvent::MessageDeleted(MessageId {
                conversation: ConversationId(Arc::from(channel.as_str())),
                ts: ts_of(&deleted_ts),
            })]
        }
        SlackEvent::ChannelMarked { channel, ts } => vec![ProviderEvent::ReadMarker {
            conversation: ConversationId(Arc::from(channel.as_str())),
            ts: ts_of(&ts),
        }],
        SlackEvent::UserTyping {
            channel,
            user,
            thread_ts,
        } => vec![ProviderEvent::Typing {
            conversation: ConversationId(Arc::from(channel.as_str())),
            user: user_id(&user),
            thread: thread_ts.as_deref().map(ts_of),
        }],
        SlackEvent::PresenceChange { users, presence } => users
            .iter()
            .map(|u| ProviderEvent::Presence {
                user: user_id(u),
                active: presence == Presence::Active,
            })
            .collect(),
        SlackEvent::UserChange { user } => {
            if user.id.is_empty() {
                return Vec::new();
            }
            let m = map_user(*user);
            let id = m.id.clone();
            vec![
                ProviderEvent::MemberUpdated(m),
                ProviderEvent::ProfileChanged(id),
            ]
        }
        SlackEvent::DndUpdated { user, dnd } | SlackEvent::DndUpdatedUser { user, dnd } => {
            if user.is_empty() {
                return Vec::new();
            }
            vec![ProviderEvent::DndChanged {
                user: user_id(&user),
                status: map_dnd(&dnd),
            }]
        }
        SlackEvent::MessageReplied { channel, message } => vec![ProviderEvent::ThreadUpdated {
            root: MessageId {
                conversation: ConversationId(Arc::from(channel.as_str())),
                ts: ts_of(&message.ts),
            },
            reply_count: message.reply_count.unwrap_or(0),
            latest_reply: message.latest_reply.as_deref().and_then(ts_opt),
            reply_users: message
                .reply_users
                .iter()
                .flatten()
                .map(|u| user_id(u))
                .collect(),
        }],
        SlackEvent::ThreadMarked {
            channel,
            thread_ts,
            ts,
        } => vec![
            ProviderEvent::ThreadReadMarker {
                root: MessageId {
                    conversation: ConversationId(Arc::from(channel.as_str())),
                    ts: ts_of(&thread_ts),
                },
                ts: ts_of(&ts),
            },
            // The Threads view shows unread counts: a read mark makes it stale.
            ProviderEvent::ThreadInboxChanged,
        ],
        // An archived entry leaves the feed; the web client drops it the same way.
        SlackEvent::ActivityUpdated { entry } if entry.archived => {
            vec![ProviderEvent::ActivityRemoved {
                key: Arc::from(entry.key.as_str()),
            }]
        }
        SlackEvent::ActivityUpdated { entry } => map_activity(*entry)
            .map(ProviderEvent::ActivityChanged)
            .into_iter()
            .collect(),
        SlackEvent::ActivityDeleted { key } => vec![ProviderEvent::ActivityRemoved {
            key: Arc::from(key.as_str()),
        }],
        SlackEvent::PinAdded { channel, ts } => vec![pin_event(&channel, &ts, true)],
        SlackEvent::PinRemoved { channel, ts } => vec![pin_event(&channel, &ts, false)],
        SlackEvent::BookmarksChanged { channel } => vec![ProviderEvent::BookmarksChanged(
            ConversationId(Arc::from(channel.as_str())),
        )],
        SlackEvent::SavedChanged => vec![ProviderEvent::SavedChanged],
        SlackEvent::ConversationStarred { channel, starred } => {
            vec![ProviderEvent::StarredChanged {
                conversation: ConversationId(Arc::from(channel.as_str())),
                starred,
            }]
        }
        // One frame feeds both lists: Reminders and the Later view are read again.
        SlackEvent::SavedItemChanged => {
            vec![ProviderEvent::RemindersChanged, ProviderEvent::SavedChanged]
        }
        // Section frames need the order of the whole list (system sections included), which
        // only the provider holds: the pump maps them (`sections::change_of`).
        SlackEvent::SectionUpserted { .. }
        | SlackEvent::SectionDeleted { .. }
        | SlackEvent::SectionChannelsAdded { .. }
        | SlackEvent::SectionChannelsRemoved { .. } => vec![],
        // Draft frames need the id map the provider holds: the pump maps them
        // (`Shared::draft_event`).
        SlackEvent::DraftUpserted { .. }
        | SlackEvent::DraftDeleted { .. }
        | SlackEvent::DraftSent { .. } => vec![],
        SlackEvent::ThreadInboxChanged => vec![ProviderEvent::ThreadInboxChanged],
        SlackEvent::ThreadState(t) => vec![
            ProviderEvent::ThreadMentionCounts(thread_mentions_by(&t)),
            ProviderEvent::ThreadInboxChanged,
        ],
        SlackEvent::ThreadSubscribed {
            channel,
            thread_ts,
            active,
        } => vec![
            ProviderEvent::ThreadFollowChanged {
                root: MessageId {
                    conversation: ConversationId(Arc::from(channel.as_str())),
                    ts: ts_of(&thread_ts),
                },
                followed: active,
            },
            ProviderEvent::ThreadInboxChanged,
        ],
        SlackEvent::ReactionAdded {
            user,
            reaction,
            channel,
            ts,
        } => vec![reaction_event(&user, &reaction, &channel, &ts, true)],
        SlackEvent::ReactionRemoved {
            user,
            reaction,
            channel,
            ts,
        } => vec![reaction_event(&user, &reaction, &channel, &ts, false)],
        SlackEvent::FileDeleted { file_id } => {
            vec![ProviderEvent::FileDeleted(domain::FileId(Arc::from(
                file_id,
            )))]
        }
        SlackEvent::Huddle { event, .. } => crate::huddles::map_huddle(*event, me),
        SlackEvent::EmojiChanged => vec![ProviderEvent::CustomEmojiChanged],
        SlackEvent::AppsChanged => vec![ProviderEvent::AppCommandsChanged],
        SlackEvent::UserGroupUpserted { id, .. } if id.is_empty() => Vec::new(),
        SlackEvent::UserGroupUpserted { id, deleted: true, .. } => {
            vec![ProviderEvent::UserGroupRemoved(Arc::from(id.as_str()))]
        }
        // A live group without a handle cannot be mentioned or shown.
        SlackEvent::UserGroupUpserted { handle, .. } if handle.is_empty() => Vec::new(),
        SlackEvent::UserGroupUpserted {
            id,
            handle,
            name,
            description,
            user_count,
            users,
            created,
            ..
        } => {
            // Without member ids an update cannot say whether the signed-in user
            // is still in the group: the domain keeps what it holds.
            let known = users.is_some() || created;
            let users = users.unwrap_or_default();
            let group = domain::UserGroup {
                is_member: me.is_some_and(|m| users.iter().any(|u| u == m)),
                member_count: user_count.max(u32::try_from(users.len()).unwrap_or(u32::MAX)),
                id: Arc::from(id.as_str()),
                handle: Arc::from(handle.as_str()),
                name: Arc::from(name.as_str()),
                description: Arc::from(description.as_str()),
            };
            vec![if known {
                ProviderEvent::UserGroupChanged(group)
            } else {
                ProviderEvent::UserGroupDetailsChanged(group)
            }]
        }
        SlackEvent::UserGroupMembersChanged { id, added, removed } => {
            let ids = |l: Vec<String>| {
                l.into_iter()
                    .filter(|u| !u.is_empty())
                    .map(|u| UserId(Arc::from(u.as_str())))
                    .collect::<Vec<_>>()
            };
            if id.is_empty() {
                Vec::new()
            } else {
                vec![ProviderEvent::UserGroupMembersChanged {
                    id: Arc::from(id.as_str()),
                    added: ids(added),
                    removed: ids(removed),
                }]
            }
        }
        SlackEvent::UserGroupSelf { id, joined } => match me {
            Some(me) if !id.is_empty() => {
                let me = vec![UserId(Arc::from(me))];
                let none = Vec::new();
                vec![ProviderEvent::UserGroupMembersChanged {
                    id: Arc::from(id.as_str()),
                    added: if joined { me.clone() } else { none.clone() },
                    removed: if joined { none } else { me },
                }]
            }
            _ => Vec::new(),
        },
        SlackEvent::TeamRename { name } => vec![ProviderEvent::WorkspaceRenamed {
            name: Arc::from(name.as_str()),
        }],
        // A refresh needs `files_info`, which only the async provider can do.
        SlackEvent::FileShared { .. } | SlackEvent::FileChange { .. } => Vec::new(),
        SlackEvent::ChannelRenamed { channel, name } => vec![meta(&channel, |m| {
            m.name = Some(Arc::from(name.as_str()));
        })],
        SlackEvent::ChannelArchived { channel, archived } => {
            vec![meta(&channel, |m| m.is_archived = Some(archived))]
        }
        SlackEvent::ConversationOpen {
            channel,
            open,
            member,
        } => vec![meta(&channel, |m| {
            m.is_open = Some(open);
            if member {
                m.is_member = Some(true);
            }
        })],
        SlackEvent::ChannelLeft { channel } => vec![meta(&channel, |m| m.is_member = Some(false))],
        // The signed-in user's own membership changes the list itself; anyone
        // else's changes its member list and count.
        SlackEvent::MemberJoined { channel, user } if me == Some(user.as_str()) => {
            vec![meta(&channel, |m| m.is_member = Some(true))]
        }
        SlackEvent::MemberLeft { channel, user } if me == Some(user.as_str()) => {
            vec![meta(&channel, |m| m.is_member = Some(false))]
        }
        SlackEvent::MemberJoined { channel, user } => vec![member(&channel, &user, true)],
        SlackEvent::MemberLeft { channel, user } => vec![member(&channel, &user, false)],
        SlackEvent::ViewOpened { view, .. } => crate::interact::map_view(view.get())
            .map(ProviderEvent::FormOpened)
            .into_iter()
            .collect(),
        SlackEvent::ViewUpdated { view } => crate::interact::map_view(view.get())
            .map(ProviderEvent::FormUpdated)
            .into_iter()
            .collect(),
        SlackEvent::Hello
        // The notification prefs need `prefs_get`, which only the async provider can do.
        | SlackEvent::PrefChange { .. }
        | SlackEvent::Pong { .. }
        // `conn.rs` consumes these two before the pump ever sees them.
        | SlackEvent::ReconnectUrl { .. }
        | SlackEvent::Goodbye
        | SlackEvent::Error { .. }
        | SlackEvent::Unknown { .. } => Vec::new(),
    }
}

/// A metadata change of `channel` with the fields `f` sets.
fn meta(channel: &str, f: impl FnOnce(&mut domain::ConversationMeta)) -> ProviderEvent {
    let mut m = domain::ConversationMeta::new(ConversationId(Arc::from(channel)));
    f(&mut m);
    ProviderEvent::ConversationMetaChanged(m)
}

/// Someone else joining (`joined`) or leaving `channel`.
fn member(channel: &str, user: &str, joined: bool) -> ProviderEvent {
    ProviderEvent::ConversationMemberChanged {
        conversation: ConversationId(Arc::from(channel)),
        user: user_id(user),
        joined,
    }
}

pub(crate) fn map_error(e: &ApiError) -> ProviderError {
    if e.is_auth() {
        return ProviderError::SessionExpired;
    }
    match e {
        ApiError::RateLimited { .. } => ProviderError::RateLimited,
        ApiError::Http { .. } | ApiError::Transport(_) => ProviderError::Network(e.to_string()),
        ApiError::TooLarge { .. } => ProviderError::TooLarge,
        ApiError::ForeignHost => {
            ProviderError::Localized(i18n::LocalizedText::new("slack", "error-foreign-host"))
        }
        // The app did not take the press or the shortcut (not installed, down).
        ApiError::Slack { error, .. } if error == "dispatch_failed" => {
            ProviderError::Localized(i18n::LocalizedText::new("slack", "error-dispatch-failed"))
        }
        ApiError::Slack { error, .. } if is_not_allowed(error) => {
            ProviderError::NotAllowed(error.clone())
        }
        _ => ProviderError::Other(e.to_string()),
    }
}

fn is_not_allowed(error: &str) -> bool {
    matches!(
        error,
        "cant_update_message"
            | "cant_delete_message"
            | "edit_window_closed"
            | "not_in_channel"
            | "is_archived"
            | "restricted_action"
            | "channel_not_found"
            | "missing_scope"
            | "no_permission"
            | "message_not_found"
            | "invalid_scheduled_message_id"
            | "user_not_found"
            | "user_not_visible"
            | "profile_status_set_failed_not_valid_emoji"
            | "profile_status_set_failed_not_valid_text"
    )
}

#[cfg(test)]
mod avatar_tests {
    use super::*;

    fn raw(image: Option<&str>) -> ProfileRaw {
        ProfileRaw {
            id: "U1".into(),
            image: image.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn the_profile_picture_goes_through_the_session_on_a_slack_host() {
        let p = map_profile(raw(Some("https://avatars.slack-edge.com/a-192.png")));
        assert_eq!(
            p.image,
            Some(ImageRef::Provider(RemoteUrl(
                "https://avatars.slack-edge.com/a-192.png".into()
            )))
        );
    }

    #[test]
    fn the_profile_picture_on_another_host_is_fetched_without_credentials() {
        let p = map_profile(raw(Some("https://secure.gravatar.com/avatar/x.jpg")));
        assert_eq!(
            p.image,
            Some(ImageRef::Web(
                "https://secure.gravatar.com/avatar/x.jpg".into()
            ))
        );
    }

    #[test]
    fn a_plain_http_or_missing_profile_picture_is_dropped() {
        assert_eq!(
            map_profile(raw(Some("http://avatars.slack-edge.com/a.png"))).image,
            None
        );
        assert_eq!(map_profile(raw(None)).image, None);
    }
}

#[cfg(test)]
mod parse_once_tests {
    use super::*;

    fn message(json: &str) -> types::Message {
        serde_json::from_str(json).unwrap()
    }

    /// Perf guard: the rich text and the mentions come from one parse of the text.
    #[test]
    fn a_text_only_message_parses_its_text_once() {
        let m = message(
            r#"{"type":"message","ts":"1700000000.000100","user":"U0000001",
                "text":"hi <@U0000002> and <!here> *bold*"}"#,
        );
        let before = slack_markup::text_parses();
        let d = map_message("C0000001", m);
        assert_eq!(slack_markup::text_parses() - before, 1);
        assert_eq!(&*d.plain, "hi @U0000002 and @here bold");
        assert_eq!(d.mentions.len(), 2);
    }

    /// Blocks that render replace the text, whose mentions still count.
    #[test]
    fn rendering_blocks_still_take_mentions_from_the_text() {
        let m = message(
            r#"{"type":"message","ts":"1700000000.000100","user":"U0000001",
                "text":"fallback <@U0000002>",
                "blocks":[{"type":"section","text":{"type":"mrkdwn","text":"shown"}}]}"#,
        );
        let d = map_message("C0000001", m);
        assert_eq!(&*d.plain, "shown");
        assert_eq!(
            &*d.mentions,
            [domain::Mention::User(user_id("U0000002"))].as_slice()
        );
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use domain::ActivityKind as K;
    use slack_api::{
        ActivityLatest, ActivityMessage, ActivityRaw, ActivityReaction, ActivityThread,
    };

    fn raw(kind: &str) -> ActivityRaw {
        ActivityRaw {
            key: format!("{kind}-C1-1.5"),
            feed_ts: "9.5".into(),
            unread: true,
            kind: kind.into(),
            ..Default::default()
        }
    }

    fn msg(thread: Option<&str>) -> ActivityMessage {
        ActivityMessage {
            channel: "C1".into(),
            ts: "1.5".into(),
            thread_ts: thread.map(str::to_string),
            author: Some("U2".into()),
        }
    }

    #[test]
    fn mention_types_map_to_mention_with_message_thread_and_actor() {
        for t in [
            "at_user",
            "at_user_group",
            "at_channel",
            "at_everyone",
            "keyword",
            "unjoined_channel_mention",
            "code_review_requested",
        ] {
            let mut r = raw(t);
            r.message = Some(msg(Some("1.0")));
            let i = map_activity(r).unwrap();
            assert_eq!(i.kind, K::Mention, "{t}");
            assert_eq!(&*i.key, format!("{t}-C1-1.5"));
            assert_eq!(&*i.at.0, "9.5");
            assert!(i.unread);
            assert_eq!(&*i.conversation.0, "C1");
            let m = i.message.unwrap();
            assert_eq!((&*m.conversation.0, &*m.ts.0), ("C1", "1.5"));
            assert_eq!(i.thread.map(|t| t.0.to_string()).as_deref(), Some("1.0"));
            assert_eq!(&*i.actor.unwrap().0, "U2");
            assert_eq!(i.count, 0);
        }
    }

    #[test]
    fn a_reaction_names_the_reactor_and_the_emoji() {
        let mut r = raw("message_reaction");
        r.message = Some(ActivityMessage {
            author: None,
            ..msg(None)
        });
        r.reaction = Some(ActivityReaction {
            user: "U3".into(),
            name: "tada".into(),
        });
        let i = map_activity(r).unwrap();
        assert_eq!(i.kind, K::Reaction);
        assert_eq!(&*i.actor.unwrap().0, "U3");
        assert_eq!(i.reaction.as_deref(), Some("tada"));
        assert_eq!(&*i.message.unwrap().ts.0, "1.5");
    }

    #[test]
    fn invitation_types_map_to_invite() {
        for t in [
            "internal_channel_invite",
            "external_channel_invite",
            "external_dm_invite",
            "quietly_added_to_channel",
        ] {
            let mut r = raw(t);
            r.message = Some(msg(None));
            let i = map_activity(r).unwrap();
            assert_eq!(i.kind, K::Invite, "{t}");
            assert_eq!(&*i.actor.unwrap().0, "U2");
            assert!(i.reaction.is_none() && i.thread.is_none());
        }
    }

    #[test]
    fn a_thread_bundle_points_at_its_newest_reply() {
        let mut r = raw("thread_v2");
        r.thread = Some(ActivityThread {
            channel: "C8".into(),
            thread_ts: "5.0".into(),
            latest_ts: "7.5".into(),
            unread: 4,
        });
        let i = map_activity(r).unwrap();
        assert_eq!(i.kind, K::Thread);
        assert_eq!(&*i.conversation.0, "C8");
        assert_eq!(&*i.message.unwrap().ts.0, "7.5");
        assert_eq!(i.thread.map(|t| t.0.to_string()).as_deref(), Some("5.0"));
        assert_eq!(i.count, 4);
        assert!(i.actor.is_none());
    }

    #[test]
    fn direct_message_and_channel_bundles_point_at_their_latest_message() {
        let mut d = raw("dm");
        d.dm = Some(ActivityLatest {
            channel: "D3".into(),
            ts: "3.5".into(),
            unread: 0,
        });
        let i = map_activity(d).unwrap();
        assert_eq!(i.kind, K::DirectMessage);
        assert_eq!(&*i.conversation.0, "D3");
        assert_eq!(&*i.message.unwrap().ts.0, "3.5");
        let mut c = raw("channel");
        c.channel = Some(ActivityLatest {
            channel: "C1".into(),
            ts: "4.5".into(),
            unread: 6,
        });
        let i = map_activity(c).unwrap();
        assert_eq!(i.kind, K::Channel);
        assert_eq!(i.count, 6);
    }

    #[test]
    fn app_reminder_and_other_types_map_by_type() {
        for (t, k) in [
            ("bot_dm_bundle", K::App),
            ("saved_reminder", K::Reminder),
            ("list_record_edited", K::Other),
            ("brand_new_type", K::Other),
        ] {
            let mut r = raw(t);
            r.message = Some(msg(None));
            assert_eq!(map_activity(r).unwrap().kind, k, "{t}");
        }
    }

    #[test]
    fn archived_and_unresolvable_items_are_skipped() {
        let mut a = raw("at_user");
        a.message = Some(msg(None));
        a.archived = true;
        assert!(map_activity(a).is_none());
        assert!(map_activity(raw("at_user")).is_none());
        let mut e = raw("at_user");
        e.message = Some(ActivityMessage::default());
        assert!(map_activity(e).is_none());
    }

    #[test]
    fn an_archived_or_deleted_activity_frame_becomes_activity_removed() {
        let mut r = raw("at_user");
        r.key = "k1".into();
        r.archived = true;
        let ev = map_events_as(SlackEvent::ActivityUpdated { entry: Box::new(r) }, None);
        assert!(matches!(
            ev.as_slice(),
            [ProviderEvent::ActivityRemoved { key }] if &**key == "k1"
        ));
        let ev = map_events_as(SlackEvent::ActivityDeleted { key: "k2".into() }, None);
        assert!(matches!(
            ev.as_slice(),
            [ProviderEvent::ActivityRemoved { key }] if &**key == "k2"
        ));
    }

    #[test]
    fn an_activity_frame_becomes_an_activity_changed_event() {
        let mut r = raw("channel");
        r.channel = Some(ActivityLatest {
            channel: "C1".into(),
            ts: "4.5".into(),
            unread: 1,
        });
        let ev = map_events_as(SlackEvent::ActivityUpdated { entry: Box::new(r) }, None);
        assert!(matches!(
            ev.as_slice(),
            [ProviderEvent::ActivityChanged(i)] if i.kind == K::Channel
        ));
    }
}
