//! The workspace Files page: the list in the workspace scope and its type and
//! person filters (menus, search, keyboard).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::media_viewer::Gallery;
use components::{FilesDone, FilesPage, FilesPageEvent, FilesScope, FilesSource};
use domain::test_support::{member, uid};
use domain::{
    FileHit, FileId, FileKind, FileListQuery, FileRef, Page, ProviderExt, WorkspaceState,
};
use gpui::{App, AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use settings::WorkspaceKey;

struct Src {
    state: WorkspaceState,
    scopes: Vec<FilesScope>,
    answer: Vec<FileHit>,
}

impl FilesSource for Src {
    fn files_state(&self) -> &WorkspaceState {
        &self.state
    }
    fn load_files(
        &mut self,
        scope: FilesScope,
        _cursor: Option<Arc<str>>,
        _limit: usize,
        done: FilesDone,
        cx: &mut App,
    ) {
        self.scopes.push(scope);
        let items = self.answer.clone();
        cx.defer(move |cx| done(Ok(Page { items, next: None }), cx));
    }
    fn view_file(&mut self, _g: Gallery, _cx: &mut App) {}
    fn download_file(&mut self, _f: &FileRef, _cx: &mut App) {}
}

fn hit(id: &str) -> FileHit {
    FileHit {
        file: FileRef {
            id: FileId(Arc::from(id)),
            name: Arc::from(format!("{id}.bin")),
            title: None,
            mime: Arc::from("application/octet-stream"),
            size: 10,
            kind: FileKind::Other,
            thumbs: Arc::from([]),
            animated: [].into(),
            download: None,
            preview: None,
            video: None,
            tombstone: false,
            lines: None,
            ext: ProviderExt::none(),
        },
        conversation: None,
        author: Some(uid("u2")),
        ts: None,
        created: Some(jiff::Timestamp::from_second(1_794_650_400).unwrap()),
    }
}

type Events = Rc<RefCell<Vec<FilesPageEvent>>>;
type Setup<'a> = (
    Entity<Src>,
    Entity<FilesPage<Src>>,
    Events,
    &'a mut VisualTestContext,
);

fn setup(cx: &mut TestAppContext, extra_members: usize, answer: Vec<FileHit>) -> Setup<'_> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(cx, &[components::catalog()], i18n::LocalePref::System);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        components::set_time_zone(cx, jiff::tz::TimeZone::UTC);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    state.self_user = Some(uid("u1"));
    let mut people = vec![
        member("u1", "Me Myself"),
        member("u2", "Aiko Tanaka"),
        member("u3", "Jonas Weber"),
        member("u4", "Jon\u{e0}s Pau"),
    ];
    let mut bot = member("b1", "Jonbot");
    bot.is_bot = true;
    people.push(bot);
    for n in 0..extra_members {
        people.push(member(&format!("x{n}"), &format!("Zed Person {n:02}")));
    }
    for m in people {
        state.members.insert(m.id.clone(), m);
    }
    let src = cx.new(|_| Src {
        state,
        scopes: Vec::new(),
        answer,
    });
    let s = src.clone();
    let (page, vcx) = cx.add_window_view(move |_w, cx| FilesPage::new(s, cx));
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&page, move |_, ev: &FilesPageEvent, _| {
            sink.borrow_mut().push(ev.clone())
        })
        .detach();
    });
    draw(vcx);
    (src, page, events, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    draw(vcx);
}

fn scopes(src: &Entity<Src>, vcx: &mut VisualTestContext) -> Vec<FilesScope> {
    src.read_with(vcx, |s, _| s.scopes.clone())
}

#[gpui::test]
fn it_lists_the_whole_workspace_at_first(cx: &mut TestAppContext) {
    let (src, _page, _ev, vcx) = setup(cx, 0, vec![hit("F1")]);
    assert_eq!(
        scopes(&src, vcx),
        [FilesScope::Workspace(FileListQuery::default())]
    );
    assert!(vcx.debug_bounds("files-row-0").is_some());
    assert!(vcx.debug_bounds("files-filter-type").is_some());
    assert!(vcx.debug_bounds("files-filter-person").is_some());
}

#[gpui::test]
fn the_type_menu_reloads_the_list_for_that_type(cx: &mut TestAppContext) {
    let (src, page, _ev, vcx) = setup(cx, 0, vec![hit("F1")]);
    click(vcx, "files-filter-type");
    assert!(page.read_with(vcx, |p, _| p.type_menu_open()));
    click(vcx, "files-type-image");
    let want = FileListQuery {
        kind: Some(FileKind::Image),
        author: None,
    };
    assert_eq!(
        scopes(&src, vcx).last(),
        Some(&FilesScope::Workspace(want.clone()))
    );
    assert_eq!(scopes(&src, vcx).len(), 2);
    page.read_with(vcx, |p, _| {
        assert_eq!(p.query(), &want);
        assert!(!p.type_menu_open());
    });
}

#[gpui::test]
fn the_person_menu_searches_members_and_sets_the_author(cx: &mut TestAppContext) {
    let (src, page, _ev, vcx) = setup(cx, 0, vec![hit("F1")]);
    click(vcx, "files-filter-person");
    assert!(page.read_with(vcx, |p, _| p.person_menu_open()));
    // Everyone but me, bots and deleted people, by name.
    assert_eq!(
        page.read_with(vcx, |p, _| p.person_matches()),
        ["Aiko Tanaka", "Jon\u{e0}s Pau", "Jonas Weber"]
    );
    // Case and accents do not matter.
    let input = page.read_with(vcx, |p, _| p.person_input().clone());
    input.update(vcx, |i, cx| i.set_text("JONA", cx));
    draw(vcx);
    assert_eq!(
        page.read_with(vcx, |p, _| p.person_matches()),
        ["Jon\u{e0}s Pau", "Jonas Weber"]
    );
    click(vcx, "files-person-0");
    let want = FileListQuery {
        kind: None,
        author: Some(uid("u4")),
    };
    assert_eq!(scopes(&src, vcx).last(), Some(&FilesScope::Workspace(want)));
    assert!(!page.read_with(vcx, |p, _| p.person_menu_open()));
    // Closing drops the index and the typed text.
    assert!(page.read_with(vcx, |p, _| p.person_matches().is_empty()));
    assert_eq!(input.read_with(vcx, |i, _| i.text().to_string()), "");
}

#[gpui::test]
fn you_and_anyone_are_fixed_rows(cx: &mut TestAppContext) {
    let (src, page, _ev, vcx) = setup(cx, 0, vec![hit("F1")]);
    click(vcx, "files-filter-person");
    click(vcx, "files-person-me");
    assert_eq!(
        page.read_with(vcx, |p, _| p.query().author.clone()),
        Some(uid("u1"))
    );
    click(vcx, "files-filter-person");
    click(vcx, "files-person-anyone");
    assert_eq!(page.read_with(vcx, |p, _| p.query().author.clone()), None);
    assert_eq!(scopes(&src, vcx).len(), 3);
}

#[gpui::test]
fn the_person_menu_lists_a_bounded_number_of_people(cx: &mut TestAppContext) {
    let (_src, page, _ev, vcx) = setup(cx, 40, vec![hit("F1")]);
    click(vcx, "files-filter-person");
    assert_eq!(
        page.read_with(vcx, |p, _| p.person_matches().len()),
        components::files_page::MAX_PERSON_ROWS
    );
}

#[gpui::test]
fn escape_closes_a_menu_first_then_the_page(cx: &mut TestAppContext) {
    let (_src, page, events, vcx) = setup(cx, 0, vec![hit("F1")]);
    click(vcx, "files-filter-type");
    assert!(page.read_with(vcx, |p, _| p.type_menu_open()));
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert!(!page.read_with(vcx, |p, _| p.type_menu_open()));
    assert!(events.borrow().is_empty(), "the page stays open");
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert_eq!(*events.borrow(), [FilesPageEvent::Close]);
}

#[gpui::test]
fn the_button_of_an_open_menu_closes_it(cx: &mut TestAppContext) {
    let (_src, page, _ev, vcx) = setup(cx, 0, vec![hit("F1")]);
    click(vcx, "files-filter-type");
    click(vcx, "files-filter-type");
    assert!(!page.read_with(vcx, |p, _| p.type_menu_open()));
}

#[gpui::test]
fn no_matching_files_shows_the_empty_state(cx: &mut TestAppContext) {
    let (_src, _page, _ev, vcx) = setup(cx, 0, Vec::new());
    assert!(vcx.debug_bounds("files-empty").is_some());
}

#[gpui::test]
fn the_empty_text_names_the_filter_only_when_one_is_set(cx: &mut TestAppContext) {
    let (_src, page, _ev, vcx) = setup(cx, 0, Vec::new());
    let tab = page.read_with(vcx, |p, _| p.tab().clone());
    let title = |vcx: &mut VisualTestContext| tab.read_with(vcx, |t, cx| t.empty_copy(cx).0);
    assert_eq!(title(vcx), "No files yet");
    page.update(vcx, |p, cx| p.set_kind(Some(FileKind::Image), cx));
    draw(vcx);
    assert_eq!(title(vcx), "No files match");
}

#[gpui::test]
fn the_page_keeps_the_keyboard_after_a_pick(cx: &mut TestAppContext) {
    let (_src, page, events, vcx) = setup(cx, 0, vec![hit("F1")]);
    click(vcx, "files-filter-type");
    vcx.simulate_keystrokes("down down enter");
    draw(vcx);
    assert_eq!(
        page.read_with(vcx, |p, _| p.query().kind),
        Some(FileKind::Image)
    );
    assert!(!page.read_with(vcx, |p, _| p.type_menu_open()));
    // The focus is back on the button, so Escape still reaches the page.
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert_eq!(*events.borrow(), [FilesPageEvent::Close]);
}

#[gpui::test]
fn the_person_menu_marks_the_first_match(cx: &mut TestAppContext) {
    // The first match is what Enter picks; Enter in the field applies it.
    let (src, page, _ev, vcx) = setup(cx, 0, vec![hit("F1")]);
    click(vcx, "files-filter-person");
    let input = page.read_with(vcx, |p, _| p.person_input().clone());
    input.update(vcx, |i, cx| i.set_text("jon", cx));
    draw(vcx);
    assert!(vcx.debug_bounds("files-person-0").is_some());
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(
        scopes(&src, vcx).last(),
        Some(&FilesScope::Workspace(FileListQuery {
            kind: None,
            author: Some(uid("u4")),
        }))
    );
}
