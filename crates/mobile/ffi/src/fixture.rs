//! A demo workspace for the debug apps' screenshots (`-ParlaStartRoute
//! sidebar` on iOS, the same extra on Android). It is the domain's fake provider with synthetic people and
//! channels behind the real `Workspaces`, so opening, the first sync, the
//! sidebar and selecting all run the code the apps ship. Compiled only with
//! the `fixture` feature, which the release builds never enable.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, conv, member, msg, ts, uid};
use domain::{
    AccountInfo, Block, Capabilities, ContentParser, Conversation, ConversationId,
    ConversationKind, EmojiRef, FileKind, FileRef, Inline, LiveCall, LiveCallId, Mention, Message,
    Profile, ProfileField, ProviderEvent, Reaction, RichText, Status, Style,
};
use settings::WorkspaceKey;

use crate::{ParlaCore, ParlaError, SessionProviders, Workspaces};

const PEOPLE: &[&str] = &[
    "Ada Lovelace",
    "Grace Hopper",
    "Linus Tork",
    "Margaret Hamil",
    "Alan Turing",
    "Edsger Dijk",
    "Barbara Liskow",
    "Dennis Ritch",
    "Ken Thomps",
    "Radia Perl",
    "Donald Knuth",
    "Frances Allen",
    "Tim Berners",
    "Hedy Lamar",
    "Niklaus Wirt",
    "Sophie Wilson",
    "Guido Rossum",
    "Anita Borg",
    "Brian Kern",
    "Shafi Gold",
    "Leslie Lamp",
    "Vint Cerf",
    "Jean Sammet",
    "Katherine John",
];

fn dm(id: usize, person: &str) -> Conversation {
    Conversation {
        kind: ConversationKind::Direct,
        peer: Some(uid(&format!("P{id}"))),
        // Later ids are older: the cap keeps the first rows.
        latest: Some(ts(&format!("{}.000000", 2_000_000_000 - id))),
        ..conv(&format!("D{id}"), person)
    }
}

fn channel(id: &str, name: &str, age: u32) -> Conversation {
    Conversation {
        latest: Some(ts(&format!("{}.000000", 2_000_000_000 - age))),
        ..conv(id, name)
    }
}

/// Local midnight (UTC) of the first demo day, 2025-03-10. Fixed, so the
/// history reads the same on every run.
const DAY_ONE: i64 = 1_741_564_800;
const DAY: i64 = 86_400;
/// Messages of C1: 30 on each of two days.
const C1_COUNT: usize = 60;
/// C1's read marker sits after this message, so the "New" divider is mid-way.
const C1_READ: usize = 44;

fn at(secs: i64) -> String {
    format!("{secs}.000100")
}

/// The time of C1's `i`-th message: every 4 minutes from 09:00 on day one,
/// every 5 from 08:30 on day two.
fn c1_secs(i: usize) -> i64 {
    let i = i as i64;
    if i < 30 {
        DAY_ONE + 9 * 3600 + i * 240
    } else {
        DAY_ONE + DAY + 8 * 3600 + 1800 + (i - 30) * 300
    }
}

const LINES: &[&str] = &[
    "Morning, everyone.",
    "The release notes are in the doc.",
    "I will review the layout after lunch.",
    "Can someone take the on-call swap?",
    "Staging is green again.",
    "Thanks, that fixed it.",
    "Let's sync on the roadmap tomorrow.",
];

fn file(id: &str, name: &str, kind: FileKind, mime: &str, tombstone: bool) -> FileRef {
    FileRef {
        id: domain::FileId(Arc::from(id)),
        name: Arc::from(name),
        title: None,
        mime: Arc::from(mime),
        size: 20_480,
        kind,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: None,
        preview: None,
        lines: None,
        video: None,
        tombstone,
        ext: Default::default(),
    }
}

fn reaction(shortcode: &str, unicode: &str, users: &[&str], me: bool) -> Reaction {
    Reaction {
        emoji: EmojiRef {
            shortcode: shortcode.into(),
            unicode: Some(unicode.into()),
            skin_tone: None,
        },
        count: users.len() as u32,
        users: users.iter().map(|u| uid(u)).collect(),
        me,
    }
}

/// C1's messages: two days of chat with the kinds of content a phone has to
/// draw (a mention, an edit, reactions, a thread, files, code, a link, a
/// quote and a notice).
fn c1_messages() -> Vec<Message> {
    const AUTHORS: [&str; 7] = ["P0", "P1", "U1", "P2", "P2", "P3", "P4"];
    (0..C1_COUNT)
        .map(|i| {
            let secs = c1_secs(i);
            let text = match i {
                46 => "@You can you look at the release notes?".to_string(),
                49 => "Kicking off the roadmap thread.".to_string(),
                53 => "```rust\nfn main() {\n    println!(\"Northwind\");\n}\n```".to_string(),
                54 => "https://example.com/northwind/handbook".to_string(),
                56 => "> Ship small, ship often.".to_string(),
                57 => "Ada Lovelace started a call".to_string(),
                _ => format!("{} ({})", LINES[i % LINES.len()], i + 1),
            };
            let mut m = msg("C1", &at(secs), &text);
            m.author = Some(uid(AUTHORS[i % AUTHORS.len()]));
            match i {
                46 => m.mentions = Arc::from([Mention::User(uid("U1"))]),
                47 => {
                    m.reactions = Arc::from([
                        reaction("tada", "\u{1F389}", &["P1", "U1", "P3"], true),
                        reaction("eyes", "\u{1F440}", &["P2"], false),
                    ]);
                }
                48 => {
                    m.files = Arc::from([
                        file(
                            "F1",
                            "launch-plan.pdf",
                            FileKind::Pdf,
                            "application/pdf",
                            false,
                        ),
                        file("F2", "board.png", FileKind::Image, "image/png", false),
                    ]);
                }
                49 => {
                    m.reply_count = 4;
                    m.reply_users = Arc::from([uid("P1"), uid("P2"), uid("U1")]);
                    m.latest_reply = Some(ts(&at(c1_secs(52) + 90)));
                }
                50 => m.edited = Some(ts(&at(secs + 60))),
                51 => {
                    m.files = Arc::from([
                        file("F3", "standup.mp4", FileKind::Video, "video/mp4", false),
                        file("F4", "notes.txt", FileKind::Other, "text/plain", false),
                    ]);
                }
                52 => {
                    m.files = Arc::from([file(
                        "F5",
                        "old-mock.png",
                        FileKind::Image,
                        "image/png",
                        true,
                    )]);
                }
                57 => {
                    m.notice = true;
                    m.author = Some(uid("P0"));
                }
                _ => {}
            }
            m
        })
        .collect()
}

/// The replies under C1's "roadmap thread" message: what its summary counts.
fn c1_replies() -> Vec<Message> {
    let root = c1_secs(49);
    [
        ("P1", 60, "I can draft the milestones."),
        ("P2", 390, "Add the mobile themes too."),
        ("U1", 690, "I will review it on Friday."),
        ("P1", 990, "Thanks, the draft is in the doc."),
    ]
    .iter()
    .map(|(author, after, text)| {
        // The last one is the summary's `latest_reply`.
        let mut m = msg("C1", &at(root + after), text);
        m.author = Some(uid(author));
        m.thread_root = Some(ts(&at(root)));
        m
    })
    .collect()
}

/// D0 (Ada Lovelace): a short conversation, so its start is in reach.
fn d0_messages() -> Vec<Message> {
    let base = DAY_ONE + DAY + 10 * 3600;
    [
        "Hi! Did the invite reach you?",
        "It did, thanks.",
        "Great, see you at ten.",
    ]
    .iter()
    .enumerate()
    .map(|(i, text)| {
        let mut m = msg("D0", &at(base + i as i64 * 120), text);
        m.author = Some(uid(if i == 1 { "U1" } else { "P0" }));
        m
    })
    .collect()
}

/// Reads the demo's message text as the markup it stands for, so the phone
/// shows a code block, a quote, a link and a mention without a provider.
struct DemoContent;

impl ContentParser for DemoContent {
    fn parse(&self, m: &Message) -> RichText {
        let text = &*m.text;
        let blocks = if let Some(body) = text.strip_prefix("```rust\n") {
            vec![Block::Code {
                lang: Some(Arc::from("rust")),
                text: Arc::from(body.trim_end_matches("\n```")),
                links: Default::default(),
            }]
        } else if let Some(quote) = text.strip_prefix("> ") {
            vec![Block::Quote(vec![Block::Paragraph(vec![Inline::Text {
                text: Arc::from(quote),
                style: Style::default(),
            }])])]
        } else if text.starts_with("https://") {
            vec![Block::Paragraph(vec![Inline::Link {
                url: Arc::from(text),
                label: None,
                style: Style::default(),
            }])]
        } else if let Some(rest) = text.strip_prefix("@You") {
            vec![Block::Paragraph(vec![
                Inline::User {
                    id: uid("U1"),
                    label: None,
                },
                Inline::Text {
                    text: Arc::from(rest),
                    style: Style::default(),
                },
            ])]
        } else {
            return RichText::plain(text);
        };
        RichText {
            blocks: Arc::from(blocks),
        }
    }
}

/// The status of the first person (P0), also on their profile.
fn heads_down(now: i64) -> Status {
    Status {
        emoji: Some(EmojiRef {
            shortcode: "headphones".into(),
            unicode: Some("\u{1F3A7}".into()),
            skin_tone: None,
        }),
        text: Arc::from("Heads down"),
        expires: Some(now + 3 * 3600),
    }
}

fn demo(now: i64) -> (Arc<FakeProvider>, Vec<ProviderEvent>) {
    let p = Arc::new(
        FakeProvider::new("northwind", uid("U1"))
            .with_threaded_history()
            .with_capabilities(Capabilities {
                threads: true,
                status: true,
                open_direct: true,
                ..Capabilities::default()
            }),
    );
    p.set_workspace_name("Northwind");
    p.add_member(member("U1", "You"));
    for (i, name) in PEOPLE.iter().enumerate() {
        let mut m = member(&format!("P{i}"), name);
        if i == 0 {
            m.status = Some(heads_down(now));
        }
        p.add_member(m);
    }
    // The profile `-ParlaStartRoute profile` shows.
    p.set_profile(Profile {
        user: uid("P0"),
        display_name: "Ada Lovelace".into(),
        own_display_name: "Ada Lovelace".into(),
        real_name: "Ada Lovelace".into(),
        title: Some("Analyst".into()),
        pronouns: Some("she/her".into()),
        tz: Some("Asia/Tokyo".into()),
        // The member's own status: opening a profile copies it onto the
        // member, so a different one would replace "Heads down".
        status: Some(heads_down(now)),
        email: None,
        phone: None,
        fields: vec![ProfileField {
            id: "Xf_team".into(),
            label: "Team".into(),
            value: "Engines".into(),
        }],
        image: None,
        is_bot: false,
        deleted: false,
    });
    p.add_conversation(Conversation {
        unread: true,
        mentions: 3,
        last_read: Some(ts(&at(c1_secs(C1_READ)))),
        ..channel("C1", "general", 1)
    });
    // C1 and D0 have history; the rest of the channels have none (C6 is the
    // empty conversation).
    for m in c1_messages()
        .into_iter()
        .chain(c1_replies())
        .chain(d0_messages())
    {
        p.add_message(m);
    }
    p.add_conversation(channel("C2", "design", 2));
    p.add_conversation(Conversation {
        external: true,
        ..channel("C3", "partners", 3)
    });
    p.add_conversation(Conversation {
        is_muted: true,
        ..channel("C4", "random", 4)
    });
    p.add_conversation(Conversation {
        kind: ConversationKind::PrivateChannel,
        ..channel("C5", "leads", 5)
    });
    p.add_conversation(channel("C6", "roadmap", 6));
    for (i, name) in PEOPLE.iter().enumerate() {
        p.add_conversation(Conversation {
            unread: i == 0,
            ..dm(i, name)
        });
    }
    p.add_conversation(Conversation {
        kind: ConversationKind::Group,
        participants: Arc::from([Arc::from("Ada"), Arc::from("Grace"), Arc::from("Linus")]),
        latest: Some(ts("1999999990.000000")),
        ..conv("G1", "mpdm")
    });
    let events = vec![
        ProviderEvent::StarredChanged {
            conversation: ConversationId(Arc::from("C6")),
            starred: true,
        },
        ProviderEvent::LiveCallUpdated(LiveCall {
            id: LiveCallId(Arc::from("L1")),
            conversation: ConversationId(Arc::from("C2")),
            participants: Arc::from([uid("P2"), uid("P3"), uid("P4"), uid("P5")]),
            started: now,
            created_by: None,
            is_dm: false,
            webinar: None,
            thread: None,
            invited: Arc::from([]),
            declined: Arc::from([]),
        }),
    ];
    (p, events)
}

#[uniffi::export]
impl ParlaCore {
    /// The demo workspace ("Northwind", key `fake/northwind`) as a saved
    /// workspace of a `Workspaces`, for screenshots from a debug build: open it
    /// like any other. Present only when the core is built with the `fixture`
    /// feature. `Io` when the session thread cannot start.
    pub fn fixture_workspaces(&self) -> Result<Arc<Workspaces>, ParlaError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let (provider, events) = demo(now);
        let key = WorkspaceKey::new("fake", "northwind");
        let factory = FakeFactory::default()
            .with_provider(provider.clone())
            .with_parser(Arc::new(DemoContent));
        factory.set_accounts(vec![AccountInfo {
            key,
            name: Arc::from("Northwind"),
            org: None,
            icon: None,
        }]);
        for ev in events {
            provider.push_event(ev);
        }
        let providers =
            SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>]);
        self.workspaces_with(Box::new(move |_rt| providers), None)
    }
}
