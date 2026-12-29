use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{Composer, ComposerEvent, ComposerSource};
use components::{
    CustomCheck, ScheduledFilter, ScheduledSource, ScheduledView, SendLaterConfig, check_custom,
    needs_local, preset_choices,
};
use domain::test_support::cid;
use domain::{
    Capabilities, ComposedText, ConversationId, FixedNow, LocalSchedule, LocalScheduleState,
    MessageWindow, ScheduleId, ScheduledMessage, UserId,
};
use gpui::{
    App, AppContext as _, Entity, Focusable as _, IntoElement, ParentElement as _, Styled as _,
    TestAppContext, VisualTestContext, div,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use settings::Clock;

/// 2026-11-15 10:00:00 UTC (a Sunday); 11:00 in Madrid.
const NOW: i64 = 1_794_736_800;

fn madrid() -> TimeZone {
    TimeZone::get("Europe/Madrid").expect("tz")
}

fn zoned_now() -> jiff::ZonedDateTime {
    Timestamp::from_second(NOW)
        .unwrap()
        .to_zoned_datetime(madrid())
}

fn config(server: bool) -> SendLaterConfig {
    SendLaterConfig {
        presets: vec!["tomorrow 09:00".into(), "in 2h".into(), "bogus".into()],
        zone: madrid(),
        clock: Clock::H24,
        server,
    }
}

// Presets and the custom check, pure.

#[test]
fn preset_choices_compute_in_zone_and_skip_unparsable() {
    let presets = ["tomorrow 09:00", "monday 09:00", "bogus"].map(String::from);
    let got = preset_choices(&presets, &zoned_now());
    // Tomorrow 09:00 CET is 08:00 UTC. Today is Sunday, so "monday 09:00" is the
    // same moment and is listed once.
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].preset, "tomorrow 09:00");
    assert_eq!(got[0].at, NOW - 2 * 3600 + 86_400);
    let later = vec!["tomorrow 09:00".to_string(), "in 2h".to_string()];
    assert_eq!(preset_choices(&later, &zoned_now()).len(), 2);
}

#[test]
fn custom_check_rules() {
    let now = zoned_now();
    assert_eq!(check_custom("", "09:00", &now), CustomCheck::Incomplete);
    assert_eq!(
        check_custom("2026-11-16", "", &now),
        CustomCheck::Incomplete
    );
    assert_eq!(
        check_custom("tomorrow", "09:00", &now),
        CustomCheck::Invalid
    );
    assert_eq!(
        check_custom("2026-11-16", "25:00", &now),
        CustomCheck::Invalid
    );
    assert_eq!(check_custom("2026-11-15", "10:59", &now), CustomCheck::Past);
    assert_eq!(check_custom("2026-11-15", "11:00", &now), CustomCheck::Past);
    assert_eq!(
        check_custom("2026-11-15", "11:01", &now),
        CustomCheck::Ok(NOW + 60)
    );
    assert_eq!(
        check_custom("2027-06-01", "09:00", &now),
        CustomCheck::TooFar
    );
    // Exactly 120 days ahead is the last allowed day.
    assert!(matches!(
        check_custom("2027-03-15", "10:00", &now),
        CustomCheck::Ok(_)
    ));
}

// Composer.

struct Src {
    caps: Capabilities,
    cfg: SendLaterConfig,
    windows: std::collections::HashMap<ConversationId, MessageWindow>,
}

impl ComposerSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.windows.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        None
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn send_later(&self, _: &App) -> SendLaterConfig {
        self.cfg.clone()
    }
}

type Events = Rc<RefCell<Vec<ComposerEvent>>>;

/// The composer where the app puts it: at the bottom of the window.
struct Bottom(Entity<Composer<Src>>);

impl gpui::Render for Bottom {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

fn setup(
    cx: &mut TestAppContext,
    server: bool,
) -> (Entity<Composer<Src>>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let src = cx.new(|_| Src {
        caps: Capabilities {
            scheduled_send: server,
            ..Default::default()
        },
        cfg: config(server),
        windows: Default::default(),
    });
    let composer = cx.new(|cx| Composer::new(src, cid("C1"), cx));
    let view = composer.clone();
    let (_, vcx) = cx.add_window_view(move |_w, _| Bottom(composer));
    let events: Events = Rc::default();
    let sink = events.clone();
    vcx.update(|w, cx| {
        cx.subscribe(&view, move |_, e: &ComposerEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    (view, events, vcx)
}

#[gpui::test]
fn presets_show_times_in_zone(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    let rows = v
        .read_with(vcx, |c, cx| c.send_later_rows(cx))
        .expect("menu open");
    // Two presets and Custom.
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].at, Some(NOW - 2 * 3600 + 86_400));
    assert_eq!(rows[0].label, "Tomorrow at 09:00");
    assert!(
        rows[0]
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("2026")),
        "the date sits at the right of the row: {:?}",
        rows[0].detail
    );
    assert_eq!(rows[0].icon, components::icon::IconName::Clock);
    assert_eq!(rows[1].at, Some(NOW + 2 * 3600));
    // A preset that only offsets from now has no time in its label, so the
    // detail carries it.
    assert_eq!(rows[1].label, "In 2 hours");
    assert!(
        rows[1].detail.as_deref().unwrap_or("").contains("13:00"),
        "{:?}",
        rows[1].detail
    );
    assert_eq!(rows[2].at, None);
    assert_eq!(rows[2].label, "Custom…");
    assert_eq!(rows[2].icon, components::icon::IconName::Calendar);
    assert_eq!(v.read_with(vcx, |c, cx| c.send_later_local_label(cx)), None);
    v.update_in(vcx, |c, w, cx| c.choose_send_later(0, w, cx));
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::Schedule {
            body: ComposedText::plain("later"),
            post_at: NOW - 2 * 3600 + 86_400,
        }]
    );
    assert!(!v.read_with(vcx, |c, _| c.send_later_open()));
    assert_eq!(v.read_with(vcx, |c, cx| c.text(cx).to_string()), "");
}

#[gpui::test]
fn scheduling_shows_a_check_on_the_chevron_then_the_split_goes(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (v, _, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    v.update_in(vcx, |c, w, cx| c.choose_send_later(0, w, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-send-later").is_some());
    assert!(vcx.debug_bounds("copy-feedback-check").is_some());
    assert!(vcx.debug_bounds("copy-feedback-live").is_some());
    vcx.executor()
        .advance_clock(themes::metrics::DURATION_FEEDBACK);
    vcx.run_until_parked();
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("copy-feedback-check").is_none());
    assert!(
        vcx.debug_bounds("composer-send-later").is_none(),
        "the field is empty: the control is as before"
    );
}

#[gpui::test]
fn empty_text_does_not_open_the_menu(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, true);
    v.update(vcx, |c, cx| c.open_send_later(cx));
    assert!(!v.read_with(vcx, |c, _| c.send_later_open()));
}

#[gpui::test]
fn custom_picker_disables_past_and_far(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    v.update_in(vcx, |c, w, cx| c.choose_send_later(2, w, cx));
    let check = |v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext| {
        v.read_with(vcx, |c, cx| c.custom_check(cx))
            .expect("custom open")
    };
    v.update(vcx, |c, cx| c.set_custom("2026-11-15", "09:00", cx));
    assert_eq!(check(&v, vcx), CustomCheck::Past);
    v.update(vcx, |c, cx| c.submit_custom(cx));
    assert!(ev.borrow().is_empty(), "a past time is not submitted");
    v.update(vcx, |c, cx| c.set_custom("2028-01-01", "09:00", cx));
    assert_eq!(check(&v, vcx), CustomCheck::TooFar);
    v.update(vcx, |c, cx| c.submit_custom(cx));
    assert!(ev.borrow().is_empty());
    v.update(vcx, |c, cx| c.set_custom("2026-12-01", "09:30", cx));
    let CustomCheck::Ok(at) = check(&v, vcx) else {
        panic!("valid time");
    };
    v.update(vcx, |c, cx| c.submit_custom(cx));
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::Schedule {
            body: ComposedText::plain("later"),
            post_at: at,
        }]
    );
    // 09:30 in Madrid (CET, UTC+1) on 2026-12-01.
    assert_eq!(at, 1_796_113_800);
}

#[test]
fn files_force_local_with_label() {
    assert!(needs_local(true, true));
    assert!(needs_local(false, false));
    assert!(!needs_local(false, true));
}

#[test]
fn preset_icons_and_times() {
    use components::send_later::{preset_icon, preset_names_time};
    assert_eq!(preset_icon("monday 09:00"), components::IconName::Calendar);
    assert_eq!(preset_icon("tomorrow 09:00"), components::IconName::Clock);
    assert!(preset_names_time("tomorrow 09:00"));
    assert!(!preset_names_time("in 2h"));
}

#[test]
fn the_calendar_is_six_monday_first_weeks() {
    use components::datetime_picker::{month_grid, parse_date, shift_month, view_month};
    let cells = month_grid(2026, 11);
    assert_eq!(cells.len(), 42);
    // 2026-11-01 is a Sunday: the grid opens on Monday 26 October.
    assert_eq!(cells[0].0.to_string(), "2026-10-26");
    assert!(!cells[0].1);
    assert_eq!(cells[6].0.to_string(), "2026-11-01");
    assert!(cells[6].1);
    assert_eq!(cells[35].0.to_string(), "2026-11-30");
    assert!(cells[35].1);
    // The weeks after the month are marked as another month.
    assert!(!cells[36].1);
    assert_eq!(shift_month(2026, 12, 1), (2027, 1));
    assert_eq!(shift_month(2026, 1, -1), (2025, 12));
    assert_eq!(shift_month(2026, 6, 14), (2027, 8));
    assert_eq!(
        parse_date("2026-11-16").map(|d| d.to_string()).as_deref(),
        Some("2026-11-16")
    );
    let fallback = parse_date("2026-11-16").expect("date");
    assert_eq!(view_month("2027-03-02", fallback), (2027, 3));
    assert_eq!(view_month("nonsense", fallback), (2026, 11));
}

#[gpui::test]
fn the_menu_floats_and_has_the_boards_heading_and_row_keys(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, true);
    vcx.run_until_parked();
    let before = vcx.debug_bounds("composer-frame").expect("frame");
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    vcx.run_until_parked();
    let after = vcx.debug_bounds("composer-frame").expect("frame");
    assert_eq!(before, after, "the menu must not push the composer");
    assert!(vcx.debug_bounds("send-later-heading").is_some());
    let menu = vcx.debug_bounds("send-later-menu").expect("menu");
    assert!(
        (menu.size.width - themes::metrics::LAYOUT_POPOVER_SEND_LATER).abs() < gpui::px(1.),
        "{menu:?}"
    );
}

#[gpui::test]
fn custom_is_a_calendar_with_a_time_and_a_schedule_button(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    v.update_in(vcx, |c, w, cx| c.choose_send_later(usize::MAX, w, cx));
    vcx.run_until_parked();
    // The fields suggest tomorrow, so the calendar opens on November 2026.
    assert_eq!(v.read_with(vcx, |c, _| c.custom_view()), Some((2026, 11)));
    assert!(vcx.debug_bounds("send-later-grid").is_some());
    assert!(vcx.debug_bounds("send-later-weekdays").is_some());
    assert!(vcx.debug_bounds("send-later-time").is_some());
    assert!(vcx.debug_bounds("send-later-schedule").is_some());
    // The next-month arrow moves the calendar, it does not schedule.
    let next = vcx
        .debug_bounds("send-later-next-month")
        .expect("next month");
    vcx.simulate_click(next.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(v.read_with(vcx, |c, _| c.custom_view()), Some((2026, 12)));
    assert!(ev.borrow().is_empty());
    // Schedule sends at the picked time.
    v.update(vcx, |c, cx| c.set_custom("2026-12-01", "09:30", cx));
    vcx.run_until_parked();
    let button = vcx
        .debug_bounds("send-later-schedule")
        .expect("schedule button");
    vcx.simulate_click(button.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(
        ev.borrow()
            .iter()
            .any(|e| matches!(e, ComposerEvent::Schedule { .. }))
    );
}

#[gpui::test]
fn no_capability_shows_local_label(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, false);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    let label = v
        .read_with(vcx, |c, cx| c.send_later_local_label(cx))
        .expect("local label");
    assert!(label.contains("Parla must be open"), "{label}");
}

// Scheduled view.

#[derive(Default)]
struct Log {
    rescheduled: Vec<(String, String, i64)>,
    deleted: Vec<String>,
    sent_now: Vec<String>,
}

struct Sched {
    server: Vec<ScheduledMessage>,
    local: Vec<LocalSchedule>,
    log: Log,
}

impl ScheduledSource for Sched {
    fn scheduled(&self) -> &[ScheduledMessage] {
        &self.server
    }
    fn local(&self) -> &[LocalSchedule] {
        &self.local
    }
    fn reschedule(&mut self, item: ScheduledMessage, text: String, post_at: i64, _: &mut App) {
        self.log
            .rescheduled
            .push((item.id.0.to_string(), text, post_at));
    }
    fn delete(&mut self, id: ScheduleId, _: &mut App) {
        self.log.deleted.push(id.0.to_string());
    }
    fn send_now(&mut self, id: ScheduleId, _: &mut App) {
        self.log.sent_now.push(id.0.to_string());
    }
    fn conversation_label(&self, c: &ConversationId, _: &App) -> String {
        format!("#{}", c.0)
    }
    fn send_later_config(&self, _: &App) -> SendLaterConfig {
        config(true)
    }
}

fn sid(s: &str) -> ScheduleId {
    ScheduleId(Arc::from(s))
}

fn server_item(id: &str, text: &str, at: i64) -> ScheduledMessage {
    ScheduledMessage {
        id: sid(id),
        conversation: cid("C1"),
        thread: None,
        text: Arc::from(text),
        post_at: at,
    }
}

fn local_item(id: &str, text: &str, at: i64, st: LocalScheduleState) -> LocalSchedule {
    LocalSchedule {
        id: sid(id),
        conversation: cid("C2"),
        thread: None,
        text: Arc::from(text),
        files: vec![],
        post_at: at,
        created_ms: 0,
        state: st,
    }
}

fn setup_view(
    cx: &mut TestAppContext,
    src: Sched,
) -> (
    Entity<Sched>,
    Entity<ScheduledView<Sched>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let src = cx.new(|_| src);
    let s = src.clone();
    let (view, vcx) = cx.add_window_view(move |_w, cx| ScheduledView::new(s, cx));
    (src, view, vcx)
}

#[gpui::test]
fn local_items_tagged(cx: &mut TestAppContext) {
    let day = 86_400;
    let (_s, v, vcx) = setup_view(
        cx,
        Sched {
            server: vec![
                server_item("s1", "from server", NOW + day + 3600),
                server_item("s2", "also server", NOW + 3 * day),
            ],
            local: vec![
                local_item(
                    "l1",
                    "kept here",
                    NOW + day + 7200,
                    LocalScheduleState::Pending,
                ),
                local_item(
                    "l2",
                    "did not go",
                    NOW + 100,
                    LocalScheduleState::Failed("boom".into()),
                ),
            ],
            log: Log::default(),
        },
    );
    let groups = v.read_with(vcx, |v, cx| v.groups(cx));
    // Three days: the failed one today, two tomorrow, one later.
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0].rows.len(), 1);
    assert_eq!(groups[1].rows.len(), 2);
    assert_eq!(groups[1].rows[0].text, "from server");
    assert_eq!(groups[1].rows[1].text, "kept here");
    assert!(groups[1].rows[0].tag.is_none());
    assert!(!groups[1].rows[0].local);
    let tagged = &groups[1].rows[1];
    assert!(tagged.local);
    assert_eq!(tagged.tag.as_deref(), Some("Local"));
    assert_eq!(tagged.conversation, "#C2");
    // The channel's name is shown after a "#" icon.
    assert_eq!(tagged.recipient, "C2");
    assert!(tagged.channel && !tagged.thread);
    let failed = &groups[0].rows[0];
    assert!(failed.failed);
    assert!(failed.tag.as_deref().unwrap().contains("boom"));
    // Day headings name the weekday; today and tomorrow say so.
    assert_eq!(groups[0].label, "Today \u{b7} Sunday, November 15");
    assert_eq!(groups[1].label, "Tomorrow \u{b7} Monday, November 16");
    assert_eq!(groups[2].label, "Wednesday, November 18");
    // Within a day the row says how soon; a failed one does not.
    assert!(groups[1].rows[0].relative.is_none());
    assert!(failed.relative.is_none());
}

#[gpui::test]
fn the_filter_shows_every_item_or_the_failed_ones(cx: &mut TestAppContext) {
    let (_s, v, vcx) = setup_view(
        cx,
        Sched {
            server: vec![server_item("s1", "in two hours", NOW + 2 * 3600 + 60)],
            local: vec![
                local_item("l1", "kept here", NOW + 1500, LocalScheduleState::Pending),
                local_item(
                    "l2",
                    "did not go",
                    NOW + 100,
                    LocalScheduleState::Failed("boom".into()),
                ),
            ],
            log: Log::default(),
        },
    );
    assert_eq!(v.read_with(vcx, |v, cx| v.counts(cx)), (3, 1));
    let rows = |v: &Entity<ScheduledView<Sched>>, vcx: &mut VisualTestContext| {
        v.read_with(vcx, |v, cx| {
            v.groups(cx)
                .into_iter()
                .flat_map(|g| g.rows)
                .map(|r| (r.id.0.to_string(), r.relative))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        rows(&v, vcx),
        [
            ("l2".to_string(), None),
            ("l1".to_string(), Some("in 25 min".to_string())),
            ("s1".to_string(), Some("in 2 h".to_string())),
        ]
    );
    v.update(vcx, |v, cx| v.set_filter(ScheduledFilter::Failed, cx));
    assert_eq!(rows(&v, vcx), [("l2".to_string(), None)]);
    v.update(vcx, |v, cx| v.set_filter(ScheduledFilter::All, cx));
    assert_eq!(rows(&v, vcx).len(), 3);
}

#[gpui::test]
fn edit_is_one_reschedule(cx: &mut TestAppContext) {
    let (s, v, vcx) = setup_view(
        cx,
        Sched {
            server: vec![server_item("s1", "old text", NOW + 86_400)],
            local: vec![],
            log: Log::default(),
        },
    );
    v.update_in(vcx, |v, w, cx| v.begin_edit(sid("s1"), w, cx));
    v.update(vcx, |v, cx| {
        v.set_edit("new text", "2026-12-01", "09:30", cx)
    });
    v.update(vcx, |v, cx| v.save_edit(cx));
    s.read_with(vcx, |s, _| {
        assert_eq!(
            s.log.rescheduled,
            [("s1".to_string(), "new text".to_string(), 1_796_113_800)]
        );
        assert!(s.log.deleted.is_empty() && s.log.sent_now.is_empty());
    });
    // The edit closed; saving again does nothing.
    v.update(vcx, |v, cx| v.save_edit(cx));
    s.read_with(vcx, |s, _| assert_eq!(s.log.rescheduled.len(), 1));
}

#[gpui::test]
fn edit_with_a_past_time_is_refused(cx: &mut TestAppContext) {
    let (s, v, vcx) = setup_view(
        cx,
        Sched {
            server: vec![server_item("s1", "old text", NOW + 86_400)],
            local: vec![],
            log: Log::default(),
        },
    );
    v.update_in(vcx, |v, w, cx| v.begin_edit(sid("s1"), w, cx));
    v.update(vcx, |v, cx| v.set_edit("x", "2026-11-14", "09:30", cx));
    v.update(vcx, |v, cx| v.save_edit(cx));
    s.read_with(vcx, |s, _| assert!(s.log.rescheduled.is_empty()));
}

fn edit_open(
    cx: &mut TestAppContext,
) -> (
    Entity<Sched>,
    Entity<ScheduledView<Sched>>,
    &mut VisualTestContext,
) {
    let (s, v, vcx) = setup_view(
        cx,
        Sched {
            server: vec![server_item("s1", "old text", NOW + 86_400)],
            local: vec![],
            log: Log::default(),
        },
    );
    v.update_in(vcx, |v, w, cx| v.begin_edit(sid("s1"), w, cx));
    vcx.run_until_parked();
    (s, v, vcx)
}

#[gpui::test]
fn edit_tab_order_runs_text_cancel_send_now_save(cx: &mut TestAppContext) {
    // From the text: Cancel, Enter closes without saving.
    let (s, _v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("tab enter");
    s.read_with(vcx, |s, _| {
        assert!(s.log.rescheduled.is_empty() && s.log.sent_now.is_empty())
    });
    // Then Send now: the unchanged text sends at once.
    let (s, _v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("tab tab enter");
    s.read_with(vcx, |s, _| {
        assert_eq!(s.log.sent_now, ["s1"]);
        assert!(s.log.rescheduled.is_empty());
    });
    // Then Save: Enter reschedules.
    let (s, _v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("tab tab tab enter");
    s.read_with(vcx, |s, _| {
        assert_eq!(s.log.rescheduled.len(), 1);
        assert_eq!(s.log.rescheduled[0].1, "old text");
    });
    // Save wraps to the time chip: Enter opens the time picker.
    let (_s, v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("tab tab tab tab enter");
    assert!(v.read_with(vcx, |v, _| v.picker_open()));
    vcx.simulate_keystrokes("escape");
    assert!(v.read_with(vcx, |v, _| !v.picker_open()));
}

#[gpui::test]
fn edit_send_now_is_offered_only_for_the_unchanged_text(cx: &mut TestAppContext) {
    let (s, v, vcx) = setup_view(
        cx,
        Sched {
            server: vec![server_item("s1", "old text", NOW + 86_400)],
            local: vec![],
            log: Log::default(),
        },
    );
    v.update_in(vcx, |v, w, cx| v.begin_edit(sid("s1"), w, cx));
    v.update(vcx, |v, cx| {
        v.set_edit("new text", "2026-12-01", "09:30", cx);
        v.send_edit_now(cx);
    });
    s.read_with(vcx, |s, _| assert!(s.log.sent_now.is_empty()));
    assert!(v.read_with(vcx, |v, cx| v.edit_text(cx)).is_some());
}

#[gpui::test]
fn edit_toolbar_formats_and_presets_fill_the_time(cx: &mut TestAppContext) {
    // Shift-Tab from the text reaches the last tool, Code: Enter inserts the
    // marker pair at the caret.
    let (s, v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("shift-tab enter");
    assert_eq!(
        v.read_with(vcx, |v, cx| v.edit_text(cx)).as_deref(),
        Some("old text``")
    );
    // A preset of the picker fills the date and time (Madrid, a Sunday).
    v.update(vcx, |v, cx| {
        v.toggle_picker(cx);
        v.pick_preset(domain::RemindPreset::Tomorrow, cx);
    });
    assert_eq!(
        v.read_with(vcx, |v, cx| v.edit_when(cx)),
        Some(("2026-11-16".to_string(), "09:00".to_string()))
    );
    v.update(vcx, |v, cx| v.save_edit(cx));
    s.read_with(vcx, |s, _| assert_eq!(s.log.rescheduled[0].1, "old text``"));
}

#[gpui::test]
fn a_bad_time_keeps_the_editor_open_with_the_picker_shown(cx: &mut TestAppContext) {
    let (s, v, vcx) = setup_view(
        cx,
        Sched {
            server: vec![server_item("s1", "old text", NOW + 86_400)],
            local: vec![],
            log: Log::default(),
        },
    );
    v.update_in(vcx, |v, w, cx| v.begin_edit(sid("s1"), w, cx));
    assert!(!v.read_with(vcx, |v, _| v.picker_open()));
    v.update(vcx, |v, cx| {
        v.set_edit("x", "someday", "09:30", cx);
        v.save_edit(cx);
    });
    assert!(v.read_with(vcx, |v, _| v.picker_open()));
    s.read_with(vcx, |s, _| assert!(s.log.rescheduled.is_empty()));
}

#[gpui::test]
fn edit_enter_saves_and_escape_closes_the_editor(cx: &mut TestAppContext) {
    let (s, _v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("enter");
    s.read_with(vcx, |s, _| assert_eq!(s.log.rescheduled.len(), 1));
    let (s, _v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("escape");
    s.read_with(vcx, |s, _| assert!(s.log.rescheduled.is_empty()));
    // The editor is gone: Enter no longer saves.
    vcx.simulate_keystrokes("enter");
    s.read_with(vcx, |s, _| assert!(s.log.rescheduled.is_empty()));
}

#[gpui::test]
fn shift_enter_on_cancel_does_not_save(cx: &mut TestAppContext) {
    // text, Cancel: Shift+Enter must neither cancel nor save.
    let (s, _v, vcx) = edit_open(cx);
    vcx.simulate_keystrokes("tab shift-enter");
    s.read_with(vcx, |s, _| assert!(s.log.rescheduled.is_empty()));
}

/// The "Change send time" dialog: a click on a day of its calendar sets the
/// date, the arrows move the month, and Save time reschedules.
#[gpui::test]
fn the_change_send_time_dialog_picks_a_day_and_saves(cx: &mut TestAppContext) {
    let (s, v, vcx) = edit_open(cx);
    v.update(vcx, |v, cx| v.toggle_picker(cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("scheduled-edit-picker").is_some());
    assert!(vcx.debug_bounds("scheduled-edit-grid").is_some());
    // The item is due 2026-11-16; the calendar opens on November 2026.
    let b = vcx
        .debug_bounds("scheduled-edit-day-2026-11-20")
        .expect("a November day");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(
        v.read_with(vcx, |v, cx| v.edit_when(cx)).map(|w| w.0),
        Some("2026-11-20".to_string())
    );
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let next = vcx.debug_bounds("scheduled-edit-next-month").unwrap();
    vcx.simulate_click(next.center(), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("scheduled-edit-day-2026-12-15").is_some());
    let save = vcx.debug_bounds("scheduled-edit-save-time").unwrap();
    vcx.simulate_click(save.center(), gpui::Modifiers::none());
    s.read_with(vcx, |s, _| assert_eq!(s.log.rescheduled.len(), 1));
}

#[gpui::test]
fn preset_labels_are_full_and_localised(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    for (code, tomorrow, offset, custom) in [
        ("ca", "Demà a les ", "D'aquí a 2 hores", "Personalitzat…"),
        ("es", "Mañana a las ", "En 2 horas", "Personalizado…"),
    ] {
        vcx.update(|_, cx| i18n::gpui::set_pref(cx, i18n::LocalePref::Code(code.parse().unwrap())));
        let rows = v
            .read_with(vcx, |c, cx| c.send_later_rows(cx))
            .expect("menu open");
        assert!(rows[0].label.starts_with(tomorrow), "{:?}", rows[0].label);
        assert!(rows[0].label.ends_with("9:00"), "{:?}", rows[0].label);
        assert_eq!(rows[1].label.replace(['\u{2068}', '\u{2069}'], ""), offset);
        assert_eq!(rows[2].label, custom);
    }
}

#[gpui::test]
fn the_menu_opens_above_the_chevron_right_aligned(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    settle(vcx);
    let chevron = vcx
        .debug_bounds("composer-send-later")
        .expect("chevron drawn");
    let menu = vcx.debug_bounds("send-later-menu").expect("menu drawn");
    assert!(
        (menu.right() - chevron.right()).abs() < gpui::px(2.),
        "right edges line up: {menu:?} {chevron:?}"
    );
    assert!(menu.bottom() <= chevron.top(), "{menu:?} {chevron:?}");
}

#[gpui::test]
fn the_chevron_shows_only_while_there_is_text(cx: &mut TestAppContext) {
    let (_, _, vcx) = setup(cx, true);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-send-later").is_none());
    assert!(vcx.debug_bounds("composer-send-split").is_none());
    vcx.simulate_input("later");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-send-later").is_some());
    vcx.simulate_keystrokes("backspace backspace backspace backspace backspace");
    vcx.run_until_parked();
    settle(vcx);
    assert!(vcx.debug_bounds("composer-send-later").is_none());
}

/// Lets a fast exit finish and draws again.
fn settle(vcx: &mut VisualTestContext) {
    vcx.executor()
        .advance_clock(themes::metrics::DURATION_FAST * 2);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn clear(vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes("backspace backspace backspace backspace backspace");
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn the_chevron_leaves_over_the_exit_then_stops(cx: &mut TestAppContext) {
    let (_, _, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    settle(vcx);
    let shown = vcx.debug_bounds("composer-send-later").expect("shown");
    clear(vcx);
    assert!(
        vcx.debug_bounds("composer-send-later").is_some(),
        "still drawn while leaving"
    );
    settle(vcx);
    assert!(vcx.debug_bounds("composer-send-later").is_none());
    crate::common::assert_no_frames(vcx);
    vcx.simulate_input("later");
    vcx.run_until_parked();
    let entering = vcx.debug_bounds("composer-send-later").expect("entering");
    assert!(
        entering.origin.x > shown.origin.x,
        "slides in from the right"
    );
    settle(vcx);
    assert_eq!(vcx.debug_bounds("composer-send-later"), Some(shown));
}

fn chevron_swaps_at_once(cx: &mut TestAppContext) {
    let (_, _, vcx) = setup(cx, true);
    settle(vcx);
    vcx.simulate_input("later");
    vcx.run_until_parked();
    let shown = vcx.debug_bounds("composer-send-later").expect("shown");
    crate::common::assert_no_frames(vcx);
    settle(vcx);
    assert_eq!(vcx.debug_bounds("composer-send-later"), Some(shown));
    clear(vcx);
    assert!(vcx.debug_bounds("composer-send-later").is_none());
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_chevron_swaps_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    chevron_swaps_at_once(cx);
}

#[gpui::test]
fn the_chevron_swaps_at_once_when_frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    chevron_swaps_at_once(cx);
}

#[gpui::test]
fn the_chevron_fades_in_once_and_asks_for_no_more_frames(cx: &mut TestAppContext) {
    let (_, _, vcx) = setup(cx, true);
    vcx.simulate_input("x");
    assert!(crate::common::frames_requested(vcx) > 0, "fading");
    vcx.executor()
        .advance_clock(themes::metrics::DURATION_FAST + std::time::Duration::from_millis(1));
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-send-later").is_some());
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_chevron_appears_at_once_when_motion_is_frozen(cx: &mut TestAppContext) {
    let (_, _, vcx) = setup(cx, true);
    vcx.update(|_, cx| components::set_motion(cx, components::Motion::Frozen));
    vcx.simulate_input("x");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-send-later").is_some());
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_chevron_appears_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    let (_, _, vcx) = setup(cx, true);
    vcx.update(|_, cx| cx.set_reduce_motion(true));
    vcx.simulate_input("x");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-send-later").is_some());
    crate::common::assert_no_frames(vcx);
}

/// The menu opens like a popover over its chevron and fades out (PAR-188).
#[gpui::test]
fn the_menu_slides_in_and_fades_out(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, true);
    vcx.run_until_parked();
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    vcx.run_until_parked();
    let first = crate::common::top_of(vcx, "send-later-menu");
    crate::common::settle(vcx);
    assert_eq!(
        first - crate::common::top_of(vcx, "send-later-menu"),
        themes::metrics::SPACE_2
    );
    crate::common::assert_no_frames(vcx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!v.read_with(vcx, |c, _| c.send_later_open()));
    assert!(vcx.debug_bounds("send-later-menu").is_some(), "leaving");
    crate::common::settle(vcx);
    assert!(vcx.debug_bounds("send-later-menu").is_none());
    crate::common::assert_no_frames(vcx);
}

fn the_menu_is_at_once(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, true);
    vcx.run_until_parked();
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    vcx.run_until_parked();
    let first = crate::common::top_of(vcx, "send-later-menu");
    crate::common::assert_no_frames(vcx);
    assert_eq!(crate::common::top_of(vcx, "send-later-menu"), first);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("send-later-menu").is_none());
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_menu_is_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    the_menu_is_at_once(cx);
}

#[gpui::test]
fn the_menu_is_at_once_when_frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    the_menu_is_at_once(cx);
}

#[gpui::test]
fn the_scheduled_check_stays_with_its_conversation(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (v, _, vcx) = setup(cx, true);
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    v.update_in(vcx, |c, w, cx| c.choose_send_later(0, w, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("copy-feedback-check").is_some());
    v.update(vcx, |c, cx| c.set_conversation(cid("C2"), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("copy-feedback-check").is_none());
    assert!(vcx.debug_bounds("copy-feedback-live").is_none());
    assert!(vcx.debug_bounds("composer-send-later").is_none());
}

/// The time field sets no size, so it holds the root text and its border.
#[gpui::test]
fn the_time_field_holds_the_largest_root_text(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, true);
    vcx.update(|_, cx| crate::common::apply_theme(cx, r#""font.size.md": 24"#));
    vcx.simulate_input("later");
    v.update(vcx, |c, cx| c.open_send_later(cx));
    v.update_in(vcx, |c, w, cx| c.choose_send_later(usize::MAX, w, cx));
    vcx.run_until_parked();
    let field = vcx.debug_bounds("send-later-time").expect("field");
    assert_eq!(field.size.height, gpui::px(41.0));
}
