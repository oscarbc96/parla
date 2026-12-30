//! Provider-neutral sign-in screen. A provider describes how to sign in through
//! the [`SignIn`] trait (consent notice, options, input fields); this view
//! renders it and reports the workspace the user ended up with. Values typed
//! into fields are never logged or echoed.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, Subscription, Task, Window, div, prelude::*, relative,
};
use i18n::Translate as _;
use settings::WorkspaceKey;
use themes::ActiveTheme;

use crate::controls::{
    ButtonKind, IconButtonSize, button, button_frame, card, check_box, error_banner, field_frame,
    focus_style, icon_button_sized, no_focus_on_click, on_activate,
};
use crate::icon::{Icon, IconName};
use crate::pump::Steps;
use crate::text_input::TextInput;
use crate::workspace_picker::{WorkspacePicker, WorkspacePickerEvent, WorkspacePickerModel};
pub use sign_in_api::host_ready;
pub use sign_in_api::{
    Candidate, Capability, GpuiHost, GpuiWindow, HostConfirm, HostTask, HostWindow, OVERLAY_TOP,
    Proceed, ProviderLogo, RefreshOutcome, RefreshStep, SignIn, SignInError, SignInField,
    SignInFieldKind, SignInHost, SignInInsets, SignInOption, SignInResult, SignInText,
    WorkspaceAdder, WorkspaceChoice, WorkspacePickerSession, overlay_top,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInEvent {
    SignedIn(WorkspaceKey),
    /// Several workspaces were added at once; the first one opens.
    Added(Vec<WorkspaceKey>),
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Options,
    /// The fields of one option.
    Form(String),
    /// A sign-in is running (for example the browser window).
    Waiting,
    /// The provider signs in on another host than the typed one; nothing opens
    /// until the user continues.
    ConfirmHost {
        typed: String,
        host: String,
    },
    Pick(Vec<Candidate>),
    /// Several workspaces to tick before adding them.
    PickWorkspaces(Entity<WorkspacePicker>),
}

pub struct SignInScreen {
    signin: Rc<dyn SignIn>,
    options: Vec<SignInOption>,
    notice: Vec<SignInText>,
    consented: bool,
    step: Step,
    /// One input per field of the open form; dropped (with what was typed) when the
    /// sign-in ends or is cancelled.
    inputs: HashMap<String, Entity<TextInput>>,
    active: usize,
    /// Focus the active input on the next render (no window at hand yet).
    refocus: bool,
    error: Option<SignInText>,
    running: Option<Task<()>>,
    /// The rest of the sign-in that waits at `Step::ConfirmHost`.
    proceed: Option<Proceed>,
    /// The option of the latest run, to reopen its form.
    ran: Option<String>,
    picker: Option<Subscription>,
    /// The steps of the current run.
    steps: Option<Steps<RefreshStep>>,
    /// Workspaces the current run saved and reported.
    reported_refresh: Vec<WorkspaceKey>,
    /// The workspace this screen signs in to again, if it is not a new one.
    reauth: Option<WorkspaceKey>,
    focus: FocusHandle,
    /// Tab stops of the form's Back and Submit buttons, and of Cancel and
    /// Continue when another host is confirmed.
    back_focus: FocusHandle,
    submit_focus: FocusHandle,
    copy_focus: FocusHandle,
    /// Height of the first-run header the host draws above this screen.
    page_header: f32,
    /// Width of the first-run side panel the host draws to its left (0 when
    /// the screen is used alone).
    page_aside: f32,
    /// Secret fields the user chose to show in plain text.
    revealed: HashSet<String>,
    /// Reveal and paste tab stops of each secret field, by field id.
    field_actions: HashMap<String, (FocusHandle, FocusHandle)>,
}

impl EventEmitter<SignInEvent> for SignInScreen {}

impl SignInScreen {
    pub fn new(signin: Rc<dyn SignIn>, cx: &mut Context<Self>) -> Self {
        let notice = signin.notice();
        Self {
            options: signin.options(),
            consented: notice.is_empty(),
            notice,
            signin,
            step: Step::Options,
            inputs: HashMap::new(),
            active: 0,
            refocus: false,
            error: None,
            running: None,
            proceed: None,
            ran: None,
            picker: None,
            steps: None,
            reported_refresh: Vec::new(),
            reauth: None,
            focus: cx.focus_handle(),
            back_focus: cx.focus_handle().tab_stop(true),
            submit_focus: cx.focus_handle().tab_stop(true),
            copy_focus: cx.focus_handle().tab_stop(true),
            page_header: 0.0,
            page_aside: 0.0,
            revealed: HashSet::new(),
            field_actions: HashMap::new(),
        }
    }

    /// Saved workspaces reported so far by the running sign-in.
    pub fn reported_refresh(&self) -> &[WorkspaceKey] {
        &self.reported_refresh
    }

    /// Signs in again to `key`: a workspace list closes by itself once that
    /// workspace is refreshed.
    pub fn for_reauth(mut self, key: Option<WorkspaceKey>) -> Self {
        self.reauth = key;
        self
    }

    /// The workspace this screen signs in to again.
    pub fn reauth(&self) -> Option<&WorkspaceKey> {
        self.reauth.as_ref()
    }

    /// Takes the workspaces saved so far, by the running sign-in or by the open
    /// workspace list, for a host that ends the flow without an event. No more
    /// steps are taken: what the provider stores from now on is undone (the
    /// rule of [`WorkspaceAdder`]). The list's work ends too.
    pub fn take_reported_refresh(&mut self, cx: &mut App) -> Vec<WorkspaceKey> {
        let last = self.steps.take().map(|s| s.stop());
        for step in last.unwrap_or_default() {
            self.apply_step(step);
        }
        let mut keys = std::mem::take(&mut self.reported_refresh);
        if let Step::PickWorkspaces(picker) = &self.step {
            for key in picker.update(cx, |picker, _| picker.saved()) {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    pub fn step(&self) -> &Step {
        &self.step
    }

    pub fn notice(&self) -> &[SignInText] {
        &self.notice
    }

    pub fn consented(&self) -> bool {
        self.consented
    }

    pub fn error(&self) -> Option<&SignInText> {
        self.error.as_ref()
    }

    /// Tells the screen about the first-run page around it: the height of the
    /// header above it and the width of the side panel to its left. `0` for
    /// either means the screen is used alone.
    pub fn set_page_insets(&mut self, header: f32, aside: f32) {
        self.page_header = header;
        self.page_aside = aside;
    }

    /// Stops a running sign-in without [`SignInEvent::Cancelled`], for a host
    /// that takes the user somewhere else (Back, or the manual form). What it
    /// already saved counts, so that is still emitted.
    pub fn abandon(&mut self, cx: &mut Context<Self>) {
        let reported = self.take_reported_refresh(cx);
        if !reported.is_empty() {
            cx.emit(SignInEvent::Added(reported));
        }
        self.running = None;
        self.proceed = None;
        self.inputs.clear();
        self.picker = None;
        self.step = Step::Options;
        self.error = None;
        cx.notify();
    }

    /// Whether the provider has a manual entry option ("Enter manually instead").
    pub fn has_manual_option(&self) -> bool {
        self.signin.manual_option().is_some()
    }

    /// Stops the running sign-in and opens the provider's manual entry option.
    pub fn enter_manually(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(option) = self.signin.manual_option() else {
            return;
        };
        self.abandon(cx);
        self.choose(&option, window, cx);
    }

    /// Shows or hides the text of a secret field.
    fn toggle_secret(&mut self, field: &str, cx: &mut Context<Self>) {
        let show = !self.revealed.contains(field);
        if show {
            self.revealed.insert(field.to_string());
        } else {
            self.revealed.remove(field);
        }
        if let Some(input) = self.inputs.get(field) {
            input.update(cx, |i, _| i.set_masked(!show));
        }
        cx.notify();
    }

    /// Replaces a field's text with the clipboard's, trimmed.
    fn paste_field(&mut self, field: &str, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        if let Some(input) = self.inputs.get(field) {
            input.update(cx, |i, cx| i.set_text(text.trim(), cx));
        }
        cx.notify();
    }

    /// The "Where to find them" panel beside a form, from the provider's steps
    /// and warning.
    fn form_aside(&self, option: &SignInOption, cx: &App) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let loc = i18n::gpui::localizer(cx);
        let mut panel = div()
            .debug_selector(|| "sign-in-form-aside".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(themes::metrics::LAYOUT_MANUAL_ASIDE)
            .h_full()
            .gap(themes::metrics::SPACE_6)
            .px(themes::metrics::SPACE_8)
            .py(themes::metrics::SPACE_9)
            .border_l(themes::metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .bg(colors.surface_background)
            .child(
                div()
                    .text_size(themes::metrics::font_size_2xs())
                    .font_weight(themes::metrics::font_weight_bold())
                    .text_color(tokens.text_subtle)
                    .child(t!(cx, "sign-in-where").into_owned()),
            );
        for (n, step) in self.signin.option_steps(&option.id).iter().enumerate() {
            panel = panel.child(
                div()
                    .flex()
                    .items_start()
                    .gap(themes::metrics::SPACE_4)
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(themes::metrics::text_rows(
                                themes::metrics::SPACE_7,
                                &[themes::metrics::font_size_2xs()],
                            ))
                            .rounded(themes::metrics::radius_sm())
                            .bg(colors.accent_soft)
                            .text_color(tokens.accent_soft_text)
                            .text_size(themes::metrics::font_size_2xs())
                            .font_weight(themes::metrics::font_weight_bold())
                            .child((n + 1).to_string()),
                    )
                    .child(div().flex_1().min_w_0().child(step.resolve(&loc))),
            );
        }
        panel = panel.child(
            div()
                .flex_none()
                .w_full()
                .h(themes::metrics::border_width_hairline())
                .bg(colors.border),
        );
        if let Some(warning) = self.signin.option_warning(&option.id) {
            panel = panel.child(
                div()
                    .flex()
                    .gap(themes::metrics::SPACE_4)
                    .p(themes::metrics::SPACE_5)
                    .rounded(themes::metrics::radius_md())
                    .bg(tokens.warning_soft)
                    .child(
                        Icon::new(IconName::Alert)
                            .size(themes::metrics::ICON_SIZE_LG)
                            .color(cx.theme().status().warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(themes::metrics::font_size_xs())
                            .line_height(relative(themes::metrics::line_height_body()))
                            .text_color(colors.text)
                            .child(warning.resolve(&loc)),
                    ),
            );
        }
        if let Some(url) = self.signin.option_guide(&option.id) {
            panel = panel.child(crate::controls::on_activate_app(
                div()
                    .id("sign-in-guide")
                    .debug_selector(|| "sign-in-guide".into())
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_3)
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors))
                    .role(gpui::Role::Link)
                    .text_size(themes::metrics::font_size_sm())
                    .font_weight(themes::metrics::font_weight_semibold())
                    .text_color(colors.text_accent)
                    .child(
                        cx.localizer()
                            .format("i18n", "sign-in-guide", None)
                            .into_owned(),
                    )
                    .child(
                        Icon::new(IconName::External)
                            .size(themes::metrics::ICON_SIZE_SM)
                            .color(colors.text_accent),
                    ),
                move |_, cx| cx.open_url(&url),
            ));
        }
        panel
    }

    pub fn set_consent(&mut self, on: bool, cx: &mut Context<Self>) {
        self.consented = on;
        cx.notify();
    }

    fn option(&self, id: &str) -> Option<&SignInOption> {
        self.options.iter().find(|o| o.id == id)
    }

    /// Picks an option: opens its form, or runs it when it has no fields.
    /// Does nothing until the consent box is ticked.
    pub fn choose(&mut self, option: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.consented {
            return;
        }
        let Some(has_fields) = self.option(option).map(|o| !o.fields.is_empty()) else {
            return;
        };
        self.error = None;
        if !has_fields {
            self.start(option.to_string(), window, cx);
        } else {
            self.open_form(option, window, cx);
            cx.notify();
        }
    }

    /// Opens the form of `option` with empty inputs (masked for secret fields) and
    /// focuses the first.
    fn open_form(&mut self, option: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.make_inputs(option, cx);
        self.focus_active(window, cx);
    }

    /// Fresh empty inputs for the fields of `option`, and its form as the step.
    fn make_inputs(&mut self, option: &str, cx: &mut Context<Self>) {
        let fields = self.option(option).map(|o| o.fields.clone());
        self.inputs.clear();
        self.field_actions.clear();
        self.revealed.clear();
        for f in fields.unwrap_or_default() {
            let secret = f.kind == SignInFieldKind::Secret;
            let input = cx.new(|cx| {
                let mut i = TextInput::new(cx);
                i.set_single_line(true);
                i.set_masked(secret);
                i
            });
            if secret {
                self.field_actions.insert(
                    f.id.clone(),
                    (
                        cx.focus_handle().tab_stop(true),
                        cx.focus_handle().tab_stop(true),
                    ),
                );
            }
            self.inputs.insert(f.id, input);
        }
        self.active = 0;
        self.step = Step::Form(option.to_string());
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.step, Step::ConfirmHost { .. }) {
            // On Cancel: a stray Enter must not open the other host.
            window.focus(&self.back_focus, cx);
            return;
        }
        let handle = match self.active_field().and_then(|f| self.inputs.get(&f)) {
            Some(i) => i.read(cx).focus_handle(cx),
            None => self.focus.clone(),
        };
        window.focus(&handle, cx);
    }

    /// The text typed in `field` so far (empty after sign-in ends or is cancelled).
    pub fn field_value(&self, field: &str, cx: &App) -> String {
        self.inputs
            .get(field)
            .map_or_else(String::new, |i| i.read(cx).text().to_string())
    }

    pub fn set_field(&mut self, field: &str, value: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.inputs.get(field) {
            i.update(cx, |i, cx| i.set_text(value, cx));
        }
        cx.notify();
    }

    /// Runs the option whose form is open.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Step::Form(option) = self.step.clone()
            && self.consented
        {
            self.start(option, window, cx);
        }
    }

    fn start(&mut self, option: String, window: &mut Window, cx: &mut Context<Self>) {
        let fields = self.option(&option).map(|o| o.fields.clone());
        let values: Vec<(String, String)> = fields
            .unwrap_or_default()
            .iter()
            .map(|f| {
                (
                    f.id.clone(),
                    self.inputs
                        .get(&f.id)
                        .map(|i| i.read(cx).text().trim().to_string())
                        .unwrap_or_default(),
                )
            })
            .collect();
        self.reported_refresh.clear();
        let (progress, rx) = futures::channel::mpsc::unbounded();
        let work = {
            let host = sign_in_api::GpuiHost::new(window, cx);
            self.signin.run(&option, values, progress, &host)
        };
        let task = cx.spawn(async move |_, _| work.await);
        self.step = Step::Waiting;
        self.ran = Some(option);
        let steps = Steps::new(rx);
        let rx = steps.stream();
        self.steps = Some(steps);
        self.running = Some(self.drive(task, rx, cx, |this, r, cx| this.finished(r, cx)));
        cx.notify();
    }

    /// Runs `task`, reporting its refresh steps as they come, then `done` with its
    /// result (after any steps still queued).
    fn drive<R: Unpin + 'static>(
        &self,
        task: Task<R>,
        rx: impl futures::Stream<Item = RefreshStep> + Unpin + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        crate::pump::pump(
            task,
            rx,
            cx,
            |this, step, cx| this.report_refresh(step, cx),
            done,
        )
    }

    fn report_refresh(&mut self, step: RefreshStep, cx: &mut Context<Self>) {
        self.apply_step(step);
        cx.notify();
    }

    fn apply_step(&mut self, step: RefreshStep) {
        if let RefreshOutcome::Updated(key) = step.outcome
            && !self.reported_refresh.iter().any(|k| k == &key)
        {
            self.reported_refresh.push(key);
        }
    }

    fn finished(&mut self, result: Result<SignInResult, SignInError>, cx: &mut Context<Self>) {
        self.running = None;
        self.steps = None;
        if result
            .as_ref()
            .is_ok_and(|r| !matches!(r, SignInResult::ConfirmHost(_)))
        {
            // Typed values can hold tokens or cookies; keep them only while a retry may need them.
            self.inputs.clear();
        }
        match result {
            Ok(SignInResult::Workspaces(found)) => match sign_in_api::ready_candidates(found) {
                Err(text) => self.fail(text),
                Ok(ready) => match ready.len() {
                    1 => {
                        let key = ready[0].key.clone();
                        self.step = Step::Options;
                        self.reported_refresh.clear();
                        cx.emit(SignInEvent::SignedIn(key));
                    }
                    _ => self.step = Step::Pick(ready),
                },
            },
            Ok(SignInResult::Restart(found)) => {
                let mut keys: Vec<WorkspaceKey> = sign_in_api::ready_candidates(found)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| c.key)
                    .collect();
                let reported = std::mem::take(&mut self.reported_refresh);
                for key in reported {
                    if !keys.iter().any(|k| k == &key) {
                        keys.push(key);
                    }
                }
                if keys.is_empty() {
                    self.fail(sign_in_api::SignInText::no_workspace());
                } else {
                    self.step = Step::Options;
                    cx.emit(SignInEvent::Added(keys));
                }
            }
            Ok(SignInResult::ConfirmHost(confirm)) => {
                self.proceed = Some(confirm.proceed);
                self.step = Step::ConfirmHost {
                    typed: confirm.typed,
                    host: confirm.host,
                };
                self.refocus = true;
            }
            Ok(SignInResult::Pick(session)) => {
                self.picker = None;
                let reauth = self.reauth.clone();
                let picker = cx.new(|cx| {
                    WorkspacePicker::new(
                        WorkspacePickerModel::new(session.choices),
                        session.adder,
                        session.refreshed,
                        session.refresh,
                        cx,
                    )
                    .for_reauth(reauth)
                });
                let sub = cx.subscribe(&picker, |this, _, ev: &WorkspacePickerEvent, cx| {
                    match ev {
                        WorkspacePickerEvent::Added(keys) => {
                            this.picker = None;
                            this.step = Step::Options;
                            cx.emit(SignInEvent::Added(keys.clone()));
                        }
                        WorkspacePickerEvent::Cancelled => this.cancel(cx),
                    }
                    cx.notify();
                });
                self.picker = Some(sub);
                self.step = Step::PickWorkspaces(picker);
            }
            Err(SignInError::SwitchTo { option, reason }) => {
                self.make_inputs(&option, cx);
                self.refocus = true;
                self.error = Some(reason);
            }
            Err(SignInError::Failed(m)) => self.fail(m),
        }
        cx.notify();
    }

    /// Goes on with a sign-in that waits at [`Step::ConfirmHost`].
    pub fn accept_host(&mut self, cx: &mut Context<Self>) {
        let Some(proceed) = self.proceed.take() else {
            return;
        };
        let work = proceed();
        self.step = Step::Waiting;
        // Continue goes away with its focus.
        self.refocus = true;
        self.running = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| this.finished(result, cx)).ok();
        }));
        cx.notify();
    }

    /// Goes from [`Step::ConfirmHost`] back to the form it came from, with what
    /// was typed still in it. `false` at any other step, or when no form led
    /// there.
    pub fn back_to_form(&mut self, cx: &mut Context<Self>) -> bool {
        if !matches!(self.step, Step::ConfirmHost { .. }) || !self.reported_refresh.is_empty() {
            return false;
        }
        let Some(option) = self
            .ran
            .clone()
            .filter(|id| self.option(id).is_some_and(|o| !o.fields.is_empty()))
        else {
            return false;
        };
        self.proceed = None;
        self.step = Step::Form(option);
        self.refocus = true;
        cx.notify();
        true
    }

    fn fail(&mut self, message: SignInText) {
        self.step = Step::Options;
        self.error = Some(message);
    }

    pub fn pick(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        let known = matches!(&self.step, Step::Pick(c) if c.iter().any(|c| &c.key == key));
        if known {
            // Every listed workspace was saved; the host restarts them all and
            // opens the picked one.
            let mut keys: Vec<WorkspaceKey> = match &self.step {
                Step::Pick(c) => c
                    .iter()
                    .filter(|c| &c.key != key)
                    .map(|c| c.key.clone())
                    .collect(),
                _ => Vec::new(),
            };
            self.step = Step::Options;
            self.reported_refresh.clear();
            if keys.is_empty() {
                cx.emit(SignInEvent::SignedIn(key.clone()));
            } else {
                keys.push(key.clone());
                cx.emit(SignInEvent::Added(keys));
            }
            cx.notify();
        }
    }

    /// Abandons a running sign-in (drops its task, which closes any window).
    /// Workspaces it already saved and reported are restarted. At the other
    /// host's step it only goes back to the form (see [`Self::back_to_form`]).
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.back_to_form(cx) {
            return;
        }
        // Its focused button goes away: the keyboard stays on the screen.
        self.refocus |= matches!(self.step, Step::ConfirmHost { .. });
        let reported = self.take_reported_refresh(cx);
        self.running = None;
        self.proceed = None;
        self.inputs.clear();
        self.picker = None;
        self.step = Step::Options;
        self.error = None;
        if reported.is_empty() {
            cx.emit(SignInEvent::Cancelled);
        } else {
            cx.emit(SignInEvent::Added(reported));
        }
        cx.notify();
    }

    fn active_field(&self) -> Option<String> {
        let Step::Form(option) = &self.step else {
            return None;
        };
        self.option(option)?
            .fields
            .get(self.active)
            .map(|f| f.id.clone())
    }

    /// Keys the screen handles: Tab and Shift-Tab move through the controls,
    /// Enter submits the form and Escape leaves it.
    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.platform || m.control || m.alt {
            return;
        }
        match k.key.as_str() {
            "tab" => {
                if matches!(self.step, Step::Form(_)) {
                    self.tab_in_form(m.shift, window, cx);
                } else if m.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
            "enter" if self.active_field().is_some() => self.submit(window, cx),
            "escape" if self.active_field().is_some() => {
                self.step = Step::Options;
                window.focus(&self.focus, cx);
            }
            "escape" if matches!(self.step, Step::ConfirmHost { .. }) => self.cancel(cx),
            _ => return,
        }
        // The field must not also insert the tab.
        cx.stop_propagation();
        cx.notify();
    }

    /// Tab order of a form: Copy (when it has one), then each field with its
    /// reveal and paste buttons, then Back and Submit, wrapping.
    fn tab_in_form(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Form(option) = self.step.clone() else {
            return;
        };
        let Some(o) = self.option(&option).cloned() else {
            return;
        };
        let mut stops: Vec<(FocusHandle, Option<usize>)> = Vec::new();
        if o.copy.is_some() {
            stops.push((self.copy_focus.clone(), None));
        }
        for (i, f) in o.fields.iter().enumerate() {
            if let Some(input) = self.inputs.get(&f.id) {
                stops.push((input.read(cx).focus_handle(cx), Some(i)));
            }
            if let Some((reveal, paste)) = self.field_actions.get(&f.id) {
                stops.push((reveal.clone(), Some(i)));
                stops.push((paste.clone(), Some(i)));
            }
        }
        stops.push((self.back_focus.clone(), None));
        stops.push((self.submit_focus.clone(), None));
        if stops.is_empty() {
            return;
        }
        let current = stops.iter().position(|(h, _)| h.is_focused(window));
        let next = match (current, back) {
            (None, false) => 0,
            (None, true) => stops.len() - 1,
            (Some(c), false) => (c + 1) % stops.len(),
            (Some(c), true) => (c + stops.len() - 1) % stops.len(),
        };
        let (handle, field) = stops.remove(next);
        if let Some(field) = field {
            self.active = field;
        }
        window.focus(&handle, cx);
    }
}

impl Focusable for SignInScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SignInScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus) {
            self.focus_active(window, cx);
        }
        let colors = *cx.theme().colors();
        let error_colour = cx.theme().status().error;
        let control_border = themes::parla_tokens(cx.theme()).border_control;
        let tokens = themes::parla_tokens(cx.theme());
        let loc = i18n::gpui::localizer(cx);
        let primary = ButtonKind::Primary;
        let secondary = ButtonKind::Secondary;
        if self.step == Step::Waiting {
            self.signin.set_window_insets(SignInInsets {
                top: self.page_header,
                left: self.page_aside,
                bottom: themes::metrics::LAYOUT_SIGN_IN_NOTE.as_f32(),
            });
            self.signin.layout_window(&sign_in_api::GpuiWindow(window));
            // One height for the three controls, centred in the bar.
            let control = themes::metrics::ruled_rows(
                themes::metrics::LAYOUT_TITLEBAR_BUTTON,
                &[themes::metrics::font_size_sm()],
                themes::metrics::border_width_hairline() * 2.0,
            );
            let cancel = on_activate(
                button(
                    "cancel",
                    cx.localizer()
                        .format("i18n", "sign-in-cancel", None)
                        .into_owned(),
                    secondary,
                    true,
                    &colors,
                )
                .h(control)
                .min_h(control)
                .py(themes::metrics::SPACE_0),
                cx,
                |this, _, cx| this.cancel(cx),
            );
            return div()
                .flex()
                .flex_col()
                .size_full()
                .bg(colors.background)
                .text_color(colors.text)
                .child(
                    // The browser bar: the page below belongs to the provider and
                    // covers everything under it.
                    div()
                        .debug_selector(|| "sign-in-browser-bar".into())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(themes::metrics::SPACE_4)
                        .h(OVERLAY_TOP)
                        // Lines up with the macOS traffic lights above.
                        .px(themes::metrics::SPACE_6)
                        .child(
                            div()
                                .debug_selector(|| "sign-in-address".into())
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(themes::metrics::SPACE_4)
                                .h(control)
                                .px(themes::metrics::SPACE_5)
                                .rounded(themes::metrics::radius_full())
                                .border(themes::metrics::border_width_hairline())
                                .border_color(colors.border)
                                .bg(colors.surface_background)
                                .text_size(themes::metrics::font_size_sm())
                                .child(
                                    Icon::new(IconName::Lock)
                                        .size(themes::metrics::ICON_SIZE_SM)
                                        .color(cx.theme().status().success),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(colors.text_muted)
                                        .child(
                                            cx.localizer()
                                                .format("i18n", "sign-in-waiting", None)
                                                .into_owned(),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(|| "sign-in-private-chip".into())
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(themes::metrics::SPACE_2)
                                .h(control)
                                .px(themes::metrics::SPACE_5)
                                .rounded(themes::metrics::radius_full())
                                .border(themes::metrics::border_width_hairline())
                                .border_color(colors.border)
                                .bg(tokens.bg_sunken)
                                .text_size(themes::metrics::font_size_xs())
                                .text_color(colors.text_muted)
                                .child(
                                    Icon::new(IconName::Eye)
                                        .size(themes::metrics::ICON_SIZE_SM)
                                        .color(colors.text_muted),
                                )
                                .child(t!(cx, "sign-in-private").into_owned()),
                        )
                        .child(cancel.debug_selector(|| "sign-in-cancel".into())),
                )
                // The pane the provider's window is placed over.
                .child(
                    div()
                        .debug_selector(|| "sign-in-browser-pane".into())
                        .flex_1()
                        .min_h_0(),
                )
                .child(
                    div()
                        .debug_selector(|| "sign-in-browser-note".into())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(themes::metrics::SPACE_3)
                        .h(themes::metrics::LAYOUT_SIGN_IN_NOTE)
                        .px(themes::metrics::SPACE_6)
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(
                            Icon::new(IconName::Info)
                                .size(themes::metrics::ICON_SIZE_SM)
                                .color(tokens.text_subtle),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(t!(cx, "sign-in-browser-note").into_owned()),
                        ),
                );
        }
        if let Step::PickWorkspaces(picker) = &self.step {
            self.signin.set_window_insets(SignInInsets {
                top: self.page_header,
                ..SignInInsets::default()
            });
            self.signin.layout_window(&sign_in_api::GpuiWindow(window));
            return div().flex().size_full().child(picker.clone());
        }
        let form_option = match &self.step {
            Step::Form(option) => self.option(option).cloned(),
            _ => None,
        };
        let mut col = div()
            .key_context("SignIn")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_col()
            .w_full()
            .gap(themes::metrics::SPACE_7)
            .p(themes::metrics::SPACE_9)
            .max_w(themes::metrics::LAYOUT_SIGN_IN_CONTENT_MAX);
        // A form names itself with its option; the welcome screens carry the wordmark.
        if form_option.is_none() {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_5)
                    .child(crate::logo::logo(themes::metrics::SPACE_12, cx))
                    .child(
                        div()
                            .text_size(themes::metrics::font_size_4xl())
                            .font_weight(themes::metrics::font_weight_bold())
                            .child(t!(cx, "sign-in-wordmark").into_owned()),
                    ),
            );
        }
        let manual = self.signin.manual_option();
        let title = match &form_option {
            // Board ManualEntry: the pasted-credentials form has its own title.
            Some(o) if manual.as_deref() == Some(o.id.as_str()) => {
                t!(cx, "sign-in-manual-title").into_owned()
            }
            Some(o) => o.label.resolve(&loc),
            None => {
                let mut args = i18n::FluentArgs::new();
                args.set("provider", self.signin.provider_name());
                cx.localizer()
                    .format("i18n", "sign-in-title", Some(&args))
                    .into_owned()
            }
        };
        col = col.child(
            div()
                .text_size(themes::metrics::font_size_3xl())
                .font_weight(themes::metrics::font_weight_bold())
                .child(title),
        );
        if let Some(e) = &self.error {
            col = col.child(error_banner(e.resolve(&loc), error_colour, &colors));
        }
        match self.step.clone() {
            Step::Options => {
                if !self.notice.is_empty() {
                    let mut notice = card(&colors)
                        .text_size(themes::metrics::font_size_md())
                        .text_color(colors.text_muted);
                    for line in &self.notice {
                        notice = notice.child(div().child(line.resolve(&loc)));
                    }
                    col = col.child(notice);
                    let box_ = div()
                        .id("consent")
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_4)
                        .py(themes::metrics::SPACE_2)
                        .rounded(themes::metrics::radius_sm())
                        .border(themes::metrics::border_width_hairline())
                        .border_color(gpui::transparent_black())
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(focus_style(&colors))
                        .child(check_box(
                            "consent-check",
                            self.consented,
                            &colors,
                            control_border,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(themes::metrics::font_size_md())
                                .child(t!(cx, "sign-in-consent").into_owned()),
                        );
                    col = col.child(on_activate(box_, cx, |this, _, cx| {
                        let on = !this.consented;
                        this.set_consent(on, cx);
                    }));
                }
                for (n, o) in self.options.iter().enumerate() {
                    let id = o.id.clone();
                    let sel = format!("sign-in-opt-{}", o.id);
                    col = col.child(on_activate(
                        button(
                            format!("opt-{}", o.id),
                            o.label.resolve(&loc),
                            if n == 0 { primary } else { secondary },
                            self.consented,
                            &colors,
                        )
                        .debug_selector(move || sel.clone()),
                        cx,
                        move |this, window, cx| this.choose(&id, window, cx),
                    ));
                }
            }
            Step::Form(option) => {
                if let Some(o) = self.option(&option).cloned() {
                    if let Some(help) = &o.help {
                        col = col.child(
                            div()
                                .text_size(themes::metrics::font_size_sm())
                                .text_color(colors.text_muted)
                                .child(help.resolve(&loc)),
                        );
                    }
                    if let Some(copy) = o.copy.clone() {
                        // The option is in the key: the mark stays with what it copied.
                        let key = gpui::SharedString::from(format!("sign-in-copy:{option}"));
                        let press_key = key.clone();
                        col = col.child(on_activate(
                            button(
                                "copy",
                                crate::copy_feedback::label(
                                    &key,
                                    cx.localizer()
                                        .format("i18n", "sign-in-copy", None)
                                        .into_owned(),
                                    cx,
                                ),
                                secondary,
                                true,
                                &colors,
                            )
                            .track_focus(&self.copy_focus)
                            .children(crate::copy_feedback::live_region(&key, cx)),
                            cx,
                            move |_, _, cx| {
                                crate::copy_feedback::copy(
                                    press_key.clone(),
                                    ClipboardItem::new_string(copy.clone()),
                                    cx,
                                )
                            },
                        ));
                    }
                    for (i, f) in o.fields.iter().enumerate() {
                        let focused = self.inputs.get(&f.id).is_some_and(|input| {
                            input.read(cx).focus_handle(cx).is_focused(window)
                        });
                        let value = self.field_value(&f.id, cx);
                        let status = self.signin.field_status(&option, &f.id, &value);
                        let mut frame = field_frame(focused, &colors, control_border).child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .children(self.inputs.get(&f.id).cloned()),
                        );
                        if f.kind == SignInFieldKind::Secret
                            && let Some((reveal, paste_handle)) = self.field_actions.get(&f.id)
                        {
                            let shown = self.revealed.contains(&f.id);
                            let (icon, label) = if shown {
                                (IconName::EyeOff, t!(cx, "sign-in-hide-secret").into_owned())
                            } else {
                                (IconName::Eye, t!(cx, "sign-in-show-secret").into_owned())
                            };
                            let this = cx.entity().downgrade();
                            let id = f.id.clone();
                            let toggle = icon_button_sized(
                                gpui::SharedString::from(format!("reveal-{}", f.id)),
                                icon,
                                label,
                                IconButtonSize::Small,
                                &colors,
                                move |_, cx| {
                                    this.update(cx, |s, cx| s.toggle_secret(&id, cx)).ok();
                                },
                            )
                            .debug_selector({
                                let id = f.id.clone();
                                move || format!("sign-in-reveal-{}", id)
                            })
                            .track_focus(reveal);
                            let this = cx.entity().downgrade();
                            let id = f.id.clone();
                            let paste = icon_button_sized(
                                gpui::SharedString::from(format!("paste-{}", f.id)),
                                IconName::Copy,
                                t!(cx, "sign-in-paste-secret").into_owned(),
                                IconButtonSize::Small,
                                &colors,
                                move |_, cx| {
                                    this.update(cx, |s, cx| s.paste_field(&id, cx)).ok();
                                },
                            )
                            .debug_selector({
                                let id = f.id.clone();
                                move || format!("sign-in-paste-{}", id)
                            })
                            .track_focus(paste_handle);
                            frame = frame
                                .gap(themes::metrics::SPACE_2)
                                .child(no_focus_on_click(toggle))
                                .child(no_focus_on_click(paste));
                        }
                        let mut field = div()
                            .id(gpui::SharedString::from(format!("field-{}", f.id)))
                            .debug_selector({
                                let id = f.id.clone();
                                move || format!("sign-in-field-{}", id)
                            })
                            .flex()
                            .flex_col()
                            .gap(themes::metrics::SPACE_3)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.active = i;
                                this.focus_active(window, cx);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(themes::metrics::font_size_xs())
                                    .font_weight(themes::metrics::font_weight_semibold())
                                    .text_color(colors.text_muted)
                                    .child(f.label.resolve(&loc)),
                            )
                            .child(frame);
                        if let Some(status) = status {
                            field = field.child(
                                div()
                                    .debug_selector({
                                        let id = f.id.clone();
                                        move || format!("sign-in-status-{}", id)
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(themes::metrics::SPACE_3)
                                    .text_size(themes::metrics::font_size_xs())
                                    .text_color(cx.theme().status().success)
                                    .child(
                                        Icon::new(IconName::CheckCircle)
                                            .size(themes::metrics::ICON_SIZE_SM)
                                            .color(cx.theme().status().success),
                                    )
                                    .child(status.resolve(&loc)),
                            );
                        }
                        col = col.child(field);
                    }
                    let back = on_activate(
                        button_frame("back", secondary, true, &colors)
                            .gap(themes::metrics::SPACE_3)
                            .child(
                                crate::icon::Icon::new(crate::icon::IconName::ArrowLeft)
                                    .size(themes::metrics::ICON_SIZE_SM)
                                    .color(colors.text),
                            )
                            .child(t!(cx, "sign-in-back").into_owned())
                            .track_focus(&self.back_focus),
                        cx,
                        |this, window, cx| {
                            this.step = Step::Options;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        },
                    );
                    let submit = on_activate(
                        button(
                            "submit",
                            cx.localizer()
                                .format("i18n", "sign-in-submit", None)
                                .into_owned(),
                            primary,
                            true,
                            &colors,
                        )
                        .track_focus(&self.submit_focus),
                        cx,
                        |this, window, cx| this.submit(window, cx),
                    );
                    let keychain = div()
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_3)
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(
                            Icon::new(IconName::Key)
                                .size(themes::metrics::ICON_SIZE_SM)
                                .color(tokens.text_subtle),
                        )
                        .child(t!(cx, "sign-in-keychain").into_owned());
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(themes::metrics::SPACE_5)
                            .child(back)
                            .child(div().flex_1())
                            .child(keychain)
                            .child(submit),
                    );
                }
            }
            Step::Waiting => {}
            Step::PickWorkspaces(_) => {}
            Step::ConfirmHost { typed, host } => {
                let text = t!(cx, "sign-in-other-host", typed = typed.as_str()).into_owned();
                // One label, so the host is announced with the text.
                let label = t!(
                    cx,
                    "sign-in-other-host-label",
                    typed = typed,
                    host = host.as_str()
                )
                .into_owned();
                let hint: gpui::SharedString =
                    t!(cx, "sign-in-other-host-hint").into_owned().into();
                let dialog = div()
                    .id("sign-in-other-host")
                    .debug_selector(|| "sign-in-other-host".into())
                    // The focus is on Cancel, so the text is announced.
                    .role(gpui::Role::AlertDialog)
                    .aria_label(label)
                    .aria_description(hint.clone())
                    .a11y_synthetic_children(crate::a11y::assertive_live_region)
                    .flex()
                    .flex_col()
                    .w_full()
                    .gap(themes::metrics::SPACE_7);
                let question = card(&colors)
                    .text_size(themes::metrics::font_size_md())
                    .child(text)
                    // Whole and wrapped, never cut: the end of a name is
                    // what tells two hosts apart.
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .font_family(crate::live_settings::code_font(cx))
                            .font_weight(themes::metrics::font_weight_bold())
                            .child(host),
                    )
                    .child(div().text_color(colors.text_muted).child(hint));
                let cancel = on_activate(
                    button(
                        "cancel",
                        cx.localizer()
                            .format("i18n", "sign-in-cancel", None)
                            .into_owned(),
                        secondary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "sign-in-other-host-cancel".into())
                    .track_focus(&self.back_focus),
                    cx,
                    |this, _, cx| this.cancel(cx),
                );
                let go_on = on_activate(
                    button(
                        "continue",
                        t!(cx, "sign-in-other-host-continue").into_owned(),
                        primary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "sign-in-other-host-continue".into())
                    .track_focus(&self.submit_focus),
                    cx,
                    |this, _, cx| this.accept_host(cx),
                );
                let buttons = div()
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_5)
                    .child(cancel)
                    .child(div().flex_1())
                    .child(go_on);
                col = col.child(dialog.child(question).child(buttons));
            }
            Step::Pick(found) => {
                col = col.child(
                    div()
                        .text_size(themes::metrics::font_size_md())
                        .text_color(colors.text_muted)
                        .child(t!(cx, "sign-in-pick").into_owned()),
                );
                for c in found {
                    let key = c.key.clone();
                    col = col.child(on_activate(
                        button(format!("pick-{}", c.key), c.name, secondary, true, &colors),
                        cx,
                        move |this, _, cx| this.pick(&key, cx),
                    ));
                }
            }
        }
        let widescreen = form_option
            .clone()
            .filter(|o| self.page_aside > 0.0 && !self.signin.option_steps(&o.id).is_empty());
        let mut page = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text);
        if let Some(o) = &widescreen {
            // Board ManualEntry: the form at the left, where to find the
            // credentials at the right.
            page = page.child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("sign-in-scroll")
                            .debug_selector(|| "sign-in-scroll".into())
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .child(col),
                    )
                    .child(self.form_aside(o, cx)),
            );
        } else {
            page = page
                .child(
                    // Scrolls when the card is taller than the window; `my_auto`
                    // centres it while it fits.
                    div()
                        .id("sign-in-scroll")
                        .debug_selector(|| "sign-in-scroll".into())
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .overflow_y_scroll()
                        .child(col.flex_none().my_auto()),
                )
                .child(
                    div()
                        .debug_selector(|| "sign-in-footer".into())
                        .flex_none()
                        .px(themes::metrics::SPACE_9)
                        .py(themes::metrics::SPACE_5)
                        .border_t(themes::metrics::border_width_hairline())
                        .border_color(colors.border)
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(t!(cx, "sign-in-independent").into_owned()),
                );
        }
        page
    }
}
