//! The demo page: the invented workspace with no server and no sign-in.

use std::sync::Arc;
use std::time::Duration;

use components::{SearchPanel, TimelineSource as _};
use domain::test_support::cid;
use domain::test_support::demo::{CONVERSATION, SEARCH, thread_root};
use domain::{Block, Inline, Message, RichText};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use native_web::MemoryKeyValue;
use parla_web::{BootConfig, Mode, Resume, Shell, WebRoot, WebSession, demo};

use crate::support::{flow, no_eraser};

/// When most tests open the demo (seconds).
const NOW: u64 = 1_750_000_000;
/// The clock the fake provider's own timestamps start at: a test of how a sent
/// message looks does not depend on how fast one is stamped (the tests of
/// `demo_workspace` in `domain` cover that).
const EARLY: u64 = 1_000_000_000;

fn root(cx: &mut TestAppContext) -> (Entity<WebRoot>, &mut VisualTestContext) {
    root_at(NOW, cx)
}

fn root_at(now: u64, cx: &mut TestAppContext) -> (Entity<WebRoot>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        i18n::gpui::add_catalog(cx, native::catalog());
    });
    let config = BootConfig::from_page(
        Some("demo"),
        "https://justparla.com/demo/",
        "https://justparla.com",
    )
    .unwrap();
    let flow = flow(Arc::new(MemoryKeyValue::default()));
    let (root, cx) = cx.add_window_view(|window, cx| {
        WebRoot::new(config, flow, demo::starter(now), no_eraser(), window, cx)
    });
    root.update(cx, |r, cx| r.resume(Resume::Demo, cx));
    cx.run_until_parked();
    (root, cx)
}

fn shell(root: &Entity<WebRoot>, cx: &mut VisualTestContext) -> Entity<Shell> {
    root.read_with(cx, |r, _| r.shell().cloned().expect("the shell"))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
}

fn open_thread(now: u64, cx: &mut VisualTestContext) {
    click(cx, format!("thread-open-{}", thread_root(now).ts.0).leak());
}

fn open_search(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
) -> Entity<SearchPanel<WebSession>> {
    click(cx, "open-search");
    shell.read_with(cx, |s, _| s.search_panel().cloned().expect("search"))
}

/// The snippets `query` finds.
fn hits(
    panel: &Entity<SearchPanel<WebSession>>,
    query: &str,
    cx: &mut VisualTestContext,
) -> Vec<String> {
    panel.update(cx, |p, cx| p.set_query(query, cx));
    // The query waits out the search debounce.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    panel.read_with(cx, |p, cx| {
        p.hits(cx).iter().map(|h| h.snippet.to_string()).collect()
    })
}

/// The messages of `conversation`, each with the text the timeline draws.
fn drawn(
    shell: &Entity<Shell>,
    conversation: &str,
    cx: &mut VisualTestContext,
) -> Vec<(Message, RichText)> {
    let session = shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |s, cx| s.open(cid(conversation), cx));
    cx.run_until_parked();
    session.read_with(cx, |s, _| {
        s.state().windows[&cid(conversation)]
            .messages()
            .iter()
            .map(|m| (m.clone(), s.content().parse(m)))
            .collect()
    })
}

fn inlines(rich: &RichText) -> Vec<Inline> {
    rich.blocks
        .iter()
        .flat_map(|b| match b {
            Block::Paragraph(p) => p.clone(),
            _ => Vec::new(),
        })
        .collect()
}

fn is_bold(i: &Inline, words: &str) -> bool {
    matches!(i, Inline::Text { text, style } if style.bold && &**text == words)
}

#[test]
fn the_demo_mode_is_named() {
    assert_eq!(Mode::parse("demo"), Some(Mode::Demo));
}

#[gpui::test]
fn it_opens_the_demo_conversation_without_signing_in(cx: &mut TestAppContext) {
    let (root, cx) = root(cx);
    let shell = shell(&root, cx);
    shell.read_with(cx, |s, _| {
        assert_eq!(s.conversation(), Some(&cid(CONVERSATION)))
    });
    assert!(cx.debug_bounds("open-search").is_some());
    assert!(
        cx.debug_bounds("sign-out").is_none(),
        "nothing to sign out of"
    );
}

#[gpui::test]
fn a_note_says_it_is_a_demo_and_links_to_download(cx: &mut TestAppContext) {
    let (_, cx) = root(cx);
    assert!(cx.debug_bounds("demo-note").is_some());
    click(cx, "demo-download");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://justparla.com/downloads/")
    );
}

#[gpui::test]
fn the_thread_search_and_switcher_work(cx: &mut TestAppContext) {
    let (root, cx) = root(cx);
    let shell = shell(&root, cx);
    open_thread(NOW, cx);
    assert!(shell.read_with(cx, |s, _| s.thread_panel().is_some()));
    let panel = open_search(&shell, cx);
    assert!(!hits(&panel, SEARCH, cx).is_empty());
    cx.simulate_keystrokes("escape secondary-k");
    cx.run_until_parked();
    assert!(shell.read_with(cx, |s, _| s.switcher().is_some()));
}

#[gpui::test]
fn the_messages_of_the_demo_are_drawn_formatted(cx: &mut TestAppContext) {
    let (root, cx) = root(cx);
    let shell = shell(&root, cx);
    let open = drawn(&shell, CONVERSATION, cx);
    let code = open
        .iter()
        .flat_map(|(_, r)| r.blocks.iter())
        .find_map(|b| match b {
            Block::Code { text, .. } => Some(text.clone()),
            _ => None,
        })
        .expect("a code block");
    assert!(code.starts_with("fn can_download("), "{code}");
    assert!(!code.contains("```"), "{code}");
    let parts: Vec<Inline> = open.iter().flat_map(|(_, r)| inlines(r)).collect();
    assert!(
        parts
            .iter()
            .any(|i| matches!(i, Inline::Code(c) if &**c == "RESERVE")),
        "{parts:?}"
    );
    assert!(
        parts.iter().any(|i| is_bold(i, "stop the download early")),
        "{parts:?}"
    );
    assert!(
        parts
            .iter()
            .any(|i| matches!(i, Inline::Emoji(e) if e.unicode.as_deref() == Some("\u{1F30A}"))),
        "{parts:?}"
    );
    let releases: Vec<Inline> = drawn(&shell, "C-releases", cx)
        .iter()
        .flat_map(|(_, r)| inlines(r))
        .collect();
    assert!(
        releases
            .iter()
            .any(|i| matches!(i, Inline::User { id, .. } if &*id.0 == "robin")),
        "{releases:?}"
    );
}

#[gpui::test]
fn a_message_the_visitor_sends_is_drawn_formatted(cx: &mut TestAppContext) {
    let (root, cx) = root_at(EARLY, cx);
    let shell = shell(&root, cx);
    click(cx, "main-composer");
    cx.simulate_input("The *harbour* list & `RESERVE` are done");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let (sent, rich) = drawn(&shell, CONVERSATION, cx).pop().unwrap();
    assert_eq!(sent.state, domain::DeliveryState::Delivered);
    let parts = inlines(&rich);
    assert!(parts.iter().any(|i| is_bold(i, "harbour")), "{parts:?}");
    assert!(
        parts
            .iter()
            .any(|i| matches!(i, Inline::Code(c) if &**c == "RESERVE")),
        "{parts:?}"
    );
    assert_eq!(rich.plain_text(), "The harbour list & RESERVE are done");
}

#[gpui::test]
fn a_reply_the_visitor_sends_joins_the_thread(cx: &mut TestAppContext) {
    let (root, cx) = root_at(EARLY, cx);
    let shell = shell(&root, cx);
    open_thread(EARLY, cx);
    cx.simulate_input("Count *me* in");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let session = shell.read_with(cx, |s, _| s.session().clone());
    let (reply, rich) = session.read_with(cx, |s, _| {
        let root = thread_root(EARLY);
        let m = s.state().threads[&root]
            .replies
            .messages()
            .last()
            .cloned()
            .expect("a reply");
        let rich = s.content().parse(&m);
        (m, rich)
    });
    assert_eq!(reply.thread_root, Some(thread_root(EARLY).ts));
    assert_eq!(rich.plain_text(), "Count me in");
}

#[gpui::test]
fn the_search_reads_the_messages_of_the_demo(cx: &mut TestAppContext) {
    let (root, cx) = root(cx);
    let shell = shell(&root, cx);
    let panel = open_search(&shell, cx);
    assert_eq!(
        hits(&panel, "Fish chips", cx),
        ["Best harbour for fish and chips?"]
    );
    assert_eq!(hits(&panel, "zebra", cx), Vec::<String>::new());
    // The snippet reads as the message does: names, no markup.
    assert_eq!(
        hits(&panel, "release notes", cx),
        ["@Robin Ellery can you write the release notes for 4.2?"]
    );
}

#[gpui::test]
fn the_search_finds_what_the_visitor_sent(cx: &mut TestAppContext) {
    let (root, cx) = root_at(EARLY, cx);
    let shell = shell(&root, cx);
    click(cx, "main-composer");
    cx.simulate_input("The *lighthouse* is on");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let panel = open_search(&shell, cx);
    assert_eq!(hits(&panel, "lighthouse", cx), ["The lighthouse is on"]);
}
