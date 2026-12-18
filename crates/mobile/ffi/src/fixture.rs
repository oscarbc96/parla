//! A demo workspace for the debug apps' screenshots (`-ParlaStartRoute
//! sidebar`). It is the domain's fake provider with synthetic people and
//! channels behind the real `Workspaces`, so opening, the first sync, the
//! sidebar and selecting all run the code the apps ship. Compiled only with
//! the `fixture` feature, which the release builds never enable.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, conv, member, ts, uid};
use domain::{
    AccountInfo, Conversation, ConversationId, ConversationKind, EmojiRef, LiveCall, LiveCallId,
    ProviderEvent, Status,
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

fn demo(now: i64) -> (Arc<FakeProvider>, Vec<ProviderEvent>) {
    let p = Arc::new(FakeProvider::new("northwind", uid("U1")));
    p.set_workspace_name("Northwind");
    p.add_member(member("U1", "You"));
    for (i, name) in PEOPLE.iter().enumerate() {
        let mut m = member(&format!("P{i}"), name);
        if i == 0 {
            m.status = Some(Status {
                emoji: Some(EmojiRef {
                    shortcode: "headphones".into(),
                    unicode: Some("\u{1F3A7}".into()),
                    skin_tone: None,
                }),
                text: Arc::from("Heads down"),
                expires: Some(now + 3 * 3600),
            });
        }
        p.add_member(m);
    }
    p.add_conversation(Conversation {
        unread: true,
        mentions: 3,
        ..channel("C1", "general", 1)
    });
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
        let factory = FakeFactory::default().with_provider(provider.clone());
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
        Workspaces::with_providers(self.locale.clone(), Box::new(move |_rt| providers))
    }
}
