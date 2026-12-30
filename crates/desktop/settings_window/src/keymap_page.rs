//! The Keymap page of the Settings window (the SettingsKeymap board): every
//! action with its live binding, a search over titles and keys, All/Changed
//! filters, and per-row editing. Recording a binding captures the next
//! keystroke (before any binding runs), warns when the keys already run
//! another action in the same context, and writes `keymap.json` through
//! [`settings::edit_keymap_file`]; the keymap is rebound at once.

use components::a11y::Named as _;
use components::controls::{ButtonKind, button_small};
use components::icon::{Icon, IconName};
use components::settings_controls::{segment, segmented};
use components::shortcuts_sheet::key_caps;
use components::text_input::{TextInput, TextInputEvent};
use gpui::{
    Context, Entity, FocusHandle, Focusable as _, SharedString, Subscription, Window, div,
    prelude::*,
};
use themes::{ActiveTheme as _, ThemeColors, metrics};

use super::SettingsView;
use std::rc::Rc;

use crate::shortcuts::{self, Shortcut, Source};

/// The pane shortcut's context, shown as its first word.
const KEY_CONTEXT: &str = "Split || (Split > ThreadPanel)";

/// The readable name of a keymap context: the board's "Message (focused)" for
/// the app's Timeline context and "Text input" for TextInput, in the mono
/// context column. A context this build does not know stays as written.
pub fn context_label(l: &i18n::Localizer, context: Option<&str>) -> String {
    match context {
        None => t!(l, "settings-keymap-context-any"),
        Some("Composer") => t!(l, "settings-keymap-context-composer"),
        Some("Composer && send_cmd_enter") => t!(l, "settings-keymap-context-composer-send"),
        // A message's keys stay out of text fields inside the timeline (the
        // inline editor, the remind field): they are typed there.
        Some("Timeline") | Some("Timeline && !TextInput") => {
            t!(l, "settings-keymap-context-message")
        }
        Some("ThreadPanel && !TextInput") => t!(l, "settings-keymap-context-thread"),
        // Its list keys stay out of the sidebar's own fields (New section,
        // rename): Enter there submits the name.
        Some("Sidebar") | Some("Sidebar && !SidebarField") => {
            t!(l, "settings-keymap-context-sidebar")
        }
        Some("Workspace") => t!(l, "settings-keymap-context-workspace"),
        Some("TextInput") => t!(l, "settings-keymap-context-text-input"),
        Some("Picker") => t!(l, "settings-keymap-context-picker"),
        Some("ConfirmWrite") => t!(l, "settings-keymap-context-confirm-write"),
        // The pane shortcut; spelled out so a thread panel's own keys lose to it.
        Some(c @ KEY_CONTEXT) => return c[..5].to_string(),
        Some(other) => return other.to_string(),
    }
    .into_owned()
}

/// A `keymap.json`-style code span inside a sentence.
fn code_span(text: &'static str, font: SharedString, colors: &ThemeColors) -> gpui::Div {
    div()
        .debug_selector(|| "settings-keymap-subtitle-code".into())
        .font_family(font)
        .text_size(metrics::font_size_xs())
        .text_color(colors.text)
        .px(metrics::SPACE_2)
        .rounded(metrics::radius_2xs())
        .bg(colors.editor_background)
        .child(text)
}

/// A binding being recorded: the row and the keys pressed so far.
pub(super) struct Recording {
    row: Shortcut,
    keys: Option<String>,
    _intercept: Subscription,
}

/// The Keymap page's own state, made on first use.
pub(super) struct KeymapUi {
    search: Entity<TextInput>,
    record_focus: FocusHandle,
    recording: Option<Recording>,
    /// The "Search by keys" button's focus, and the keystroke interceptor
    /// while it waits for keys.
    key_focus: FocusHandle,
    key_search: Option<Subscription>,
    filter: Filter,
    /// The rows of the user keymap text they were built from.
    rows: Option<(String, Rc<Vec<Shortcut>>)>,
    _subs: Vec<Subscription>,
}

/// Which rows the page lists.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Changed,
    Conflicts,
}

/// The id of a row's control: the action, plus the keys and the context for a
/// second binding (Copy has the same keys in a message and in a text field).
fn row_id(prefix: &str, row: &Shortcut, first: bool) -> String {
    if first {
        format!("{prefix}-{}", row.action)
    } else {
        format!(
            "{prefix}-{}-{}-{}",
            row.action,
            row.keystrokes.as_deref().unwrap_or("none"),
            row.context.as_deref().unwrap_or("any")
        )
    }
}

impl SettingsView {
    fn keymap_path(&self) -> std::path::PathBuf {
        self.path.with_file_name("keymap.json")
    }

    /// The user keymap text: the one bound now, else the file read once.
    fn keymap_text(&self, cx: &mut Context<Self>) -> String {
        if cx.try_global::<shortcuts::LiveKeymap>().is_none() {
            let text = std::fs::read_to_string(self.keymap_path()).unwrap_or_default();
            cx.set_global(shortcuts::LiveKeymap { user: text });
        }
        cx.global::<shortcuts::LiveKeymap>().user.clone()
    }

    fn keymap_ui(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> &mut KeymapUi {
        if self.keymap.is_none() {
            let search = cx.new(TextInput::new);
            let ph = t!(l, "settings-keymap-search").into_owned();
            search.update(cx, |t, _| {
                t.set_single_line(true);
                t.set_placeholder(ph);
            });
            let subs = vec![cx.subscribe(&search, |_, _, _: &TextInputEvent, cx| cx.notify())];
            self.keymap = Some(KeymapUi {
                search,
                record_focus: cx.focus_handle(),
                recording: None,
                key_focus: cx.focus_handle().tab_stop(true),
                key_search: None,
                filter: Filter::All,
                rows: None,
                _subs: subs,
            });
        }
        self.keymap.as_mut().expect("made above")
    }

    /// Replaces the search text (tests and the page).
    pub fn set_keymap_query(&mut self, q: &str, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let search = self.keymap_ui(&l, cx).search.clone();
        search.update(cx, |t, cx| t.set_text(q, cx));
        cx.notify();
    }

    /// The keys being recorded and the conflicting action, for tests.
    pub fn keymap_recording(&self) -> Option<(String, Option<String>)> {
        let r = self.keymap.as_ref()?.recording.as_ref()?;
        Some((r.row.action.clone(), r.keys.clone()))
    }

    /// The Keymap search text, for tests.
    pub fn keymap_query(&self, cx: &gpui::App) -> String {
        self.keymap
            .as_ref()
            .map(|k| k.search.read(cx).text().to_string())
            .unwrap_or_default()
    }

    /// "Search by keys": the next keystroke, written as keymap text
    /// (`cmd-k`), becomes the search. Escape cancels; Tab moves on.
    fn start_key_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let focus = self.keymap_ui(&l, cx).key_focus.clone();
        let window_id = window.window_handle().window_id();
        let this = cx.entity().downgrade();
        let watched = focus.clone();
        // Runs before key bindings, so the pressed keys do not also run.
        let intercept = cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle().window_id() != window_id || !watched.is_focused(window) {
                return;
            }
            let k = &ev.keystroke;
            let plain = !k.modifiers.platform
                && !k.modifiers.control
                && !k.modifiers.alt
                && !k.modifiers.shift;
            if plain && k.key == "tab" {
                this.update(cx, |v, cx| v.end_key_search(None, cx)).ok();
                return;
            }
            let keys = (!(plain && k.key == "escape")).then(|| k.unparse(cx.platform_info().os));
            this.update(cx, |v, cx| v.end_key_search(keys, cx)).ok();
            cx.stop_propagation();
        });
        if let Some(ui) = self.keymap.as_mut() {
            ui.key_search = Some(intercept);
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Stops waiting for keys; `keys` (if any) replaces the search text.
    fn end_key_search(&mut self, keys: Option<String>, cx: &mut Context<Self>) {
        let Some(ui) = self.keymap.as_mut() else {
            return;
        };
        ui.key_search = None;
        let search = ui.search.clone();
        if let Some(keys) = keys {
            search.update(cx, |t, cx| t.set_text(&keys, cx));
        }
        cx.notify();
    }

    /// Whether "Search by keys" waits for keys, for tests.
    pub fn keymap_key_search_active(&self) -> bool {
        self.keymap.as_ref().is_some_and(|k| k.key_search.is_some())
    }

    fn start_recording(&mut self, row: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let ui = self.keymap_ui(&l, cx);
        let focus = ui.record_focus.clone();
        let window_id = window.window_handle().window_id();
        let this = cx.entity().downgrade();
        let watched = focus.clone();
        // Runs before key bindings, so a recorded cmd-q does not quit.
        let intercept = cx.intercept_keystrokes(move |ev, window, cx| {
            if window.window_handle().window_id() != window_id || !watched.is_focused(window) {
                return;
            }
            let k = &ev.keystroke;
            let plain = !k.modifiers.platform
                && !k.modifiers.control
                && !k.modifiers.alt
                && !k.modifiers.shift;
            if plain && k.key == "tab" {
                return;
            }
            let keys = k.unparse(cx.platform_info().os);
            let escape = plain && k.key == "escape";
            let enter = plain && k.key == "enter";
            this.update(cx, |v, cx| {
                if escape {
                    v.cancel_recording(cx);
                } else if enter && v.keymap_recording().is_some_and(|(_, k)| k.is_some()) {
                    v.save_recording(cx);
                } else {
                    v.recorded(keys, cx);
                }
            })
            .ok();
            cx.stop_propagation();
        });
        ui.recording = Some(Recording {
            row,
            keys: None,
            _intercept: intercept,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// A keystroke arrived while recording: a second one makes a sequence
    /// (`cmd-k cmd-s`), a third starts over.
    pub fn recorded(&mut self, keys: String, cx: &mut Context<Self>) {
        if let Some(r) = self.keymap.as_mut().and_then(|k| k.recording.as_mut()) {
            r.keys = Some(match r.keys.take() {
                Some(first) if !first.contains(' ') => [first, keys].join(" "),
                _ => keys,
            });
            cx.notify();
        }
    }

    /// Starts recording a new binding for the first row of `action` (the
    /// page and the visual tests).
    pub fn begin_recording(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.keymap_text(cx);
        let row = self
            .keymap_rows(&user, cx)
            .iter()
            .find(|r| r.action == action)
            .cloned();
        if let Some(row) = row {
            self.start_recording(row, window, cx);
        }
    }

    /// The rows for the user keymap `user`, parsed again only when it changed.
    fn keymap_rows(&mut self, user: &str, cx: &mut Context<Self>) -> Rc<Vec<Shortcut>> {
        let l = i18n::gpui::localizer(cx);
        let ui = self.keymap_ui(&l, cx);
        match &ui.rows {
            Some((text, rows)) if text == user => rows.clone(),
            _ => {
                let rows = Rc::new(shortcuts::shortcuts(shortcuts::DEFAULT_KEYMAP, user));
                ui.rows = Some((user.to_string(), rows.clone()));
                rows
            }
        }
    }

    fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(k) = self.keymap.as_mut() {
            k.recording = None;
        }
        cx.notify();
    }

    /// Writes `edit` of the user keymap and rebinds it.
    fn write_keymap(&mut self, edit: impl FnOnce(&str) -> Option<String>, cx: &mut Context<Self>) {
        let path = self.keymap_path();
        let result = settings::edit_keymap_file(&path, edit);
        let l = i18n::gpui::localizer(cx);
        match result {
            Ok(true) => {
                self.error = None;
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                super::host(cx).keymap_written(cx, text);
            }
            Ok(false) => {
                crate::log::error("keymap: the file is not a keymap array");
                self.error = Some(t!(l, "settings-keymap-error-not-array").into_owned());
            }
            Err(e) => {
                crate::log::error(&format!("keymap: cannot write: {e}"));
                self.error =
                    Some(t!(l, "settings-error-write", reason = e.to_string()).into_owned());
            }
        }
        cx.notify();
    }

    /// Saves the recorded keys for the recorded row.
    pub fn save_recording(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.keymap.as_mut().and_then(|k| k.recording.take()) else {
            return;
        };
        let Some(keys) = r.keys.clone() else {
            return;
        };
        if shortcuts::needs_modifier(&keys, r.row.context.as_deref()) {
            // Refused: keep recording so another key can be pressed.
            if let Some(k) = self.keymap.as_mut() {
                k.recording = Some(r);
            }
            return;
        }
        let row = r.row;
        self.write_keymap(move |t| shortcuts::rebind(t, &row, &keys), cx);
    }

    fn reset_row(&mut self, row: Shortcut, cx: &mut Context<Self>) {
        self.write_keymap(
            move |t| shortcuts::reset(t, shortcuts::DEFAULT_KEYMAP, &row),
            cx,
        );
    }

    pub(super) fn keymap_page(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let status = *cx.theme().status();
        let mac = cfg!(target_os = "macos");
        let user = self.keymap_text(cx);
        let rows = self.keymap_rows(&user, cx);
        let ui = self.keymap_ui(l, cx);
        let search = ui.search.clone();
        let record_focus = ui.record_focus.clone();
        let key_focus = ui.key_focus.clone();
        let key_search_active = ui.key_search.is_some();
        let filter = ui.filter;
        let recording = ui
            .recording
            .as_ref()
            .map(|r| (r.row.clone(), r.keys.clone()));
        let query = search.read(cx).text().to_string();
        let title =
            |r: &Shortcut| crate::actions::title(l, &r.action).unwrap_or_else(|| r.action.clone());
        let shown: Vec<&Shortcut> = rows
            .iter()
            .filter(|r| match filter {
                Filter::All => true,
                Filter::Changed => r.source == Source::User,
                Filter::Conflicts => shortcuts::in_conflict(&rows, r),
            })
            .filter(|r| shortcuts::matches(r, &title(r), &query, mac))
            .collect();
        let total = {
            let mut names: Vec<&str> = rows.iter().map(|r| r.action.as_str()).collect();
            names.dedup();
            names.len()
        };

        let open = Self::action_button(
            "settings-keymap-open-file",
            IconName::Code,
            t!(l, "settings-keymap-open-file").into_owned(),
            ButtonKind::Secondary,
            &colors,
            crate::actions::OpenKeymap,
        )
        .when(self.a11y, |el| {
            el.a11y_button(true, || t!(l, "settings-keymap-open-file").into_owned())
        });
        let code_font = components::live_settings::code_font(cx);
        let subtitle = div()
            .flex()
            .flex_wrap()
            .items_center()
            .text_size(metrics::font_size_sm())
            .text_color(colors.text_muted)
            .child(t!(l, "settings-keymap-subtitle-before").into_owned())
            .child(code_span("keymap.json", code_font.clone(), &colors))
            .child(t!(l, "settings-keymap-subtitle-after").into_owned());
        let head = div()
            .flex()
            .items_start()
            .gap(metrics::SPACE_6)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .text_size(metrics::font_size_3xl())
                            .font_weight(metrics::font_weight_bold())
                            .child(t!(l, "settings-page-keymap").into_owned()),
                    )
                    .child(subtitle),
            )
            .child(open);

        let shown_actions = {
            let mut names: Vec<&str> = shown.iter().map(|r| r.action.as_str()).collect();
            names.dedup();
            names.len()
        };
        let count = div()
            .debug_selector(|| "settings-keymap-count".into())
            .flex_none()
            .text_size(metrics::font_size_xs())
            .text_color(tokens.text_subtle)
            .child(
                t!(
                    l,
                    "settings-keymap-count",
                    shown = shown_actions,
                    total = total
                )
                .into_owned(),
            );

        let focused = search.read(cx).focus_handle(cx).is_focused(window);
        let field = div()
            .debug_selector(|| "settings-keymap-search".into())
            .flex()
            .flex_1()
            // Wide enough for the placeholder and the count on one line; the
            // filters wrap below it in a narrow window.
            .min_w(metrics::LAYOUT_SETTINGS_SEARCH_WIDTH)
            .items_center()
            .gap(metrics::SPACE_3)
            .h(metrics::LAYOUT_INPUT_MIN)
            .px(metrics::SPACE_4)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(tokens.border_control)
            .bg(colors.surface_background)
            .text_size(metrics::font_size_sm())
            .when(focused, |d| {
                d.border_color(gpui::transparent_black())
                    .shadow(components::controls::ring(&colors))
            })
            .child(
                Icon::new(IconName::Search)
                    .size(metrics::ICON_SIZE_BASE)
                    .color(tokens.text_subtle),
            )
            .child(div().flex_1().min_w_0().child(search))
            .child(count);
        let conflicts = rows
            .iter()
            .filter(|r| shortcuts::in_conflict(&rows, r))
            .count();
        let filters = segmented(
            [
                (
                    Filter::All,
                    "settings-keymap-filter-all",
                    t!(l, "settings-keymap-filter-all").into_owned(),
                ),
                (
                    Filter::Changed,
                    "settings-keymap-filter-changed",
                    t!(l, "settings-keymap-filter-changed").into_owned(),
                ),
                (
                    Filter::Conflicts,
                    "settings-keymap-filter-conflicts",
                    t!(l, "settings-keymap-filter-conflicts", count = conflicts).into_owned(),
                ),
            ]
            .map(|(f, id, label)| {
                let el = segment(id, label.clone(), filter == f, &colors)
                    .debug_selector(move || id.to_string())
                    .when(self.a11y, |el| el.a11y_radio(true, || label, filter == f));
                self.wire(el, cx, move |v, _, cx| {
                    if let Some(k) = v.keymap.as_mut() {
                        k.filter = f;
                    }
                    cx.notify();
                })
            }),
            &colors,
        );
        let search_by_keys = {
            let label = if key_search_active {
                t!(l, "settings-keymap-press-keys")
            } else {
                t!(l, "settings-keymap-search-by-keys")
            };
            let label = label.into_owned();
            let el = Self::ghost_button(
                "settings-keymap-search-by-keys",
                Some(IconName::Keyboard),
                label.clone(),
                &colors,
            )
            .when(self.a11y, |el| el.a11y_button(true, || label))
            .track_focus(&key_focus)
            .when(key_search_active, |d| d.bg(colors.accent_soft));
            self.wire(el, cx, |v, window, cx| v.start_key_search(window, cx))
        };
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_5)
            .child(field)
            .child(filters)
            .child(search_by_keys);

        // Below the window's default width the columns do not fit: the
        // context moves under its action, so it is never cut.
        let compact = window.viewport_size().width < metrics::LAYOUT_WINDOW_SETTINGS_WIDTH;
        let cell_head = |label: String| {
            div()
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(tokens.text_subtle)
                .child(label.to_uppercase())
        };
        let header = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .bg(tokens.bg_sunken)
            .border_b(metrics::border_width_hairline())
            .border_color(colors.border)
            .child(
                cell_head(t!(l, "settings-keymap-col-action").into_owned())
                    .flex_1()
                    .min_w(metrics::LAYOUT_FIELD_XS),
            )
            .child(
                cell_head(t!(l, "settings-keymap-col-shortcut").into_owned())
                    .w(metrics::LAYOUT_FIELD_SM)
                    .min_w(metrics::LAYOUT_FIELD_XS)
                    .overflow_hidden(),
            )
            .children((!compact).then(|| {
                cell_head(t!(l, "settings-keymap-col-context").into_owned())
                    .debug_selector(|| "settings-keymap-col-context".into())
                    .w(metrics::LAYOUT_FIELD_XS)
                    .min_w_0()
                    .overflow_hidden()
                    // A narrow window truncates the label instead of
                    // breaking it inside a word.
                    .whitespace_nowrap()
                    .text_ellipsis()
            }))
            .child(
                cell_head(t!(l, "settings-keymap-col-source").into_owned())
                    .w(metrics::LAYOUT_FIELD_XS)
                    .min_w_0()
                    .overflow_hidden()
                    // A narrow window truncates the label instead of
                    // breaking it inside a word.
                    .whitespace_nowrap()
                    .text_ellipsis(),
            )
            .child(div().w(metrics::LAYOUT_COLUMN_WIDE).min_w_0());

        let mut body = div().flex().flex_col();
        let mut seen: Vec<&str> = Vec::new();
        for r in shown {
            let first = !seen.contains(&r.action.as_str());
            seen.push(&r.action);
            let is_recording = recording.as_ref().is_some_and(|(row, _)| row == r);
            let shortcut_cell = if is_recording {
                let keys = recording.as_ref().and_then(|(_, k)| k.clone());
                let rec_focused = record_focus.is_focused(window);
                let id = row_id("settings-keymap-record", r, first);
                let sel = id.clone();
                let mut b = div()
                    .id(SharedString::from(id))
                    .debug_selector(move || sel.clone())
                    .track_focus(&record_focus)
                    .tab_stop(true)
                    .when(self.a11y, |el| {
                        el.a11y_button(true, || t!(l, "settings-keymap-press-keys").into_owned())
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .h(metrics::ruled_rows(
                        metrics::layout_row_compact(),
                        &[metrics::font_size_xs()],
                        metrics::border_width_strong() * 2.0,
                    ))
                    .px(metrics::SPACE_4)
                    .rounded(metrics::radius_sm())
                    .border(metrics::border_width_strong())
                    .border_color(colors.border_focused)
                    .bg(colors.surface_background)
                    .text_size(metrics::font_size_xs())
                    .font_weight(metrics::font_weight_semibold())
                    .when(rec_focused, |d| {
                        d.shadow(components::controls::ring(&colors))
                    })
                    .child(
                        div()
                            .size(metrics::SPACE_4)
                            .rounded(metrics::radius_full())
                            .bg(status.error),
                    );
                b = match keys.as_deref() {
                    Some(k) => b.child(key_caps(
                        &shortcuts::key_caps(k, mac)
                            .into_iter()
                            .map(SharedString::from)
                            .collect::<Vec<_>>(),
                        &colors,
                        cx,
                    )),
                    None => b.child(t!(l, "settings-keymap-press-keys").into_owned()),
                };
                div().flex().items_center().gap(metrics::SPACE_3).child(b)
            } else {
                let id = row_id("settings-keymap-edit", r, first);
                let sel = id.clone();
                let label = t!(l, "settings-keymap-edit-label", action = title(r)).into_owned();
                let inner = match r.keystrokes.as_deref() {
                    Some(k) => key_caps(
                        &shortcuts::key_caps(k, mac)
                            .into_iter()
                            .map(SharedString::from)
                            .collect::<Vec<_>>(),
                        &colors,
                        cx,
                    ),
                    None => div()
                        .text_size(metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(t!(l, "settings-keymap-unbound").into_owned()),
                };
                let hover = colors.element_hover;
                let el = div()
                    .id(SharedString::from(id))
                    .debug_selector(move || sel.clone())
                    .flex()
                    .items_center()
                    .min_h(metrics::layout_row_compact())
                    .px(metrics::SPACE_3)
                    .rounded(metrics::radius_sm())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(move |s| s.shadow(components::controls::ring(&colors)))
                    .hover(move |s| s.bg(hover))
                    .when(self.a11y, |el| {
                        let keys = match r.keystrokes.as_deref() {
                            Some(k) => shortcuts::key_caps(k, mac).join(" "),
                            None => t!(l, "settings-keymap-unbound").into_owned(),
                        };
                        el.a11y_button(true, || label.clone()).aria_value(keys)
                    })
                    .tooltip(components::reactions::tooltip_shared(label.into()))
                    .child(inner);
                let row = r.clone();
                div().child(self.wire(el, cx, move |v, window, cx| {
                    v.start_recording(row.clone(), window, cx)
                }))
            };
            let source = if is_recording {
                div()
                    .debug_selector(|| "settings-keymap-source-editing".into())
                    .text_color(tokens.signal_text)
                    .child(t!(l, "settings-keymap-source-editing").into_owned())
            } else {
                match r.source {
                    Source::Default => div()
                        .text_color(tokens.text_subtle)
                        .child(t!(l, "settings-keymap-source-default").into_owned()),
                    Source::User => div()
                        .text_color(tokens.signal_text)
                        .child(t!(l, "settings-keymap-source-user").into_owned()),
                }
            };
            let mut actions_cell = div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_3)
                .flex_none();
            if is_recording {
                let has_keys = recording.as_ref().is_some_and(|(_, k)| {
                    k.as_deref()
                        .is_some_and(|k| !shortcuts::needs_modifier(k, r.context.as_deref()))
                });
                let save = button_small(
                    "settings-keymap-save",
                    t!(l, "settings-keymap-save").into_owned(),
                    ButtonKind::Primary,
                    &colors,
                )
                .debug_selector(|| "settings-keymap-save".into());
                let cancel = button_small(
                    "settings-keymap-cancel",
                    t!(l, "settings-keymap-cancel").into_owned(),
                    ButtonKind::Secondary,
                    &colors,
                )
                .debug_selector(|| "settings-keymap-cancel".into());
                if has_keys {
                    actions_cell =
                        actions_cell.child(self.wire(save, cx, |v, _, cx| v.save_recording(cx)));
                }
                actions_cell =
                    actions_cell.child(self.wire(cancel, cx, |v, _, cx| v.cancel_recording(cx)));
            } else if r.source == Source::User {
                let id = row_id("settings-keymap-reset", r, first);
                let sel = id.clone();
                let reset = button_small(
                    SharedString::from(id),
                    t!(l, "settings-keymap-reset").into_owned(),
                    ButtonKind::Secondary,
                    &colors,
                )
                .debug_selector(move || sel.clone());
                let row = r.clone();
                actions_cell = actions_cell
                    .child(self.wire(reset, cx, move |v, _, cx| v.reset_row(row.clone(), cx)));
            }
            let context = div()
                .font_family(code_font.clone())
                .text_size(metrics::font_size_xs())
                .text_color(colors.text_muted)
                .child(context_label(l, r.context.as_deref()));
            let (context_under, context_column) = if compact {
                let context = context.debug_selector(|| "settings-keymap-context-under".into());
                (Some(context), None)
            } else {
                let context = context
                    .w(metrics::LAYOUT_FIELD_XS)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis();
                (None, Some(context))
            };
            let line = div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_5)
                .min_h(metrics::LAYOUT_SETTING_ROW)
                .px(metrics::SPACE_5)
                .text_size(metrics::font_size_sm())
                .when(!is_recording && shortcuts::in_conflict(&rows, r), |d| {
                    d.bg(tokens.warning_soft)
                })
                .when(is_recording, |d| d.bg(colors.accent_soft))
                .child(
                    div()
                        .flex_1()
                        .min_w(metrics::LAYOUT_FIELD_XS)
                        .py(metrics::SPACE_3)
                        .child(title(r))
                        .children(context_under),
                )
                .child(
                    div()
                        .w(metrics::LAYOUT_FIELD_SM)
                        .min_w(metrics::LAYOUT_FIELD_XS)
                        .overflow_hidden()
                        .child(shortcut_cell),
                )
                .children(context_column)
                .child(
                    div()
                        .w(metrics::LAYOUT_FIELD_XS)
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(metrics::font_size_2xs())
                        .font_weight(metrics::font_weight_semibold())
                        .child(source),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .w(metrics::LAYOUT_COLUMN_WIDE)
                        .min_w_0()
                        .child(actions_cell),
                );
            let recorded = if is_recording {
                recording.as_ref().and_then(|(_, k)| k.as_deref())
            } else {
                None
            };
            let refused = recorded.filter(|k| shortcuts::needs_modifier(k, r.context.as_deref()));
            let conflict = recorded
                .filter(|_| refused.is_none())
                .and_then(|k| shortcuts::conflict(&rows, k, r));
            let banner = |selector: &'static str, text: String| {
                div()
                    .debug_selector(move || selector.into())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_3)
                    .bg(tokens.warning_soft)
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.warning_text)
                    .child(
                        Icon::new(IconName::Alert)
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.warning_text),
                    )
                    .child(div().flex_1().min_w_0().child(text))
            };
            let note = if refused.is_some() {
                Some(banner(
                    "settings-keymap-needs-modifier",
                    t!(l, "settings-keymap-needs-modifier").into_owned(),
                ))
            } else {
                conflict.map(|c| {
                    let text = if c.context == r.context {
                        t!(l, "settings-keymap-conflict", action = title(c)).into_owned()
                    } else {
                        let ctx = c
                            .context
                            .clone()
                            .or_else(|| r.context.clone())
                            .unwrap_or_default();
                        t!(
                            l,
                            "settings-keymap-shadow",
                            action = title(c),
                            context = ctx
                        )
                        .into_owned()
                    };
                    banner("settings-keymap-conflict", text)
                })
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .border_b(metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(line)
                    .children(note),
            );
        }

        let table = div()
            .debug_selector(|| "settings-keymap-table".into())
            .flex()
            .flex_col()
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .id("settings-keymap-rows")
                    .debug_selector(|| "settings-keymap-rows".into())
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(metrics::LAYOUT_SETTINGS_KEYMAP_TABLE_MAX)
                    .overflow_y_scroll()
                    .child(body),
            );

        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_6)
            .pb(metrics::SPACE_9)
            .child(head)
            .child(toolbar)
            .child(table)
            .child(
                div()
                    .debug_selector(|| "settings-keymap-footer".into())
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "settings-keymap-footer").into_owned()),
            )
    }
}
