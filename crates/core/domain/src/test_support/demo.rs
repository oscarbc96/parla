//! A small, realistic workspace for product screenshots (`PARLA_FIXTURE=demo`):
//! the invented company "Tidewick", which makes a tide and sailing app.
//! Every person, channel and message is made up. Times are relative to the
//! `now` given, so the conversations always read as recent.

use std::sync::Arc;

use super::{FakeProvider, cid, conv, member, uid};
use crate::{
    Capabilities, Conversation, ConversationId, ConversationKind, EmojiRef, HitSource, LiveCall,
    LiveCallId, Message, MessageHit, MessageId, MessageTs, ProviderEvent, Reaction, UserId,
};

/// The company, also the name the demo's provider goes by.
pub const NAME: &str = "Tidewick";
/// The conversation a screenshot opens.
pub const CONVERSATION: &str = "C-mobile";
/// The query the scripted search results answer.
pub const SEARCH: &str = "offline";
/// Minutes before `now` of the message with the thread.
const THREAD_AGE: u64 = 47;

/// The person who shares their screen in [`live_call`].
pub const CALL_SHARER: &str = "priya";

const ME: &str = "robin";

/// (id, name, title). The first is the signed-in user.
const PEOPLE: &[(&str, &str, &str)] = &[
    (ME, "Robin Ellery", "Product engineer"),
    ("maya", "Maya Okafor", "Engineering lead"),
    ("jonas", "Jonas Lindqvist", "iOS engineer"),
    ("priya", "Priya Raman", "Product designer"),
    ("diego", "Diego Fuentes", "Backend engineer"),
    ("hana", "Hana Morikawa", "Data scientist"),
    ("tomasz", "Tomasz Wilk", "Site reliability"),
    ("amara", "Amara Diallo", "Customer support"),
    ("leo", "Leo Marchetti", "Android engineer"),
    ("noor", "Noor Haddad", "Marketing"),
    ("ines", "Ines Carvalho", "Product manager"),
];

const ACTIVE: &[&str] = &[ME, "maya", "jonas", "priya", "leo", "ines"];

/// A message: minutes before `now`, author, text.
type Line = (u64, &'static str, &'static str);

struct Room {
    id: &'static str,
    name: &'static str,
    topic: &'static str,
    members: u32,
    /// Unread messages at the end, and how many of them mention the user.
    unread: usize,
    mentions: u32,
    lines: &'static [Line],
}

const ROOMS: &[Room] = &[
    Room {
        id: "C-announcements",
        name: "announcements",
        topic: "Company news, one post at a time",
        members: 48,
        unread: 0,
        mentions: 0,
        lines: &[
            (
                1510,
                "ines",
                "The spring roadmap is final. Thanks to everyone who sent comments.",
            ),
            (
                300,
                "noor",
                "We passed *40,000 sailors* this morning :sailboat: Cake in the kitchen at four.",
            ),
        ],
    },
    Room {
        id: "C-backend",
        name: "backend",
        topic: "Tide API, storage and jobs",
        members: 14,
        unread: 2,
        mentions: 0,
        lines: &[
            (
                210,
                "diego",
                "Station imports now run in parallel: 11 minutes down to 3.",
            ),
            (95, "tomasz", "Nice. Memory stays flat too."),
            (
                38,
                "diego",
                "I will turn it on for every region after lunch.",
            ),
        ],
    },
    Room {
        id: "C-customers",
        name: "customer-feedback",
        topic: "What sailors tell us",
        members: 31,
        unread: 0,
        mentions: 0,
        lines: &[
            (
                400,
                "amara",
                "Third request this week for offline tide tables on long crossings.",
            ),
            (
                380,
                "ines",
                "That is the top request of the quarter. Offline charts ship in 4.2.",
            ),
        ],
    },
    Room {
        id: "C-data",
        name: "data-science",
        topic: "Models, notebooks and forecasts",
        members: 9,
        unread: 0,
        mentions: 0,
        lines: &[
            (
                700,
                "hana",
                "The new surge model is within 4 cm of the harbour gauges.",
            ),
            (
                640,
                "maya",
                "That is a great result. Can we show it next to the old one?",
            ),
        ],
    },
    Room {
        id: "C-design",
        name: "design",
        topic: "Mocks, critique and the component library",
        members: 12,
        unread: 0,
        mentions: 0,
        lines: &[
            (
                330,
                "priya",
                "Night palette is ready for review. Red tones keep your eyes adapted to the dark.",
            ),
            (310, "leo", "Looks lovely on deck. I tried it last evening."),
        ],
    },
    Room {
        id: "C-general",
        name: "general",
        topic: "Everyone at Tidewick",
        members: 48,
        unread: 0,
        mentions: 0,
        lines: &[
            (
                520,
                "noor",
                "Photos from the harbour day are in the shared album.",
            ),
            (505, "tomasz", "Somebody owes me a dry pair of shoes."),
        ],
    },
    Room {
        id: "C-incidents",
        name: "incidents",
        topic: "Only for live incidents",
        members: 22,
        unread: 0,
        mentions: 0,
        lines: &[
            (
                2890,
                "tomasz",
                "Map tiles were slow for 6 minutes. Cause: a full cache disk.",
            ),
            (2850, "tomasz", "Resolved. The write-up is in the runbook."),
        ],
    },
    Room {
        id: CONVERSATION,
        name: "mobile-app",
        topic: "Release 4.2: offline charts and the night palette",
        members: 17,
        unread: 0,
        mentions: 0,
        lines: &[
            (
                92,
                "ines",
                "Release 4.2 is two days away. What is still open?",
            ),
            (
                90,
                "jonas",
                "On iOS only the download screen. It is in review.",
            ),
            (
                88,
                "leo",
                "Android is done. I am testing on the oldest phone I could find.",
            ),
            (
                THREAD_AGE,
                "maya",
                "How should offline charts behave when the disk is almost full? I would *stop the download early* and say so, instead of failing at 98%.",
            ),
            (
                31,
                "jonas",
                "This is the check in the shared core:\n```\nfn can_download(region: &Region, disk: &Disk) -> bool {\n    let needed = region.byte_count + RESERVE;\n    disk.free_bytes > needed\n}\n```",
            ),
            (
                28,
                "leo",
                "Works on Android too, with a `RESERVE` of 200 MB.",
            ),
            (
                12,
                "priya",
                "New empty state for the download list is in the design file. The boat now rocks gently :ocean:",
            ),
            (9, "robin", "Love it. I will wire it up this afternoon."),
            (4, "ines", "Then we are on track. Thank you all!"),
        ],
    },
    Room {
        id: "C-oncall",
        name: "on-call",
        topic: "This week: Tomasz, then Diego",
        members: 8,
        unread: 0,
        mentions: 0,
        lines: &[(
            1300,
            "tomasz",
            "Quiet night, no pages. Handing over on Friday.",
        )],
    },
    Room {
        id: "C-random",
        name: "random",
        topic: "Boats, snacks and everything else",
        members: 45,
        unread: 1,
        mentions: 0,
        lines: &[
            (180, "leo", "Best harbour for fish and chips?"),
            (
                22,
                "amara",
                "The one with the blue door. No further questions.",
            ),
        ],
    },
    Room {
        id: "C-releases",
        name: "releases",
        topic: "What shipped and when",
        members: 26,
        unread: 2,
        mentions: 1,
        lines: &[
            (1450, "jonas", "4.1.3 is live in both stores."),
            (64, "leo", "4.2 beta 2 is out, offline charts included."),
            (
                17,
                "maya",
                "<@robin> can you write the release notes for 4.2?",
            ),
        ],
    },
    Room {
        id: "C-website",
        name: "website",
        topic: "Landing page and docs",
        members: 11,
        unread: 0,
        mentions: 0,
        lines: &[(
            840,
            "noor",
            "The new landing page loads in under a second on a phone.",
        )],
    },
];

/// Direct messages: peer, unread count, lines.
const DIRECTS: &[(&str, usize, &[Line])] = &[
    (
        "maya",
        1,
        &[
            (70, ME, "The download queue is ready for another look."),
            (
                14,
                "maya",
                "Reading it now. The retry logic is much clearer.",
            ),
        ],
    ),
    (
        "priya",
        0,
        &[
            (
                130,
                "priya",
                "Do you have ten minutes for the empty states?",
            ),
            (125, ME, "Yes, after stand-up."),
        ],
    ),
    (
        "jonas",
        0,
        &[(260, "jonas", "Thanks for the review, all fixed.")],
    ),
    (
        "hana",
        0,
        &[(980, "hana", "The offline forecast fits in 3 MB per region.")],
    ),
    (
        "amara",
        0,
        &[(
            1600,
            "amara",
            "The sailor with the sync problem is happy again.",
        )],
    ),
];

/// Replies to the message at [`THREAD_AGE`].
const REPLIES: &[Line] = &[
    (
        45,
        "leo",
        "Agreed. A clear message beats a failed download.",
    ),
    (
        43,
        "priya",
        "I can add a line with the space needed: \"Needs 340 MB, 120 MB free\".",
    ),
    (
        41,
        ME,
        "And a button that opens the list of saved regions, so people can remove one.",
    ),
    (36, "maya", "Perfect. Let's do exactly that."),
];

fn at(now: u64, minutes: u64) -> MessageTs {
    MessageTs(Arc::from(format!("{}.000100", now - minutes * 60)))
}

fn message(now: u64, c: &ConversationId, (age, author, text): Line) -> Message {
    let id = MessageId {
        conversation: c.clone(),
        ts: at(now, age),
    };
    Message::new(id, Some(uid(author)), Arc::from(text))
}

fn reaction(shortcode: &str, unicode: &str, users: &[&str]) -> Reaction {
    Reaction {
        emoji: EmojiRef {
            shortcode: Arc::from(shortcode),
            unicode: Some(Arc::from(unicode)),
            skin_tone: None,
        },
        count: users.len() as u32,
        users: users.iter().map(|u| uid(u)).collect(),
        me: users.contains(&ME),
    }
}

/// The message in [`CONVERSATION`] that has a thread.
pub fn thread_root(now: u64) -> MessageId {
    MessageId {
        conversation: cid(CONVERSATION),
        ts: at(now, THREAD_AGE),
    }
}

/// A call that runs in [`CONVERSATION`] and the signed-in user can join. The
/// workspace starts without it: push it to show a call.
pub fn live_call(now: u64) -> LiveCall {
    LiveCall {
        id: LiveCallId(Arc::from("call-mobile")),
        conversation: cid(CONVERSATION),
        participants: ["maya", CALL_SHARER, "jonas", "leo"].map(uid).into(),
        started: now.saturating_sub(12 * 60) as i64,
        created_by: Some(uid("maya")),
        is_dm: false,
        webinar: None,
        thread: None,
        invited: Default::default(),
        declined: Default::default(),
    }
}

/// The open conversation's messages: reactions, a code block and a thread.
fn open_messages(now: u64, lines: &[Line]) -> Vec<Message> {
    let c = cid(CONVERSATION);
    let mut all: Vec<Message> = lines.iter().map(|l| message(now, &c, *l)).collect();
    for (m, (age, ..)) in all.iter_mut().zip(lines) {
        m.reactions = match *age {
            88 => Arc::from([reaction(
                "raised_hands",
                "\u{1F64C}",
                &["ines", "jonas", ME],
            )]),
            12 => Arc::from([
                reaction("heart_eyes", "\u{1F60D}", &["ines", "leo", "maya", ME]),
                reaction("sailboat", "\u{26F5}", &["jonas", "leo"]),
            ]),
            4 => Arc::from([reaction("rocket", "\u{1F680}", &["maya", "jonas", "priya"])]),
            THREAD_AGE => {
                m.reply_count = REPLIES.len() as u32;
                m.latest_reply = REPLIES.last().map(|(age, ..)| at(now, *age));
                m.reply_users = ["leo", "priya", ME, "maya"].map(uid).into();
                Arc::from([reaction("+1", "\u{1F44D}", &["jonas", "leo"])])
            }
            _ => Arc::from([]),
        };
    }
    let root = thread_root(now).ts;
    all.extend(REPLIES.iter().map(|l| {
        let mut m = message(now, &c, *l);
        m.thread_root = Some(root.clone());
        m
    }));
    all
}

/// Adds `c` with `lines`, the last `unread` of them not read yet.
fn add(p: &FakeProvider, now: u64, mut c: Conversation, lines: &[Line], unread: usize) {
    c.latest = lines.last().map(|(age, ..)| at(now, *age));
    c.last_read = match lines.len().checked_sub(unread + 1) {
        Some(read) => Some(at(now, lines[read].0)),
        None => None,
    };
    c.unread = unread > 0;
    let id = c.id.clone();
    p.add_conversation(c);
    let messages = if id.0.as_ref() == CONVERSATION {
        open_messages(now, lines)
    } else {
        lines.iter().map(|l| message(now, &id, *l)).collect()
    };
    p.add_messages(&id, messages);
}

/// The demo workspace as seen at `now` (Unix seconds).
pub fn demo_workspace(now: u64) -> FakeProvider {
    let p = FakeProvider::new("demo", uid(ME))
        .with_capabilities(Capabilities {
            threads: true,
            presence: true,
            search: true,
            pins: true,
            saved: true,
            live_calls: true,
            call_surface: true,
            native_calls: true,
            ..Capabilities::default()
        })
        .with_threaded_history();
    p.set_workspace_name(NAME);
    for (id, name, title) in PEOPLE {
        let mut m = member(id, name);
        m.title = Some(Arc::from(*title));
        p.add_member(m);
    }
    let mut hits = Vec::new();
    let mut find = |c: &ConversationId, lines: &[Line]| {
        for l in lines.iter().filter(|l| l.2.to_lowercase().contains(SEARCH)) {
            hits.push(MessageHit {
                message: message(now, c, *l),
                snippet: Arc::from(l.2),
                source: HitSource::Remote,
            });
        }
    };
    for r in ROOMS {
        let mut c = conv(r.id, r.name);
        c.topic = Arc::from(r.topic);
        c.member_count = Some(r.members);
        c.mentions = r.mentions;
        find(&c.id, r.lines);
        add(&p, now, c, r.lines, r.unread);
    }
    for (peer, unread, lines) in DIRECTS {
        let name = PEOPLE.iter().find(|p| p.0 == *peer).map_or(*peer, |p| p.1);
        let mut c = conv(&format!("D-{peer}"), name);
        c.kind = ConversationKind::Direct;
        c.peer = Some(uid(peer));
        c.mentions = *unread as u32;
        find(&c.id, lines);
        add(&p, now, c, lines, *unread);
    }
    hits.sort_by(|a, b| b.message.id.ts.cmp(&a.message.id.ts));
    p.set_search_hits(hits);
    p.push_event(ProviderEvent::Connected { reconnect: false });
    for user in ACTIVE {
        p.push_event(ProviderEvent::Presence {
            user: UserId(Arc::from(*user)),
            active: true,
        });
    }
    p
}
