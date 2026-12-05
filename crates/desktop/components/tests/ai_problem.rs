//! The AI provider error card (the ErrorStates board, frame e): each problem
//! draws its own words and actions, the pull command is copied, and the
//! buttons run what the caller passed.

use std::cell::Cell;
use std::rc::Rc;

use components::ai_problem::{AiProblem, AiProblemActions, ai_problem_card};
use gpui::{
    Context, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window, div,
    prelude::*,
};

/// Counts presses of one button.
type Counter = Rc<Cell<u32>>;

struct Host {
    problem: AiProblem,
    retried: Rc<Cell<u32>>,
    settings: Rc<Cell<u32>>,
    other: Rc<Cell<u32>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let retried = self.retried.clone();
        let settings = self.settings.clone();
        let other = self.other.clone();
        let actions = AiProblemActions {
            open_settings: Some(Rc::new(move |_, _| settings.set(settings.get() + 1))),
            retry: Some(Rc::new(move |_, _| retried.set(retried.get() + 1))),
            other_model: Some(Rc::new(move |_, _| other.set(other.get() + 1))),
            check_key: None,
        };
        div()
            .size_full()
            .child(ai_problem_card("test-ai", &self.problem, actions, cx))
    }
}

fn open(
    cx: &mut TestAppContext,
    problem: AiProblem,
) -> (Counter, Counter, Counter, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let retried = Rc::new(Cell::new(0));
    let settings = Rc::new(Cell::new(0));
    let other = Rc::new(Cell::new(0));
    let host = Host {
        problem,
        retried: retried.clone(),
        settings: settings.clone(),
        other: other.clone(),
    };
    let (_view, vcx) = cx.add_window_view(move |_, _| host);
    vcx.run_until_parked();
    (retried, settings, other, vcx)
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
fn not_reachable_offers_settings_and_retry(cx: &mut TestAppContext) {
    let (retried, settings, _, vcx) = open(
        cx,
        AiProblem::NotReachable {
            provider: "Ollama".into(),
            endpoint: "localhost:11434".into(),
        },
    );
    assert!(vcx.debug_bounds("test-ai-not-reachable").is_some());
    assert!(vcx.debug_bounds("test-ai-copy").is_none());
    click(vcx, "test-ai-retry");
    click(vcx, "test-ai-settings");
    assert_eq!((retried.get(), settings.get()), (1, 1));
}

#[gpui::test]
fn model_not_installed_copies_the_pull_command(cx: &mut TestAppContext) {
    let (_, _, other, vcx) = open(
        cx,
        AiProblem::ModelNotInstalled {
            model: "llama3.1".into(),
            install_command: Some("ollama pull llama3.1".into()),
        },
    );
    assert!(vcx.debug_bounds("test-ai-model-missing").is_some());
    assert!(vcx.debug_bounds("test-ai-command").is_some());
    click(vcx, "test-ai-copy");
    let copied = vcx
        .read_from_clipboard()
        .and_then(|c| c.text())
        .unwrap_or_default();
    assert_eq!(copied, "ollama pull llama3.1");
    click(vcx, "test-ai-other-model");
    assert_eq!(other.get(), 1);
}

#[gpui::test]
fn a_model_without_a_command_shows_none(cx: &mut TestAppContext) {
    let (_, _, _, vcx) = open(
        cx,
        AiProblem::ModelNotInstalled {
            model: "qwen".into(),
            install_command: None,
        },
    );
    assert!(vcx.debug_bounds("test-ai-model-missing").is_some());
    assert!(vcx.debug_bounds("test-ai-command").is_none());
    assert!(vcx.debug_bounds("test-ai-copy").is_none());
}

#[gpui::test]
fn other_problems_offer_retry(cx: &mut TestAppContext) {
    for problem in [
        AiProblem::Unauthorized {
            provider: "LM Studio".into(),
        },
        AiProblem::Timeout {
            provider: "Ollama".into(),
        },
        AiProblem::BadResponse {
            provider: "Ollama".into(),
        },
        AiProblem::InvalidEndpoint,
    ] {
        let (retried, _, _, vcx) = open(cx, problem);
        assert!(vcx.debug_bounds("test-ai-problem").is_some());
        click(vcx, "test-ai-retry");
        assert_eq!(retried.get(), 1);
    }
}

#[test]
fn the_pull_command_is_ollamas_own() {
    assert_eq!(
        components::ai_problem::ollama_pull_command("llama3.1"),
        "ollama pull llama3.1"
    );
}

/// A card on a page with a key field: `check_key` is passed with the
/// other actions.
struct KeyHost {
    problem: AiProblem,
    settings: Counter,
    key: Counter,
}

impl Render for KeyHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.clone();
        let key = self.key.clone();
        let actions = AiProblemActions {
            open_settings: Some(Rc::new(move |_, _| settings.set(settings.get() + 1))),
            check_key: Some(Rc::new(move |_, _| key.set(key.get() + 1))),
            ..Default::default()
        };
        div()
            .size_full()
            .child(ai_problem_card("test-ai", &self.problem, actions, cx))
    }
}

fn open_with_key(
    cx: &mut TestAppContext,
    problem: AiProblem,
) -> (Counter, Counter, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let settings = Rc::new(Cell::new(0));
    let key = Rc::new(Cell::new(0));
    let host = KeyHost {
        problem,
        settings: settings.clone(),
        key: key.clone(),
    };
    let (_view, vcx) = cx.add_window_view(move |_, _| host);
    vcx.run_until_parked();
    (settings, key, vcx)
}

#[gpui::test]
fn a_refused_key_offers_check_api_key_instead_of_settings(cx: &mut TestAppContext) {
    let (settings, key, vcx) = open_with_key(
        cx,
        AiProblem::Unauthorized {
            provider: "OpenAI-compatible".into(),
        },
    );
    assert!(vcx.debug_bounds("test-ai-settings").is_none());
    click(vcx, "test-ai-check-key");
    assert_eq!((settings.get(), key.get()), (0, 1));
}

#[gpui::test]
fn check_api_key_is_only_for_a_refused_key(cx: &mut TestAppContext) {
    let (settings, key, vcx) = open_with_key(
        cx,
        AiProblem::NotReachable {
            provider: "Ollama".into(),
            endpoint: "localhost:11434".into(),
        },
    );
    assert!(vcx.debug_bounds("test-ai-check-key").is_none());
    click(vcx, "test-ai-settings");
    assert_eq!((settings.get(), key.get()), (1, 0));
}
