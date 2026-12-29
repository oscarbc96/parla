//! Protocol to domain mapping (protocol sections 6.3, 7, 8).
//!
//! A message is `(conversation, ts)`. The wire `ts` is integer microseconds;
//! the domain's [`MessageTs`] is the text `secs.micros` (six fractional
//! digits), so the two convert without loss over the whole `u64` range.

use std::collections::HashMap;
use std::sync::Arc;

use domain::{
    Capabilities, ClientMsgId, ConversationCounts, ConversationId, ConversationKind, EmojiRef,
    FileId, FileRef, Member, Message, MessageId, MessageTs, ProviderEvent, ProviderExt, RemoteUrl,
    UserId,
};
use protocol as p;

use crate::ext::NativeMessageExt;
use crate::richtext;

// ---- timestamps

pub fn ts_from_micros(us: u64) -> MessageTs {
    MessageTs(Arc::from(format!(
        "{}.{:06}",
        us / 1_000_000,
        us % 1_000_000
    )))
}

/// `None` when the text is not `secs[.frac]` with at most six fractional digits
/// (it did not come from this server) or does not fit a `u64`.
pub fn micros_from_ts(ts: &MessageTs) -> Option<u64> {
    let (secs, frac) = ts.0.split_once('.').unwrap_or((&ts.0, ""));
    if secs.is_empty() || !secs.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if frac.len() > 6 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs: u64 = secs.parse().ok()?;
    let mut micros = 0u64;
    for i in 0..6 {
        let d = frac.as_bytes().get(i).map_or(0, |b| u64::from(b - b'0'));
        micros = micros * 10 + d;
    }
    secs.checked_mul(1_000_000)?.checked_add(micros)
}

// ---- ids

fn cid(s: &str) -> ConversationId {
    ConversationId(s.into())
}

pub fn uid(s: &str) -> UserId {
    UserId(s.into())
}

pub fn mid(conversation: &str, ts: u64) -> MessageId {
    MessageId {
        conversation: cid(conversation),
        ts: ts_from_micros(ts),
    }
}

// ---- emoji

/// `:name:` is a shortcode; anything else is a Unicode sequence.
pub fn emoji_from_wire(s: &str) -> EmojiRef {
    match s.strip_prefix(':').and_then(|r| r.strip_suffix(':')) {
        Some(name) if !name.is_empty() => EmojiRef {
            shortcode: name.into(),
            unicode: None,
            skin_tone: None,
        },
        _ => EmojiRef {
            shortcode: s.into(),
            unicode: Some(s.into()),
            skin_tone: None,
        },
    }
}

// ---- capabilities

/// Domain capabilities for a list of protocol capability names (section 12).
/// Unknown names are ignored (R5).
pub fn capabilities(names: &[String]) -> Capabilities {
    let mut c = Capabilities::default();
    for n in names {
        match n.as_str() {
            p::caps::THREADS => c.threads = true,
            p::caps::THREAD_INBOX => c.thread_inbox = true,
            p::caps::EDIT => c.edit = true,
            p::caps::DELETE => c.delete = true,
            p::caps::TYPING => c.typing = true,
            p::caps::PRESENCE => c.presence = true,
            p::caps::PRESENCE_WATCH => c.presence_watch = true,
            p::caps::OPEN_DIRECT => c.open_direct = true,
            p::caps::MEMBER_LOOKUP => c.member_lookup = true,
            p::caps::USER_GROUPS => c.user_groups = true,
            p::caps::SEARCH => c.search = true,
            p::caps::FILES => c.files = true,
            p::caps::CUSTOM_EMOJI => c.custom_emoji = true,
            p::caps::STATUS => c.status = true,
            p::caps::DND => c.dnd = true,
            p::caps::NOTIFY_PREFS => c.notify_prefs = true,
            p::caps::PINS => c.pins = true,
            p::caps::BOOKMARKS => c.bookmarks = true,
            p::caps::SAVED => c.saved = true,
            p::caps::SCHEDULED_SEND => c.scheduled_send = true,
            p::caps::REMINDERS => c.reminders = true,
            p::caps::CALLS => {
                c.live_calls = true;
                c.call_surface = true;
            }
            p::caps::CALLS_RELAY => c.relay_calls = true,
            p::caps::CALL_E2EE => c.call_e2ee = true,
            crate::webinar::CALL_WEBINARS => c.call_webinars = true,
            p::caps::CALL_GUESTS => c.call_guests = true,
            _ => {}
        }
    }
    c
}

/// What this provider implements today; later stages widen it. A capability
/// the server offers but the provider cannot drive stays off, so the UI does
/// not show a feature that would answer `Unsupported`.
pub fn implemented(c: Capabilities) -> Capabilities {
    Capabilities {
        threads: c.threads,
        edit: c.edit,
        delete: c.delete,
        typing: c.typing,
        presence: c.presence,
        open_direct: c.open_direct,
        // The one open call makes a group from two or more people, and the
        // prefs write carries `is_open`: both ride on the same capability.
        group_direct: c.open_direct,
        close_direct: c.open_direct,
        member_lookup: c.member_lookup,
        search: c.search,
        // Upload, fetch and download are driven (`upload_bytes`, `server_e2e`).
        files: c.files,
        // The server deletes a file through `DELETE /files/{id}`.
        delete_files: c.files,
        presence_watch: c.presence_watch,
        pins: c.pins,
        status: c.status,
        scheduled_send: c.scheduled_send,
        reminders: c.reminders,
        // The server stores a recurrence and a target user or channel.
        reminder_repeat: c.reminders,
        reminder_for_others: c.reminders,
        dnd: c.dnd,
        bookmarks: c.bookmarks,
        saved: c.saved,
        saved_manage: c.saved,
        saved_archive: c.saved,
        thread_inbox: c.thread_inbox,
        notify_prefs: c.notify_prefs,
        custom_emoji: c.custom_emoji,
        live_calls: c.live_calls,
        call_surface: c.call_surface,
        relay_calls: c.relay_calls,
        // Encrypted calls go through the relay only.
        call_e2ee: c.call_e2ee && c.relay_calls,
        // Webinars are encrypted relay calls.
        call_webinars: c.call_webinars && c.call_e2ee && c.relay_calls,
        // Guest links are a route of their own, whatever the stage.
        call_guests: c.call_guests,
        // The read marker route (`POST .../read`) is part of the base
        // protocol, not a negotiated capability.
        read_state: true,
        // Removing a member (`DELETE .../members/{u}`) is a base protocol
        // route too; the server refuses it for someone who may not.
        remove_member: true,
        // Canvases, lists, workflows and user groups have no `ChatProvider`
        // methods, so they stay off.
        ..Capabilities::default()
    }
}

/// Narrows `c` to what the signed-in user may do (`policies`, section 7.2),
/// so the client does not offer an action the server would refuse. Only the
/// permissions that have a counterpart in [`Capabilities`] count: `edit_own`
/// and `delete_own` (messages), `pin`. A policy the server did not send is
/// not assumed to be false.
pub fn narrow(mut c: Capabilities, policies: &p::Policies) -> Capabilities {
    if policies.can.get("edit_own") == Some(&false) {
        c.edit = false;
    }
    if policies.delete_own == Some(false) {
        c.delete = false;
        c.delete_files = false;
    }
    if policies.can.get("pin") == Some(&false) {
        c.pins = false;
    }
    c
}

/// The capabilities a bootstrap grants: the effective set (section 7.2) may
/// be smaller than discovery's; policies then narrow it further.
pub fn effective(b: &p::Bootstrap) -> Capabilities {
    narrow(implemented(capabilities(&b.capabilities)), &b.policies)
}

// ---- calls

/// A call as a live_call. A direct conversation's call is a DM live_call.
pub fn live_call(c: &p::Call) -> domain::LiveCall {
    domain::LiveCall {
        id: domain::LiveCallId(c.id.as_str().into()),
        conversation: cid(&c.conversation),
        participants: c.participants.iter().map(|u| uid(u)).collect(),
        started: secs(c.started),
        created_by: (!c.created_by.is_empty()).then(|| uid(&c.created_by)),
        is_dm: c.is_direct,
        // The typed call keeps no kind: the caller adds it from the JSON
        // (`webinar::live_call_webinar`).
        webinar: None,
        thread: c.message.map(ts_from_micros),
        invited: Default::default(),
        declined: Default::default(),
    }
}

/// What the call window needs for a started or joined call. The token rides
/// in the URL fragment, never in the query (section 9.5). `None` when the
/// join address is not an `http(s)` or `ws(s)` URL.
pub fn call_surface(title: &str, j: &p::Join) -> Option<domain::CallSurface> {
    let base = url::Url::parse(&j.url).ok()?;
    if !matches!(base.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let mut hosts: Vec<Arc<str>> = Vec::new();
    let mut add = |h: Option<&str>| {
        if let Some(h) = h
            && !hosts.iter().any(|x| &**x == h)
        {
            hosts.push(h.into());
        }
    };
    add(base.host_str());
    for o in &j.allowed_origins {
        add(url::Url::parse(o)
            .ok()
            .as_ref()
            .and_then(url::Url::host_str));
    }
    let mut with_token = base;
    with_token.set_fragment(Some(&format!("token={}", p::encode_component(&j.token))));
    Some(domain::CallSurface {
        url: with_token.as_str().into(),
        title: title.into(),
        cookies: Vec::new(),
        allowed_host_suffixes: hosts.into(),
        signed_out_paths: Arc::from([]),
        user_agent: None,
    })
}

/// The relay's default per-sender limit (spec 8.6.9), when a join names none.
const RELAY_DEFAULT_KBPS: u32 = 2_500;

/// What the native relay client needs from a join answer: the transports in
/// the server's order (only kinds and addresses it can use), the tickets and
/// the bitrate limit. `None` when no transport is usable.
pub fn relay_join(call: &str, me: &str, j: &p::Join) -> Option<domain::RelayCallJoin> {
    let transports: Vec<domain::RelayTransport> = j
        .transports
        .iter()
        .filter_map(|t| {
            let scheme = url::Url::parse(&t.url).ok()?.scheme().to_owned();
            let kind = match (t.kind.as_str(), scheme.as_str()) {
                ("webtransport", "https") => domain::RelayTransportKind::WebTransport,
                ("websocket", "ws" | "wss") => domain::RelayTransportKind::WebSocket,
                _ => return None,
            };
            Some(domain::RelayTransport {
                kind,
                url: t.url.as_str().into(),
                ticket: domain::SecretText::new(t.ticket.clone()),
            })
        })
        .collect();
    if transports.is_empty() {
        return None;
    }
    Some(domain::RelayCallJoin {
        call_id: call.into(),
        user_id: me.into(),
        transports,
        max_bitrate_kbps: j
            .limits
            .as_ref()
            .map_or(RELAY_DEFAULT_KBPS, |l| l.max_bitrate_kbps),
        // The server says "going away" when it restarts or drains: come back
        // with a fresh ticket. Every other application close ends the call.
        reconnect_close_codes: vec![p::CLOSE_GOING_AWAY],
        e2ee: None,
        role: domain::CallRole::Panelist,
        signals: None,
    })
}

/// The `PUT /calls/{id}/state` body that turns one camera or screen flag
/// on or off and leaves the others as they are.
pub fn call_media_state(media: domain::CallMedia, on: bool) -> p::PutCallState {
    match media {
        domain::CallMedia::Camera => p::PutCallState {
            camera: Some(on),
            ..Default::default()
        },
        domain::CallMedia::Screen => p::PutCallState {
            screen: Some(on),
            ..Default::default()
        },
    }
}

/// The wire form of an emoji: `:name:` for a shortcode, the sequence itself
/// for Unicode.
pub fn emoji_to_wire(e: &EmojiRef) -> String {
    match &e.unicode {
        Some(u) => u.to_string(),
        None => format!(":{}:", e.shortcode),
    }
}

/// Microseconds at 00:00 UTC of a calendar day (search bounds).
pub fn day_micros(y: i64, m: i64, d: i64) -> u64 {
    // Days from civil, proleptic Gregorian.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    (days.max(0) as u64) * 86_400_000_000
}

/// A search snippet without the match markers of the wire (U+0002, U+0003).
pub fn snippet(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\u{2}' && *c != '\u{3}')
        .collect()
}

// ---- people

pub fn member(m: p::Member) -> Member {
    let display: Arc<str> = if m.display_name.is_empty() {
        m.handle.as_str().into()
    } else {
        m.display_name.as_str().into()
    };
    let avatar = m
        .avatar_url
        .as_deref()
        .map(|u| domain::ImageRef::Provider(RemoteUrl(u.into())));
    Member {
        id: uid(&m.id),
        real_name: m
            .real_name
            .as_deref()
            .map_or_else(|| display.clone(), Into::into),
        display_name: display,
        handle: m.handle.as_str().into(),
        is_bot: m.is_bot,
        deleted: m.deleted,
        status: m.status.map(|s| domain::Status {
            emoji: (!s.emoji.is_empty()).then(|| emoji_from_wire(&s.emoji)),
            text: s.text.as_str().into(),
            expires: s.expires.map(|us| (us / 1_000_000) as i64),
        }),
        title: None,
        tz: m.tz.as_deref().filter(|t| !t.is_empty()).map(Into::into),
        avatar: domain::Avatar::new(avatar.clone(), avatar),
        external: false,
        org: None,
        details: None,
        ext: ProviderExt::none(),
    }
}

// ---- conversations

pub fn conversation(c: p::Conversation) -> domain::Conversation {
    let kind = match c.kind {
        p::ConversationKind::Channel => ConversationKind::Channel,
        p::ConversationKind::Private => ConversationKind::PrivateChannel,
        p::ConversationKind::Direct => ConversationKind::Direct,
        p::ConversationKind::Group => ConversationKind::Group,
        // A kind from a newer server: the closest neutral shape.
        p::ConversationKind::Other(_) => ConversationKind::Channel,
    };
    let member_ids: Vec<UserId> = c.member_ids.iter().map(|m| uid(m)).collect();
    domain::Conversation {
        id: cid(&c.id),
        kind,
        name: c.name.as_deref().unwrap_or("").into(),
        peer: c.peer.as_deref().map(uid),
        is_member: c.is_member,
        thread_mentions: 0,
        is_archived: c.is_archived,
        is_open: c.is_open,
        is_muted: c.is_muted,
        last_read: c.last_read.map(ts_from_micros),
        latest: c.latest.map(ts_from_micros),
        unread: c.unread,
        mentions: c.mentions,
        participants: Arc::from([]),
        topic: c.topic.as_str().into(),
        member_count: c.member_count,
        purpose: c.purpose.as_str().into(),
        member_ids: member_ids.into(),
        external: false,
        ext: ProviderExt::none(),
    }
}

/// The directory's handles fill a group's `participants`.
pub fn fill_participants(convs: &mut [domain::Conversation], members: &[Member]) {
    let handles: HashMap<&UserId, &Arc<str>> = members.iter().map(|m| (&m.id, &m.handle)).collect();
    for c in convs
        .iter_mut()
        .filter(|c| c.kind == ConversationKind::Group)
    {
        let list: Vec<Arc<str>> = c
            .member_ids
            .iter()
            .filter_map(|u| handles.get(u).map(|h| Arc::clone(h)))
            .collect();
        c.participants = list.into();
    }
}

pub fn counts_entry(e: &p::CountsEntry) -> ConversationCounts {
    ConversationCounts {
        conversation: cid(&e.conversation),
        latest: e.latest.map(ts_from_micros),
        last_read: e.last_read.map(ts_from_micros),
        unread: e.unread,
        thread_mentions: 0,
        mentions: e.mentions,
    }
}

// ---- lists the user keeps

fn secs(us: u64) -> i64 {
    (us / 1_000_000) as i64
}

pub fn scheduled(s: p::Scheduled) -> domain::ScheduledMessage {
    domain::ScheduledMessage {
        id: domain::ScheduleId(s.id.as_str().into()),
        conversation: cid(&s.conversation),
        thread: s.thread_root.map(ts_from_micros),
        text: s.text.as_str().into(),
        post_at: secs(s.post_at),
    }
}

/// Seconds between two occurrences of a recurrence the domain can count.
fn interval_secs(r: &p::Recurrence) -> i64 {
    match r {
        p::Recurrence::Daily => 86_400,
        p::Recurrence::Weekly => 7 * 86_400,
        // Weekdays, months and years have no fixed length: the server keeps
        // the schedule.
        _ => 0,
    }
}

pub fn reminder(r: p::Reminder) -> domain::Reminder {
    domain::Reminder {
        id: domain::ReminderId(r.id.as_str().into()),
        text: r.text.as_str().into(),
        due: Some(secs(r.at)),
        recurring: r.recurrence.is_some(),
        interval_secs: r.recurrence.as_ref().map_or(0, interval_secs),
        completed: r.complete,
        fired: false,
        for_user: uid(&r.user),
        link: None,
        snoozed_until: None,
    }
}

/// The recurrence the server stores for a domain interval.
pub fn recurrence(recurring: bool, interval_secs: i64) -> Option<p::Recurrence> {
    match (recurring, interval_secs) {
        (true, 86_400) => Some(p::Recurrence::Daily),
        (true, 604_800) => Some(p::Recurrence::Weekly),
        _ => None,
    }
}

pub fn bookmark(conversation: &str, b: p::Bookmark) -> domain::Bookmark {
    domain::Bookmark {
        id: domain::BookmarkId(b.id.as_str().into()),
        conversation: cid(conversation),
        title: b.title.as_str().into(),
        link: b.url.as_str().into(),
        emoji: b.emoji.as_deref().map(emoji_from_wire),
    }
}

pub fn saved(s: p::SavedItem) -> domain::SavedItem {
    domain::SavedItem {
        message: mid(&s.message.conversation, s.message.ts),
        saved_at: secs(s.saved_at),
        due: s.due.map(secs),
        done: s.state == p::SavedState::Done,
        archived: s.state == p::SavedState::Archived,
    }
}

/// The `state` query value of a Later tab; `None` (no query) lists every
/// state, so the caller keeps what the tab admits.
pub fn saved_state(f: domain::SavedFilter) -> Option<p::SavedState> {
    match f {
        domain::SavedFilter::Active => None,
        domain::SavedFilter::InProgress => Some(p::SavedState::Open),
        domain::SavedFilter::Completed => Some(p::SavedState::Done),
        domain::SavedFilter::Archived => Some(p::SavedState::Archived),
    }
}

/// The `PUT /saved/{c}/{ts}` body of an edit: archived wins over done, a
/// reopen (done or archived turned off) is `open`, and the due date is
/// written in microseconds (`Some(None)` clears it).
pub fn put_saved(c: &domain::SavedChange) -> p::PutSaved {
    let state = match (c.archived, c.done) {
        (Some(true), _) => Some(p::SavedState::Archived),
        (_, Some(true)) => Some(p::SavedState::Done),
        (Some(false), _) | (_, Some(false)) => Some(p::SavedState::Open),
        (None, None) => None,
    };
    p::PutSaved {
        due: c.due.map(|d| d.map(|s| (s.max(0) as u64) * 1_000_000)),
        state,
    }
}

pub fn inbox_thread(t: p::ThreadInboxItem) -> domain::InboxThread {
    let latest = t.root.latest_reply.unwrap_or(t.root.ts);
    domain::InboxThread {
        root: mid(&t.conversation, t.root.ts),
        unread_replies: t.unread_count,
        // The protocol does not count mentions per thread.
        mentions: 0,
        latest: ts_from_micros(latest),
    }
}

pub fn dnd(d: &p::Dnd) -> domain::DndStatus {
    domain::DndStatus {
        enabled: d.enabled.unwrap_or(false),
        next_start: d.next_start.map(secs),
        next_end: d.next_end.map(secs),
        snooze_until: d.snooze_until.map(secs),
    }
}

pub fn notify_level(l: &p::NotifyLevel) -> domain::NotifyLevel {
    match l {
        p::NotifyLevel::All => domain::NotifyLevel::All,
        p::NotifyLevel::Mentions => domain::NotifyLevel::Mentions,
        p::NotifyLevel::None => domain::NotifyLevel::Nothing,
        _ => domain::NotifyLevel::Default,
    }
}

pub fn conversation_prefs(c: &p::ConversationPrefs) -> domain::ConversationPrefs {
    domain::ConversationPrefs {
        level: c
            .notify_level
            .as_ref()
            .map_or(domain::NotifyLevel::Default, notify_level),
        muted: c.is_muted.unwrap_or(false),
    }
}

/// The wire body that sets `prefs` (mute and level; `is_open` is left alone).
pub fn prefs_body(prefs: domain::ConversationPrefs) -> p::ConversationPrefs {
    p::ConversationPrefs {
        is_muted: Some(prefs.muted),
        is_open: None,
        notify_level: Some(match prefs.level {
            domain::NotifyLevel::Default => p::NotifyLevel::Default,
            domain::NotifyLevel::All => p::NotifyLevel::All,
            domain::NotifyLevel::Mentions => p::NotifyLevel::Mentions,
            domain::NotifyLevel::Nothing => p::NotifyLevel::None,
        }),
        push_level: None,
        ignore_channel_mentions: None,
    }
}

pub fn custom_emoji(e: p::Emoji) -> Option<domain::CustomEmoji> {
    (!e.url.is_empty()).then(|| domain::CustomEmoji {
        shortcode: e.name.as_str().into(),
        image: domain::ImageRef::Provider(RemoteUrl(e.url.as_str().into())),
    })
}

pub fn profile(m: p::MemberProfile) -> domain::Profile {
    let member = m.member;
    let display: Arc<str> = if member.display_name.is_empty() {
        member.handle.as_str().into()
    } else {
        member.display_name.as_str().into()
    };
    domain::Profile {
        user: uid(&member.id),
        real_name: member
            .real_name
            .as_deref()
            .map_or_else(|| display.clone(), Into::into),
        own_display_name: member.display_name.as_str().into(),
        display_name: display,
        title: m.title.as_deref().map(Into::into),
        pronouns: m.pronouns.as_deref().map(Into::into),
        tz: member.tz.as_deref().map(Into::into),
        status: member.status.map(|s| domain::Status {
            emoji: (!s.emoji.is_empty()).then(|| emoji_from_wire(&s.emoji)),
            text: s.text.as_str().into(),
            expires: s.expires.map(secs),
        }),
        email: m.email.as_deref().map(Into::into),
        phone: m.phone.as_deref().map(Into::into),
        fields: m
            .fields
            .iter()
            .map(|(k, v)| {
                let text = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                domain::ProfileField {
                    id: Arc::from(k.as_str()),
                    label: Arc::from(k.as_str()),
                    value: Arc::from(text.as_str()),
                }
            })
            .collect(),
        image: member
            .avatar_url
            .as_deref()
            .map(|u| domain::ImageRef::Provider(RemoteUrl(u.into()))),
        is_bot: member.is_bot,
        deleted: member.deleted,
    }
}

pub fn pin(p: p::Pin) -> domain::Pin {
    domain::Pin {
        message: mid(&p.message.conversation, p.message.ts),
        by: Some(uid(&p.pinned_by)),
        at: (p.pinned_at / 1_000_000) as i64,
    }
}

#[cfg(test)]
pub fn counts(c: &p::Conversation) -> ConversationCounts {
    ConversationCounts {
        conversation: cid(&c.id),
        latest: c.latest.map(ts_from_micros),
        last_read: c.last_read.map(ts_from_micros),
        unread: c.unread,
        thread_mentions: 0,
        mentions: c.mentions,
    }
}

// ---- messages

pub fn file(f: p::File) -> FileRef {
    use domain::FileKind;
    let url = |u: &str| RemoteUrl(u.into());
    let rendition = |t: &p::Thumb| domain::Rendition {
        url: url(&t.url),
        width: t.width,
        height: t.height,
    };
    FileRef {
        id: FileId(f.id.as_str().into()),
        name: f.name.as_str().into(),
        title: f.title.as_deref().map(Into::into),
        animated: Arc::from([]),
        mime: f.mime.as_str().into(),
        size: f.size,
        kind: match f.kind.as_str() {
            "image" => FileKind::Image,
            "video" => FileKind::Video,
            "audio" => FileKind::Audio,
            "pdf" => FileKind::Pdf,
            "snippet" => FileKind::Snippet,
            _ => FileKind::Other,
        },
        thumbs: f.thumbs.iter().map(rendition).collect(),
        download: (!f.url.is_empty()).then(|| url(&f.url)),
        preview: f.preview.as_deref().map(Into::into),
        lines: None,
        video: f.video.as_ref().map(|v| domain::VideoInfo {
            mp4_low: v.mp4_low.as_deref().map(url),
            mp4: Some(url(&v.mp4)),
            poster: v.poster.as_ref().map(rendition),
            duration_ms: f.duration_ms,
            vtt: None,
            uploaded: false,
            height: None,
        }),
        tombstone: f.deleted,
        ext: ProviderExt::none(),
    }
}

pub fn message(m: p::Message) -> Message {
    let text: Arc<str> = m.text.as_str().into();
    let mut out = Message::new(
        mid(&m.conversation, m.ts),
        m.author.as_deref().map(uid),
        text,
    );
    out.thread_root = m.thread_root.map(ts_from_micros);
    out.reply_count = m.reply_count;
    out.edited = m.edited.map(ts_from_micros);
    out.client_msg_id = m.client_msg_id.as_deref().map(|c| ClientMsgId(c.into()));
    out.broadcast = m.broadcast;
    out.pinned = m.pinned;
    out.saved = m.saved;
    out.notice = m.kind == p::MessageKind::System;
    out.latest_reply = m.latest_reply.map(ts_from_micros);
    out.reply_users = m.reply_users.iter().map(|u| uid(u)).collect();
    out.reactions = m.reactions.iter().map(reaction).collect();
    out.files = m.files.into_iter().map(file).collect();
    if let Some(content) = m.content {
        out.mentions = richtext::mentions(&content);
        out.ext = ProviderExt::new(NativeMessageExt { content });
    }
    out
}

fn reaction(r: &p::Reaction) -> domain::Reaction {
    domain::Reaction {
        emoji: emoji_from_wire(&r.emoji),
        count: r.count,
        users: r.users.iter().map(|u| uid(u)).collect(),
        me: r.me,
    }
}

// ---- events

/// The visibility change a `prefs_changed` event carries (`is_open`), which
/// `event` leaves out: sent before it so a conversation closed or reopened on
/// another device hides or shows here.
pub fn prefs_visibility(e: &p::Event) -> Option<ProviderEvent> {
    let p::Event::PrefsChanged {
        conversation,
        prefs,
    } = e
    else {
        return None;
    };
    let open = prefs.is_open?;
    let mut m = domain::ConversationMeta::new(cid(conversation));
    m.is_open = Some(open);
    Some(ProviderEvent::ConversationMetaChanged(m))
}

/// The domain event for a durable protocol event, if the domain has a
/// counterpart. Unknown event types and ones with no counterpart give `None`.
pub fn event(e: p::Event) -> Option<ProviderEvent> {
    use p::Event as E;
    Some(match e {
        E::MessagePosted { message: m } => ProviderEvent::MessagePosted(message(m)),
        E::MessageUpdated { message: m } => ProviderEvent::MessageUpdated(message(m)),
        E::MessageDeleted { conversation, ts } => {
            ProviderEvent::MessageDeleted(mid(&conversation, ts))
        }
        E::ReactionChanged {
            conversation,
            ts,
            reaction,
            user,
            added,
        } => ProviderEvent::ReactionChanged {
            id: mid(&conversation, ts),
            emoji: emoji_from_wire(&reaction.emoji),
            user: uid(&user),
            added,
        },
        E::ThreadUpdated {
            conversation,
            root_ts,
            reply_count,
            latest_reply,
            reply_users,
        } => ProviderEvent::ThreadUpdated {
            root: mid(&conversation, root_ts),
            reply_count,
            latest_reply: latest_reply.map(ts_from_micros),
            reply_users: reply_users.iter().map(|u| uid(u)).collect(),
        },
        E::ReadMarker {
            conversation, ts, ..
        } => ProviderEvent::ReadMarker {
            conversation: cid(&conversation),
            ts: ts_from_micros(ts),
        },
        E::ThreadInboxChanged {} => ProviderEvent::ThreadInboxChanged,
        E::ThreadReadMarker {
            conversation,
            root_ts,
            ts,
        } => ProviderEvent::ThreadReadMarker {
            root: mid(&conversation, root_ts),
            ts: ts_from_micros(ts),
        },
        E::ConversationUpdated { conversation: c } => {
            let c = conversation(c);
            ProviderEvent::ConversationMetaChanged(domain::ConversationMeta {
                id: c.id,
                name: Some(c.name),
                topic: Some(c.topic),
                is_archived: Some(c.is_archived),
                is_member: Some(c.is_member),
                member_count: c.member_count,
                purpose: Some(c.purpose),
                external: None,
                is_open: None,
            })
        }
        E::ConversationRemoved { conversation } => {
            ProviderEvent::ConversationMetaChanged(domain::ConversationMeta {
                id: cid(&conversation),
                name: None,
                topic: None,
                is_archived: None,
                is_member: Some(false),
                member_count: None,
                purpose: None,
                external: None,
                is_open: None,
            })
        }
        E::WorkspaceUpdated { workspace } => ProviderEvent::WorkspaceRenamed {
            name: workspace.name.as_str().into(),
        },
        E::MemberUpdated { member: m } => ProviderEvent::MemberUpdated(member(m)),
        E::EmojiChanged {} => ProviderEvent::CustomEmojiChanged,
        E::FileDeleted { file } => ProviderEvent::FileDeleted(FileId(file.as_str().into())),
        E::BookmarksChanged { conversation } => ProviderEvent::BookmarksChanged(cid(&conversation)),
        E::SavedChanged {} => ProviderEvent::SavedChanged,
        E::ScheduledChanged {} => ProviderEvent::ScheduledChanged,
        E::RemindersChanged {} | E::ReminderDue { .. } => ProviderEvent::RemindersChanged,
        E::DndChanged { user, dnd: d } => ProviderEvent::DndChanged {
            user: uid(&user),
            status: dnd(&d),
        },
        E::PrefsChanged {
            conversation,
            prefs,
        } => ProviderEvent::NotifyPrefsChanged(HashMap::from([(
            cid(&conversation),
            conversation_prefs(&prefs),
        )])),
        E::CallStarted { call } | E::CallUpdated { call } => {
            ProviderEvent::LiveCallUpdated(live_call(&call))
        }
        E::CallEnded {
            conversation,
            call_id,
            ended,
        } => ProviderEvent::LiveCallEnded {
            conversation: cid(&conversation),
            id: domain::LiveCallId(call_id.as_str().into()),
            ended: ended.map_or_else(|| jiff::Timestamp::now().as_second(), secs),
        },
        E::CallRing {
            conversation,
            call_id,
            from,
        } => ProviderEvent::LiveCallRing {
            conversation: cid(&conversation),
            live_call: domain::LiveCallId(call_id.as_str().into()),
            from: uid(&from),
        },
        E::CallRingCancelled { conversation, .. } => ProviderEvent::LiveCallRingCancelled {
            conversation: cid(&conversation),
        },
        // No counterpart in the domain: mention counts, groups and user
        // groups, pins (the message update carries the flag), drafts, stars,
        // sections, sidebar and keyword settings, policy and capability
        // changes after start, documents and their operations and comments,
        // lists, activity, workflows, templates, invite requests, bots and
        // apps, and event types this version does not know.
        _ => return None,
    })
}

pub fn ephemeral(e: p::Ephemeral) -> Option<ProviderEvent> {
    match e {
        p::Ephemeral::Typing {
            conversation,
            user,
            thread_root,
        } => Some(ProviderEvent::Typing {
            conversation: cid(&conversation),
            user: uid(&user),
            thread: thread_root.map(ts_from_micros),
        }),
        p::Ephemeral::Presence { user, active } => Some(ProviderEvent::Presence {
            user: uid(&user),
            active,
        }),
        // No counterpart in the domain: call flags, document presence, bot
        // and command traffic, and types this version does not know.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_round_trips_including_boundaries() {
        for us in [
            0u64,
            1,
            999_999,
            1_000_000,
            1_763_640_200_000_001,
            (1u64 << 53) - 1,
            u64::MAX,
        ] {
            let ts = ts_from_micros(us);
            assert_eq!(micros_from_ts(&ts), Some(us), "{us} via {}", ts.0);
        }
        assert_eq!(
            ts_from_micros(1_763_640_200_000_001).0.as_ref(),
            "1763640200.000001"
        );
        assert_eq!(ts_from_micros(7).0.as_ref(), "0.000007");
    }

    #[test]
    fn ts_order_matches_numeric_order() {
        assert!(ts_from_micros(999_999) < ts_from_micros(1_000_000));
        assert!(ts_from_micros(10_000_009) < ts_from_micros(10_000_010));
    }

    #[test]
    fn foreign_ts_text_is_refused() {
        for bad in [
            "",
            ".5",
            "1.2345678",
            "x.1",
            "1.x",
            "18446744073709551616",
            "-1",
        ] {
            assert_eq!(micros_from_ts(&MessageTs(bad.into())), None, "{bad}");
        }
        // Short fractions are padded: text from other clients still parses.
        assert_eq!(micros_from_ts(&MessageTs("5.5".into())), Some(5_500_000));
        assert_eq!(micros_from_ts(&MessageTs("5".into())), Some(5_000_000));
    }

    fn wire_conv(kind: p::ConversationKind) -> p::Conversation {
        serde_json::from_value(serde_json::json!({
            "id": "c1", "kind": kind.as_str(), "name": "general", "topic": "t",
            "is_member": true, "is_archived": false, "is_open": false, "is_muted": true,
            "peer": "u2", "member_ids": ["u1", "u2"], "member_count": 2,
            "last_read": 1_000_000, "latest": 2_500_000, "unread": true, "mentions": 3
        }))
        .unwrap()
    }

    #[test]
    fn conversation_kinds_and_read_state() {
        let cases = [
            (p::ConversationKind::Channel, ConversationKind::Channel),
            (
                p::ConversationKind::Private,
                ConversationKind::PrivateChannel,
            ),
            (p::ConversationKind::Direct, ConversationKind::Direct),
            (p::ConversationKind::Group, ConversationKind::Group),
        ];
        for (wire, want) in cases {
            let c = conversation(wire_conv(wire));
            assert_eq!(c.kind, want);
            assert_eq!(c.last_read, Some(ts_from_micros(1_000_000)));
            assert_eq!(c.latest, Some(ts_from_micros(2_500_000)));
            assert!(c.unread && c.is_member && !c.is_open && c.is_muted && !c.is_archived);
            assert_eq!(c.mentions, 3);
            assert_eq!(c.peer, Some(uid("u2")));
            assert_eq!(c.member_count, Some(2));
            assert_eq!(c.member_ids.len(), 2);
            assert_eq!(&*c.topic, "t");
        }
        let counts = counts(&wire_conv(p::ConversationKind::Channel));
        assert_eq!(counts.latest, Some(ts_from_micros(2_500_000)));
        assert!(counts.unread);
        assert_eq!(counts.mentions, 3);
    }

    #[test]
    fn conversation_without_read_state_or_name() {
        let c: p::Conversation = serde_json::from_value(serde_json::json!({
            "id": "c2", "kind": "direct"
        }))
        .unwrap();
        let c = conversation(c);
        assert_eq!(&*c.name, "");
        assert_eq!(c.last_read, None);
        assert!(!c.unread && !c.is_member);
        assert!(c.is_open, "is_open defaults to true");
    }

    #[test]
    fn group_participants_come_from_the_directory() {
        let mut convs = vec![conversation(wire_conv(p::ConversationKind::Group))];
        let members = vec![
            member(serde_json::from_value(serde_json::json!({"id":"u1","handle":"ada"})).unwrap()),
            member(serde_json::from_value(serde_json::json!({"id":"u2","handle":"bob"})).unwrap()),
        ];
        fill_participants(&mut convs, &members);
        let names: Vec<&str> = convs[0].participants.iter().map(|h| &**h).collect();
        assert_eq!(names, ["ada", "bob"]);
    }

    #[test]
    fn member_falls_back_to_handle() {
        let m = member(
            serde_json::from_value(serde_json::json!({
                "id":"u1","handle":"ada","is_bot":true,"deleted":true,
                "status":{"emoji":":palm_tree:","text":"Away","expires":5000000}
            }))
            .unwrap(),
        );
        assert_eq!(&*m.display_name, "ada");
        assert_eq!(&*m.real_name, "ada");
        assert!(m.is_bot && m.deleted);
        let s = m.status.unwrap();
        assert_eq!(s.expires, Some(5));
        assert_eq!(&*s.emoji.unwrap().shortcode, "palm_tree");
    }

    #[test]
    fn message_with_thread_fields() {
        let m: p::Message = serde_json::from_value(serde_json::json!({
            "conversation": "c1", "ts": 1_763_640_200_000_001u64, "uuid": "m1",
            "author": "u1",
            "content": {"blocks":[{"type":"paragraph","inlines":[
                {"type":"text","text":"hi "},{"type":"user","id":"u2"}]}]},
            "text": "hi @bob",
            "thread_root": 1_763_640_100_000_000u64, "broadcast": true,
            "reply_count": 2, "latest_reply": 1_763_640_300_000_000u64,
            "reply_users": ["u1","u2"], "edited": 1_763_640_250_000_000u64,
            "client_msg_id": "cm1",
            "reactions": [{"emoji":":+1:","users":["u2"],"count":1,"me":true}],
            "pinned": true, "saved": true
        }))
        .unwrap();
        let m = message(m);
        assert_eq!(m.id.ts.0.as_ref(), "1763640200.000001");
        assert_eq!(&*m.text, "hi @bob");
        assert_eq!(m.thread_root, Some(ts_from_micros(1_763_640_100_000_000)));
        assert_eq!(m.reply_count, 2);
        assert_eq!(m.latest_reply, Some(ts_from_micros(1_763_640_300_000_000)));
        assert_eq!(m.reply_users.len(), 2);
        assert_eq!(m.edited, Some(ts_from_micros(1_763_640_250_000_000)));
        assert_eq!(m.client_msg_id.as_ref().map(|c| &*c.0), Some("cm1"));
        assert!(m.broadcast && m.pinned && m.saved);
        assert_eq!(m.reactions.len(), 1);
        assert!(m.reactions[0].me);
        assert_eq!(m.mentions.as_ref(), [domain::Mention::User(uid("u2"))]);
        assert!(m.ext.get::<NativeMessageExt>().is_some());
    }

    #[test]
    fn tombstone_and_system_messages_map_without_content() {
        let m: p::Message = serde_json::from_value(serde_json::json!({
            "conversation": "c1", "ts": 5, "kind": "deleted"
        }))
        .unwrap();
        let m = message(m);
        assert_eq!(&*m.text, "");
        assert!(m.author.is_none());
        assert!(m.ext.get::<NativeMessageExt>().is_none());
    }

    #[test]
    fn file_fields() {
        let m: p::Message = serde_json::from_value(serde_json::json!({
            "conversation": "c1", "ts": 5, "text": "x",
            "files": [{"id":"f1","name":"a.png","mime":"image/png","size":10,"kind":"image",
              "uploader":"u1","created":1,"url":"http://h/f1",
              "thumbs":[{"url":"http://h/t","width":3,"height":2}]}]
        }))
        .unwrap();
        let f = &message(m).files[0];
        assert_eq!(f.kind, domain::FileKind::Image);
        assert_eq!(f.thumbs.len(), 1);
        assert!(f.download.is_some());
        assert!(!f.tombstone);
    }

    #[test]
    fn prefs_changed_with_is_open_gives_a_visibility_meta() {
        let ev = |prefs: serde_json::Value| -> p::Event {
            serde_json::from_value(
                serde_json::json!({ "type": "prefs_changed", "conversation": "c1", "prefs": prefs }),
            )
            .unwrap()
        };
        match prefs_visibility(&ev(serde_json::json!({ "is_open": false }))) {
            Some(ProviderEvent::ConversationMetaChanged(m)) => {
                assert_eq!((&*m.id.0, m.is_open), ("c1", Some(false)));
            }
            other => panic!("{other:?}"),
        }
        assert!(prefs_visibility(&ev(serde_json::json!({ "is_muted": true }))).is_none());
    }

    #[test]
    fn group_and_close_follow_open_direct() {
        let c = implemented(capabilities(&["open_direct".to_owned()]));
        assert!(c.group_direct && c.close_direct);
        assert!(!implemented(Capabilities::default()).group_direct);
    }

    #[test]
    fn capability_mapping() {
        let names: Vec<String> = [
            "threads",
            "edit",
            "delete",
            "typing",
            "presence",
            "open_direct",
            "search",
            "dev.example/x",
            "nonsense",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let c = capabilities(&names);
        assert!(
            c.threads && c.edit && c.delete && c.typing && c.presence && c.open_direct && c.search
        );
        assert!(!c.reminders && !c.pins && !c.thread_inbox);
        // Only what the provider drives today is switched on.
        let i = implemented(c);
        assert!(i.threads && i.edit && i.delete && i.typing && i.open_direct);
        assert!(i.search, "search is driven now");
        assert!(!i.reminders && !i.scheduled_send && !i.thread_inbox);
        assert_eq!(capabilities(&[]), Capabilities::default());
    }

    #[test]
    fn emoji_round_trip() {
        let e = emoji_from_wire(":+1:");
        assert_eq!(&*e.shortcode, "+1");
        let u = emoji_from_wire("\u{1F44D}");
        assert_eq!(u.unicode.as_deref(), Some("\u{1F44D}"));
    }

    #[test]
    fn events_map_and_unknown_ones_are_ignored() {
        let ev = |v: serde_json::Value| -> p::Event { serde_json::from_value(v).unwrap() };
        match event(ev(
            serde_json::json!({"type":"message_deleted","conversation":"c1","ts":7}),
        )) {
            Some(ProviderEvent::MessageDeleted(id)) => assert_eq!(id.ts, ts_from_micros(7)),
            other => panic!("{other:?}"),
        }
        match event(ev(
            serde_json::json!({"type":"thread_updated","conversation":"c1",
            "root_ts":7,"reply_count":2,"latest_reply":9,"reply_users":["u1"]}),
        )) {
            Some(ProviderEvent::ThreadUpdated {
                reply_count,
                latest_reply,
                ..
            }) => {
                assert_eq!(reply_count, 2);
                assert_eq!(latest_reply, Some(ts_from_micros(9)));
            }
            other => panic!("{other:?}"),
        }
        match event(ev(
            serde_json::json!({"type":"conversation_removed","conversation":"c1"}),
        )) {
            Some(ProviderEvent::ConversationMetaChanged(m)) => assert_eq!(m.is_member, Some(false)),
            other => panic!("{other:?}"),
        }
        assert!(event(ev(serde_json::json!({"type":"from_the_future","x":1}))).is_none());
        assert!(event(ev(serde_json::json!({"type":"mentions_changed","conversation":"c1","mentions":1,"ts":1}))).is_none());
    }

    #[test]
    fn typing_maps_with_thread() {
        let e: p::Ephemeral = serde_json::from_value(serde_json::json!({
            "type":"typing","conversation":"c1","user":"u1","thread_root":8}))
        .unwrap();
        match ephemeral(e) {
            Some(ProviderEvent::Typing { thread, .. }) => {
                assert_eq!(thread, Some(ts_from_micros(8)))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn kept_lists_map_to_the_domain() {
        let r: p::Reminder = serde_json::from_value(serde_json::json!({
            "id": "r1", "text": "t", "at": 3_000_000, "recurrence": "daily",
            "user": "u1", "complete": true}))
        .unwrap();
        let r = reminder(r);
        assert_eq!(
            (r.due, r.recurring, r.interval_secs, r.completed),
            (Some(3), true, 86_400, true)
        );
        assert_eq!(recurrence(true, 86_400), Some(p::Recurrence::Daily));
        assert_eq!(recurrence(true, 604_800), Some(p::Recurrence::Weekly));
        assert_eq!(recurrence(false, 86_400), None);
        assert_eq!(recurrence(true, 5), None);
        let s: p::SavedItem = serde_json::from_value(serde_json::json!({
            "message": {"conversation": "c1", "ts": 9_000_000}, "saved_at": 2_000_000,
            "state": "done"}))
        .unwrap();
        let s = saved(s);
        assert!(s.done && !s.archived && s.due.is_none());
        assert_eq!(s.saved_at, 2);
        let a: p::SavedItem = serde_json::from_value(serde_json::json!({
            "message": {"conversation": "c1", "ts": 9_000_000}, "state": "archived"}))
        .unwrap();
        assert!(saved(a).archived);
    }

    #[test]
    fn saved_edits_become_a_state_and_a_due_in_microseconds() {
        use domain::{SavedChange, SavedFilter};
        assert_eq!(saved_state(SavedFilter::Active), None);
        assert_eq!(
            saved_state(SavedFilter::InProgress),
            Some(p::SavedState::Open)
        );
        assert_eq!(
            saved_state(SavedFilter::Completed),
            Some(p::SavedState::Done)
        );
        assert_eq!(
            saved_state(SavedFilter::Archived),
            Some(p::SavedState::Archived)
        );
        let b = put_saved(&SavedChange {
            done: Some(true),
            ..Default::default()
        });
        assert_eq!(b.state, Some(p::SavedState::Done));
        assert_eq!(b.due, None);
        let b = put_saved(&SavedChange {
            done: Some(true),
            archived: Some(true),
            due: Some(Some(7)),
        });
        assert_eq!(b.state, Some(p::SavedState::Archived));
        assert_eq!(b.due, Some(Some(7_000_000)));
        let b = put_saved(&SavedChange {
            archived: Some(false),
            ..Default::default()
        });
        assert_eq!(b.state, Some(p::SavedState::Open));
        let b = put_saved(&SavedChange {
            due: Some(None),
            ..Default::default()
        });
        assert_eq!((b.state, b.due), (None, Some(None)));
    }

    #[test]
    fn dnd_and_prefs_map_both_ways() {
        let d = dnd(&p::Dnd {
            enabled: Some(true),
            next_start: None,
            next_end: Some(7_000_000),
            snooze_until: Some(5_000_000),
            schedule: None,
            ..p::Dnd::default()
        });
        assert!(d.enabled && d.snooze_until == Some(5) && d.next_end == Some(7));
        assert!(!dnd(&p::Dnd::default()).enabled);
        let prefs = domain::ConversationPrefs {
            level: domain::NotifyLevel::Nothing,
            muted: true,
        };
        assert_eq!(conversation_prefs(&prefs_body(prefs)), prefs);
        assert_eq!(
            conversation_prefs(&p::ConversationPrefs::default()),
            domain::ConversationPrefs::default()
        );
    }

    #[test]
    fn read_state_is_always_driven() {
        // The read marker is a baseline route, not a negotiated capability.
        assert!(implemented(capabilities(&[])).read_state);
        assert!(implemented(capabilities(&[])).remove_member);
    }

    #[test]
    fn the_implemented_set_follows_the_server() {
        let all = capabilities(
            &p::caps::ALL
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>(),
        );
        let i = implemented(all);
        assert!(i.scheduled_send && i.reminders && i.dnd && i.bookmarks);
        assert!(
            i.saved
                && i.saved_manage
                && i.saved_archive
                && i.thread_inbox
                && i.notify_prefs
                && i.custom_emoji
        );
        assert!(i.live_calls && i.call_surface, "calls are driven now");
        assert!(i.files, "upload and fetch are driven");
        assert!(i.delete_files, "an uploaded file can be deleted");
        assert!(!implemented(capabilities(&["threads".to_owned()])).delete_files);
        // Without the capability there are no files.
        assert!(!implemented(capabilities(&["threads".to_owned()])).files);
        // No trait methods for these, so they stay off.
        assert!(!i.canvases && !i.lists && !i.workflows && !i.user_groups);
        // Without the capability there are no calls.
        let none = implemented(capabilities(&["threads".to_owned()]));
        assert!(!none.live_calls && !none.call_surface);
    }

    #[test]
    fn policies_narrow_what_is_offered_and_silence_changes_nothing() {
        let full = implemented(capabilities(
            &["edit", "delete", "pins", "threads"].map(str::to_owned),
        ));
        assert!(full.edit && full.delete && full.pins);
        let policies = |v: serde_json::Value| -> p::Policies { serde_json::from_value(v).unwrap() };
        let n = narrow(
            full.clone(),
            &policies(
                serde_json::json!({"can": {"edit_own": false, "pin": false}, "delete_own": false}),
            ),
        );
        assert!(!n.edit && !n.delete && !n.pins && n.threads);
        // Nothing said: nothing taken away.
        assert_eq!(narrow(full.clone(), &p::Policies::default()), full);
        // True keeps it.
        let t = narrow(
            full.clone(),
            &policies(
                serde_json::json!({"can": {"edit_own": true, "pin": true}, "delete_own": true}),
            ),
        );
        assert_eq!(t, full);
    }

    fn call_json(participants: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "id": "k1", "conversation": "c1", "started": 5_000_000, "created_by": "u1",
            "participants": participants, "is_direct": true, "kind": "meeting"
        })
    }

    #[test]
    fn a_calls_message_is_the_live_calls_thread() {
        let mut v = call_json(&["u1"]);
        let c: p::Call = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(live_call(&c).thread, None);
        v["message"] = serde_json::json!(1_763_640_200_000_001u64);
        let c: p::Call = serde_json::from_value(v).unwrap();
        assert_eq!(
            live_call(&c).thread.as_ref().map(|t| &*t.0),
            Some("1763640200.000001")
        );
    }

    #[test]
    fn calls_map_to_live_calls() {
        let ev = |v: serde_json::Value| -> p::Event { serde_json::from_value(v).unwrap() };
        for t in ["call_started", "call_updated"] {
            match event(ev(
                serde_json::json!({"type": t, "call": call_json(&["u1", "u2"])}),
            )) {
                Some(ProviderEvent::LiveCallUpdated(h)) => {
                    assert_eq!(&*h.id.0, "k1");
                    assert_eq!(&*h.conversation.0, "c1");
                    assert_eq!(h.participants.len(), 2);
                    assert_eq!(h.started, 5);
                    assert!(h.is_dm);
                    assert_eq!(h.created_by, Some(uid("u1")));
                }
                other => panic!("{other:?}"),
            }
        }
        match event(ev(
            serde_json::json!({"type": "call_ended", "conversation": "c1", "call_id": "k1", "ended": 9_000_000}),
        )) {
            Some(ProviderEvent::LiveCallEnded { id, ended, .. }) => {
                assert_eq!((&*id.0, ended), ("k1", 9));
            }
            other => panic!("{other:?}"),
        }
        // No end time: the time it was heard.
        match event(ev(
            serde_json::json!({"type": "call_ended", "conversation": "c1", "call_id": "k1"}),
        )) {
            Some(ProviderEvent::LiveCallEnded { ended, .. }) => assert!(ended > 1_700_000_000),
            other => panic!("{other:?}"),
        }
        match event(ev(
            serde_json::json!({"type": "call_ring", "conversation": "c1", "call_id": "k1", "from": "u2"}),
        )) {
            Some(ProviderEvent::LiveCallRing {
                live_call, from, ..
            }) => {
                assert_eq!((&*live_call.0, from), ("k1", uid("u2")));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            event(ev(
                serde_json::json!({"type": "call_ring_cancelled", "conversation": "c1", "call_id": "k1", "from": "u2"})
            )),
            Some(ProviderEvent::LiveCallRingCancelled { .. })
        ));
        // Flag changes are an ephemeral frame with no domain event.
        let e: p::Ephemeral = serde_json::from_value(serde_json::json!({
            "type": "call_state", "call": "k1", "conversation": "c1", "user": "u2", "muted": true
        }))
        .unwrap();
        assert!(!matches!(e, p::Ephemeral::Unknown(_)));
        assert!(ephemeral(e).is_none());
    }

    #[test]
    fn the_call_surface_carries_the_token_in_the_fragment() {
        let join = |url: &str| p::Join {
            url: url.into(),
            token: "t k+n".into(),
            expires: 0,
            allowed_origins: vec!["https://media.example.org".into(), "bad origin".into()],
            transports: Vec::new(),
            limits: None,
            e2ee: None,
            role: "panelist".into(),
        };
        let s = call_surface("Standup", &join("wss://rtc.example.org/room")).unwrap();
        assert_eq!(&*s.title, "Standup");
        assert!(
            s.url.starts_with("wss://rtc.example.org/room#token="),
            "{}",
            s.url
        );
        assert!(!s.url.contains('?') && !s.url.contains("t k+n"));
        let hosts: Vec<&str> = s.allowed_host_suffixes.iter().map(|h| &**h).collect();
        assert_eq!(hosts, ["rtc.example.org", "media.example.org"]);
        assert!(s.cookies.is_empty());
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "not a url"] {
            assert!(call_surface("", &join(bad)).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_relay_capability_turns_on_relay_calls() {
        let names = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let on = implemented(capabilities(&names(&[
            p::caps::CALLS,
            p::caps::CALLS_RELAY,
        ])));
        assert!(on.relay_calls && on.live_calls);
        let off = implemented(capabilities(&names(&[p::caps::CALLS])));
        assert!(!off.relay_calls, "an external media server is not a relay");
    }

    #[test]
    fn the_guest_link_capability_is_mapped_and_kept() {
        let names = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let c = implemented(capabilities(&names(&[p::caps::CALL_GUESTS])));
        assert!(c.call_guests && !c.call_webinars);
        assert!(!implemented(capabilities(&names(&[p::caps::CALLS]))).call_guests);
    }

    #[test]
    fn a_camera_or_screen_change_sets_only_its_own_flag() {
        let cam = serde_json::to_value(call_media_state(domain::CallMedia::Camera, true)).unwrap();
        assert_eq!(cam, serde_json::json!({"camera": true}));
        let screen =
            serde_json::to_value(call_media_state(domain::CallMedia::Screen, false)).unwrap();
        assert_eq!(screen, serde_json::json!({"screen": false}));
    }

    #[test]
    fn a_relay_join_keeps_the_transport_order_and_drops_unknown_kinds() {
        let t = |kind: &str, url: &str, ticket: &str| p::MediaTransport {
            kind: kind.into(),
            url: url.into(),
            ticket: ticket.into(),
        };
        let j = p::Join {
            url: String::new(),
            token: String::new(),
            expires: 0,
            allowed_origins: vec![],
            e2ee: None,
            role: "panelist".into(),
            transports: vec![
                t(
                    "webtransport",
                    "https://chat.example.org:4433/v1/media/k1",
                    "a",
                ),
                t("carrier-pigeon", "coo://", "x"),
                t("websocket", "wss://chat.example.org/v1/media/k1", "b"),
                t("websocket", "javascript:alert(1)", "c"),
            ],
            limits: Some(p::MediaLimits {
                max_bitrate_kbps: 900,
                video: 9,
                screen: 2,
            }),
        };
        let r = relay_join("k1", "u_me", &j).unwrap();
        assert_eq!(
            (&*r.call_id, &*r.user_id, r.max_bitrate_kbps),
            ("k1", "u_me", 900)
        );
        assert_eq!(
            r.reconnect_close_codes,
            vec![p::CLOSE_GOING_AWAY],
            "a restart says come back; every other close ends the call"
        );
        let got: Vec<(domain::RelayTransportKind, &str, &str)> = r
            .transports
            .iter()
            .map(|t| (t.kind, &*t.url, t.ticket.expose()))
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    domain::RelayTransportKind::WebTransport,
                    "https://chat.example.org:4433/v1/media/k1",
                    "a"
                ),
                (
                    domain::RelayTransportKind::WebSocket,
                    "wss://chat.example.org/v1/media/k1",
                    "b"
                ),
            ]
        );
        // No limits sent: the relay's default.
        let bare = p::Join {
            limits: None,
            ..j.clone()
        };
        assert_eq!(
            relay_join("k1", "u", &bare).unwrap().max_bitrate_kbps,
            2_500
        );
        // A join without a usable transport is no relay join.
        let none = p::Join {
            transports: vec![t("websocket", "not a url", "z")],
            ..j
        };
        assert!(relay_join("k1", "u", &none).is_none());
    }

    #[test]
    fn events_the_domain_cannot_show_are_ignored_not_errors() {
        // One of each typed event without a domain counterpart (and an
        // unknown one): the frame parses as a known type, the mapping is
        // `None`, nothing is logged.
        let cases = [
            serde_json::json!({"type": "mentions_changed", "conversation": "c", "mentions": 2, "ts": 1}),
            serde_json::json!({"type": "group_updated", "group": {"id": "g", "name": "n", "position": 0}}),
            serde_json::json!({"type": "group_removed", "group": "g"}),
            serde_json::json!({"type": "user_groups_changed"}),
            serde_json::json!({"type": "pins_changed", "conversation": "c"}),
            serde_json::json!({"type": "policies_changed", "policies": {"can": {"upload": false}}}),
            serde_json::json!({"type": "capabilities_changed", "capabilities": ["threads"]}),
            serde_json::json!({"type": "activity_read", "ids": ["a"], "all": false, "unread": 0}),
            serde_json::json!({"type": "saved_due", "conversation": "c", "ts": 1, "due": 2}),
            serde_json::json!({"type": "shortcuts_changed"}),
            serde_json::json!({"type": "commands_changed"}),
            serde_json::json!({"type": "workflow_changed", "workflow": "wf"}),
            serde_json::json!({"type": "invite_request_added", "id": "i"}),
            serde_json::json!({"type": "invite_request_decided", "id": "i", "state": "approved"}),
            serde_json::json!({"type": "templates_changed"}),
            serde_json::json!({"type": "list_removed", "list": "l"}),
            serde_json::json!({"type": "list_row_comment", "list": "l", "row": "r", "action": "deleted",
                "comment": {"id": "k", "list": "l", "row": "r"}, "comment_count": 0}),
            serde_json::json!({"type": "stars_changed", "starred": ["c"]}),
            serde_json::json!({"type": "keywords_changed", "keywords": ["x"]}),
            serde_json::json!({"type": "subscription_disabled", "subscription": "s", "bot": "b"}),
            serde_json::json!({"type": "document_removed", "document": "d"}),
            serde_json::json!({"type": "a_type_from_next_year", "anything": [1, 2]}),
        ];
        for c in cases {
            let ty = c["type"].as_str().unwrap().to_owned();
            let e: p::Event = serde_json::from_value(c).unwrap();
            if ty != "a_type_from_next_year" {
                assert!(!matches!(e, p::Event::Unknown(_)), "{ty} should be typed");
            }
            assert!(event(e).is_none(), "{ty}");
        }
    }

    #[test]
    fn manager_and_posting_changes_reach_the_conversation_as_meta() {
        let mut v = serde_json::json!({
            "id": "c1", "kind": "channel", "name": "news", "topic": "t", "is_member": true,
            "manager_ids": ["u2"],
            "posting": {"mode": "list", "users": ["u3"], "groups": ["g1"], "thread_replies": true}
        });
        v["policies"] = serde_json::json!({"can": {"post": false}});
        let e: p::Event = serde_json::from_value(
            serde_json::json!({"type": "conversation_updated", "conversation": v}),
        )
        .unwrap();
        assert!(!matches!(e, p::Event::Unknown(_)));
        match event(e) {
            Some(ProviderEvent::ConversationMetaChanged(m)) => {
                assert_eq!(&*m.name.unwrap(), "news");
                assert_eq!(m.is_member, Some(true));
            }
            other => panic!("{other:?}"),
        }
    }

    fn wire_message(kind: &str, author: Option<&str>) -> p::Message {
        let mut v = serde_json::json!({
            "conversation": "c1", "ts": 1_763_640_200_000_001u64, "text": "Ana started a call",
            "kind": kind,
        });
        if let Some(a) = author {
            v["author"] = serde_json::json!(a);
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn system_messages_are_notices_and_others_are_not() {
        let sys = message(wire_message("system", None));
        assert!(sys.notice);
        assert!(sys.author.is_none());
        assert!(!message(wire_message("webhook", None)).notice);
        assert!(!message(wire_message("user", Some("u1"))).notice);
    }
}
