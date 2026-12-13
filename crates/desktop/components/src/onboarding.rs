//! First-run screens around a provider's sign-in: Welcome, the provider
//! picker, the provider's own sign-in screen untouched, then the first-sync
//! progress fed by the workspace sessions. Provider-neutral: providers are
//! shown by the display name, one-line description and capabilities their
//! sign-in reports.
//!
//! Each screen is an entity on a [`NavStack`]; [`Onboarding`] owns the flow,
//! its keys and its events, and moves the focus to the page it pushes.

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, SharedString, Subscription, WeakEntity, Window, div, prelude::*,
    relative,
};
use gpui_base::NavStackState;
use themes::{ActiveTheme, ThemeColors, metrics, parla_tokens};

use crate::controls::{ButtonKind, button_frame, error_banner, on_activate, on_activate_app};
use crate::icon::{Icon, IconName};
use crate::nav_stack::NavStack;
use crate::sign_in::{Capability, SignInScreen, SignInText, Step};
use i18n::Translate as _;

/// Where the onboarding footer's Privacy link goes. Keep in step with
/// `apps/desktop/src/about.rs`.
pub const PRIVACY_URL: &str = "https://oscarbc96.github.io/parla/docs/privacy/";
/// The licence the product ships under (the footer's "Licence MPL-2.0").
pub const LICENCE_URL: &str = "https://mozilla.org/MPL/2.0/";

/// How many steps the stepper shows: Welcome, provider, sign in, pick
/// workspaces, first sync, tour.
pub const STEPS: usize = 6;

/// The steps of the add-workspace window: Welcome, provider, sign in, pick
/// workspaces. No first sync or tour follows; the main window already shows.
pub const ADDED_STEPS: usize = 4;

/// The screen the first-run flow is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingStep {
    Welcome,
    Provider,
    /// The provider's own sign-in screen (consent, options, workspace picker).
    SignIn,
    FirstSync,
}

/// A provider the picker offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderCard {
    /// The display name the provider's sign-in reports.
    pub name: String,
    /// One line about the provider, under its name (its catalog text, resolved
    /// in the current language).
    pub description: Option<SignInText>,
    /// What the provider can do, shown as chips under its name.
    pub capabilities: &'static [Capability],
}

/// How far one workspace's first sync got, from its session's own events: the
/// local store opened, the bootstrap answered, and the catch-up jobs ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncProgress {
    pub store_ready: bool,
    /// Conversations and people the bootstrap brought.
    pub directory: Option<(usize, usize)>,
    /// Catch-up jobs done and planned, once the counts answered.
    pub catch_up: Option<(usize, usize)>,
    /// The bootstrap failed or the session could not start.
    pub failed: bool,
}

impl SyncProgress {
    /// Whole percent: the store is a tenth, the bootstrap half, catch-up the rest.
    pub fn percent(&self) -> u8 {
        let mut p = 0usize;
        if self.store_ready {
            p += 10;
        }
        if self.directory.is_some() {
            p += 50;
        }
        if let Some((done, total)) = self.catch_up {
            p += (40 * done.min(total)).checked_div(total).unwrap_or(40);
        }
        p.min(100) as u8
    }

    /// Finished, or stopped by a failure the main window shows.
    pub fn done(&self) -> bool {
        self.failed
            || (self.directory.is_some()
                && matches!(self.catch_up, Some((done, total)) if done >= total))
    }
}

/// One workspace in the first sync.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceSync {
    pub name: String,
    pub progress: SyncProgress,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnboardingEvent {
    /// The provider picker moved on with this provider (index into the cards).
    ProviderChosen(usize),
    /// "Open Parla" after the first sync.
    Finished,
    /// The language select picked a language: the host writes the `locale`
    /// setting, which applies live.
    LanguageChosen(settings::LocaleSetting),
    /// Back from Welcome: nothing earlier to go to. The add-workspace window
    /// closes on it; the first-run window has nothing to close and ignores it.
    Dismissed,
}

pub struct Onboarding {
    step: OnboardingStep,
    nav: Entity<NavStackState>,
    welcome: Entity<WelcomePage>,
    provider: Entity<ProviderPage>,
    sign_in_page: Entity<SignInPage>,
    first_sync: Entity<FirstSyncPage>,
    language: Entity<LanguagePicker>,
    providers: Vec<ProviderCard>,
    selected: usize,
    sign_in: Entity<SignInScreen>,
    _sign_in_changed: Subscription,
    _nav_changed: Subscription,
    sync: Vec<WorkspaceSync>,
    focus: FocusHandle,
    /// The interface language the select shows (the `locale` setting).
    language_setting: settings::LocaleSetting,
    /// Shown in the add-workspace window: a Cancel button on Welcome and a
    /// stepper without the first-sync and tour steps.
    added: bool,
    /// The page on top takes the focus on the next draw, once every entity of
    /// the push (a newly picked sign-in screen included) exists.
    focus_next_page: bool,
}

impl EventEmitter<OnboardingEvent> for Onboarding {}

impl Onboarding {
    /// Starts on Welcome, ahead of `sign_in` (the screen shown at the sign-in step).
    pub fn new(
        providers: Vec<ProviderCard>,
        sign_in: Entity<SignInScreen>,
        cx: &mut Context<Self>,
    ) -> Self {
        let parent = cx.entity().downgrade();
        let language = cx.new(|cx| LanguagePicker::new(parent.clone(), cx));
        let welcome = cx.new(|cx| WelcomePage::new(parent.clone(), language.clone(), cx));
        let provider = cx.new(|cx| ProviderPage::new(parent.clone(), language.clone(), cx));
        let sign_in_focus = sign_in.read(cx).focus_handle(cx);
        let sign_in_page = cx.new(|cx| SignInPage::new(parent.clone(), sign_in_focus, cx));
        let first_sync = cx.new(|cx| FirstSyncPage::new(parent, cx));
        let nav = cx.new(|_| NavStackState::new());
        nav.update(cx, |nav, cx| {
            nav.push(welcome.clone(), gpui_base::NavMotion::Immediate, cx);
        });
        let sub = cx.observe(&sign_in, |this, _, cx| {
            this.sign_in_page.update(cx, |_, cx| cx.notify());
            cx.notify();
        });
        let nav_sub = cx.observe(&nav, |_, _, cx| cx.notify());
        Self {
            step: OnboardingStep::Welcome,
            nav,
            welcome,
            provider,
            sign_in_page,
            first_sync,
            language,
            providers,
            selected: 0,
            sign_in,
            _sign_in_changed: sub,
            _nav_changed: nav_sub,
            sync: Vec::new(),
            focus: cx.focus_handle(),
            language_setting: settings::LocaleSetting::System,
            added: false,
            focus_next_page: false,
        }
    }

    /// Makes this the add-workspace window's flow (see `added`).
    pub fn for_added_workspace(mut self) -> Self {
        self.added = true;
        self
    }

    /// Whether this is the add-workspace window's flow.
    pub fn is_added_workspace(&self) -> bool {
        self.added
    }

    /// The number of steps the flow shows (four in the add-workspace window).
    pub fn steps(&self) -> usize {
        self.steps_for_added(self.added)
    }

    fn steps_for_added(&self, added: bool) -> usize {
        if added { ADDED_STEPS } else { STEPS }
    }

    /// Shows `version` in the Welcome footer instead of the crate version
    /// (visual tests fix it so a release does not move the golden).
    pub fn set_version(&mut self, version: &str, cx: &mut Context<Self>) {
        let version: SharedString = format!("v{version}").into();
        self.welcome.update(cx, |w, cx| {
            w.version = version;
            cx.notify();
        });
    }

    /// The interface language the select shows.
    pub fn language(&self) -> &settings::LocaleSetting {
        &self.language_setting
    }

    /// Shows `language` in the select (the host reads the `locale` setting).
    pub fn set_language(&mut self, language: settings::LocaleSetting, cx: &mut Context<Self>) {
        if self.language_setting != language {
            self.language_setting = language.clone();
            self.language
                .update(cx, |picker, cx| picker.set_language(language, cx));
            cx.notify();
        }
    }

    /// Opens the language list (a test and screenshot hook).
    pub fn open_language(&mut self, cx: &mut Context<Self>) {
        self.language.update(cx, |picker, cx| picker.open(cx));
    }

    /// Picks a language: closes the list and tells the host. The select sets
    /// its own copy first, so this never re-enters the picker.
    pub fn choose_language(&mut self, language: settings::LocaleSetting, cx: &mut Context<Self>) {
        self.language_setting = language.clone();
        cx.emit(OnboardingEvent::LanguageChosen(language));
        cx.notify();
    }

    pub fn step(&self) -> OnboardingStep {
        self.step
    }

    /// The focus of the page on top: hosts focus the flow through it.
    pub fn focus_handle_for(&self, cx: &App) -> FocusHandle {
        match self.step {
            OnboardingStep::Welcome => self.welcome.read(cx).focus_handle_for(),
            OnboardingStep::Provider => self.provider.read(cx).focus_handle_for(),
            OnboardingStep::SignIn => self.sign_in.read(cx).focus_handle(cx),
            OnboardingStep::FirstSync => self.first_sync.read(cx).focus_handle_for(),
        }
    }

    /// Index of the highlighted provider card.
    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn sign_in(&self) -> &Entity<SignInScreen> {
        &self.sign_in
    }

    pub fn welcome_page(&self) -> &Entity<WelcomePage> {
        &self.welcome
    }

    pub fn provider_page(&self) -> &Entity<ProviderPage> {
        &self.provider
    }

    pub fn sign_in_page(&self) -> &Entity<SignInPage> {
        &self.sign_in_page
    }

    pub fn first_sync_page(&self) -> &Entity<FirstSyncPage> {
        &self.first_sync
    }

    /// Replaces the screen shown at the sign-in step (another provider).
    pub fn set_sign_in(&mut self, screen: Entity<SignInScreen>, cx: &mut Context<Self>) {
        let focus = screen.read(cx).focus_handle(cx);
        self._sign_in_changed = cx.observe(&screen, |this, _, cx| {
            this.sign_in_page.update(cx, |_, cx| cx.notify());
            cx.notify();
        });
        self.sign_in_page
            .update(cx, |page, cx| page.set_focus(focus, cx));
        self.sign_in = screen;
        cx.notify();
    }

    /// Moves on: Welcome to the provider picker, the picker to the sign-in,
    /// and the first sync to the main window once it is done.
    pub fn next(&mut self, cx: &mut Context<Self>) {
        match self.step {
            OnboardingStep::Welcome => {
                self.step = OnboardingStep::Provider;
                crate::nav_stack::push(&self.nav, self.provider.clone(), cx);
                self.focus_next_page = true;
            }
            OnboardingStep::Provider => {
                self.step = OnboardingStep::SignIn;
                cx.emit(OnboardingEvent::ProviderChosen(self.selected));
                crate::nav_stack::push(&self.nav, self.sign_in_page.clone(), cx);
                self.focus_next_page = true;
            }
            OnboardingStep::SignIn => return,
            OnboardingStep::FirstSync => return self.finish(cx),
        }
        cx.notify();
    }

    /// One screen back: the sign-in's first screen to the picker, the picker
    /// to Welcome, Welcome out of the flow. A running sign-in and the first sync have no way back.
    pub fn back(&mut self, cx: &mut Context<Self>) {
        match self.step {
            OnboardingStep::Welcome => return cx.emit(OnboardingEvent::Dismissed),
            OnboardingStep::Provider => self.step = OnboardingStep::Welcome,
            OnboardingStep::SignIn if matches!(self.sign_in.read(cx).step(), Step::Options) => {
                self.step = OnboardingStep::Provider
            }
            _ => return,
        }
        crate::nav_stack::pop(&self.nav, cx);
        self.focus_next_page = true;
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        cx.emit(OnboardingEvent::Dismissed);
    }

    /// Back from the provider page: stops the running sign-in without reporting
    /// it and returns to the provider picker.
    pub fn leave_sign_in(&mut self, cx: &mut Context<Self>) {
        if self.step != OnboardingStep::SignIn {
            return;
        }
        self.sign_in.update(cx, |screen, cx| screen.abandon(cx));
        self.step = OnboardingStep::Provider;
        crate::nav_stack::pop(&self.nav, cx);
        self.focus_next_page = true;
        cx.notify();
    }

    /// "Enter manually instead": stops the provider page and opens the
    /// provider's manual entry option.
    pub fn enter_manually(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_in
            .update(cx, |screen, cx| screen.enter_manually(window, cx));
        cx.notify();
    }

    /// The sign-in added these workspaces: show their first sync.
    pub fn start_first_sync(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        self.step = OnboardingStep::FirstSync;
        self.sync = names
            .into_iter()
            .map(|name| WorkspaceSync {
                name,
                progress: SyncProgress::default(),
            })
            .collect();
        crate::nav_stack::push(&self.nav, self.first_sync.clone(), cx);
        self.first_sync.update(cx, |_, cx| cx.notify());
        self.focus_next_page = true;
        cx.notify();
    }

    /// The latest progress of every workspace being synced.
    pub fn set_sync(&mut self, sync: Vec<WorkspaceSync>, cx: &mut Context<Self>) {
        if self.sync != sync {
            self.sync = sync;
            self.first_sync.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    pub fn workspaces(&self) -> &[WorkspaceSync] {
        &self.sync
    }

    /// Every workspace finished (or failed, which the main window shows).
    pub fn can_finish(&self) -> bool {
        self.step == OnboardingStep::FirstSync && self.sync.iter().all(|w| w.progress.done())
    }

    /// "Open Parla": ends the flow once the first sync is done.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        if self.can_finish() {
            cx.emit(OnboardingEvent::Finished);
        }
    }

    fn move_selection(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.providers.len() as isize;
        if n > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(n) as usize;
            cx.notify();
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.platform || m.control || m.alt || m.shift {
            return;
        }
        match (k.key.as_str(), self.step) {
            ("enter", OnboardingStep::SignIn) => return,
            ("enter", _) => self.next(cx),
            ("escape", _) => self.back(cx),
            ("left", OnboardingStep::Provider) => self.move_selection(-1, cx),
            ("right", OnboardingStep::Provider) => self.move_selection(1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Focusable for Onboarding {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The language select shared by the Welcome and provider headers: the
/// floating settings select, one option per shipped language and "System
/// default".
pub struct LanguagePicker {
    onboarding: WeakEntity<Onboarding>,
    language: settings::LocaleSetting,
    open: bool,
}

impl LanguagePicker {
    fn new(onboarding: WeakEntity<Onboarding>, _cx: &mut Context<Self>) -> Self {
        Self {
            onboarding,
            language: settings::LocaleSetting::System,
            open: false,
        }
    }

    pub fn language(&self) -> &settings::LocaleSetting {
        &self.language
    }

    pub fn set_language(&mut self, language: settings::LocaleSetting, cx: &mut Context<Self>) {
        if self.language != language {
            self.language = language;
            cx.notify();
        }
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }

    fn choose(&mut self, language: settings::LocaleSetting, cx: &mut Context<Self>) {
        self.open = false;
        self.language = language.clone();
        if let Some(onboarding) = self.onboarding.upgrade() {
            onboarding.update(cx, |onboarding, cx| {
                onboarding.choose_language(language, cx)
            });
        }
        cx.notify();
    }
}

impl Render for LanguagePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::settings_controls::{select, select_option, select_trigger_with};
        let colors = *cx.theme().colors();
        let loc = i18n::gpui::localizer(cx);
        let locales = i18n::LocaleSet::embedded();
        let system = t!(cx, "onboarding-language-system").into_owned();
        let current = match &self.language {
            // The board shows the language in use ("English"), not the word
            // "system": the localizer's chain starts with what the OS picks.
            settings::LocaleSetting::System => loc
                .chain()
                .first()
                .and_then(|code| locales.locales.iter().find(|i| &i.code == code))
                .map(|i| i.name.clone())
                .unwrap_or_else(|| system.clone()),
            settings::LocaleSetting::Code(c) => locales
                .locales
                .iter()
                .find(|i| i.code.to_string() == *c)
                .map(|i| i.name.clone())
                .unwrap_or_else(|| c.clone()),
        };
        let trigger = on_activate(
            select_trigger_with(
                "onboarding-language",
                Some(IconName::Globe),
                current,
                self.open,
                &colors,
            )
            // Board `.sel`: content width, 32px high, 10px side padding.
            .h(metrics::SPACE_9)
            .min_w(metrics::SPACE_0)
            .px(metrics::LAYOUT_TIGHT_GAP),
            cx,
            |this, _, cx| this.toggle(cx),
        )
        .aria_label(t!(cx, "onboarding-language").into_owned());
        let options = self.open.then(|| {
            let mut options = vec![on_activate(
                select_option(
                    "onboarding-language-system",
                    system,
                    self.language == settings::LocaleSetting::System,
                    &colors,
                ),
                cx,
                |this, _, cx| this.choose(settings::LocaleSetting::System, cx),
            )];
            for info in &locales.locales {
                let code = info.code.to_string();
                let choice = settings::LocaleSetting::Code(code.clone());
                let el = select_option(
                    format!("onboarding-language-{code}"),
                    info.name.clone(),
                    self.language == choice,
                    &colors,
                );
                options.push(on_activate(el, cx, move |this, _, cx| {
                    this.choose(choice.clone(), cx)
                }));
            }
            options
        });
        let this = cx.entity();
        select(
            "onboarding-language",
            trigger,
            options,
            &colors,
            move |_, cx| {
                this.update(cx, |v, cx| {
                    v.open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        )
    }
}

/// The Welcome screen.
pub struct WelcomePage {
    onboarding: WeakEntity<Onboarding>,
    language: Entity<LanguagePicker>,
    focus: FocusHandle,
    /// The footer's version ("v0.4.0"), built once.
    version: SharedString,
}

impl WelcomePage {
    fn new(
        onboarding: WeakEntity<Onboarding>,
        language: Entity<LanguagePicker>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            onboarding,
            language,
            focus: cx.focus_handle(),
            version: format!("v{}", env!("CARGO_PKG_VERSION")).into(),
        }
    }

    pub fn focus_handle_for(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn update(&self, cx: &mut App, f: impl FnOnce(&mut Onboarding, &mut Context<Onboarding>)) {
        if let Some(onboarding) = self.onboarding.upgrade() {
            onboarding.update(cx, f);
        }
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        self.update(cx, |onboarding, cx| onboarding.next(cx));
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.update(cx, |onboarding, cx| onboarding.dismiss(cx));
        cx.notify();
    }
}

impl Render for WelcomePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(onboarding) = self.onboarding.upgrade() else {
            return div().id("onboarding-page-welcome").size_full();
        };
        let (added, steps) = onboarding.read_with(cx, |onboarding, _| {
            (
                onboarding.added,
                onboarding.steps_for_added(onboarding.added),
            )
        });
        let colors = *cx.theme().colors();
        let tokens = parla_tokens(cx.theme());
        let prop = |icon: IconName, title: String, body: String| {
            div()
                .flex()
                .items_start()
                .gap(metrics::LAYOUT_INLINE_GAP)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(metrics::LAYOUT_WORKSPACE_BADGE)
                        .rounded(metrics::RADIUS_CONTROL_LG)
                        .bg(colors.accent_soft)
                        .child(
                            Icon::new(icon)
                                .size(metrics::ICON_SIZE_LG)
                                .color(tokens.accent_soft_text),
                        ),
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
                                .text_size(metrics::FONT_SIZE_LG)
                                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_SIZE_SM)
                                .text_color(colors.text_muted)
                                .child(body),
                        ),
                )
        };
        let props = div()
            .flex()
            .flex_col()
            .gap(metrics::LAYOUT_WELCOME_CARD_GAP)
            .p(metrics::LAYOUT_WELCOME_CARD_PAD)
            .rounded(metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_background)
            .shadow_md()
            .child(prop(
                IconName::Zap,
                cx.localizer()
                    .format("i18n", "onboarding-value-light-title", None)
                    .into_owned(),
                cx.localizer()
                    .format("i18n", "onboarding-value-light-body", None)
                    .into_owned(),
            ))
            .child(prop(
                IconName::Shield,
                cx.localizer()
                    .format("i18n", "onboarding-value-encrypted-title", None)
                    .into_owned(),
                cx.localizer()
                    .format("i18n", "onboarding-value-encrypted-body", None)
                    .into_owned(),
            ))
            .child(prop(
                IconName::Layers,
                cx.localizer()
                    .format("i18n", "onboarding-value-workspaces-title", None)
                    .into_owned(),
                cx.localizer()
                    .format("i18n", "onboarding-value-workspaces-body", None)
                    .into_owned(),
            ))
            .child(prop(
                IconName::Palette,
                cx.localizer()
                    .format("i18n", "onboarding-value-yours-title", None)
                    .into_owned(),
                cx.localizer()
                    .format("i18n", "onboarding-value-yours-body", None)
                    .into_owned(),
            ));
        let start = on_activate(
            arrow_button(
                "onboarding-next",
                cx.localizer()
                    .format("i18n", "onboarding-get-started", None)
                    .into_owned(),
                ButtonKind::Primary,
                true,
                false,
                &colors,
            )
            // Board `.btn-lg`: 44px high, 14px text, 10px corners, 20px sides.
            .min_h(metrics::LAYOUT_BUTTON_LG)
            .px(metrics::SPACE_7)
            .rounded(metrics::RADIUS_CONTROL_LG)
            .text_size(metrics::FONT_SIZE_MD),
            cx,
            |this, _, cx| this.next(cx),
        );
        // The add-workspace window has no earlier screen: a visible way out.
        let cancel = added.then(|| {
            let label = t!(cx, "sign-in-cancel").into_owned();
            on_activate(
                button_frame("onboarding-cancel", ButtonKind::Secondary, true, &colors)
                    .debug_selector(|| "onboarding-cancel".into())
                    .aria_label(label.clone())
                    .child(label),
                cx,
                |this, _, cx| this.dismiss(cx),
            )
        });
        let intro = div()
            .flex()
            .flex_col()
            .justify_center()
            .flex_1()
            .min_w_0()
            .gap(metrics::LAYOUT_WELCOME_GAP)
            .pl(metrics::LAYOUT_WELCOME_INSET)
            .pr(metrics::LAYOUT_WELCOME_INSET_END)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::LAYOUT_INLINE_GAP)
                    .child(crate::logo::logo(metrics::SPACE_12, cx))
                    .child(
                        div()
                            .text_size(metrics::FONT_SIZE_WORDMARK)
                            .font_weight(metrics::FONT_WEIGHT_BOLD)
                            .child(t!(cx, "sign-in-wordmark").into_owned()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_5)
                    .child(
                        // The board breaks the headline after "Your team chat,":
                        // two messages, so every language breaks where it reads
                        // best (no letter spacing: GPUI has none).
                        div()
                            .text_size(metrics::FONT_SIZE_DISPLAY)
                            .line_height(relative(1.1))
                            .font_weight(metrics::FONT_WEIGHT_BOLD)
                            .child(
                                div().child(
                                    cx.localizer()
                                        .format("i18n", "onboarding-welcome-title-line-1", None)
                                        .into_owned(),
                                ),
                            )
                            .child(
                                div().child(
                                    cx.localizer()
                                        .format("i18n", "onboarding-welcome-title-line-2", None)
                                        .into_owned(),
                                ),
                            ),
                    )
                    .child(signature(cx))
                    .child(
                        div()
                            .max_w(metrics::LAYOUT_DIALOG_SM)
                            .text_size(metrics::FONT_SIZE_LG)
                            .text_color(colors.text_muted)
                            .child(
                                cx.localizer()
                                    .format("i18n", "onboarding-welcome-body", None)
                                    .into_owned(),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::LAYOUT_TIGHT_GAP)
                    .max_w(metrics::LAYOUT_POPOVER_LG)
                    .child(start)
                    .children(cancel)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_3)
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.text_subtle)
                            .child(
                                Icon::new(IconName::Layers)
                                    .size(metrics::ICON_SIZE_SM)
                                    .color(tokens.text_subtle),
                            )
                            .child(
                                cx.localizer()
                                    .format("i18n", "onboarding-welcome-next", None)
                                    .into_owned(),
                            ),
                    ),
            );
        div()
            .id("onboarding-page-welcome")
            .debug_selector(|| "onboarding-page-welcome".into())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .child(header(
                1,
                steps,
                Some(self.language.clone().into_any_element()),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .pb(metrics::SPACE_10)
                    .child(intro)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .flex_1()
                            .min_w_0()
                            .pl(metrics::SPACE_8)
                            .pr(metrics::LAYOUT_WELCOME_INSET)
                            .child(props),
                    ),
            )
            .child(footer(
                cx.localizer()
                    .format("i18n", "onboarding-footer", None)
                    .into_owned(),
                Some(self.version.clone()),
                metrics::LAYOUT_WELCOME_INSET,
                cx,
            ))
    }
}

/// The provider picker.
pub struct ProviderPage {
    onboarding: WeakEntity<Onboarding>,
    language: Entity<LanguagePicker>,
    focus: FocusHandle,
}

impl ProviderPage {
    fn new(
        onboarding: WeakEntity<Onboarding>,
        language: Entity<LanguagePicker>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            onboarding,
            language,
            focus: cx.focus_handle(),
        }
    }

    pub fn focus_handle_for(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn update(&self, cx: &mut App, f: impl FnOnce(&mut Onboarding, &mut Context<Onboarding>)) {
        if let Some(onboarding) = self.onboarding.upgrade() {
            onboarding.update(cx, f);
        }
    }

    fn choose(&mut self, i: usize, cx: &mut Context<Self>) {
        self.update(cx, |onboarding, _| onboarding.selected = i);
        cx.notify();
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        self.update(cx, |onboarding, cx| onboarding.next(cx));
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.update(cx, |onboarding, cx| onboarding.back(cx));
        cx.notify();
    }

    fn choose_and_next(&mut self, i: usize, cx: &mut Context<Self>) {
        self.update(cx, |onboarding, cx| {
            onboarding.selected = i;
            onboarding.next(cx);
        });
        cx.notify();
        cx.stop_propagation();
    }
}

impl Render for ProviderPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(onboarding) = self.onboarding.upgrade() else {
            return div().id("onboarding-page-provider").size_full();
        };
        let (providers, selected, steps) = onboarding.read_with(cx, |onboarding, _| {
            (
                onboarding.providers.clone(),
                onboarding.selected,
                onboarding.steps_for_added(onboarding.added),
            )
        });
        let colors = *cx.theme().colors();
        let tokens = parla_tokens(cx.theme());
        let hover = colors.element_hover;
        let loc = i18n::gpui::localizer(cx);
        // Board `.pp-grid`: three fluid columns, so a row of one or two cards
        // keeps its columns instead of stretching them.
        const COLUMNS: usize = 3;
        let mut grid = div()
            .id("provider-cards")
            .role(gpui::Role::RadioGroup)
            .aria_label(
                cx.localizer()
                    .format("i18n", "onboarding-provider-title", None)
                    .into_owned(),
            )
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .debug_selector(|| "provider-cards".into());
        for (row_index, chunk) in providers.chunks(COLUMNS).enumerate() {
            let mut row = div().flex().items_stretch().gap(metrics::SPACE_5);
            for (column, p) in chunk.iter().enumerate() {
                let i = row_index * COLUMNS + column;
                let on = i == selected;
                let mut chips = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(metrics::SPACE_2);
                for capability in p.capabilities {
                    chips = chips.child(
                        div()
                            .flex()
                            .items_center()
                            .h(metrics::SPACE_7)
                            .px(metrics::SPACE_4)
                            .rounded_full()
                            .bg(tokens.bg_sunken)
                            .text_color(colors.text_muted)
                            .text_size(metrics::FONT_SIZE_2XS)
                            .font_weight(metrics::FONT_WEIGHT_MEDIUM)
                            .child(capability.label(&loc)),
                    );
                }
                let card = div()
                    .id(SharedString::from(format!("provider-{i}")))
                    .debug_selector(move || format!("provider-card-{i}"))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(metrics::LAYOUT_TIGHT_GAP)
                    .p(metrics::LAYOUT_COMPACT_PAD)
                    .rounded(metrics::RADIUS_LG)
                    .border_1()
                    .border_color(if on {
                        gpui::transparent_black()
                    } else {
                        colors.border
                    })
                    .when(on, |d| d.shadow(crate::controls::ring(&colors)))
                    .bg(colors.surface_background)
                    .hover(move |d| d.bg(hover))
                    .cursor_pointer()
                    .role(gpui::Role::RadioButton)
                    .aria_label(p.name.clone())
                    .aria_selected(on)
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(metrics::SPACE_5)
                            .child(mono(
                                sign_in_api::provider_initials(&p.name),
                                metrics::LAYOUT_WORKSPACE_BADGE,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(metrics::FONT_SIZE_MD)
                                            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                                            .truncate()
                                            .child(p.name.clone()),
                                    )
                                    .children(p.description.as_ref().map(|d| {
                                        div()
                                            .text_size(metrics::FONT_SIZE_XS)
                                            .line_height(relative(1.35))
                                            .text_color(colors.text_muted)
                                            .child(d.resolve(&loc))
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(metrics::SPACE_3)
                                    .child(
                                        // Board `.pp-tag`: 20px high, the row's
                                        // auto margin pushes it to the edge.
                                        div()
                                            .flex()
                                            .items_center()
                                            .h(metrics::SPACE_7)
                                            .px(metrics::SPACE_4)
                                            .rounded_full()
                                            .bg(colors.accent_soft)
                                            .text_color(tokens.accent_soft_text)
                                            .text_size(metrics::FONT_SIZE_2XS)
                                            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                                            .child(
                                                cx.localizer()
                                                    .format(
                                                        "i18n",
                                                        "onboarding-provider-available",
                                                        None,
                                                    )
                                                    .into_owned(),
                                            ),
                                    )
                                    .when(on, |d| {
                                        d.child(
                                            div()
                                                .debug_selector(|| "provider-card-check".into())
                                                .flex()
                                                .flex_none()
                                                .items_center()
                                                .justify_center()
                                                .size(metrics::SPACE_7)
                                                .rounded_full()
                                                .bg(colors.element_background)
                                                .child(
                                                    Icon::new(IconName::Check)
                                                        .size(metrics::ICON_SIZE_SM)
                                                        .color(colors.text_on_accent),
                                                ),
                                        )
                                    }),
                            ),
                    )
                    .children((!p.capabilities.is_empty()).then_some(chips));
                // Click or Space picks the card; Enter picks it and moves on.
                let card = card
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(i, cx)))
                    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _window, cx| {
                        let k = &ev.keystroke;
                        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
                            return;
                        }
                        match k.key.as_str() {
                            "space" => this.choose(i, cx),
                            "enter" => this.choose_and_next(i, cx),
                            _ => {}
                        }
                    }));
                row = row.child(card);
            }
            // Empty columns keep the grid fluid: a lone card is a third wide.
            for _ in chunk.len()..COLUMNS {
                row = row.child(div().flex_1().min_w_0());
            }
            grid = grid.child(row);
        }
        let name = providers
            .get(selected)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let back = on_activate(
            arrow_button(
                "onboarding-back",
                cx.localizer()
                    .format("i18n", "onboarding-back", None)
                    .into_owned(),
                ButtonKind::Secondary,
                true,
                true,
                &colors,
            ),
            cx,
            |this, _, cx| this.back(cx),
        );
        let next = on_activate(
            arrow_button(
                "onboarding-next",
                {
                    let mut args = i18n::FluentArgs::new();
                    args.set("provider", name.as_str());
                    cx.localizer()
                        .format("i18n", "onboarding-continue", Some(&args))
                        .into_owned()
                },
                ButtonKind::Primary,
                !providers.is_empty(),
                false,
                &colors,
            ),
            cx,
            |this, _, cx| this.next(cx),
        );
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(metrics::SPACE_7)
            .px(metrics::SPACE_12)
            .pt(metrics::SPACE_5)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_4)
                    .child(crate::logo::logo(metrics::SPACE_9, cx))
                    .child(
                        div()
                            .text_size(metrics::FONT_SIZE_TITLE)
                            .font_weight(metrics::FONT_WEIGHT_BOLD)
                            .child(
                                cx.localizer()
                                    .format("i18n", "onboarding-provider-title", None)
                                    .into_owned(),
                            ),
                    )
                    .child(
                        div()
                            .text_size(metrics::FONT_SIZE_MD)
                            .text_color(colors.text_muted)
                            .child(
                                cx.localizer()
                                    .format("i18n", "onboarding-provider-body", None)
                                    .into_owned(),
                            ),
                    ),
            )
            .child(grid)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_6)
                    .child(back)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(metrics::SPACE_4)
                            .text_size(metrics::FONT_SIZE_SM)
                            .text_color(colors.text_muted)
                            .child(
                                Icon::new(IconName::Info)
                                    .size(metrics::ICON_SIZE_SM)
                                    .color(colors.text_muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    // One line, cut with an ellipsis: wrapping in
                                    // a very narrow slot breaks it letter by letter.
                                    .truncate()
                                    .debug_selector(|| "onboarding-provider-later".into())
                                    .child(
                                        cx.localizer()
                                            .format("i18n", "onboarding-provider-later", None)
                                            .into_owned(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.text_subtle)
                            .child(
                                crate::keycap::kbd(
                                    crate::keycap::LEFT.into(),
                                    colors.border,
                                    colors.text_muted,
                                    cx,
                                )
                                .debug_selector(|| "onboarding-key-left".into())
                                .bg(colors.surface_background),
                            )
                            .child(
                                crate::keycap::kbd(
                                    crate::keycap::RIGHT.into(),
                                    colors.border,
                                    colors.text_muted,
                                    cx,
                                )
                                .debug_selector(|| "onboarding-key-right".into())
                                .bg(colors.surface_background),
                            )
                            .child(
                                cx.localizer()
                                    .format("i18n", "onboarding-provider-move", None)
                                    .into_owned(),
                            )
                            .child(
                                crate::keycap::kbd(
                                    crate::keycap::RETURN.into(),
                                    colors.border,
                                    colors.text_muted,
                                    cx,
                                )
                                .debug_selector(|| "onboarding-key-return".into())
                                .bg(colors.surface_background),
                            )
                            .child(
                                cx.localizer()
                                    .format("i18n", "onboarding-provider-continue", None)
                                    .into_owned(),
                            ),
                    )
                    .child(next),
            );
        div()
            .id("onboarding-page-provider")
            .debug_selector(|| "onboarding-page-provider".into())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .child(header(
                2,
                steps,
                Some(self.language.clone().into_any_element()),
                cx,
            ))
            .child(main)
            .child(footer(
                cx.localizer()
                    .format("i18n", "onboarding-provider-footer", None)
                    .into_owned(),
                None,
                metrics::SPACE_12,
                cx,
            ))
    }
}

/// The provider's sign-in on the flow's stack, with the stepper and Back above
/// its first screens. While it runs (a provider window over the screen, the
/// picker) it shows alone, so its layout is exactly what the provider expects.
pub struct SignInPage {
    onboarding: WeakEntity<Onboarding>,
    focus: FocusHandle,
}

impl SignInPage {
    fn new(
        onboarding: WeakEntity<Onboarding>,
        focus: FocusHandle,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self { onboarding, focus }
    }

    pub fn focus_handle_for(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn set_focus(&mut self, focus: FocusHandle, cx: &mut Context<Self>) {
        self.focus = focus;
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(onboarding) = self.onboarding.upgrade() {
            onboarding.update(cx, |onboarding, cx| onboarding.back(cx));
        }
        cx.notify();
    }
}

impl Render for SignInPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(onboarding) = self.onboarding.upgrade() else {
            return div().id("onboarding-page-sign-in").size_full();
        };
        let (sign_in, steps) = onboarding.read_with(cx, |onboarding, _| {
            (
                onboarding.sign_in.clone(),
                onboarding.steps_for_added(onboarding.added),
            )
        });
        let screen = sign_in.read(cx).step().clone();
        let n = match screen {
            Step::Options | Step::Form(_) | Step::Waiting => 3,
            Step::Pick(_) => 4,
            // The native workspace list keeps the flow's header (board
            // WorkspacePicker: "Step 4 of 6, Pick workspaces", no language
            // select) and a rule under it.
            Step::PickWorkspaces(_) => {
                return div()
                    .id("onboarding-page-sign-in")
                    .debug_selector(|| "onboarding-page-sign-in".into())
                    .track_focus(&self.focus)
                    .flex()
                    .flex_col()
                    .size_full()
                    .bg(cx.theme().colors().background)
                    .child(header_rule(4, steps, cx))
                    .child(div().flex_1().min_h_0().child(sign_in));
            }
        };
        // The first-run page draws the side panel and the header; the screen
        // keeps the space free for the provider's window and draws its own
        // side panel on the manual form.
        let aside = matches!(screen, Step::Waiting).then(|| sign_in.read(cx).has_manual_option());
        sign_in.update(cx, |screen, _| {
            screen.set_page_insets(
                metrics::LAYOUT_SIGN_IN_HEADER.as_f32(),
                metrics::LAYOUT_SIGN_IN_ASIDE.as_f32(),
            )
        });
        let colors = *cx.theme().colors();
        let tokens = parla_tokens(cx.theme());
        let back = (n == 3 && matches!(screen, Step::Options)).then(|| {
            on_activate(
                arrow_button(
                    "onboarding-back",
                    cx.localizer()
                        .format("i18n", "onboarding-back", None)
                        .into_owned(),
                    ButtonKind::Secondary,
                    true,
                    true,
                    &colors,
                ),
                cx,
                |this, _, cx| this.back(cx),
            )
            .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
            .px(metrics::SPACE_5)
            .text_size(metrics::FONT_SIZE_XS)
        });
        let manual = matches!(screen, Step::Form(_)).then(|| {
            div()
                .flex_none()
                .text_size(metrics::FONT_SIZE_XS)
                .text_color(tokens.text_subtle)
                .child(t!(cx, "onboarding-manual-label").into_owned())
        });
        let head = div()
            .debug_selector(|| "onboarding-sign-in-header".into())
            .flex()
            .flex_none()
            .items_center()
            .h(metrics::LAYOUT_SIGN_IN_HEADER)
            .px(metrics::SPACE_6)
            .border_b_1()
            .border_color(tokens.border_subtle)
            // A flex row, so the button keeps its label's width instead of
            // stretching across the block's full width.
            .child(div().flex_1().flex().items_center().children(back))
            .child(if matches!(screen, Step::Form(_)) {
                stepper_manual(n, steps, cx)
            } else {
                stepper(n, steps, cx)
            })
            .child(div().flex_1().flex().justify_end().children(manual));
        let body = match (&screen, aside) {
            (Step::Waiting, Some(manual)) => div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(sign_in_aside(manual, cx))
                .child(div().flex().flex_1().min_w_0().min_h_0().child(sign_in)),
            _ => div().flex().flex_1().min_h_0().child(sign_in),
        };
        div()
            .id("onboarding-page-sign-in")
            .debug_selector(|| "onboarding-page-sign-in".into())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .child(head)
            .child(body)
    }
}

/// The side panel beside the provider page (board SignInBrowser): what happens
/// in three steps, what Parla keeps, and the way back or to manual entry.
fn sign_in_aside(offers_manual: bool, cx: &mut Context<SignInPage>) -> Div {
    let colors = *cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let success = cx.theme().status().success;
    let danger = cx.theme().status().error;
    let step = |state: u8, number: &str, title: String, detail: Option<String>| {
        let (ground, ink) = match state {
            0 => (success, colors.text_on_accent),
            1 => (colors.element_background, colors.text_on_accent),
            _ => (tokens.bg_sunken, tokens.text_subtle),
        };
        let marker = if state == 0 {
            Icon::new(IconName::Check)
                .size(metrics::ICON_SIZE_SM)
                .color(ink)
                .into_any_element()
        } else {
            div()
                .text_size(metrics::FONT_SIZE_XS)
                .font_weight(metrics::FONT_WEIGHT_BOLD)
                .text_color(ink)
                .child(number.to_string())
                .into_any_element()
        };
        div()
            .flex()
            .items_start()
            .gap(metrics::SPACE_5)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(metrics::SPACE_8)
                    .rounded_full()
                    .bg(ground)
                    .when(state == 2, |d| d.border_1().border_color(colors.border))
                    .child(marker),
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
                            .text_size(metrics::FONT_SIZE_SM)
                            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                            .when(state == 2, |d| d.text_color(colors.text_muted))
                            .child(title),
                    )
                    .children(detail.map(|detail| {
                        div()
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.text_subtle)
                            .child(detail)
                    })),
            )
    };
    let keeps = |ok: bool, text: String| {
        let (icon, ink) = if ok {
            (IconName::Check, success)
        } else {
            (IconName::X, danger)
        };
        div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            .text_size(metrics::FONT_SIZE_SM)
            .text_color(colors.text_muted)
            .child(Icon::new(icon).size(metrics::ICON_SIZE_BASE).color(ink))
            .child(text)
    };
    let back = on_activate(
        button_frame("sign-in-aside-back", ButtonKind::Secondary, true, &colors)
            .gap(metrics::SPACE_3)
            .debug_selector(|| "sign-in-aside-back".into())
            .child(
                Icon::new(IconName::ArrowLeft)
                    .size(metrics::ICON_SIZE_SM)
                    .color(colors.text),
            )
            .child(
                cx.localizer()
                    .format("i18n", "onboarding-back", None)
                    .into_owned(),
            ),
        cx,
        |page, _, cx| page.leave_sign_in(cx),
    );
    let manual = offers_manual.then(|| {
        on_activate(
            button_frame("sign-in-aside-manual", ButtonKind::Secondary, true, &colors)
                .debug_selector(|| "sign-in-aside-manual".into())
                .border_color(gpui::transparent_black())
                .bg(gpui::transparent_black())
                .text_color(colors.text_muted)
                .child(t!(cx, "sign-in-aside-manual").into_owned()),
            cx,
            |page, window, cx| page.enter_manually(window, cx),
        )
    });
    div()
        .debug_selector(|| "sign-in-aside".into())
        .flex()
        .flex_none()
        .flex_col()
        .w(metrics::LAYOUT_SIGN_IN_ASIDE)
        .h_full()
        .gap(metrics::SPACE_7)
        .px(metrics::SPACE_8)
        .py(metrics::SPACE_7)
        .border_r_1()
        .border_color(tokens.border_subtle)
        .bg(colors.surface_background)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_3)
                .child(
                    div()
                        .text_size(metrics::FONT_SIZE_2XL)
                        .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                        .child(t!(cx, "sign-in-aside-title").into_owned()),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_SIZE_SM)
                        .text_color(colors.text_muted)
                        .child(t!(cx, "sign-in-aside-body").into_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_6)
                .child(step(
                    0,
                    "1",
                    t!(cx, "sign-in-aside-step-address").into_owned(),
                    None,
                ))
                .child(step(
                    1,
                    "2",
                    t!(cx, "sign-in-aside-step-signin").into_owned(),
                    Some(t!(cx, "sign-in-aside-step-signin-detail").into_owned()),
                ))
                .child(step(
                    2,
                    "3",
                    t!(cx, "sign-in-aside-step-pick").into_owned(),
                    None,
                )),
        )
        .child(
            div()
                .flex_none()
                .w_full()
                .h(gpui::px(1.0))
                .bg(colors.border),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_5)
                .child(
                    div()
                        .text_size(metrics::FONT_SIZE_2XS)
                        .font_weight(metrics::FONT_WEIGHT_BOLD)
                        .text_color(tokens.text_subtle)
                        .child(t!(cx, "sign-in-aside-keeps").into_owned()),
                )
                .child(keeps(
                    true,
                    t!(cx, "sign-in-aside-keeps-session").into_owned(),
                ))
                .child(keeps(true, t!(cx, "sign-in-aside-keeps-list").into_owned()))
                .child(keeps(
                    false,
                    t!(cx, "sign-in-aside-keeps-password").into_owned(),
                )),
        )
        .child(
            div()
                .flex()
                .gap(metrics::SPACE_5)
                .p(metrics::SPACE_5)
                .rounded(metrics::RADIUS_LG)
                .bg(colors.accent_soft)
                .child(
                    Icon::new(IconName::Shield)
                        .size(metrics::ICON_SIZE_LG)
                        .color(colors.text_accent),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(metrics::FONT_SIZE_XS)
                        .line_height(relative(1.5))
                        .text_color(colors.text)
                        .child(t!(cx, "sign-in-aside-info").into_owned()),
                ),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .gap(metrics::SPACE_4)
                .child(back)
                .children(manual),
        )
}

impl SignInPage {
    fn leave_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(onboarding) = self.onboarding.upgrade() {
            onboarding.update(cx, |onboarding, cx| onboarding.leave_sign_in(cx));
        }
        cx.notify();
    }

    fn enter_manually(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(onboarding) = self.onboarding.upgrade() {
            onboarding.update(cx, |onboarding, cx| onboarding.enter_manually(window, cx));
        }
        cx.notify();
    }
}

/// The first-sync progress of the workspaces the sign-in added.
pub struct FirstSyncPage {
    onboarding: WeakEntity<Onboarding>,
    focus: FocusHandle,
}

impl FirstSyncPage {
    fn new(onboarding: WeakEntity<Onboarding>, cx: &mut Context<Self>) -> Self {
        Self {
            onboarding,
            focus: cx.focus_handle(),
        }
    }

    pub fn focus_handle_for(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        if let Some(onboarding) = self.onboarding.upgrade() {
            onboarding.update(cx, |onboarding, cx| onboarding.finish(cx));
        }
        cx.notify();
    }
}

impl Render for FirstSyncPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(onboarding) = self.onboarding.upgrade() else {
            return div().id("onboarding-page-first-sync").size_full();
        };
        let (sync, can_finish) = onboarding.read_with(cx, |onboarding, _| {
            (onboarding.sync.clone(), onboarding.can_finish())
        });
        let colors = *cx.theme().colors();
        let tokens = parla_tokens(cx.theme());
        let error = cx.theme().status().error;
        let success = cx.theme().status().success;
        let current = sync.iter().position(|w| !w.progress.done()).unwrap_or(0);
        let ws = sync.get(current).cloned().unwrap_or_default();
        let p = &ws.progress;
        let pct = p.percent();
        #[derive(Clone, Copy, PartialEq)]
        enum State {
            Done,
            Now,
            Todo,
        }
        let row = |state: State, icon: IconName, label: String, detail: String, last: bool| {
            let (ground, fg) = match state {
                State::Done => (tokens.success_soft, success),
                State::Now => (tokens.signal_soft, tokens.signal_text),
                State::Todo => (tokens.bg_sunken, tokens.text_subtle),
            };
            let glyph = if state == State::Done {
                IconName::Check
            } else {
                icon
            };
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_5)
                .h(metrics::SPACE_11)
                .px(metrics::SPACE_2)
                .when(!last, |d| d.border_b_1().border_color(tokens.border_subtle))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(metrics::LAYOUT_SYNC_STEP_ICON)
                        .rounded_full()
                        .bg(ground)
                        .when(state == State::Todo, |d| {
                            d.border_1().border_color(colors.border)
                        })
                        .child(Icon::new(glyph).size(metrics::ICON_SIZE_BASE).color(fg)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(if state == State::Now {
                            metrics::FONT_WEIGHT_SEMIBOLD
                        } else {
                            metrics::FONT_WEIGHT_MEDIUM
                        })
                        .text_color(if state == State::Todo {
                            colors.text_muted
                        } else {
                            colors.text
                        })
                        .child(label),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(metrics::FONT_SIZE_XS)
                        .when(state == State::Now, |d| {
                            d.text_color(tokens.signal_text)
                                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                        })
                        .when(state != State::Now, |d| d.text_color(tokens.text_subtle))
                        .child(detail),
                )
        };
        let store = if p.store_ready {
            State::Done
        } else {
            State::Now
        };
        let directory = match (p.directory, p.store_ready && !p.failed) {
            (Some(_), _) => State::Done,
            (None, true) => State::Now,
            (None, false) => State::Todo,
        };
        let messages = match (p.catch_up, p.directory.is_some() && !p.failed) {
            (Some((d, t)), _) if d >= t => State::Done,
            (_, true) => State::Now,
            _ => State::Todo,
        };
        let waiting = t!(cx, "onboarding-sync-waiting").into_owned();
        let encrypt_detail = if p.store_ready {
            t!(cx, "onboarding-sync-encrypt-detail").into_owned()
        } else {
            t!(cx, "onboarding-sync-store-opening").into_owned()
        };
        let channels_detail = match p.directory {
            Some((c, _)) => t!(cx, "onboarding-sync-channels-count", count = c).into_owned(),
            None => waiting.clone(),
        };
        let people_detail = match p.directory {
            Some((_, m)) => t!(cx, "onboarding-sync-people-count", count = m).into_owned(),
            None => waiting.clone(),
        };
        let messages_detail = match p.catch_up {
            Some((d, t)) => t!(
                cx,
                "onboarding-sync-messages-count",
                done = d.min(t),
                total = t
            )
            .into_owned(),
            None => waiting.clone(),
        };
        let steps = div()
            .flex()
            .flex_col()
            .px(metrics::SPACE_6)
            .py(metrics::SPACE_2)
            .rounded(metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_background)
            .text_size(metrics::FONT_SIZE_MD)
            .child(row(
                directory,
                IconName::Hash,
                t!(cx, "onboarding-sync-channels").into_owned(),
                channels_detail,
                false,
            ))
            .child(row(
                directory,
                IconName::Users,
                t!(cx, "onboarding-sync-people").into_owned(),
                people_detail,
                false,
            ))
            .child(row(
                messages,
                IconName::Refresh,
                t!(cx, "onboarding-sync-messages").into_owned(),
                messages_detail,
                false,
            ))
            .child(row(
                store,
                IconName::Lock,
                t!(cx, "onboarding-sync-store").into_owned(),
                encrypt_detail,
                true,
            ));
        let bar = |fraction: f32, tall: bool| {
            div()
                .flex_1()
                .h(if tall {
                    metrics::SPACE_4
                } else {
                    metrics::SPACE_3
                })
                .rounded_full()
                .bg(tokens.bg_sunken)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(fraction.clamp(0.0, 1.0)))
                        .rounded_full()
                        .bg(tokens.signal),
                )
        };
        let mut col = div()
            .flex()
            .flex_col()
            .w(metrics::LAYOUT_FIRST_SYNC_WIDTH)
            .max_w_full()
            .h_full()
            .gap(metrics::SPACE_7)
            .pt(metrics::SPACE_7)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_6)
                    .child(crate::logo::logo(metrics::LAYOUT_SYNC_LOGO, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(metrics::SPACE_1)
                            .child(
                                div()
                                    .text_size(metrics::FONT_SIZE_3XL)
                                    .font_weight(metrics::FONT_WEIGHT_BOLD)
                                    .truncate()
                                    .child(
                                        t!(
                                            cx,
                                            "onboarding-sync-title",
                                            workspace = ws.name.clone()
                                        )
                                        .into_owned(),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_SIZE_SM)
                                    .text_color(colors.text_muted)
                                    .child(t!(cx, "onboarding-sync-body").into_owned()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_4)
                    .child(
                        div()
                            .debug_selector(|| "first-sync-percent".into())
                            .text_size(metrics::FONT_SIZE_3XL)
                            .line_height(relative(1.2))
                            .font_weight(metrics::FONT_WEIGHT_BOLD)
                            .child(t!(cx, "onboarding-sync-percent", percent = pct).into_owned()),
                    )
                    .child(div().flex().child(bar(f32::from(pct) / 100.0, true))),
            );
        if p.failed {
            col = col.child(error_banner(
                t!(cx, "onboarding-sync-failed", workspace = ws.name.clone()).into_owned(),
                error,
                &colors,
            ));
        }
        col = col.child(steps);
        let others: Vec<&WorkspaceSync> = sync
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != current)
            .map(|(_, w)| w)
            .collect();
        if !others.is_empty() {
            let mut list = div().flex().flex_col().gap(metrics::SPACE_5).child(
                div()
                    .text_size(metrics::FONT_SIZE_2XS)
                    .font_weight(metrics::FONT_WEIGHT_BOLD)
                    .text_color(tokens.text_subtle)
                    .child(t!(cx, "onboarding-sync-next").into_owned()),
            );
            for w in others {
                let status = if w.progress.done() {
                    t!(cx, "onboarding-sync-done").into_owned()
                } else if w.progress.percent() == 0 {
                    waiting.clone()
                } else {
                    t!(
                        cx,
                        "onboarding-sync-percent",
                        percent = w.progress.percent()
                    )
                    .into_owned()
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_5)
                        .child(
                            crate::badge::workspace_badge_sized(
                                &w.name,
                                None,
                                metrics::SPACE_8,
                                metrics::RADIUS_MD,
                            )
                            .into_any_element(),
                        )
                        .child(
                            div()
                                .w(metrics::LAYOUT_FIELD_XS)
                                .flex_none()
                                .truncate()
                                .text_size(metrics::FONT_SIZE_SM)
                                .child(w.name.clone()),
                        )
                        .child(bar(f32::from(w.progress.percent()) / 100.0, false))
                        .child(
                            div()
                                .flex_none()
                                .text_size(metrics::FONT_SIZE_XS)
                                .text_color(tokens.text_subtle)
                                .child(status),
                        ),
                );
            }
            col = col.child(list);
        }
        let open = on_activate(
            arrow_button(
                "first-sync-open",
                t!(cx, "onboarding-open").into_owned(),
                ButtonKind::Primary,
                can_finish,
                false,
                &colors,
            ),
            cx,
            |this, _, cx| this.finish(cx),
        );
        col = col.child(div().flex_1()).child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_5)
                .pb(metrics::SPACE_8)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .text_size(metrics::FONT_SIZE_XS)
                        .text_color(tokens.text_subtle)
                        .child(
                            Icon::new(IconName::Info)
                                .size(metrics::ICON_SIZE_SM)
                                .color(tokens.text_subtle),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(t!(cx, "onboarding-sync-note").into_owned()),
                        ),
                )
                .child(open),
        );
        div()
            .id("onboarding-page-first-sync")
            .debug_selector(|| "onboarding-page-first-sync".into())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .child(header(5, STEPS, None, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .px(metrics::SPACE_6)
                    .child(col),
            )
    }
}

/// The setup stepper (board Stepper): "Step n of 6", the step's name and one
/// segment per step, done ones in the accent, the current one in the signal.
pub fn stepper(current: usize, total: usize, cx: &App) -> Div {
    let current = current.clamp(1, total);
    let label = t!(cx, "onboarding-step", step = current, total = total).into_owned();
    stepper_with(current, total, label, cx)
}

/// [`stepper`] with the manual-entry sub-step: "Step 3b of 6".
pub fn stepper_manual(current: usize, total: usize, cx: &App) -> Div {
    let current = current.clamp(1, total);
    let label = t!(cx, "onboarding-step-manual", step = current, total = total).into_owned();
    stepper_with(current, total, label, cx)
}

fn stepper_with(current: usize, total: usize, label: String, cx: &App) -> Div {
    let colors = cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let l = i18n::gpui::localizer(cx);
    let name = match current {
        1 => t!(l, "onboarding-step-welcome"),
        2 => t!(l, "onboarding-step-provider"),
        3 => t!(l, "onboarding-step-sign-in"),
        4 => t!(l, "onboarding-step-pick"),
        5 => t!(l, "onboarding-step-sync"),
        _ => t!(l, "onboarding-step-tour"),
    }
    .into_owned();
    let mut segs = div().flex().items_center().gap(metrics::SPACE_2);
    for i in 1..=total {
        let (w, bg) = match i.cmp(&current) {
            // Board `.stp-seg.done`: the accent fill, not the lighter link text.
            std::cmp::Ordering::Less => {
                (metrics::LAYOUT_STEPPER_SEGMENT, colors.element_background)
            }
            std::cmp::Ordering::Equal => (metrics::LAYOUT_STEPPER_SEGMENT_ACTIVE, tokens.signal),
            std::cmp::Ordering::Greater => (metrics::LAYOUT_STEPPER_SEGMENT, colors.border_strong),
        };
        segs = segs.child(div().w(w).h(metrics::SPACE_2).rounded_full().bg(bg));
    }
    div()
        .debug_selector(|| "onboarding-stepper".into())
        .flex()
        .items_center()
        .gap(metrics::SPACE_5)
        .text_size(metrics::FONT_SIZE_XS)
        .child(
            div()
                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                .text_color(colors.text_muted)
                .child(label),
        )
        .child(
            div()
                .font_weight(metrics::FONT_WEIGHT_MEDIUM)
                .text_color(tokens.text_subtle)
                .child(name),
        )
        .child(segs)
}

/// A button with a label and a trailing or leading arrow.
fn arrow_button(
    id: &'static str,
    label: String,
    kind: ButtonKind,
    enabled: bool,
    leading: bool,
    colors: &ThemeColors,
) -> gpui::Stateful<Div> {
    let glyph = if kind == ButtonKind::Primary {
        colors.text_on_accent
    } else {
        colors.text
    };
    let icon = Icon::new(if leading {
        IconName::ArrowLeft
    } else {
        IconName::ArrowRight
    })
    .size(metrics::ICON_SIZE_BASE)
    .color(glyph);
    let frame = button_frame(id, kind, enabled, colors)
        .gap(metrics::SPACE_4)
        .debug_selector(move || id.into());
    if leading {
        frame.child(icon).child(label)
    } else {
        frame.child(label).child(icon)
    }
}

/// A footer link: the label in `colour`, a tab stop with the focus ring,
/// opening `url` on a click or Enter.
fn footer_link(
    id: &'static str,
    label: String,
    url: &'static str,
    colour: gpui::Hsla,
    colors: &ThemeColors,
) -> gpui::Stateful<Div> {
    on_activate_app(
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_none()
            .cursor_pointer()
            .role(gpui::Role::Link)
            .text_color(colour)
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(colors))
            .hover(|d| d.underline())
            .child(label),
        move |_, cx| cx.open_url(url),
    )
}

/// The footer line along the bottom edge: the info glyph and the sentence, then
/// the Privacy and licence links, and on Welcome (`version` given) the version
/// (board Welcome: links in the link colour; board ProviderPicker: muted
/// `.pp-link`s).
fn footer(text: String, version: Option<SharedString>, inset: gpui::Pixels, cx: &App) -> Div {
    let colors = *cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let link = if version.is_some() {
        colors.text_accent
    } else {
        colors.text_muted
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(metrics::SPACE_6)
        .px(inset)
        .py(metrics::LAYOUT_COMPACT_PAD)
        .border_t_1()
        .border_color(tokens.border_subtle)
        .text_size(metrics::FONT_SIZE_XS)
        .text_color(tokens.text_subtle)
        .child(
            Icon::new(IconName::Info)
                .size(metrics::ICON_SIZE_SM)
                .color(tokens.text_subtle),
        )
        .child(div().flex_1().min_w_0().child(text))
        .child(footer_link(
            "onboarding-privacy",
            cx.localizer()
                .format("i18n", "onboarding-footer-privacy", None)
                .into_owned(),
            PRIVACY_URL,
            link,
            &colors,
        ))
        .child(footer_link(
            "onboarding-licence",
            cx.localizer()
                .format("i18n", "onboarding-footer-licence", None)
                .into_owned(),
            LICENCE_URL,
            link,
            &colors,
        ))
        .children(version.map(|v| div().flex_none().child(v)))
}

/// The header row: the stepper centred, the language select (when given) at
/// the right.
fn header(step: usize, total: usize, language: Option<AnyElement>, cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(metrics::LAYOUT_TITLEBAR)
        .px(metrics::SPACE_6)
        .child(div().flex_1())
        .child(stepper(step, total, cx))
        .child(div().flex_1().flex().justify_end().children(language))
}

/// [`header`] with a rule under it and no language select (board
/// WorkspacePicker).
fn header_rule(step: usize, total: usize, cx: &App) -> Div {
    let tokens = parla_tokens(cx.theme());
    header(step, total, None, cx)
        .border_b_1()
        .border_color(tokens.border_subtle)
}

/// The brand signature: the three logo accents in a row.
pub fn signature(cx: &App) -> Div {
    let logo = parla_tokens(cx.theme()).logo;
    div()
        .flex()
        .flex_none()
        .w(metrics::LAYOUT_WELCOME_SIGNATURE_WIDTH)
        .h(metrics::LAYOUT_SIGNATURE_BAR)
        .child(div().flex_1().bg(logo.accent_1))
        .child(div().flex_1().bg(logo.accent_2))
        .child(div().flex_1().bg(logo.accent_3))
}

/// A square tile with initials on the sunken ground.
fn mono(text: String, size: gpui::Pixels, cx: &App) -> Div {
    let colors = cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(metrics::RADIUS_MD)
        .bg(tokens.bg_sunken)
        .border_1()
        .border_color(tokens.border_subtle)
        .text_color(colors.text)
        .text_size(metrics::FONT_SIZE_MD)
        .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
        .child(text)
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_next_page) {
            let focus = self.focus_handle_for(cx);
            window.focus(&focus, cx);
        }
        let colors = *cx.theme().colors();
        div()
            .id("onboarding")
            .debug_selector(|| "onboarding".into())
            .key_context("Onboarding")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .child(NavStack::new(&self.nav).size_full())
    }
}

/// The main pane before a conversation is open (board Onboarding, "You're
/// all set", behind the first-run tour): the brand signature, the title, what
/// was synced from `workspace`, and how to open a conversation.
pub fn welcome_pane(workspace: &str, channels: usize, direct: usize, cx: &App) -> Div {
    let theme = cx.theme();
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let l = i18n::gpui::localizer(cx);
    div()
        .debug_selector(|| "welcome-pane".into())
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(metrics::SPACE_5)
        .px(metrics::SPACE_9)
        .text_center()
        .child(signature(cx))
        .child(
            div()
                .text_size(metrics::FONT_SIZE_3XL)
                .font_weight(metrics::FONT_WEIGHT_BOLD)
                .text_color(colors.text)
                .child(t!(l, "welcome-all-set").into_owned()),
        )
        .child(
            div()
                .max_w(metrics::LAYOUT_DIALOG_MD)
                .text_size(metrics::FONT_SIZE_MD)
                .text_color(colors.text_muted)
                .child(
                    t!(
                        l,
                        "welcome-synced",
                        workspace = workspace.to_string(),
                        channels = channels as i64,
                        direct = direct as i64
                    )
                    .into_owned(),
                ),
        )
        .child(
            div()
                .text_size(metrics::FONT_SIZE_SM)
                .text_color(tokens.text_subtle)
                .child(t!(l, "welcome-pick").into_owned()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_weights_each_stage() {
        let mut p = SyncProgress::default();
        assert_eq!(p.percent(), 0);
        p.store_ready = true;
        assert_eq!(p.percent(), 10);
        p.directory = Some((1, 1));
        assert_eq!(p.percent(), 60);
        p.catch_up = Some((1, 2));
        assert_eq!(p.percent(), 80);
        assert!(!p.done());
        p.catch_up = Some((2, 2));
        assert_eq!(p.percent(), 100);
        assert!(p.done());
        assert!(
            SyncProgress {
                failed: true,
                ..Default::default()
            }
            .done()
        );
    }
}
