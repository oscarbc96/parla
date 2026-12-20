//! `Workspaces.tap`, `open_link`, the runs' `action_label` and
//! `Session.focus_message` with `TimelineView.scroll_to`.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{FakeFactory, FakeProvider, Op, conv, member, msg, uid};
use domain::{
    AccountInfo, Block, ContentParser, ConversationId, Inline, Message, MessageTs, ParsedPermalink,
    RichText, Style,
};
use parla_ffi::{
    ChangeKind, FirstSyncView, RunBlockKind, RunTarget, ScrollTo, Session, SessionFailure,
    SessionListener, SessionProviders, TapAction, TimelineItemKind, TimelineRequest, TimelineView,
    Workspaces,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Rec {
    ready: Mutex<bool>,
    timelines: Mutex<usize>,
    cv: Condvar,
}

impl Rec {
    fn wait(&self, what: &str, pred: impl Fn(bool, usize) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut g = self.timelines.lock().unwrap();
        while !pred(*self.ready.lock().unwrap(), *g) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }
}

struct L(Arc<Rec>);

impl SessionListener for L {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {
        *self.0.ready.lock().unwrap() = true;
        let _g = self.0.timelines.lock().unwrap();
        self.0.cv.notify_all();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, kinds: Vec<ChangeKind>) {
        if kinds
            .iter()
            .any(|k| matches!(k, ChangeKind::Timeline { conversation } if conversation == "C1"))
        {
            *self.0.timelines.lock().unwrap() += 1;
        }
        self.0.cv.notify_all();
    }
}

/// Parses "rich" into one of each tappable run.
struct Script;

impl ContentParser for Script {
    fn parse(&self, m: &Message) -> RichText {
        if &*m.text != "rich" {
            return RichText::plain(&m.text);
        }
        let t = |s: &str| Inline::Text {
            text: Arc::from(s),
            style: Style::default(),
        };
        let link = |u: &str| Inline::Link {
            url: Arc::from(u),
            label: None,
            style: Style::default(),
        };
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(vec![
                Inline::User {
                    id: uid("U2"),
                    label: None,
                },
                t(" "),
                Inline::Broadcast(domain::Broadcast::Here),
                t(" "),
                Inline::Conversation {
                    id: ConversationId(Arc::from("C3")),
                    label: None,
                },
                t(" "),
                link("javascript:alert(1)"),
                t(" "),
                link("https://example.com/page"),
                t(" "),
                link("mailto:ann@example.com"),
            ])]),
        }
    }
}

struct Up {
    s: Arc<Session>,
    rec: Arc<Rec>,
    ws: Arc<Workspaces>,
    p: Arc<FakeProvider>,
}

fn start(count: usize) -> Up {
    let (ws, p) = build(count, None);
    let (s, rec) = open(&ws);
    rec.wait("ready", |ready, _| ready);
    Up { s, rec, ws, p }
}

fn open(ws: &Workspaces) -> (Arc<Session>, Arc<Rec>) {
    let rec = Arc::new(Rec::default());
    let s = ws
        .open("fake/acme".into(), Arc::new(L(rec.clone())))
        .unwrap();
    (s, rec)
}

fn build(count: usize, origin: Option<&str>) -> (Arc<Workspaces>, Arc<FakeProvider>) {
    let p = FakeProvider::new("acme", uid("U1"));
    if let Some(o) = origin {
        p.set_web_origin(o);
    }
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C3", "quiet"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    for i in 1..=count {
        p.add_message(Message {
            author: Some(uid("U2")),
            ..msg("C1", &format!("{i:010}.000000"), "rich")
        });
    }
    let p = Arc::new(p);
    let factory = FakeFactory::default()
        .with_provider(p.clone())
        .with_parser(Arc::new(Script))
        .with_permalink_parser(|url| {
            if url.host_str() != Some("chat.example.test") {
                return None;
            }
            let q = |key: &str| {
                url.query_pairs()
                    .find_map(|(k, v)| (k == key).then(|| v.into_owned()))
            };
            Some(ParsedPermalink {
                workspace_hint: Arc::from(q("team")?),
                conversation: ConversationId(Arc::from(q("c")?)),
                ts: q("ts").map(|t| MessageTs(Arc::from(t))),
                thread: q("thread").map(|t| MessageTs(Arc::from(t))),
            })
        });
    factory.set_accounts(vec![AccountInfo {
        key: WorkspaceKey::new("fake", "acme"),
        name: Arc::from("Acme"),
        org: None,
        icon: None,
    }]);
    let providers =
        SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>]);
    let ws = Workspaces::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_| providers),
    )
    .unwrap();
    (ws, p)
}

fn req() -> TimelineRequest {
    TimelineRequest {
        conversation: "C1".into(),
        now: 1_700_000_000,
        tz: "UTC".into(),
    }
}

fn link(url: &str) -> RunTarget {
    RunTarget::Link { url: url.into() }
}

fn open_url(url: &str) -> TapAction {
    TapAction::OpenUrl { url: url.into() }
}

#[test]
fn a_link_opens_outside_only_when_the_scheme_is_allowed() {
    let u = start(1);
    let tap = |url: &str| u.ws.tap("fake/acme".into(), link(url));
    assert_eq!(
        tap("https://example.com/a"),
        open_url("https://example.com/a")
    );
    assert_eq!(
        tap("http://example.com/a"),
        open_url("http://example.com/a")
    );
    assert_eq!(
        tap("mailto:ann@example.com"),
        open_url("mailto:ann@example.com")
    );
    for refused in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "fake://channel",
        "not a url",
    ] {
        assert_eq!(tap(refused), TapAction::None, "{refused}");
    }
}

#[test]
fn a_permalink_of_an_open_workspace_opens_in_the_app() {
    let u = start(1);
    assert_eq!(
        u.ws.tap(
            "fake/acme".into(),
            link("https://chat.example.test/p?team=acme&c=C1&ts=0000000001.000000")
        ),
        TapAction::OpenConversation {
            workspace: "fake/acme".into(),
            conversation: "C1".into(),
            message: Some("0000000001.000000".into()),
        }
    );
    assert_eq!(
        u.ws.open_link("https://chat.example.test/p?team=acme&c=C3".into()),
        TapAction::OpenConversation {
            workspace: "fake/acme".into(),
            conversation: "C3".into(),
            message: None,
        }
    );
}

#[test]
fn a_thread_permalink_opens_the_thread() {
    let u = start(1);
    assert_eq!(
        u.ws.open_link(
            "https://chat.example.test/p?team=acme&c=C1&ts=0000000002.000000&thread=0000000001.000000"
                .into()
        ),
        TapAction::OpenThread {
            workspace: "fake/acme".into(),
            conversation: "C1".into(),
            root: "0000000001.000000".into(),
            reply: Some("0000000002.000000".into()),
        }
    );
}

#[test]
fn a_permalink_of_another_workspace_is_a_web_link() {
    let u = start(1);
    let url = "https://chat.example.test/p?team=other&c=C1";
    assert_eq!(u.ws.open_link(url.into()), open_url(url));
}

#[test]
fn an_incoming_parla_link_opens_its_workspace_or_nothing() {
    let u = start(1);
    assert_eq!(
        u.ws.open_link("parla://fake/acme/conversation/C1?ts=0000000001.000000".into()),
        TapAction::OpenConversation {
            workspace: "fake/acme".into(),
            conversation: "C1".into(),
            message: Some("0000000001.000000".into()),
        }
    );
    assert_eq!(
        u.ws.open_link("parla://fake/nope/conversation/C1".into()),
        TapAction::None
    );
    assert_eq!(
        u.ws.open_link("parla://open?url=https%3A%2F%2Fexample.com%2Fa".into()),
        open_url("https://example.com/a")
    );
    assert_eq!(
        u.ws.open_link("javascript:alert(1)".into()),
        TapAction::None
    );
}

#[test]
fn people_conversations_and_broadcasts() {
    let u = start(1);
    let tap = |t: RunTarget| u.ws.tap("fake/acme".into(), t);
    assert_eq!(
        tap(RunTarget::User {
            id: "U2".into(),
            me: false
        }),
        TapAction::ShowPerson {
            workspace: "fake/acme".into(),
            user: "U2".into()
        }
    );
    assert_eq!(tap(RunTarget::Broadcast), TapAction::None);
    assert_eq!(
        tap(RunTarget::Group {
            id: "S1".into(),
            me: false
        }),
        TapAction::None
    );
    assert_eq!(
        tap(RunTarget::Conversation { id: "C3".into() }),
        TapAction::OpenConversation {
            workspace: "fake/acme".into(),
            conversation: "C3".into(),
            message: None
        }
    );
}

fn first_runs(v: &TimelineView) -> Vec<parla_ffi::TextRun> {
    for i in &v.items {
        if let TimelineItemKind::Message { row } = &i.kind
            && let RunBlockKind::Text { runs } = &row.blocks[0].kind
        {
            return runs.clone();
        }
    }
    panic!("a text row");
}

#[test]
fn runs_with_a_tap_carry_a_localized_action_label() {
    let u = start(1);
    u.s.open("C1".into());
    u.rec.wait("history", |_, n| n >= 2);
    let runs = first_runs(&u.s.timeline(req()));
    let label = |text: &str| -> Option<String> {
        runs.iter()
            .find(|r| r.text.contains(text))
            .unwrap_or_else(|| panic!("a run with {text}"))
            .action_label
            .clone()
    };
    let user = label("Bo").expect("a person label");
    assert!(user.contains("Show") && user.contains("Bo"), "{user}");
    let conversation = label("quiet").expect("a conversation label");
    assert!(
        conversation.contains("Open") && conversation.contains("quiet"),
        "{conversation}"
    );
    let web = label("example.com/page").expect("a link label");
    assert!(
        web.contains("Open link") && web.contains("example.com"),
        "{web}"
    );
    assert!(label("ann@example.com").is_some());
    // `@here` has no tap, so no action; plain text has none either.
    assert_eq!(label("here"), None);
    // A scheme the core refuses has no action either.
    assert_eq!(label("javascript"), None);
    for r in &runs {
        assert_eq!(
            r.target.is_some() && r.action_label.is_none(),
            r.text.contains("here") || r.text.contains("javascript")
        );
    }
}

#[test]
fn focus_message_scrolls_to_the_row_and_each_jump_counts() {
    let u = start(3);
    u.s.open("C1".into());
    u.rec.wait("history", |_, n| n >= 2);
    assert_eq!(u.s.timeline(req()).scroll_to, None);

    let seen = *u.rec.timelines.lock().unwrap();
    u.s.focus_message("C1".into(), "0000000002.000000".into());
    u.rec.wait("the jump", |_, n| n > seen);
    assert_eq!(
        u.s.timeline(req()).scroll_to,
        Some(ScrollTo {
            key: "m/0000000002.000000".into(),
            seq: 1
        })
    );

    let seen = *u.rec.timelines.lock().unwrap();
    u.s.focus_message("C1".into(), "0000000002.000000".into());
    u.rec.wait("the second jump", |_, n| n > seen);
    assert_eq!(u.s.timeline(req()).scroll_to.map(|s| s.seq), Some(2));

    // Another conversation's timeline has no jump.
    let other = TimelineRequest {
        conversation: "C3".into(),
        ..req()
    };
    assert_eq!(u.s.timeline(other).scroll_to, None);
}

#[test]
fn focusing_the_same_conversation_keeps_the_jump_and_another_ends_it() {
    let u = start(3);
    u.s.open("C1".into());
    u.rec.wait("history", |_, n| n >= 2);
    let seen = *u.rec.timelines.lock().unwrap();
    u.s.focus_message("C1".into(), "0000000002.000000".into());
    u.rec.wait("the jump", |_, n| n > seen);
    // The screen's own focus, again at another scroll position.
    u.s.focus("C1".into(), false);
    u.s.focus("C1".into(), true);
    u.s.open("C1".into());
    assert_eq!(u.s.timeline(req()).scroll_to.map(|s| s.seq), Some(1));
    u.s.focus("C3".into(), true);
    assert_eq!(u.s.timeline(req()).scroll_to, None);
}

fn wait_scroll(s: &Session) -> ScrollTo {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(t) = s.timeline(req()).scroll_to {
            return t;
        }
        assert!(Instant::now() < deadline, "timed out waiting for scroll_to");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_jump_outside_the_loaded_window_scrolls_once_the_row_arrives() {
    // More than one history page: the oldest message is not loaded.
    let u = start(120);
    u.s.open("C1".into());
    u.rec.wait("history", |_, n| n >= 2);
    assert!(
        !u.s.timeline(req())
            .items
            .iter()
            .any(|i| i.key == "m/0000000001.000000"),
        "the oldest row is outside the window"
    );
    u.p.hold(Op::History);
    u.s.focus_message("C1".into(), "0000000001.000000".into());
    // The around-fetch is waiting: no row, so no scroll.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(u.s.timeline(req()).scroll_to, None);
    let seen = *u.rec.timelines.lock().unwrap();
    u.p.release();
    u.rec.wait("the row arriving", |_, n| n > seen);
    let t = wait_scroll(&u.s);
    assert_eq!(t.key, "m/0000000001.000000");
    assert_eq!(t.seq, 1);
}

#[test]
fn a_permalink_resolves_by_the_web_origin_and_not_after_the_session_ends() {
    let (ws, _p) = build(1, Some("https://chat.example.test"));
    let (s, rec) = open(&ws);
    rec.wait("ready", |ready, _| ready);
    let url = "https://chat.example.test/p?team=chat.example.test&c=C3";
    assert_eq!(
        ws.open_link(url.into()),
        TapAction::OpenConversation {
            workspace: "fake/acme".into(),
            conversation: "C3".into(),
            message: None,
        }
    );
    // A tap names the workspace in the stored form.
    assert_eq!(
        ws.tap(
            "fake/acme".into(),
            RunTarget::Conversation { id: "C3".into() }
        ),
        TapAction::OpenConversation {
            workspace: "fake/acme".into(),
            conversation: "C3".into(),
            message: None,
        }
    );
    s.end();
    assert_eq!(ws.open_link(url.into()), open_url(url));
    assert_eq!(ws.tap("fake/acme".into(), link(url)), open_url(url));
}

#[test]
fn a_session_that_ended_resolves_no_workspace() {
    let u = start(1);
    let url = "https://chat.example.test/p?team=acme&c=C1";
    assert!(matches!(
        u.ws.open_link(url.into()),
        TapAction::OpenConversation { .. }
    ));
    u.s.end();
    assert_eq!(u.ws.open_link(url.into()), open_url(url));
    assert_eq!(
        u.ws.open_link("parla://fake/acme/conversation/C1".into()),
        TapAction::None
    );
}

#[test]
fn focus_message_before_ready_is_ignored_and_seq_never_repeats() {
    let (ws, p) = build(2, None);
    p.hang_bootstrap();
    let (a, _rec) = open(&ws);
    a.focus_message("C1".into(), "0000000001.000000".into());
    assert_eq!(a.timeline(req()).scroll_to, None);
    // A reopened session starts where the counter is: the ignored call took
    // no number.
    p.release_bootstrap();
    let (b, rec) = open(&ws);
    rec.wait("ready", |ready, _| ready);
    b.open("C1".into());
    rec.wait("history", |_, n| n >= 2);
    b.focus_message("C1".into(), "0000000001.000000".into());
    assert_eq!(wait_scroll(&b).seq, 1);
    // Another session of the same workspace continues the count.
    let (c, rec) = open(&ws);
    rec.wait("ready", |ready, _| ready);
    c.open("C1".into());
    rec.wait("history", |_, n| n >= 2);
    c.focus_message("C1".into(), "0000000002.000000".into());
    assert_eq!(wait_scroll(&c).seq, 2);
}

#[test]
fn blur_ends_a_jump() {
    let u = start(2);
    u.s.open("C1".into());
    u.rec.wait("history", |_, n| n >= 2);
    u.s.focus_message("C1".into(), "0000000001.000000".into());
    u.s.blur();
    assert_eq!(u.s.timeline(req()).scroll_to, None);
}
