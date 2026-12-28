//! First-run screens around the sign-in: Welcome, the provider picker, the
//! first-sync progress and the tour, against a fake `SignIn`.

use crate::common::{Mode, advance, assert_no_frames, past_base};
use std::cell::RefCell;
use std::rc::Rc;

use components::onboarding::{
    Onboarding, OnboardingEvent, OnboardingStep, ProviderCard, SyncProgress, WorkspaceSync,
};
use components::sign_in::{
    HostConfirm, HostWindow, ProviderLogo, SignIn, SignInError, SignInField, SignInFieldKind,
    SignInInsets, SignInOption, SignInResult, SignInScreen, SignInText, Step,
};
use components::tour::{Tour, TourEvent, TourKeys, TourLayout};
use components::workspace_picker::RefreshStep;
use futures::channel::mpsc::UnboundedSender;
use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use settings::WorkspaceKey;
use sign_in::{Rect, overlay_bounds};

struct Fake;

impl SignIn for Fake {
    fn provider_name(&self) -> String {
        "Example".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec!["Unofficial client.".into()]
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "window".into(),
            label: "Sign in".into(),
            fields: vec![],
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        _: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        components::sign_in::host_ready(Ok(SignInResult::Workspaces(Vec::new())))
    }
    fn sign_out(&self, _: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

type Events = Rc<RefCell<Vec<OnboardingEvent>>>;

fn setup(cx: &mut TestAppContext) -> (gpui::Entity<Onboarding>, Events, &mut VisualTestContext) {
    setup_with(cx, Rc::new(Fake), false)
}

/// A provider whose sign-in never answers: the screen stays in `Step::Waiting`.
struct Waiting;

impl SignIn for Waiting {
    fn provider_name(&self) -> String {
        "Example".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "window".into(),
            label: "Sign in".into(),
            fields: vec![],
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        _: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        Box::pin(futures::future::pending())
    }
    fn sign_out(&self, _: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

/// A provider with a manual option whose browser sign-in never answers.
struct WaitingManual;

impl SignIn for WaitingManual {
    fn provider_name(&self) -> String {
        "Example".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![
            SignInOption {
                id: "window".into(),
                label: "Sign in".into(),
                fields: vec![],
                help: None,
                copy: None,
            },
            SignInOption {
                id: "paste".into(),
                label: "Paste a token".into(),
                fields: vec![components::sign_in::SignInField {
                    id: "token".into(),
                    label: "Token".into(),
                    kind: components::sign_in::SignInFieldKind::Secret,
                }],
                help: None,
                copy: None,
            },
        ]
    }
    fn manual_option(&self) -> Option<String> {
        Some("paste".into())
    }
    fn run(
        &self,
        option: &str,
        _: Vec<(String, String)>,
        _: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        if option == "window" {
            Box::pin(futures::future::pending())
        } else {
            components::sign_in::host_ready(Ok(SignInResult::Workspaces(Vec::new())))
        }
    }
    fn sign_out(&self, _: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

fn setup_with(
    cx: &mut TestAppContext,
    signin: Rc<dyn SignIn>,
    added: bool,
) -> (gpui::Entity<Onboarding>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_motion(cx, components::Motion::Frozen);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let screen = cx.new(|cx| SignInScreen::new(signin, cx));
        let providers = vec![ProviderCard {
            name: "Example".into(),
            description: None,
            capabilities: &[],
            logo: None,
        }];
        let mut ob = Onboarding::new(providers, screen, cx);
        if added {
            ob = ob.for_added_workspace();
        }
        window.focus(&ob.focus_handle_for(cx), cx);
        ob
    });
    let events: Events = Rc::default();
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &OnboardingEvent, _| {
            sink.borrow_mut().push(ev.clone())
        })
        .detach()
    });
    (view, events, cx)
}

fn step(view: &gpui::Entity<Onboarding>, cx: &mut VisualTestContext) -> OnboardingStep {
    view.read_with(cx, |o, _| o.step())
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} painted"))
        .center();
    cx.simulate_click(at, Modifiers::none());
}

#[gpui::test]
async fn screens_come_in_order_welcome_provider_then_sign_in(cx: &mut TestAppContext) {
    let (view, events, cx) = setup(cx);
    assert_eq!(step(&view, cx), OnboardingStep::Welcome);
    click(cx, "onboarding-next");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
    click(cx, "onboarding-next");
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
    assert_eq!(*events.borrow(), vec![OnboardingEvent::ProviderChosen(0)]);
    // The consent screen of the provider's sign-in is what shows now.
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("sign-in-opt-window").is_some());
}

#[gpui::test]
async fn back_returns_one_screen(cx: &mut TestAppContext) {
    let (view, _, cx) = setup(cx);
    click(cx, "onboarding-next");
    click(cx, "onboarding-next");
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
    click(cx, "onboarding-back");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
    click(cx, "onboarding-back");
    assert_eq!(step(&view, cx), OnboardingStep::Welcome);
}

#[gpui::test]
async fn enter_goes_on_and_escape_goes_back(cx: &mut TestAppContext) {
    let (view, events, cx) = setup(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
    cx.simulate_keystrokes("escape");
    assert_eq!(step(&view, cx), OnboardingStep::Welcome);
    cx.simulate_keystrokes("enter enter");
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
    assert_eq!(*events.borrow(), vec![OnboardingEvent::ProviderChosen(0)]);
    // Escape on the consent screen goes back to the provider picker.
    cx.simulate_keystrokes("escape");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
}

#[gpui::test]
async fn first_sync_finishes_only_when_every_workspace_is_done(cx: &mut TestAppContext) {
    let (view, events, cx) = setup(cx);
    view.update(cx, |o, cx| {
        o.start_first_sync(
            vec![WorkspaceSync {
                key: "a/1".into(),
                name: "One".into(),
                progress: SyncProgress::default(),
            }],
            cx,
        )
    });
    assert_eq!(step(&view, cx), OnboardingStep::FirstSync);
    let started = view.read_with(cx, |o, _| o.workspaces()[0].progress.percent());
    assert_eq!(started, 0);
    // Open Parla does nothing while the sync runs.
    cx.simulate_keystrokes("enter");
    assert!(events.borrow().is_empty());

    let ws = |progress: SyncProgress| {
        vec![WorkspaceSync {
            key: "a/1".into(),
            name: "One".into(),
            progress,
        }]
    };
    view.update(cx, |o, cx| {
        o.set_sync(
            ws(SyncProgress {
                store_ready: true,
                directory: Some((3, 2)),
                catch_up: Some((1, 4)),
                failed: false,
            }),
            cx,
        )
    });
    let mid = view.read_with(cx, |o, _| o.workspaces()[0].progress.percent());
    assert!(mid > started && mid < 100, "{mid}");
    assert!(!view.read_with(cx, |o, _| o.can_finish()));

    view.update(cx, |o, cx| {
        o.set_sync(
            ws(SyncProgress {
                store_ready: true,
                directory: Some((3, 2)),
                catch_up: Some((4, 4)),
                failed: false,
            }),
            cx,
        )
    });
    assert_eq!(
        view.read_with(cx, |o, _| o.workspaces()[0].progress.percent()),
        100
    );
    assert!(view.read_with(cx, |o, _| o.can_finish()));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("first-sync-open").is_some());
    cx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), vec![OnboardingEvent::Finished]);
}

fn tour(cx: &mut TestAppContext) -> (gpui::Entity<Tour>, Rc<RefCell<u32>>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let t = Tour::new(TourLayout::default(), cx);
        window.focus(&t.focus_handle_for(), cx);
        t
    });
    let dismissed = Rc::new(RefCell::new(0));
    let sink = dismissed.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &TourEvent, _| match ev {
            TourEvent::Dismissed => *sink.borrow_mut() += 1,
        })
        .detach()
    });
    (view, dismissed, cx)
}

#[gpui::test]
async fn tour_steps_through_its_tips_and_finishes(cx: &mut TestAppContext) {
    let (view, dismissed, cx) = tour(cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("tour-coach").is_some());
    let total = view.read_with(cx, |t, _| t.tips());
    assert!(total >= 2);
    click(cx, "tour-next");
    assert_eq!(view.read_with(cx, |t, _| t.tip()), 1);
    click(cx, "tour-back");
    assert_eq!(view.read_with(cx, |t, _| t.tip()), 0);
    for _ in 0..total {
        cx.simulate_keystrokes("enter");
    }
    assert_eq!(*dismissed.borrow(), 1, "the last Next ends the tour");
}

#[gpui::test]
async fn tour_tip_draws_its_shortcuts_as_key_caps(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, cx) = cx.add_window_view(|window, cx| {
        let t = Tour::new(TourLayout::default(), cx).with_keys(TourKeys {
            workspace_first: "\u{2318}1".into(),
            workspace_last: "\u{2318}9".into(),
            switcher: "\u{2318}K".into(),
            shortcuts: "\u{2318}/".into(),
        });
        window.focus(&t.focus_handle_for(), cx);
        t
    });
    click(cx, "tour-next");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("tour-key-0").is_some());
    assert!(cx.debug_bounds("tour-key-1").is_some());
}

fn spot_left(vcx: &mut VisualTestContext) -> (gpui::Pixels, gpui::Pixels) {
    let spot = vcx.debug_bounds("tour-spotlight").expect("spotlight");
    let card = vcx.debug_bounds("tour-coach").expect("coach card");
    (spot.origin.x, card.origin.x)
}

/// Next moves the spotlight and the card to the next spot over `base`, or at
/// once when motion holds still.
fn tour_moves(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let (view, _dismissed, vcx) = tour(cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_no_frames(vcx);
    let from = spot_left(vcx);
    view.update(vcx, |t, cx| t.next(cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let first = spot_left(vcx);
    advance(vcx, past_base());
    let to = spot_left(vcx);
    assert_ne!(from.0, to.0, "the rail tip is elsewhere");
    if mode == Mode::Live {
        assert_eq!(first, from, "starts where it was");
    } else {
        assert_eq!(first, to, "there at once");
    }
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_tour_moves_to_the_next_spot(cx: &mut TestAppContext) {
    tour_moves(cx, Mode::Live);
}

#[gpui::test]
fn the_tour_moves_to_the_next_spot_reduced(cx: &mut TestAppContext) {
    tour_moves(cx, Mode::Reduced);
}

#[gpui::test]
fn the_tour_moves_to_the_next_spot_frozen(cx: &mut TestAppContext) {
    tour_moves(cx, Mode::Frozen);
}

/// The card starts a move from exactly where it was drawn, also when the tip
/// it leaves or goes to is centred (its height is the card's own).
#[gpui::test]
fn the_card_moves_to_and_from_a_centred_tip_without_a_jump(cx: &mut TestAppContext) {
    let (view, _dismissed, vcx) = tour(cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let card = |vcx: &mut VisualTestContext| vcx.debug_bounds("tour-coach").expect("card").origin;
    view.update(vcx, |t, cx| t.next(cx));
    advance(vcx, past_base());
    for back in [false, true] {
        let from = card(vcx);
        view.update(vcx, |t, cx| if back { t.back(cx) } else { t.next(cx) });
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let first = card(vcx);
        assert!(
            (first.x - from.x).abs() <= gpui::px(1.0) && (first.y - from.y).abs() <= gpui::px(1.0),
            "back {back}: starts at {first:?}, was at {from:?}"
        );
        advance(vcx, past_base());
        assert_ne!(card(vcx), from);
        assert_no_frames(vcx);
    }
}

#[gpui::test]
async fn tour_shows_the_stepper_and_a_capped_spotlight(cx: &mut TestAppContext) {
    let (_, _, cx) = tour(cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("tour-stepper").is_some());
    // The rail tip rings the workspace stack, not the whole rail.
    click(cx, "tour-next");
    // The ring travels to the rail; measure it where it comes to rest.
    advance(cx, past_base());
    let spot = cx.debug_bounds("tour-spotlight").expect("spotlight drawn");
    assert!(spot.size.height <= themes::metrics::LAYOUT_TOUR_SPOTLIGHT_HEIGHT);
}

#[gpui::test]
async fn tour_can_be_skipped(cx: &mut TestAppContext) {
    let (_, dismissed, cx) = tour(cx);
    click(cx, "tour-skip");
    assert_eq!(*dismissed.borrow(), 1);
}

#[gpui::test]
async fn escape_skips_the_tour(cx: &mut TestAppContext) {
    let (_, dismissed, cx) = tour(cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(*dismissed.borrow(), 1);
}

#[gpui::test]
async fn language_select_sets_the_language_on_welcome(cx: &mut TestAppContext) {
    let (view, events, cx) = setup(cx);
    // Closed: only the trigger.
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("onboarding-language").is_some());
    assert!(cx.debug_bounds("onboarding-language-list").is_none());
    click(cx, "onboarding-language");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("onboarding-language-list").is_some());
    assert!(cx.debug_bounds("onboarding-language-system").is_some());
    click(cx, "onboarding-language-es");
    assert_eq!(
        *events.borrow(),
        vec![OnboardingEvent::LanguageChosen(
            settings::LocaleSetting::Code("es".into())
        )]
    );
    assert_eq!(
        view.read_with(cx, |o, _| o.language().clone()),
        settings::LocaleSetting::Code("es".into())
    );
    // The list closed on the pick, and the step did not move.
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("onboarding-language-list").is_none());
    assert_eq!(step(&view, cx), OnboardingStep::Welcome);
}

#[gpui::test]
async fn language_select_is_also_on_the_provider_step(cx: &mut TestAppContext) {
    let (_view, _, cx) = setup(cx);
    click(cx, "onboarding-next");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("onboarding-language").is_some());
}

#[gpui::test]
async fn enter_pushes_the_provider_page_and_focuses_it(cx: &mut TestAppContext) {
    let (view, _, cx) = setup(cx);
    let welcome = view.read_with(cx, |o, _| o.welcome_page().clone());
    let welcome_focus = welcome.read_with(cx, |p, _| p.focus_handle_for());
    assert!(cx.update(|window, _| welcome_focus.is_focused(window)));
    cx.simulate_keystrokes("enter");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let provider = view.read_with(cx, |o, _| o.provider_page().clone());
    let provider_focus = provider.read_with(cx, |p, _| p.focus_handle_for());
    assert!(
        cx.update(|window, _| provider_focus.is_focused(window)),
        "the pushed page takes the focus"
    );
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("onboarding-page-provider").is_some());
    assert!(cx.debug_bounds("onboarding-page-welcome").is_none());
    for key in [
        "onboarding-key-left",
        "onboarding-key-right",
        "onboarding-key-return",
    ] {
        assert!(cx.debug_bounds(key).is_some(), "{key}");
    }
}

#[gpui::test]
async fn the_provider_hint_stays_clear_of_the_key_chips_in_a_narrow_window(
    cx: &mut TestAppContext,
) {
    let (_view, _, cx) = setup(cx);
    cx.simulate_keystrokes("enter");
    cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(700.0)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let hint = cx
        .debug_bounds("onboarding-provider-later")
        .expect("the hint renders");
    let keys = cx
        .debug_bounds("onboarding-key-left")
        .expect("the key chips render");
    assert!(
        hint.right() <= keys.left(),
        "the hint ({:?}) overlaps the key chips ({:?})",
        hint,
        keys
    );
}

#[gpui::test]
async fn escape_pops_the_provider_page(cx: &mut TestAppContext) {
    let (view, _, cx) = setup(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
    cx.simulate_keystrokes("escape");
    assert_eq!(step(&view, cx), OnboardingStep::Welcome);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let welcome = view.read_with(cx, |o, _| o.welcome_page().clone());
    let welcome_focus = welcome.read_with(cx, |p, _| p.focus_handle_for());
    assert!(cx.update(|window, _| welcome_focus.is_focused(window)));
}

#[gpui::test]
async fn escape_on_welcome_dismisses(cx: &mut TestAppContext) {
    let (_, events, cx) = setup(cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(*events.borrow(), vec![OnboardingEvent::Dismissed]);
}

#[gpui::test]
async fn escape_while_the_sign_in_runs_does_nothing(cx: &mut TestAppContext) {
    let (view, _, cx) = setup_with(cx, Rc::new(Waiting), false);
    cx.simulate_keystrokes("enter enter");
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
    let screen = view.read_with(cx, |o, _| o.sign_in().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    assert!(matches!(
        screen.read_with(cx, |s, _| s.step().clone()),
        Step::Waiting
    ));
    cx.simulate_keystrokes("escape");
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
}

#[gpui::test]
async fn the_running_sign_in_keeps_the_stepper_and_the_side_panel(cx: &mut TestAppContext) {
    let (view, _, cx) = setup_with(cx, Rc::new(Waiting), false);
    cx.simulate_keystrokes("enter enter");
    let screen = view.read_with(cx, |o, _| o.sign_in().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("onboarding-sign-in-header").is_some());
    assert!(cx.debug_bounds("onboarding-stepper").is_some());
    assert!(cx.debug_bounds("sign-in-aside").is_some());
    assert!(cx.debug_bounds("sign-in-browser-bar").is_some());
    assert!(cx.debug_bounds("sign-in-browser-note").is_some());
}

#[gpui::test]
async fn the_sign_in_header_back_button_hugs_its_label(cx: &mut TestAppContext) {
    let (view, _, cx) = setup_with(cx, Rc::new(Waiting), false);
    cx.simulate_keystrokes("enter enter");
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let header = cx.debug_bounds("onboarding-sign-in-header").unwrap();
    let back = cx.debug_bounds("onboarding-back").unwrap();
    // A compact button at the leading edge, not a bar across the left half.
    assert!(
        back.size.width < header.size.width / 4.0,
        "back {:?} in header {:?}",
        back.size,
        header.size
    );
}

#[gpui::test]
async fn back_from_the_provider_page_returns_to_the_provider(cx: &mut TestAppContext) {
    let (view, _, cx) = setup_with(cx, Rc::new(Waiting), false);
    cx.simulate_keystrokes("enter enter");
    let screen = view.read_with(cx, |o, _| o.sign_in().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    click(cx, "sign-in-aside-back");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
    assert_eq!(screen.read_with(cx, |s, _| s.step().clone()), Step::Options);
}

#[gpui::test]
async fn enter_manually_from_the_provider_page_opens_the_form(cx: &mut TestAppContext) {
    let (view, _, cx) = setup_with(cx, Rc::new(WaitingManual), false);
    cx.simulate_keystrokes("enter enter");
    let screen = view.read_with(cx, |o, _| o.sign_in().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let at = cx
        .debug_bounds("sign-in-aside-manual")
        .expect("manual button drawn")
        .center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        screen.read_with(cx, |s, _| s.step().clone()),
        Step::Form("paste".into())
    );
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
}

#[gpui::test]
async fn the_added_workspace_flow_has_four_steps(cx: &mut TestAppContext) {
    let (view, _, cx) = setup_with(cx, Rc::new(Fake), true);
    assert_eq!(view.read_with(cx, |o, _| o.steps()), 4);
    assert_eq!(components::onboarding::ADDED_STEPS, 4);
}

#[gpui::test]
async fn one_page_is_drawn_and_no_timer_runs_once_the_transition_ends(cx: &mut TestAppContext) {
    let (view, _, cx) = setup(cx);
    // A frozen-motion push is immediate: the old page is gone at once.
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("onboarding-page-provider").is_some());
    assert!(cx.debug_bounds("onboarding-page-welcome").is_none());
    // Nothing is left to animate or time: parking again does not move the clock.
    cx.run_until_parked();
    let now = cx.executor().now();
    cx.run_until_parked();
    assert_eq!(cx.executor().now(), now, "no timer is pending");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
}

#[gpui::test]
async fn an_animated_push_settles_to_one_page(cx: &mut TestAppContext) {
    let (view, _, cx) = setup(cx);
    cx.update(|_, cx| components::set_motion(cx, components::Motion::Live));
    cx.simulate_keystrokes("enter");
    // Draw to start the clock, then run the animation to its end.
    cx.update(|window, cx| window.draw(cx).clear(cx));
    for _ in 0..2 {
        cx.executor()
            .advance_clock(themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1));
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert!(cx.debug_bounds("onboarding-page-provider").is_some());
    assert!(
        cx.debug_bounds("onboarding-page-welcome").is_none(),
        "the old page unmounts when the transition ends"
    );
    let now = cx.executor().now();
    cx.run_until_parked();
    assert_eq!(cx.executor().now(), now, "no timer after the transition");
    assert_eq!(step(&view, cx), OnboardingStep::Provider);
}

#[gpui::test]
async fn the_welcome_footer_links_open_privacy_and_the_licence(cx: &mut TestAppContext) {
    let (_view, _, cx) = setup(cx);
    click(cx, "onboarding-privacy");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some(components::onboarding::PRIVACY_URL)
    );
    click(cx, "onboarding-licence");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some(components::onboarding::LICENCE_URL)
    );
}

#[gpui::test]
async fn the_provider_footer_has_the_same_links(cx: &mut TestAppContext) {
    let (_view, _, cx) = setup(cx);
    click(cx, "onboarding-next");
    click(cx, "onboarding-privacy");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some(components::onboarding::PRIVACY_URL)
    );
}

#[gpui::test]
async fn provider_cards_fill_three_fluid_columns(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_motion(cx, components::Motion::Frozen);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let screen = cx.new(|cx| SignInScreen::new(Rc::new(Fake), cx));
        let card = |name: &str| ProviderCard {
            name: name.into(),
            description: Some("Chats and threads".into()),
            capabilities: &[components::sign_in::Capability::Messages],
            logo: None,
        };
        let providers = vec![card("One"), card("Two"), card("Three"), card("Four")];
        let ob = Onboarding::new(providers, screen, cx);
        window.focus(&ob.focus_handle_for(cx), cx);
        ob
    });
    view.update(cx, |ob, cx| ob.next(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let grid = cx.debug_bounds("provider-cards").expect("the card grid");
    let one = cx.debug_bounds("provider-card-0").expect("the first card");
    let two = cx.debug_bounds("provider-card-1").expect("the second card");
    let four = cx.debug_bounds("provider-card-3").expect("the fourth card");
    let width = one.size.width.as_f32();
    assert!(
        (width - two.size.width.as_f32()).abs() < 1.0,
        "every column is equal"
    );
    let expected = grid.size.width.as_f32() - 2.0 * themes::metrics::SPACE_5.as_f32();
    assert!(
        (width * 3.0 - expected).abs() < 3.0,
        "three columns fill the grid: {width} each in {}",
        grid.size.width.as_f32()
    );
    assert!(
        four.origin.y > one.origin.y,
        "the fourth card starts a second row"
    );
}

/// A provider window host: places its window from the insets the screen
/// reports, the way a provider does, and records the frame.
#[derive(Default)]
struct WebHost {
    insets: std::cell::Cell<SignInInsets>,
    frame: std::cell::Cell<Option<Rect>>,
}

impl SignIn for WebHost {
    fn provider_name(&self) -> String {
        "Example".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<SignInOption> {
        Waiting.options()
    }
    fn run(
        &self,
        option: &str,
        values: Vec<(String, String)>,
        progress: UnboundedSender<RefreshStep>,
        host: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        Waiting.run(option, values, progress, host)
    }
    fn set_window_insets(&self, insets: SignInInsets) {
        self.insets.set(insets);
    }
    fn layout_window(&self, window: &dyn HostWindow) {
        // The test window has no titlebar strip above the page.
        self.frame
            .set(Some(overlay_bounds(window.size(), 0.0, self.insets.get())));
    }
    fn sign_out(&self, ws: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        Waiting.sign_out(ws)
    }
}

#[gpui::test]
async fn the_provider_window_covers_exactly_its_pane_also_after_a_resize(cx: &mut TestAppContext) {
    let host = Rc::new(WebHost::default());
    let (view, _, cx) = setup_with(cx, host.clone(), false);
    cx.simulate_keystrokes("enter enter");
    let screen = view.read_with(cx, |o, _| o.sign_in().clone());
    screen.update_in(cx, |s, window, cx| s.choose("window", window, cx));
    cx.run_until_parked();
    for size in [(1100.0, 700.0), (900.0, 560.0)] {
        cx.simulate_resize(gpui::size(gpui::px(size.0), gpui::px(size.1)));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let pane = cx.debug_bounds("sign-in-browser-pane").expect("pane drawn");
        let frame = host.frame.get().expect("window laid out");
        assert_eq!(
            (frame.x, frame.y, frame.w, frame.h),
            (
                pane.left().as_f32(),
                pane.top().as_f32(),
                pane.size.width.as_f32(),
                pane.size.height.as_f32()
            ),
            "at {size:?}"
        );
        let aside = cx.debug_bounds("sign-in-aside").expect("side panel");
        assert!(aside.right().as_f32() <= frame.x, "side panel covered");
    }
}

/// A card shows its provider's logo; without one it falls back to initials.
#[gpui::test]
fn provider_card_shows_the_logo_or_initials(cx: &mut TestAppContext) {
    const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'/>";
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_motion(cx, components::Motion::Frozen);
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let screen = cx.new(|cx| SignInScreen::new(Rc::new(Fake), cx));
        let card = |logo| ProviderCard {
            name: "Example".into(),
            description: None,
            capabilities: &[],
            logo,
        };
        let providers = vec![
            card(Some(ProviderLogo::Svg(SVG))),
            card(Some(ProviderLogo::Parla)),
            card(None),
        ];
        let ob = Onboarding::new(providers, screen, cx);
        window.focus(&ob.focus_handle_for(cx), cx);
        ob
    });
    view.update(cx, |ob, cx| ob.next(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    for mark in ["provider-logo-0", "provider-logo-1", "provider-initials-2"] {
        assert!(cx.debug_bounds(mark).is_some(), "{mark} is drawn");
    }
    assert!(cx.debug_bounds("provider-initials-0").is_none());
    assert!(cx.debug_bounds("provider-logo-2").is_none());
}

/// A provider that asks for an address and signs in on another host.
struct Elsewhere;

impl SignIn for Elsewhere {
    fn provider_name(&self) -> String {
        "Example".into()
    }
    fn notice(&self) -> Vec<SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: "server".into(),
            label: "Sign in".into(),
            fields: vec![SignInField {
                id: "address".into(),
                label: "Server address".into(),
                kind: SignInFieldKind::Url,
            }],
            help: None,
            copy: None,
        }]
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        _: UnboundedSender<RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<Result<SignInResult, SignInError>> {
        components::sign_in::host_ready(Ok(SignInResult::ConfirmHost(HostConfirm {
            typed: "chat.example.org".into(),
            host: "id.example.net".into(),
            proceed: Box::new(|| Box::pin(std::future::pending())),
        })))
    }
    fn sign_out(&self, _: &WorkspaceKey) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

#[gpui::test]
async fn back_from_the_other_host_keeps_the_address(cx: &mut TestAppContext) {
    let (view, _, cx) = setup_with(cx, Rc::new(Elsewhere), false);
    cx.simulate_keystrokes("enter enter");
    let screen = view.read_with(cx, |o, _| o.sign_in().clone());
    screen.update_in(cx, |s, window, cx| {
        s.choose("server", window, cx);
        s.set_field("address", "chat.example.org", cx);
        s.submit(window, cx);
    });
    cx.run_until_parked();
    view.update(cx, |o, cx| o.back(cx));
    cx.run_until_parked();
    assert_eq!(step(&view, cx), OnboardingStep::SignIn);
    assert_eq!(
        screen.read_with(cx, |s, _| s.step().clone()),
        Step::Form("server".into())
    );
    cx.simulate_input("x");
    assert_eq!(
        screen.read_with(cx, |s, cx| s.field_value("address", cx)),
        "chat.example.orgx",
        "the field has the focus"
    );
}
