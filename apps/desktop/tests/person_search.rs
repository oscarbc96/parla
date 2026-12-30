//! A person is found by every name they have, in ⌘K and in Search's People
//! tab, whether or not the workspace directory is loaded on this device.

use std::sync::Arc;

use components::{
    PickerDelegate as _, SearchResults, SearchScope, SearchSource as _, SearchTarget, SwitchItem,
    SwitchTarget,
};
use domain::test_support::{FakeFactory, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{Capabilities, Conversation, ConversationKind, Member, ProviderError};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use parla::session::WorkspaceSession;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn person(id: &str, display: &str, full: &str, handle: &str) -> Member {
    Member {
        real_name: full.into(),
        handle: handle.into(),
        ..member(id, display)
    }
}

/// `u2` shows as "ana"; `u3` comes first by name and also contains "ana".
fn provider(search: bool) -> Arc<FakeProvider> {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            search,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_message(msg("C1", "1700000100.000000", "hello"));
    p.add_member(member("u1", "Me"));
    p.add_member(person("u2", "ana", "Ana Example", "aexample7"));
    p.add_member(person("u3", "Adriana", "Adriana Sample", "adri"));
    p.add_member(person("u4", "Zoë Núñez", "Zoë Núñez", "zoe"));
    p
}

fn direct(id: &str, peer: &str) -> Conversation {
    Conversation {
        kind: ConversationKind::Direct,
        peer: Some(uid(peer)),
        ..conv(id, "")
    }
}

fn window(
    cx: &mut TestAppContext,
    p: Arc<FakeProvider>,
) -> (Entity<RootView>, &mut VisualTestContext) {
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    cx.run_until_parked();
    (view, cx)
}

fn open(view: &Entity<RootView>, cx: &mut VisualTestContext) {
    view.update_in(cx, |v, w, cx| v.open_quick_switcher(w, cx));
    cx.run_until_parked();
}

/// What ⌘K lists for `query` once typing has settled.
fn switch(view: &Entity<RootView>, cx: &mut VisualTestContext, query: &str) -> Vec<SwitchItem> {
    open(view, cx);
    cx.simulate_input(query);
    cx.executor().advance_clock(components::BROWSE_DEBOUNCE);
    cx.run_until_parked();
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    picker.read_with(cx, |p, _| p.delegate().matches().to_vec())
}

fn first(items: &[SwitchItem]) -> Option<SwitchTarget> {
    items.first().map(|i| i.target.clone())
}

fn session(cx: &mut TestAppContext, p: &Arc<FakeProvider>) -> Entity<WorkspaceSession> {
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let s = cx.new(|cx| WorkspaceSession::new(p.clone(), st, cx));
    cx.run_until_parked();
    s
}

/// The People tab's answer for `query`.
fn people(cx: &mut TestAppContext, s: &Entity<WorkspaceSession>, query: &str) -> SearchResults {
    s.update(cx, |s, cx| s.search(SearchScope::People, query.into(), cx));
    cx.run_until_parked();
    s.read_with(cx, |s, _| s.search_results().clone())
}

fn first_person(r: &SearchResults) -> Option<SearchTarget> {
    r.rows
        .iter()
        .chain(&r.remote)
        .next()
        .map(|x| x.target.clone())
}

#[gpui::test]
async fn the_switcher_finds_a_person_by_display_name(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider(false));
    let found = switch(&view, cx, "ana");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u2"))));
}

#[gpui::test]
async fn the_switcher_finds_a_person_by_full_name(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider(false));
    let found = switch(&view, cx, "Ana Example");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u2"))));
}

#[gpui::test]
async fn the_switcher_finds_a_person_by_username(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider(false));
    let found = switch(&view, cx, "aexample7");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u2"))));
}

#[gpui::test]
async fn the_switcher_finds_a_direct_message_by_full_name(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(false);
    p.add_conversation(direct("D1", "u2"));
    let (view, cx) = window(cx, p);
    let found = switch(&view, cx, "Ana Example");
    assert_eq!(first(&found), Some(SwitchTarget::Conversation(cid("D1"))));
}

#[gpui::test]
async fn the_switcher_ignores_accents(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider(false));
    let found = switch(&view, cx, "zoe nunez");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u4"))));
}

#[gpui::test]
async fn the_switcher_asks_the_service_for_a_person_not_loaded(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(true);
    let (view, cx) = window(cx, p.clone());
    // Joined the directory after it was read: only the service knows them.
    p.add_member(person("u9", "Quokka Far", "Quokka Far", "qfar"));
    let found = switch(&view, cx, "quokka");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u9"))));
}

#[gpui::test]
async fn the_people_tab_puts_the_exact_name_first(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let s = session(cx, &provider(false));
    let r = people(cx, &s, "ana");
    assert_eq!(first_person(&r), Some(SearchTarget::Person(uid("u2"))));
    let r = people(cx, &s, "Ana Example");
    assert_eq!(first_person(&r), Some(SearchTarget::Person(uid("u2"))));
}

#[gpui::test]
async fn the_people_tab_finds_a_username(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let s = session(cx, &provider(false));
    let r = people(cx, &s, "aexample7");
    assert_eq!(first_person(&r), Some(SearchTarget::Person(uid("u2"))));
}

#[gpui::test]
async fn the_people_tab_ignores_accents(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let s = session(cx, &provider(false));
    let r = people(cx, &s, "zoe nunez");
    assert_eq!(first_person(&r), Some(SearchTarget::Person(uid("u4"))));
    // And the other way round: a typed accent finds the plain name.
    let r = people(cx, &s, "áná");
    assert_eq!(first_person(&r), Some(SearchTarget::Person(uid("u2"))));
}

fn status(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<String> {
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    picker.read_with(cx, |p, cx| p.delegate().status(cx).map(|s| s.to_string()))
}

/// Types `query` over what the open switcher holds and lets it settle.
fn retype(view: &Entity<RootView>, cx: &mut VisualTestContext, query: &str) -> Vec<SwitchItem> {
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    picker.update(cx, |p, cx| p.set_query(query, cx));
    cx.executor().advance_clock(components::BROWSE_DEBOUNCE);
    cx.run_until_parked();
    picker.read_with(cx, |p, _| p.delegate().matches().to_vec())
}

#[gpui::test]
async fn the_switcher_says_which_field_matched(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(false);
    p.add_member(Member {
        title: Some("Lighthouse design".into()),
        details: Some("someone@example.com".into()),
        ..person("u5", "Ana B", "Ana B", "anab")
    });
    let (view, cx) = window(cx, p);
    let found = switch(&view, cx, "lighthouse ana");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u5"))));
    assert_eq!(found[0].meta.as_ref(), "Lighthouse design");
    let found = retype(&view, cx, "someone@example.com");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u5"))));
    assert_eq!(found[0].meta.as_ref(), "someone@example.com");
}

#[gpui::test]
async fn the_switcher_asks_the_service_once_per_settled_query(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(true);
    let (view, cx) = window(cx, p.clone());
    open(&view, cx);
    let before = p.request_count();
    cx.simulate_input("quokka");
    cx.run_until_parked();
    assert_eq!(p.request_count(), before, "asked before typing settled");
    cx.executor().advance_clock(components::BROWSE_DEBOUNCE);
    cx.run_until_parked();
    assert_eq!(p.request_count(), before + 1);
}

#[gpui::test]
async fn the_switcher_drops_a_late_answer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(true);
    let (view, cx) = window(cx, p.clone());
    p.add_member(person("u9", "Quokka Far", "Quokka Far", "qfar"));
    p.hold(Op::SearchPeople);
    let far = Some(SwitchTarget::Person(uid("u9")));
    assert_ne!(first(&switch(&view, cx, "quokka")), far);
    // The local answer does not wait for the service.
    let found = retype(&view, cx, "ana");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u2"))));
    p.release();
    cx.run_until_parked();
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    let found = picker.read_with(cx, |p, _| p.delegate().matches().to_vec());
    assert!(found.iter().all(|i| Some(&i.target) != far.as_ref()));
}

#[gpui::test]
async fn the_switcher_says_when_the_people_search_failed(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(true);
    let (view, cx) = window(cx, p.clone());
    p.fail_next(Op::SearchPeople, ProviderError::Network("down".into()));
    let found = switch(&view, cx, "ana");
    assert_eq!(first(&found), Some(SwitchTarget::Person(uid("u2"))));
    let said = status(&view, cx);
    assert_eq!(said.as_deref(), Some("The server search failed."));
    // The next query starts clean.
    retype(&view, cx, "zoe");
    assert_eq!(status(&view, cx), None);
}

#[gpui::test]
async fn the_people_tab_says_which_field_matched(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let s = session(cx, &provider(false));
    let r = people(cx, &s, "aexample7");
    assert_eq!(r.rows[0].author.as_ref(), "ana");
    assert_eq!(r.rows[0].snippet.as_ref(), "aexample7");
    // The name alone explains itself.
    let r = people(cx, &s, "ana");
    assert_eq!(r.rows[0].author.as_ref(), "");
    assert_eq!(r.rows[0].snippet.as_ref(), "ana");
}

/// What the service finds says less than the directory: it does not know who
/// was deactivated, for one.
#[gpui::test]
async fn a_found_person_does_not_replace_what_is_known_of_them(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(true);
    p.add_member(Member {
        deleted: true,
        ..person("u8", "Quokka Gone", "Quokka Gone", "qgone")
    });
    p.add_member(Member {
        is_bot: true,
        title: Some("Lighthouse design".into()),
        ..person("u9", "Quokka Far", "Quokka Far", "qfar")
    });
    let s = session(cx, &p);
    let (view, cx) = window(cx, p.clone());
    p.add_member(person("u8", "Quokka Gone", "Quokka Gone", ""));
    p.add_member(person("u9", "Quokka Far", "Quokka Far", ""));

    let found: Vec<_> = switch(&view, cx, "quokka")
        .into_iter()
        .filter(|i| matches!(i.target, SwitchTarget::Person(_)))
        .map(|i| i.target)
        .collect();
    assert_eq!(found, [SwitchTarget::Person(uid("u9"))]);

    let r = people(cx, &s, "quokka");
    let listed: Vec<_> = r.rows.iter().chain(&r.remote).map(|x| &x.target).collect();
    assert_eq!(listed, [&SearchTarget::Person(uid("u9"))]);
    s.read_with(cx, |s, _| {
        let known = &s.state().members[&uid("u9")];
        assert!(known.is_bot);
        assert_eq!(known.handle.as_ref(), "qfar");
        assert_eq!(known.title.as_deref(), Some("Lighthouse design"));
        assert!(s.state().members[&uid("u8")].deleted);
    });
}

/// What the service finds is ranked with what this device knows, not after it.
#[gpui::test]
async fn the_people_tab_lists_a_stronger_found_match_first(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider(true);
    p.add_member(person("u8", "Big Quokka", "Big Quokka", "big"));
    let s = session(cx, &p);
    // Joined the directory after it was read: only the service knows them.
    p.add_member(person("u9", "Quokka", "Quokka", "quokka"));
    let r = people(cx, &s, "quokka");
    let listed: Vec<_> = r.rows.iter().chain(&r.remote).map(|x| &x.target).collect();
    assert_eq!(
        listed,
        [
            &SearchTarget::Person(uid("u9")),
            &SearchTarget::Person(uid("u8"))
        ]
    );
}
