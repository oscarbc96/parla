//! The list view: it reads a list, shows its rows, sorts on a heading click
//! (ascending, descending, none), filters on the text box, and says so when
//! the list is too large or the read failed (Retry reads again).

use crate::common::{
    self, Mode, advance, assert_ground_covers_skeleton, assert_no_frames, mid_fade, past_base,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use components::TimelineSource;
use components::list_view::{ListDone, ListError, ListLoad, ListSource, ListView};
use domain::test_support::{member, sample_list, uid};
use domain::{
    Capabilities, ConversationId, FileId, Member, MessageWindow, SortDir, UserId, WorkspaceState,
};
use gpui::{App, AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use settings::WorkspaceKey;

struct Src {
    state: WorkspaceState,
    /// The answers to give, one per read; the last one repeats.
    answers: VecDeque<Result<domain::ListDoc, ListError>>,
    reads: Rc<RefCell<usize>>,
    held: Held,
}

/// While `.0`, a read is not answered: its callback waits in `.1`.
type Held = Rc<RefCell<(bool, Option<ListDone>)>>;

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        static CAPS: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        CAPS.get_or_init(Capabilities::default)
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: domain::MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: domain::MessageId, _: &mut App) {}
    fn react(&mut self, _: domain::MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn conversation(&self, id: &ConversationId) -> Option<&domain::Conversation> {
        self.state.conversations.get(id)
    }
}

impl ListSource for Src {
    fn load_list(&mut self, _: FileId, done: ListDone, cx: &mut App) {
        *self.reads.borrow_mut() += 1;
        let a = if self.answers.len() > 1 {
            self.answers.pop_front().unwrap()
        } else {
            self.answers.front().cloned().unwrap()
        };
        if self.held.borrow().0 {
            self.held.borrow_mut().1 = Some(done);
            return;
        }
        done(a, cx);
    }
}

fn open(
    cx: &mut TestAppContext,
    answers: Vec<Result<domain::ListDoc, ListError>>,
) -> (
    Entity<ListView<Src>>,
    Rc<RefCell<usize>>,
    &mut VisualTestContext,
) {
    open_holding(cx, answers, Held::default())
}

fn open_holding(
    cx: &mut TestAppContext,
    answers: Vec<Result<domain::ListDoc, ListError>>,
    held: Held,
) -> (
    Entity<ListView<Src>>,
    Rc<RefCell<usize>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("U1"), member("U1", "Ann"));
    state.members.insert(uid("U2"), member("U2", "Bob"));
    state.conversations.insert(
        ConversationId("C1".into()),
        domain::test_support::conv("C1", "general"),
    );
    let reads = Rc::new(RefCell::new(0));
    let r = reads.clone();
    let src = cx.new(move |_| Src {
        state,
        answers: answers.into(),
        reads: r,
        held,
    });
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| ListView::new(src, FileId("F1".into()), None, cx));
    redraw(vcx);
    (view, reads, vcx)
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    redraw(vcx);
}

/// A row's hover colour is there on the first frame and asks for no other.
#[gpui::test]
fn a_row_hover_colour_changes_at_once(cx: &mut TestAppContext) {
    let (_, _, vcx) = open(cx, vec![Ok(sample_list("F1"))]);
    // Finish the loading handoff before checking the row's own hover.
    crate::common::settle(vcx);
    // Frames the handoff asked for stay queued until a test runs them: run
    // them, so the count below is the hover's alone.
    assert_no_frames(vcx);
    let at = vcx.debug_bounds("list-check-on").expect("a row").center();
    let hover = vcx.update(|_, cx| {
        use themes::ActiveTheme as _;
        cx.theme().colors().element_hover
    });
    assert!(!crate::common::painted_under(vcx, at, hover));
    vcx.simulate_mouse_move(at, None, Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(crate::common::painted_under(vcx, at, hover));
    assert_eq!(vcx.update(|w, cx| w.simulate_next_frame(cx)), 0);
}

#[gpui::test]
fn it_shows_the_rows_of_the_list(cx: &mut TestAppContext) {
    let (view, _, vcx) = open(cx, vec![Ok(sample_list("F1"))]);
    assert_eq!(view.read_with(vcx, |v, _| v.load()), ListLoad::Ready);
    assert_eq!(
        view.read_with(vcx, |v, _| v.shown_rows().to_vec()),
        [0, 1, 2, 3, 4, 5]
    );
    assert!(vcx.debug_bounds("list-view").is_some());
    assert!(vcx.debug_bounds("list-title").is_some());
    assert!(vcx.debug_bounds("list-count").is_some());
    assert!(vcx.debug_bounds("list-open-browser").is_some());
    assert!(vcx.debug_bounds("list-col-0").is_some());
    assert!(vcx.debug_bounds("list-check-on").is_some());
    assert!(vcx.debug_bounds("list-check-off").is_some());
    assert!(vcx.debug_bounds("list-truncated").is_none());
    assert_eq!(
        view.read_with(vcx, |v, _| v.title().map(|t| t.to_string())),
        Some("Launch tasks".to_string())
    );
}

#[gpui::test]
fn a_heading_click_sorts_then_reverses_then_restores(cx: &mut TestAppContext) {
    let (view, _, vcx) = open(cx, vec![Ok(sample_list("F1"))]);
    click(vcx, "list-col-0");
    assert_eq!(
        view.read_with(vcx, |v, _| v.sort()),
        Some((0, SortDir::Asc))
    );
    // Case-insensitive, the empty cell last.
    assert_eq!(
        view.read_with(vcx, |v, _| v.shown_rows().to_vec()),
        [2, 3, 4, 1, 0, 5]
    );
    click(vcx, "list-col-0");
    assert_eq!(
        view.read_with(vcx, |v, _| v.sort()),
        Some((0, SortDir::Desc))
    );
    assert_eq!(
        view.read_with(vcx, |v, _| v.shown_rows().to_vec()),
        [0, 1, 4, 3, 2, 5]
    );
    click(vcx, "list-col-0");
    assert_eq!(view.read_with(vcx, |v, _| v.sort()), None);
    assert_eq!(
        view.read_with(vcx, |v, _| v.shown_rows().to_vec()),
        [0, 1, 2, 3, 4, 5]
    );
}

#[gpui::test]
fn a_heading_takes_enter_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, _, vcx) = open(cx, vec![Ok(sample_list("F1"))]);
    let b = vcx.debug_bounds("list-col-2").expect("heading");
    // A click focuses the heading and sorts; Enter then reverses it.
    vcx.simulate_click(b.center(), Modifiers::none());
    redraw(vcx);
    assert_eq!(
        view.read_with(vcx, |v, _| v.sort()),
        Some((2, SortDir::Asc))
    );
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    assert_eq!(
        view.read_with(vcx, |v, _| v.sort()),
        Some((2, SortDir::Desc))
    );
}

#[gpui::test]
fn typing_a_filter_narrows_the_rows(cx: &mut TestAppContext) {
    let (view, _, vcx) = open(cx, vec![Ok(sample_list("F1"))]);
    let input = view.read_with(vcx, |v, _| v.filter_input().clone());
    input.update(vcx, |i, cx| i.set_text("alpha", cx));
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.shown_rows().to_vec()), [2]);
    // People match by their names.
    input.update(vcx, |i, cx| i.set_text("bob", cx));
    redraw(vcx);
    assert_eq!(
        view.read_with(vcx, |v, _| v.shown_rows().to_vec()),
        [1, 2, 4]
    );
    input.update(vcx, |i, cx| i.set_text("zzz", cx));
    redraw(vcx);
    assert!(view.read_with(vcx, |v, _| v.shown_rows().is_empty()));
    assert!(vcx.debug_bounds("list-no-match").is_some());
    input.update(vcx, |i, cx| i.set_text("", cx));
    redraw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.shown_rows().len()), 6);
    assert!(vcx.debug_bounds("list-no-match").is_none());
}

#[gpui::test]
fn a_truncated_list_says_so(cx: &mut TestAppContext) {
    let mut l = sample_list("F1");
    l.truncated = true;
    let (_, _, vcx) = open(cx, vec![Ok(l)]);
    assert!(vcx.debug_bounds("list-truncated").is_some());
}

#[gpui::test]
fn a_too_large_list_says_so_and_offers_no_retry(cx: &mut TestAppContext) {
    let (view, reads, vcx) = open(cx, vec![Err(ListError::TooLarge)]);
    assert_eq!(view.read_with(vcx, |v, _| v.load()), ListLoad::TooLarge);
    assert!(vcx.debug_bounds("list-too-large").is_some());
    assert!(vcx.debug_bounds("list-error").is_none());
    assert!(vcx.debug_bounds("list-retry").is_none());
    assert_eq!(*reads.borrow(), 1);
}

#[gpui::test]
fn retry_reads_the_list_again_after_a_failure(cx: &mut TestAppContext) {
    let (view, reads, vcx) = open(cx, vec![Err(ListError::Failed), Ok(sample_list("F1"))]);
    assert_eq!(view.read_with(vcx, |v, _| v.load()), ListLoad::Failed);
    assert!(vcx.debug_bounds("list-error").is_some());
    click(vcx, "list-retry");
    assert_eq!(*reads.borrow(), 2);
    assert_eq!(view.read_with(vcx, |v, _| v.load()), ListLoad::Ready);
    assert!(vcx.debug_bounds("list-error").is_none());
    assert_eq!(view.read_with(vcx, |v, _| v.shown_rows().len()), 6);
}

fn list_handoff(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let held = Held::default();
    let (view, _reads, vcx) = open_holding(cx, vec![Ok(sample_list("F1"))], held.clone());
    advance(vcx, past_base());
    held.borrow_mut().0 = true;
    view.update(vcx, |v, cx| v.reload(cx));
    // The skeleton is drawn while the read waits, then the answer lands.
    redraw(vcx);
    assert!(vcx.debug_bounds("list-loading").is_some());
    let done = held.borrow_mut().1.take().expect("a read waits");
    vcx.update(|_, cx| done(Ok(sample_list("F1")), cx));
    redraw(vcx);
    assert_eq!(
        vcx.debug_bounds("list-loading").is_some(),
        mode == Mode::Live,
        "the skeleton stays under the content while it fades in"
    );
    if mode == Mode::Live {
        advance(vcx, mid_fade());
        assert_ground_covers_skeleton(vcx, "list-view", |cx| {
            use themes::ActiveTheme as _;
            cx.theme().colors().editor_background
        });
    }
    advance(vcx, past_base());
    assert!(vcx.debug_bounds("list-loading").is_none());
    assert!(vcx.debug_bounds("list-title").is_some());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_list_fades_in_over_the_skeleton(cx: &mut TestAppContext) {
    list_handoff(cx, Mode::Live);
}

#[gpui::test]
fn the_list_fades_in_over_the_skeleton_reduced(cx: &mut TestAppContext) {
    list_handoff(cx, Mode::Reduced);
}

#[gpui::test]
fn the_list_fades_in_over_the_skeleton_frozen(cx: &mut TestAppContext) {
    list_handoff(cx, Mode::Frozen);
}

/// The list's rows draw `font.size.sm`, so their height follows that size and
/// not `font.size.md`.
#[gpui::test]
fn rows_follow_the_text_size_they_draw(cx: &mut TestAppContext) {
    let (_view, _, vcx) = open(cx, vec![Ok(sample_list("F1"))]);
    for (style, height) in [
        (r#""font.size.md": 24"#, 28.0),
        (r#""font.size.sm": 20"#, 33.0),
    ] {
        vcx.update(|_, cx| common::apply_theme(cx, style));
        redraw(vcx);
        let row = vcx.debug_bounds("list-row-0").expect("row drawn");
        assert_eq!(row.size.height, gpui::px(height), "{style}");
    }
}

#[gpui::test]
fn people_cells_draw_avatars(cx: &mut TestAppContext) {
    let (_, _, vcx) = open(cx, vec![Ok(sample_list("F1"))]);
    assert!(vcx.debug_bounds("list-person").is_some());
}

#[gpui::test]
fn a_date_near_today_reads_as_a_word(cx: &mut TestAppContext) {
    let mut l = sample_list("F1");
    let today = jiff::Timestamp::now()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .date();
    l.rows[0].cells[2] = domain::ListCell::Date(today.to_string().into());
    let (_, _, vcx) = open(cx, vec![Ok(l)]);
    assert!(vcx.debug_bounds("list-date-today").is_some());
}

#[gpui::test]
fn a_past_due_date_is_overdue_until_the_row_is_done(cx: &mut TestAppContext) {
    // One open row, due long ago.
    let mut l = sample_list("F1");
    l.rows.truncate(1);
    let mut done = l.clone();
    done.rows[0].cells[4] = domain::ListCell::Check(true);
    l.rows[0].cells[2] = domain::ListCell::Date("2020-01-01".into());
    done.rows[0].cells[2] = l.rows[0].cells[2].clone();
    let (view, _, vcx) = open(cx, vec![Ok(l), Ok(done)]);
    assert!(vcx.debug_bounds("list-date-overdue").is_some());
    view.update(vcx, |v, cx| v.reload(cx));
    redraw(vcx);
    assert!(vcx.debug_bounds("list-date-overdue").is_none());
    assert!(vcx.debug_bounds("list-date").is_some());
}

#[gpui::test]
fn a_list_shared_in_a_channel_names_it(cx: &mut TestAppContext) {
    let mut l = sample_list("F1");
    l.channels = vec![ConversationId("C1".into())];
    let (_, _, vcx) = open(cx, vec![Ok(l)]);
    assert!(vcx.debug_bounds("list-channel").is_some());
}

#[gpui::test]
fn the_filter_matches_dates_as_drawn_in_the_language(cx: &mut TestAppContext) {
    let today = jiff::Timestamp::now()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .date()
        .to_string();
    let mut l = sample_list("F1");
    l.rows.truncate(1);
    l.rows[0].cells[2] = domain::ListCell::Date(today.as_str().into());
    let (view, _, vcx) = open(cx, vec![Ok(l)]);
    vcx.update(|_, cx| i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap())));
    redraw(vcx);
    let input = view.read_with(vcx, |v, _| v.filter_input().clone());
    let shown = |vcx: &mut VisualTestContext| view.read_with(vcx, |v, _| v.shown_rows().len());
    for (query, rows) in [("Today", 1), (today.as_str(), 1), ("Hoy", 0)] {
        input.update(vcx, |i, cx| i.set_text(query, cx));
        redraw(vcx);
        assert_eq!(shown(vcx), rows, "{query}");
    }
    // The typed filter is applied again to what the new language draws.
    vcx.update(|_, cx| i18n::gpui::set_pref(cx, i18n::LocalePref::Code("es".parse().unwrap())));
    redraw(vcx);
    assert_eq!(shown(vcx), 1);
}

#[gpui::test]
fn a_list_names_the_first_shared_channel_the_user_knows(cx: &mut TestAppContext) {
    let mut l = sample_list("F1");
    l.channels = vec![ConversationId("C9".into()), ConversationId("C1".into())];
    let (_, _, vcx) = open(cx, vec![Ok(l)]);
    assert!(vcx.debug_bounds("list-channel").is_some());
}
