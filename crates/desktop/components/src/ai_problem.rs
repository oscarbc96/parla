//! The AI provider error card (the ErrorStates board, frame e): what went
//! wrong talking to the model server and the one action that fixes it.
//! "Not reachable" offers AI settings and Retry; "model not installed" shows
//! the install command with a copy button and offers another model; the
//! other failures offer Retry. The Settings page's Test connection result
//! uses it now, and catch-up and Ask will.

use std::rc::Rc;

use gpui::{App, Div, SharedString, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{ButtonKind, button, compact, on_activate_app};
use crate::icon::{Icon, IconName};

/// What went wrong, with the names the card shows. `provider` is the server's
/// display name (Ollama, LM Studio).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiProblem {
    /// Nothing answered at `endpoint`.
    NotReachable {
        provider: SharedString,
        endpoint: SharedString,
    },
    /// The server does not have `model`; `install_command` installs it when
    /// the server has a command for that (Ollama's `ollama pull`).
    ModelNotInstalled {
        model: SharedString,
        install_command: Option<SharedString>,
    },
    /// The server refused the key.
    Unauthorized { provider: SharedString },
    /// The server took too long.
    Timeout { provider: SharedString },
    /// The server's answer could not be read.
    BadResponse { provider: SharedString },
    /// The provider asked Parla to slow down; `retry_after_secs` is how
    /// long it said to wait, when it said.
    RateLimited {
        provider: SharedString,
        retry_after_secs: Option<u64>,
    },
    /// The account's credit or quota with the provider is spent.
    QuotaExceeded { provider: SharedString },
    /// The endpoint is not an `http` or `https` address.
    InvalidEndpoint,
    /// AI features are switched off in Settings › AI.
    Off,
    /// AI is on but the workspace has not opted in.
    NotOptedIn,
    /// AI is on but no chat model is chosen.
    NoModel,
}

/// The command that installs `model` with Ollama.
pub fn ollama_pull_command(model: &str) -> String {
    ["ollama", "pull", model].join(" ")
}

/// A click handler of the card.
pub type AiAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the card's buttons do; a `None` button is not drawn.
#[derive(Clone, Default)]
pub struct AiProblemActions {
    /// Opens Settings › AI (not drawn on that page itself).
    pub open_settings: Option<AiAction>,
    pub retry: Option<AiAction>,
    /// Lets the user pick another model ("model not installed").
    pub other_model: Option<AiAction>,
    /// Goes to the API key field ("refused the key", on a page that has
    /// one); drawn instead of `open_settings` for that problem only.
    pub check_key: Option<AiAction>,
}

/// The card. `id` prefixes the debug selectors and element ids:
/// `<id>-problem`, `<id>-not-reachable` or `<id>-model-missing`,
/// `<id>-command`, `<id>-copy`, `<id>-settings`, `<id>-check-key`, `<id>-retry`,
/// `<id>-other-model`.
pub fn ai_problem_card(id: &str, problem: &AiProblem, actions: AiProblemActions, cx: &App) -> Div {
    let l = i18n::gpui::localizer(cx);
    let theme = cx.theme();
    let colors = *theme.colors();
    let tokens = parla_tokens(theme);
    let status = *theme.status();
    let id: SharedString = id.to_owned().into();

    let (kind, icon, warn, title, body) = match problem {
        AiProblem::NotReachable { provider, endpoint } => (
            "not-reachable",
            IconName::Server,
            false,
            t!(
                l,
                "ai-problem-not-reachable-title",
                provider = provider.to_string()
            ),
            t!(
                l,
                "ai-problem-not-reachable-body",
                provider = provider.to_string(),
                endpoint = endpoint.to_string()
            ),
        ),
        AiProblem::ModelNotInstalled { model, .. } => (
            "model-missing",
            IconName::Download,
            true,
            t!(
                l,
                "ai-problem-model-missing-title",
                model = model.to_string()
            ),
            t!(l, "ai-problem-model-missing-body"),
        ),
        AiProblem::Unauthorized { provider } => (
            "unauthorized",
            IconName::Shield,
            false,
            t!(
                l,
                "ai-problem-unauthorized-title",
                provider = provider.to_string()
            ),
            t!(l, "ai-problem-unauthorized-body"),
        ),
        AiProblem::Timeout { provider } => (
            "timeout",
            IconName::Server,
            true,
            t!(
                l,
                "ai-problem-timeout-title",
                provider = provider.to_string()
            ),
            t!(l, "ai-problem-timeout-body"),
        ),
        AiProblem::BadResponse { provider } => (
            "bad-response",
            IconName::Server,
            false,
            t!(
                l,
                "ai-problem-bad-response-title",
                provider = provider.to_string()
            ),
            t!(l, "ai-problem-bad-response-body"),
        ),
        AiProblem::RateLimited {
            provider,
            retry_after_secs,
        } => (
            "rate-limited",
            IconName::Clock,
            true,
            t!(
                l,
                "ai-problem-rate-limited-title",
                provider = provider.to_string()
            ),
            match retry_after_secs {
                Some(secs) => t!(l, "ai-problem-rate-limited-body-wait", seconds = *secs),
                None => t!(l, "ai-problem-rate-limited-body"),
            },
        ),
        AiProblem::QuotaExceeded { provider } => (
            "quota",
            IconName::Shield,
            false,
            t!(l, "ai-problem-quota-title", provider = provider.to_string()),
            t!(l, "ai-problem-quota-body", provider = provider.to_string()),
        ),
        AiProblem::InvalidEndpoint => (
            "invalid-endpoint",
            IconName::Link,
            false,
            t!(l, "ai-problem-invalid-endpoint-title"),
            t!(l, "ai-problem-invalid-endpoint-body"),
        ),
        AiProblem::Off => (
            "off",
            IconName::Zap,
            true,
            t!(l, "ai-problem-off-title"),
            t!(l, "ai-problem-off-body"),
        ),
        AiProblem::NotOptedIn => (
            "not-opted-in",
            IconName::Zap,
            true,
            t!(l, "ai-problem-not-opted-in-title"),
            t!(l, "ai-problem-not-opted-in-body"),
        ),
        AiProblem::NoModel => (
            "no-model",
            IconName::Zap,
            true,
            t!(l, "ai-problem-no-model-title"),
            t!(l, "ai-problem-no-model-body"),
        ),
    };
    let (tile_bg, tile_fg) = if warn {
        (tokens.warning_soft, status.warning)
    } else {
        (tokens.danger_soft, status.error)
    };

    let command = match problem {
        AiProblem::ModelNotInstalled {
            install_command: Some(command),
            ..
        } => {
            let copied = command.clone();
            let copy_id = SharedString::from(format!("{id}-copy"));
            let copy = crate::copy_feedback::copy_icon_button(
                copy_id,
                // The command is in the key: the mark stays with what it copied.
                SharedString::from(format!("{id}-copy:{command}")),
                t!(l, "ai-problem-copy-command").into_owned(),
                crate::controls::IconButtonSize::Large,
                theme,
                cx,
                move |_| Some(gpui::ClipboardItem::new_string(copied.to_string())),
            )
            .debug_selector({
                let id = id.clone();
                move || format!("{id}-copy")
            });
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .mt(metrics::SPACE_3)
                    .child(
                        div()
                            .debug_selector({
                                let id = id.clone();
                                move || format!("{id}-command")
                            })
                            .flex_1()
                            .min_w_0()
                            .px(metrics::SPACE_4)
                            .py(metrics::SPACE_2)
                            .rounded(metrics::radius_sm())
                            .border(metrics::border_width_hairline())
                            .border_color(tokens.code_border)
                            .bg(colors.editor_background)
                            .font_family(crate::live_settings::code_font(cx))
                            .text_size(metrics::font_size_xs())
                            .text_color(colors.text)
                            .child(command.clone()),
                    )
                    .child(copy),
            )
        }
        _ => None,
    };

    let action = |suffix: &str, label: String, kind: ButtonKind, f: &AiAction| {
        let f = f.clone();
        let selector = format!("{id}-{suffix}");
        on_activate_app(
            compact(button(
                SharedString::from(selector.clone()),
                label,
                kind,
                true,
                &colors,
            ))
            .debug_selector(move || selector.clone()),
            move |window, cx| f(window, cx),
        )
    };
    let mut buttons = div()
        .flex()
        .justify_end()
        .gap(metrics::SPACE_3)
        .mt(metrics::SPACE_4);
    let mut any = false;
    let check_key = actions
        .check_key
        .as_ref()
        .filter(|_| matches!(problem, AiProblem::Unauthorized { .. }));
    if let Some(f) = check_key {
        buttons = buttons.child(action(
            "check-key",
            t!(l, "ai-problem-check-key").into_owned(),
            ButtonKind::Secondary,
            f,
        ));
        any = true;
    } else if let Some(f) = &actions.open_settings
        && !matches!(problem, AiProblem::ModelNotInstalled { .. })
    {
        buttons = buttons.child(action(
            "settings",
            t!(l, "ai-problem-open-settings").into_owned(),
            ButtonKind::Secondary,
            f,
        ));
        any = true;
    }
    if let (Some(f), AiProblem::ModelNotInstalled { .. }) = (&actions.other_model, problem) {
        buttons = buttons.child(action(
            "other-model",
            t!(l, "ai-problem-other-model").into_owned(),
            ButtonKind::Secondary,
            f,
        ));
        any = true;
    }
    if let Some(f) = &actions.retry
        && !matches!(problem, AiProblem::ModelNotInstalled { .. })
    {
        buttons = buttons.child(action(
            "retry",
            t!(l, "ai-problem-retry").into_owned(),
            ButtonKind::Primary,
            f,
        ));
        any = true;
    }

    let kind_selector = format!("{id}-{kind}");
    let card_selector = format!("{id}-problem");
    div()
        .debug_selector(move || card_selector.clone())
        .flex()
        .flex_col()
        .w_full()
        .max_w(metrics::LAYOUT_DIALOG_SM)
        .px(metrics::SPACE_6)
        .py(metrics::SPACE_5)
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .child(
            div()
                .debug_selector(move || kind_selector.clone())
                .flex()
                .gap(metrics::SPACE_5)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(metrics::LAYOUT_ICON_TILE)
                        .rounded(metrics::radius_md())
                        .bg(tile_bg)
                        .child(Icon::new(icon).size(metrics::ICON_SIZE_MD).color(tile_fg)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .text_size(metrics::font_size_sm())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(colors.text)
                                .child(title.into_owned()),
                        )
                        .child(
                            div()
                                .text_size(metrics::font_size_xs())
                                .text_color(colors.text_muted)
                                .child(body.into_owned()),
                        )
                        .children(command),
                ),
        )
        .when(any, |d| d.child(buttons))
}
