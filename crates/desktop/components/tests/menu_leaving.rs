//! What a closing popup shows (PAR-188): assistive technology no longer meets
//! it as open, and the Notify menus keep the rows they closed with.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use components::gif_picker::fake::{FakeGifSource, item};
use components::gif_picker::{GifPage, GifSources, GifTab, GifTabState};
use components::motion::{self, Slide};
use components::{Composer, ComposerSource, MenuKind, NotifyControls, NotifyMenu, SendLaterConfig};
use domain::test_support::{cid, uid};
use domain::{
    Capabilities, ComposedText, ConversationId, ConversationPrefs, DndStatus, EmojiRef, FixedNow,
    MessageWindow, NotifyExtras, NotifyLevel, UserId, dnd_ends,
};
use gpui::{
    AppContext as _, Context, DismissEvent, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use settings::Clock;

use crate::common::{a11y_nodes, assert_no_frames, picker_nodes, settle};

/// 2026-11-15 10:00:00 UTC.
const NOW: i64 = 1_794_736_800;

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn roles(vcx: &mut VisualTestContext) -> Vec<String> {
    let roles = a11y_nodes(vcx).into_iter().map(|(role, _)| role).collect();
    draw(vcx);
    roles
}

fn count(roles: &[String], role: &str) -> usize {
    roles.iter().filter(|r| *r == role).count()
}

fn menu_roles(roles: &[String]) -> usize {
    roles.iter().filter(|r| r.starts_with("Menu")).count()
}

// Composer pickers.

struct ComposerSrc {
    me: UserId,
    caps: Capabilities,
}

impl ComposerSource for ComposerSrc {
    fn window(&self, _: &ConversationId) -> Option<&MessageWindow> {
        None
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn emoji_used(&mut self, _: EmojiRef, _: &mut gpui::App) {}
    fn decode(&self, markup: &str) -> ComposedText {
        ComposedText::plain(markup)
    }
}

type Toggle = fn(&mut Composer<ComposerSrc>, &mut Window, &mut Context<Composer<ComposerSrc>>);

fn composer(cx: &mut TestAppContext) -> (Entity<Composer<ComposerSrc>>, &mut VisualTestContext) {
    init(cx);
    cx.update(|cx| {
        let tab = GifTab {
            id: "one".into(),
            title: "Example GIFs".into(),
            description: "".into(),
            state: GifTabState::Ready,
            hosts: vec![],
            key_url: None,
        };
        let page = || {
            Ok(GifPage {
                items: vec![item("a", "A cat", 4, 3)],
                next: None,
                attribution: None,
            })
        };
        let source = FakeGifSource::new(vec![tab])
            .with_answer(page())
            .with_answer(page());
        cx.set_global(GifSources(Arc::new(source)));
    });
    let src = cx.new(|_| ComposerSrc {
        me: uid("u0"),
        caps: Capabilities::default(),
    });
    let (view, vcx) = cx.add_window_view(move |_, cx| Composer::new(src, cid("C1"), cx));
    draw(vcx);
    (view, vcx)
}

/// How many places Tab visits.
fn tab_stops(vcx: &mut VisualTestContext) -> usize {
    vcx.update(|w, cx| {
        let mut seen = Vec::new();
        for _ in 0..200 {
            w.focus_next(cx);
            match w.focused(cx) {
                Some(f) if !seen.contains(&f) => seen.push(f),
                _ => break,
            }
        }
        seen.len()
    })
}

fn a_closing_picker_is_no_dialog(cx: &mut TestAppContext, toggle: Toggle, sel: &'static str) {
    let (view, vcx) = composer(cx);
    view.update_in(vcx, toggle);
    draw(vcx);
    settle(vcx);
    assert_eq!(count(&roles(vcx), "Dialog"), 1, "open");
    view.update_in(vcx, toggle);
    draw(vcx);
    assert!(vcx.debug_bounds(sel).is_some(), "still fading");
    assert_eq!(count(&roles(vcx), "Dialog"), 0, "leaving");
}

#[gpui::test]
fn a_closing_emoji_picker_is_not_exposed_as_a_dialog(cx: &mut TestAppContext) {
    a_closing_picker_is_no_dialog(
        cx,
        |c, w, cx| c.toggle_emoji_picker(w, cx),
        "composer-emoji-picker",
    );
}

#[gpui::test]
fn a_closing_gif_picker_is_not_exposed_as_a_dialog(cx: &mut TestAppContext) {
    a_closing_picker_is_no_dialog(
        cx,
        |c, w, cx| c.toggle_gif_picker(w, cx),
        "composer-gif-picker",
    );
}

/// Opens, closes and reopens a picker: while it leaves, the tree holds only
/// what it held before, and after reopening everything is back.
fn a_closing_picker_exposes_nothing(cx: &mut TestAppContext, toggle: Toggle, sel: &'static str) {
    let (view, vcx) = composer(cx);
    let before = picker_nodes(vcx);
    draw(vcx);
    view.update_in(vcx, toggle);
    draw(vcx);
    settle(vcx);
    draw(vcx);
    let open = picker_nodes(vcx);
    assert!(open[2] > before[2], "open: {open:?} {before:?}");
    view.update_in(vcx, toggle);
    draw(vcx);
    assert!(vcx.debug_bounds(sel).is_some(), "still fading");
    assert_eq!(picker_nodes(vcx), before, "leaving");
    draw(vcx);
    view.update_in(vcx, toggle);
    draw(vcx);
    settle(vcx);
    draw(vcx);
    assert_eq!(picker_nodes(vcx), open, "reopened");
}

#[gpui::test]
fn a_closing_emoji_picker_exposes_no_tabs_or_buttons(cx: &mut TestAppContext) {
    a_closing_picker_exposes_nothing(
        cx,
        |c, w, cx| c.toggle_emoji_picker(w, cx),
        "composer-emoji-picker",
    );
}

#[gpui::test]
fn a_closing_gif_picker_exposes_no_tiles(cx: &mut TestAppContext) {
    a_closing_picker_exposes_nothing(
        cx,
        |c, w, cx| c.toggle_gif_picker(w, cx),
        "composer-gif-picker",
    );
}

#[gpui::test]
fn a_closing_emoji_picker_is_no_tab_stop(cx: &mut TestAppContext) {
    let (view, vcx) = composer(cx);
    let before = tab_stops(vcx);
    draw(vcx);
    view.update_in(vcx, |c, w, cx| c.toggle_emoji_picker(w, cx));
    draw(vcx);
    settle(vcx);
    draw(vcx);
    assert!(tab_stops(vcx) > before, "open");
    view.update_in(vcx, |c, w, cx| c.toggle_emoji_picker(w, cx));
    draw(vcx);
    assert!(
        vcx.debug_bounds("composer-emoji-picker").is_some(),
        "still fading"
    );
    assert_eq!(tab_stops(vcx), before, "leaving");
}

// Notify menus.

/// A session that applies what the menu writes, as the app's does.
#[derive(Default)]
struct Src {
    paused_until: Option<i64>,
    prefs: ConversationPrefs,
    extras: NotifyExtras,
}

impl NotifyControls for Src {
    fn can_pause(&self) -> bool {
        true
    }
    fn paused(&self, now: i64, tz: &TimeZone) -> Option<domain::DndEnds> {
        let s = DndStatus {
            snooze_until: self.paused_until,
            ..Default::default()
        };
        dnd_ends(&s, now, tz)
    }
    fn pause(&mut self, minutes: u32, _: &mut gpui::App) {
        self.paused_until = Some(NOW + i64::from(minutes) * 60);
    }
    fn resume(&mut self, _: &mut gpui::App) {
        self.paused_until = None;
    }
    fn conversation_prefs(&self, _: &ConversationId) -> ConversationPrefs {
        self.prefs
    }
    fn set_conversation_prefs(
        &mut self,
        _: ConversationId,
        p: ConversationPrefs,
        _: &mut gpui::App,
    ) {
        self.prefs = p;
    }
    fn notify_extras(&self, _: &ConversationId) -> NotifyExtras {
        self.extras
    }
    fn set_notify_extras(&mut self, _: ConversationId, e: NotifyExtras, _: &mut gpui::App) {
        self.extras = e;
    }
    fn notify_config(&self, _: &gpui::App) -> SendLaterConfig {
        SendLaterConfig {
            presets: vec![],
            zone: TimeZone::UTC,
            clock: Clock::H24,
            server: false,
        }
    }
}

/// Hosts the menu the way the app does.
struct Host {
    menu: Option<Entity<NotifyMenu<Src>>>,
    /// Whether the last frame still drew the menu.
    drawn: Rc<Cell<bool>>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = motion::linger("menu", self.menu.as_ref(), Slide::Below, window, cx);
        self.drawn.set(menu.is_some());
        if let Some((menu, fade)) = &menu {
            menu.update(cx, |menu, cx| menu.set_fade(*fade, cx));
        }
        div()
            .size_full()
            .children(menu.map(|(menu, fade)| fade.wrap(menu)))
    }
}

struct Open<'a> {
    menu: Entity<NotifyMenu<Src>>,
    drawn: Rc<Cell<bool>>,
    vcx: &'a mut VisualTestContext,
}

fn open(cx: &mut TestAppContext, src: Src, kind: MenuKind) -> Open<'_> {
    init(cx);
    let src = cx.new(|_| src);
    let drawn = Rc::new(Cell::new(false));
    let d = drawn.clone();
    let (host, vcx) = cx.add_window_view(move |_, _| Host {
        menu: None,
        drawn: d,
    });
    let menu = host.update_in(vcx, |_, window, cx| {
        let menu = cx.new(|cx| NotifyMenu::new(src, kind, vec![], window, cx));
        cx.subscribe(&menu, |host: &mut Host, _, _: &DismissEvent, cx| {
            host.menu = None;
            cx.notify();
        })
        .detach();
        menu
    });
    host.update(vcx, |h, cx| {
        h.menu = Some(menu.clone());
        cx.notify();
    });
    draw(vcx);
    settle(vcx);
    Open { menu, drawn, vcx }
}

/// Everything the frame painted inside the element `sel`.
fn painted(vcx: &mut VisualTestContext, sel: &'static str) -> Vec<String> {
    let area = vcx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel}"));
    vcx.update(|w, _| {
        let area = area.scale(w.scale_factor());
        let mut lines: Vec<String> = w
            .painted_quads()
            .into_iter()
            .filter(|q| area.contains(&q.bounds.center()))
            .map(|q| {
                format!(
                    "quad {:?} {:?} {:?}",
                    q.bounds, q.background, q.border_color
                )
            })
            .chain(w.painted_sprites())
            .collect();
        lines.sort();
        lines
    })
}

type Pick = fn(&mut NotifyMenu<Src>, &mut Window, &mut Context<NotifyMenu<Src>>);

fn keeps_its_rows(cx: &mut TestAppContext, src: Src, kind: MenuKind, pick: Pick) {
    let Open { menu, drawn, vcx } = open(cx, src, kind);
    let before = painted(vcx, "notify-menu");
    assert!(!before.is_empty());
    menu.update_in(vcx, pick);
    draw(vcx);
    assert!(drawn.get(), "still fading");
    assert_eq!(painted(vcx, "notify-menu"), before);
    settle(vcx);
    draw(vcx);
    assert!(!drawn.get(), "gone");
    assert_no_frames(vcx);
}

fn conversation() -> MenuKind {
    MenuKind::Conversation(cid("C1"))
}

#[gpui::test]
fn muting_for_an_hour_keeps_the_leaving_rows(cx: &mut TestAppContext) {
    keeps_its_rows(cx, Src::default(), conversation(), |m, _, cx| {
        m.mute_for_hour(cx)
    });
}

#[gpui::test]
fn toggling_mute_keeps_the_leaving_rows(cx: &mut TestAppContext) {
    keeps_its_rows(cx, Src::default(), conversation(), |m, _, cx| {
        m.toggle_mute(cx)
    });
}

#[gpui::test]
fn choosing_a_level_keeps_the_leaving_check(cx: &mut TestAppContext) {
    keeps_its_rows(cx, Src::default(), conversation(), |m, _, cx| {
        m.choose_level(NotifyLevel::Nothing, cx)
    });
}

#[gpui::test]
fn pausing_keeps_the_leaving_rows(cx: &mut TestAppContext) {
    keeps_its_rows(cx, Src::default(), MenuKind::Workspace, |m, w, cx| {
        m.choose_pause(0, w, cx)
    });
}

#[gpui::test]
fn resuming_keeps_the_leaving_rows(cx: &mut TestAppContext) {
    let src = Src {
        paused_until: Some(NOW + 1800),
        ..Default::default()
    };
    keeps_its_rows(cx, src, MenuKind::Workspace, |m, _, cx| m.resume(cx));
}

#[gpui::test]
fn choosing_a_sound_keeps_the_leaving_choices(cx: &mut TestAppContext) {
    let Open { menu, vcx, .. } = open(cx, Src::default(), conversation());
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    draw(vcx);
    settle(vcx);
    let before = painted(vcx, "notify-sound-menu");
    menu.update(vcx, |m, cx| m.choose_sound(false, cx));
    draw(vcx);
    // The menu stays open, so only the submenu's own quads are compared.
    let quads = |lines: Vec<String>| -> Vec<String> {
        lines
            .into_iter()
            .filter(|l| l.starts_with("quad"))
            .collect()
    };
    assert_eq!(quads(painted(vcx, "notify-sound-menu")), quads(before));
}

#[gpui::test]
fn a_closing_menu_is_not_exposed_as_a_menu(cx: &mut TestAppContext) {
    let Open { menu, drawn, vcx } = open(cx, Src::default(), conversation());
    assert!(menu_roles(&roles(vcx)) > 1, "open");
    menu.update(vcx, |_, cx| cx.emit(DismissEvent));
    draw(vcx);
    assert!(drawn.get(), "still fading");
    assert_eq!(menu_roles(&roles(vcx)), 0, "leaving");
}

#[gpui::test]
fn a_closing_submenu_is_not_exposed_as_a_menu(cx: &mut TestAppContext) {
    let Open { menu, vcx, .. } = open(cx, Src::default(), conversation());
    let alone = menu_roles(&roles(vcx));
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    draw(vcx);
    settle(vcx);
    // The submenu and its two choices.
    assert_eq!(menu_roles(&roles(vcx)), alone + 3);
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    draw(vcx);
    assert!(vcx.debug_bounds("notify-sound-menu").is_some(), "fading");
    assert_eq!(menu_roles(&roles(vcx)), alone);
}

#[gpui::test]
fn a_submenu_is_at_its_end_when_frozen(cx: &mut TestAppContext) {
    let Open { menu, vcx, .. } = open(cx, Src::default(), conversation());
    vcx.update(|_, cx| components::set_motion(cx, components::Motion::Frozen));
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    draw(vcx);
    let first = vcx.debug_bounds("notify-sound-menu").expect("open");
    assert_no_frames(vcx);
    settle(vcx);
    assert_eq!(vcx.debug_bounds("notify-sound-menu"), Some(first));
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    draw(vcx);
    assert!(vcx.debug_bounds("notify-sound-menu").is_none());
    assert_no_frames(vcx);
}
