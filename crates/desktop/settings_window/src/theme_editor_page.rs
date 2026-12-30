//! The theme editor page (the ThemeEditor board), opened from Appearance:
//! a header with the theme's name, Reset and Save, then three columns: the
//! token groups, the selected group's tokens with a hex field and a contrast
//! pill each, and a live preview or the JSON that Save writes.

use components::a11y::Named as _;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use components::controls::{ButtonKind, icon_button, small_button_with_icon};
use components::icon::IconName;
use components::settings_controls::{segment_icon, segmented};
use components::text_input::{TextInput, TextInputEvent};
use gpui::{
    App, Context, Entity, Focusable as _, Hsla, SharedString, Subscription, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, Appearance, Theme, ThemeKind, ThemeRegistry, metrics};

use super::SettingsView;
use super::theme_editor::{Contrast, GROUPS, GroupDef, ThemeDraft, TokenDef, parse_hex_input};

/// The editor's state while it is open.
pub(super) struct EditorUi {
    draft: ThemeDraft,
    /// Index into [`GROUPS`].
    group: usize,
    /// The JSON tab is shown instead of the preview.
    json: bool,
    inputs: HashMap<&'static str, Entity<TextInput>>,
    /// Fields whose text is not a hex colour (not applied).
    invalid: HashSet<&'static str>,
    _subs: Vec<Subscription>,
}

/// A colour as the hex field shows it.
fn hex_text(c: Hsla) -> String {
    themes::to_hex(c).to_uppercase()
}

impl SettingsView {
    /// Whether the theme editor is open (over the Appearance page).
    pub fn theme_editor_open(&self) -> bool {
        self.theme_editor.is_some()
    }

    /// Opens the editor on the active theme: a built-in one is forked as
    /// "<name> (custom)"; a fork saved before keeps its name.
    pub fn open_theme_editor(&mut self, cx: &mut Context<Self>) {
        let active = cx.theme().clone();
        let base = ThemeRegistry::global(cx)
            .get(&active.name)
            .unwrap_or(active);
        let l = i18n::gpui::localizer(cx);
        let suffix_of =
            |name: &str| t!(l, "theme-editor-fork-name", base = name.to_string()).into_owned();
        let name = base.name.to_string();
        // A theme this editor saved is edited in place, not forked again.
        let forked = base.kind() == ThemeKind::User && {
            let probe = suffix_of("");
            let tail = probe.trim();
            !tail.is_empty() && name.ends_with(tail)
        };
        let name = if forked { name } else { suffix_of(&name) };
        self.edit_theme(base, name, cx);
    }

    /// Opens the editor on a new copy of the theme picked for `side`, under
    /// a name no theme has.
    pub(super) fn new_theme(&mut self, side: Appearance, cx: &mut Context<Self>) {
        let registry = ThemeRegistry::global(cx);
        let (light, dark) = themes::rendered_names(cx, &self.settings(cx).theme);
        let picked = if side == Appearance::Dark {
            dark
        } else {
            light
        };
        let Ok(base) = registry.get(&picked) else {
            return;
        };
        let l = i18n::gpui::localizer(cx);
        let suffix_of =
            |name: &str| t!(l, "theme-editor-fork-name", base = name.to_string()).into_owned();
        let tail = suffix_of("");
        let root = picked.strip_suffix(tail.trim_start()).unwrap_or(&picked);
        let root = root.trim_end();
        let mut name = suffix_of(root);
        let mut n = 2;
        while registry.get(&name).is_ok() {
            name = suffix_of(&format!("{root} {n}"));
            n += 1;
        }
        self.edit_theme(base, name, cx);
    }

    fn edit_theme(&mut self, base: Arc<Theme>, name: String, cx: &mut Context<Self>) {
        self.theme_editor = Some(EditorUi {
            draft: ThemeDraft::new((*base).clone(), name),
            group: GROUPS.iter().position(|g| g.id == "sidebar").unwrap_or(0),
            json: false,
            inputs: HashMap::new(),
            invalid: HashSet::new(),
            _subs: Vec::new(),
        });
        cx.notify();
    }

    pub(super) fn close_theme_editor(&mut self, cx: &mut Context<Self>) {
        self.theme_editor = None;
        cx.notify();
    }

    /// Shows group `id` (the visual tests; the list's rows call this too).
    pub fn theme_editor_select_group(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(ui) = self.theme_editor.as_mut()
            && let Some(i) = GROUPS.iter().position(|g| g.id == id)
        {
            ui.group = i;
            cx.notify();
        }
    }

    /// The text of the hex field of `key`, when it was made (tests).
    pub fn theme_editor_hex_text(&self, key: &str, cx: &App) -> Option<String> {
        let input = self.theme_editor.as_ref()?.inputs.get(key)?;
        Some(input.read(cx).text().to_string())
    }

    /// Types `text` into the hex field of `key`, as the user would.
    pub fn set_theme_editor_hex(&mut self, key: &str, text: &str, cx: &mut Context<Self>) {
        let Some(input) = self.hex_input(key, cx) else {
            return;
        };
        input.update(cx, |t, cx| t.set_text(text, cx));
        let key = GROUPS
            .iter()
            .flat_map(|g| g.tokens)
            .find(|t| t.key == key)
            .map(|t| t.key);
        if let Some(key) = key {
            self.hex_typed(key, cx);
        }
    }

    /// The line under the title: base theme, file and the number of edits.
    pub fn theme_editor_meta(&self, cx: &App) -> String {
        let Some(ui) = &self.theme_editor else {
            return String::new();
        };
        let l = i18n::gpui::localizer(cx);
        t!(
            l,
            "theme-editor-meta",
            base = ui.draft.forked_from().to_string(),
            file = ui.draft.file_name(),
            count = ui.draft.changed_count()
        )
        .into_owned()
    }

    /// The hex field of `key`, made on first use with the drafted value.
    fn hex_input(&mut self, key: &str, cx: &mut Context<Self>) -> Option<Entity<TextInput>> {
        let token = GROUPS
            .iter()
            .flat_map(|g| g.tokens)
            .find(|t| t.key == key)?;
        let key = token.key;
        let ui = self.theme_editor.as_mut()?;
        if let Some(input) = ui.inputs.get(key) {
            return Some(input.clone());
        }
        let text = hex_text(ui.draft.value(key));
        let name = i18n::gpui::localizer(cx)
            .format("parla", token.label, None)
            .into_owned();
        let input = cx.new(|cx| {
            let mut t = TextInput::new(cx);
            t.set_single_line(true);
            t.set_tab_stop(true);
            t.set_aria_label(name);
            t.set_text(&text, cx);
            t
        });
        let sub = cx.subscribe(&input, move |v, input, _: &TextInputEvent, cx| {
            // A refill is not an edit: it would pin a colour that follows.
            if input.read(cx).user_edit() {
                v.hex_typed(key, cx);
            }
        });
        let ui = self.theme_editor.as_mut()?;
        ui.inputs.insert(key, input.clone());
        ui._subs.push(sub);
        Some(input)
    }

    /// A hex field changed: a colour is drafted; anything else marks the field.
    fn hex_typed(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let Some(ui) = self.theme_editor.as_mut() else {
            return;
        };
        let Some(input) = ui.inputs.get(key) else {
            return;
        };
        match parse_hex_input(input.read(cx).text()) {
            Some(c) => {
                ui.invalid.remove(key);
                ui.draft.set(key, c);
                self.fill_inputs(Some(key), cx);
            }
            None => {
                ui.invalid.insert(key);
            }
        }
        cx.notify();
    }

    /// Puts every made field back to the drafted value.
    fn refill_inputs(&mut self, cx: &mut Context<Self>) {
        if let Some(ui) = self.theme_editor.as_mut() {
            ui.invalid.clear();
        }
        self.fill_inputs(None, cx);
    }

    /// Writes the drafted value into every made field but `typed` and the
    /// invalid ones.
    fn fill_inputs(&mut self, typed: Option<&str>, cx: &mut Context<Self>) {
        let Some(ui) = self.theme_editor.as_ref() else {
            return;
        };
        let fills: Vec<(Entity<TextInput>, String)> = ui
            .inputs
            .iter()
            .filter(|(k, _)| Some(**k) != typed && !ui.invalid.contains(**k))
            .map(|(k, i)| (i.clone(), hex_text(ui.draft.value(k))))
            .collect();
        for (input, text) in fills {
            input.update(cx, |t, cx| t.set_text(&text, cx));
        }
        cx.notify();
    }

    fn reset_theme_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(ui) = self.theme_editor.as_mut() {
            ui.draft.reset();
        }
        self.refill_inputs(cx);
    }

    /// Writes the theme file into the themes folder, loads it and makes it the
    /// theme of its appearance. The file watcher reloads it again, harmlessly.
    fn save_theme(&mut self, cx: &mut Context<Self>) {
        let Some(ui) = self.theme_editor.as_ref() else {
            return;
        };
        let Some(dir) = self.path.parent().map(|p| p.join("themes")) else {
            return;
        };
        let name = ui.draft.name().to_string();
        match ui.draft.save(&dir) {
            Err(e) => {
                crate::log::error(&format!("theme editor: cannot save {name}: {e}"));
                let l = i18n::gpui::localizer(cx);
                self.error =
                    Some(t!(l, "theme-editor-save-error", reason = e.to_string()).into_owned());
                cx.notify();
            }
            Ok(_) => {
                let registry = ThemeRegistry::global(cx);
                let _ = themes::load_user_themes(&registry, &dir);
                if let Ok(saved) = registry.get(&name)
                    && let Some(ui) = self.theme_editor.as_mut()
                {
                    ui.draft.rebase((*saved).clone());
                }
                self.error = None;
                self.refill_inputs(cx);
                let light = (ThemeRegistry::global(cx).get(&name))
                    .is_ok_and(|t| themes::picker_appearance(&t) == Appearance::Light);
                self.pick_theme(&name, light, cx);
            }
        }
    }

    /// The editor page: header, then the three columns.
    pub(super) fn theme_editor_page(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let header = self.theme_editor_header(l, cx);
        let groups = self.theme_editor_groups(l, cx);
        let tokens = self.theme_editor_tokens(window, l, cx);
        // The token rows need their label, hex field and pill; a narrow window
        // drops the preview column first.
        let need = metrics::LAYOUT_SETTINGS_NAV
            + metrics::LAYOUT_THEME_EDITOR_GROUPS
            + metrics::LAYOUT_THEME_EDITOR_ASIDE
            + metrics::LAYOUT_THEME_EDITOR_HEX
            + metrics::LAYOUT_THEME_EDITOR_CONTRAST
            + metrics::LAYOUT_SETTINGS_ROW_LABEL_MIN;
        let aside = (window.viewport_size().width >= need).then(|| self.theme_editor_aside(l, cx));
        div()
            .debug_selector(|| "theme-editor".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(groups)
                    .child(tokens)
                    .children(aside),
            )
    }

    fn theme_editor_header(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let status = *cx.theme().status();
        let meta = self.theme_editor_meta(cx);
        let Some(ui) = self.theme_editor.as_ref() else {
            return div();
        };
        let unsaved = ui.draft.changed_count() > 0;
        let name = ui.draft.name().to_string();
        let appearance = match ui.draft.base().appearance {
            Appearance::Light => t!(l, "settings-theme-light").into_owned(),
            Appearance::Dark => t!(l, "settings-theme-dark").into_owned(),
        };
        let this = cx.entity();
        let back = icon_button(
            "theme-editor-back",
            IconName::ArrowLeft,
            t!(l, "theme-editor-back").into_owned(),
            &colors,
            move |_, cx| this.update(cx, |v, cx| v.close_theme_editor(cx)),
        )
        .debug_selector(|| "theme-editor-back".into());
        let reset = self.wire(
            small_button_with_icon(
                "theme-editor-reset",
                IconName::Refresh,
                t!(l, "theme-editor-reset").into_owned(),
                ButtonKind::Secondary,
                &colors,
            )
            .debug_selector(|| "theme-editor-reset".into())
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "theme-editor-reset").into_owned())
            })
            .bg(gpui::transparent_black())
            .border_color(gpui::transparent_black())
            .hover(|s| s.bg(colors.element_hover)),
            cx,
            |v, _, cx| v.reset_theme_editor(cx),
        );
        let save = self.wire(
            small_button_with_icon(
                "theme-editor-save",
                IconName::Check,
                t!(l, "theme-editor-save").into_owned(),
                ButtonKind::Primary,
                &colors,
            )
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "theme-editor-save").into_owned())
            })
            .debug_selector(|| "theme-editor-save".into()),
            cx,
            |v, _, cx| v.save_theme(cx),
        );
        let chip = |label: String, bg: Hsla, fg: Hsla, border: Hsla| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(metrics::ruled_rows(
                    metrics::LAYOUT_STATUS_PILL,
                    &[metrics::font_size_2xs()],
                    metrics::border_width_hairline() * 2.0,
                ))
                .px(metrics::SPACE_4)
                .rounded(metrics::radius_full())
                .border(metrics::border_width_hairline())
                .border_color(border)
                .bg(bg)
                .text_color(fg)
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_medium())
                .child(label)
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_5)
            .px(metrics::SPACE_8)
            .py(metrics::SPACE_6)
            .border_b(metrics::border_width_hairline())
            .border_color(colors.border)
            .child(back)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(metrics::SPACE_1)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_4)
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(metrics::font_size_2xl())
                                    .font_weight(metrics::font_weight_semibold())
                                    .child(name),
                            )
                            .child(chip(
                                appearance,
                                colors.surface_background,
                                colors.text_muted,
                                colors.border,
                            ))
                            .when(unsaved, |d| {
                                d.child(
                                    chip(
                                        t!(l, "theme-editor-unsaved").into_owned(),
                                        tokens.warning_soft,
                                        status.warning,
                                        gpui::transparent_black(),
                                    )
                                    .debug_selector(|| "theme-editor-unsaved".into()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(meta),
                    ),
            )
            .child(reset)
            .child(save)
    }

    fn theme_editor_groups(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let Some(ui) = self.theme_editor.as_ref() else {
            return div();
        };
        let selected = ui.group;
        let swatches: Vec<Vec<Hsla>> = GROUPS
            .iter()
            .map(|g| g.swatches.iter().map(|k| ui.draft.value(k)).collect())
            .collect();
        let mut list = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_THEME_EDITOR_GROUPS)
            .px(metrics::LAYOUT_SETTINGS_INSET)
            .py(metrics::SPACE_6)
            .gap(metrics::SPACE_1)
            .border_r(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .px(metrics::SPACE_4)
                    .pb(metrics::SPACE_3)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "theme-editor-groups").into_owned().to_uppercase()),
            );
        for (i, (group, chips)) in GROUPS.iter().zip(swatches).enumerate() {
            let on = i == selected;
            let id = format!("theme-editor-group-{}", group.id);
            let selector = id.clone();
            let name = l.format("parla", group.label, None).into_owned();
            let row = div()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .role(gpui::Role::Tab)
                .aria_selected(on)
                .aria_label(name.clone())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .h(metrics::text_rows(
                    metrics::layout_row_compact(),
                    &[metrics::font_size_sm()],
                ))
                .px(metrics::SPACE_4)
                .rounded(metrics::radius_sm())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(move |s| s.shadow(components::controls::ring(&colors)))
                .text_size(metrics::font_size_sm())
                .when(on, |d| {
                    d.bg(colors.accent_soft)
                        .text_color(tokens.accent_soft_text)
                        .font_weight(metrics::font_weight_semibold())
                })
                .when(!on, |d| {
                    d.text_color(colors.text_muted)
                        .font_weight(metrics::font_weight_medium())
                        .hover(|h| h.bg(colors.element_hover))
                })
                .child(div().flex_1().min_w_0().child(name))
                .child(div().flex().flex_none().gap(metrics::SPACE_1).children(
                    chips.into_iter().map(|c| {
                        div()
                            .size(metrics::SPACE_5)
                            .rounded(metrics::radius_xs())
                            .border(metrics::border_width_hairline())
                            .border_color(colors.border)
                            .bg(c)
                    }),
                ));
            let gid = group.id;
            list = list.child(self.wire(row, cx, move |v, _, cx| {
                v.theme_editor_select_group(gid, cx)
            }));
        }
        list
    }

    fn theme_editor_tokens(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(group) = self.theme_editor.as_ref().map(|ui| &GROUPS[ui.group]) else {
            return div().id("theme-editor-tokens");
        };
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let mut rows = div().flex().flex_col().mt(metrics::SPACE_4);
        for token in group.tokens {
            let input = self.hex_input(token.key, cx);
            rows = rows.child(self.token_row(group, token, input, window, l, cx));
        }
        div()
            .id("theme-editor-tokens")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .px(metrics::SPACE_7)
            .py(metrics::SPACE_6)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .flex_wrap()
                    .gap(metrics::SPACE_4)
                    .child(
                        div()
                            .text_size(metrics::font_size_xl())
                            .font_weight(metrics::font_weight_semibold())
                            .child(l.format("parla", group.label, None).into_owned()),
                    )
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(l.format("parla", group.caption, None).into_owned()),
                    ),
            )
            .child(rows)
            .text_color(colors.text)
    }

    fn token_row(
        &self,
        group: &GroupDef,
        token: &TokenDef,
        input: Option<Entity<TextInput>>,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let status = *cx.theme().status();
        let code = components::live_settings::code_font(cx);
        let Some(ui) = self.theme_editor.as_ref() else {
            return div();
        };
        let value = ui.draft.value(token.key);
        let changed = ui.draft.is_changed(token.key);
        let invalid = ui.invalid.contains(token.key);
        let label = l.format("parla", token.label, None).into_owned();
        let (pill, soft, fg) = match ui.draft.contrast(group, token) {
            Contrast::Base => (
                Some(t!(l, "theme-editor-contrast-base").into_owned()),
                tokens.bg_sunken,
                tokens.text_subtle,
            ),
            Contrast::Pass(r) => (
                Some(t!(l, "theme-editor-contrast-pass", ratio = format!("{r:.1}")).into_owned()),
                tokens.success_soft,
                status.success,
            ),
            Contrast::Fail(r) => (
                Some(t!(l, "theme-editor-contrast-fail", ratio = format!("{r:.1}")).into_owned()),
                tokens.danger_soft,
                status.error,
            ),
            Contrast::None => (None, tokens.bg_sunken, tokens.text_subtle),
        };
        let focused = input
            .as_ref()
            .is_some_and(|i| i.read(cx).focus_handle(cx).is_focused(window));
        let selector = if invalid {
            "theme-editor-hex-invalid".to_string()
        } else {
            format!("theme-editor-hex-{}", token.key)
        };
        let field = div()
            .id(SharedString::from(format!(
                "theme-editor-field-{}",
                token.key
            )))
            .debug_selector(move || selector.clone())
            .flex()
            .flex_none()
            .items_center()
            .w(metrics::LAYOUT_THEME_EDITOR_HEX)
            .h(metrics::ruled_rows(
                metrics::layout_row_compact(),
                &[metrics::font_size_xs()],
                metrics::border_width_hairline() * 2.0,
            ))
            .px(metrics::SPACE_4)
            .rounded(metrics::radius_sm())
            .border(metrics::border_width_hairline())
            .border_color(if invalid {
                status.error
            } else {
                tokens.border_control
            })
            .bg(colors.surface_background)
            .font_family(code.clone())
            .text_size(metrics::font_size_xs())
            .font_weight(metrics::font_weight_medium())
            .when(focused, |d| {
                d.border_color(gpui::transparent_black())
                    .shadow(components::controls::ring(&colors))
            })
            .when(invalid, |d| {
                d.aria_label(t!(l, "theme-editor-invalid").into_owned())
            })
            .children(input.map(|i| div().flex_1().min_w_0().child(i)));
        div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .border_t(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .flex_none()
                    .size(metrics::SPACE_9)
                    .rounded(metrics::radius_chrome())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(value),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_3)
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            // A long name wraps rather than run under the field.
                            .child(div().min_w_0().child(label))
                            .when(changed, |d| {
                                d.child(
                                    div()
                                        .id("theme-editor-changed")
                                        .flex_none()
                                        .size(metrics::SPACE_3)
                                        .rounded(metrics::radius_full())
                                        .bg(tokens.signal)
                                        .aria_label(t!(l, "theme-editor-changed").into_owned()),
                                )
                            }),
                    )
                    .child(
                        // A long key wraps rather than hide its end.
                        div()
                            .font_family(code)
                            .text_size(metrics::font_size_2xs())
                            .text_color(tokens.text_subtle)
                            .child(token.key),
                    ),
            )
            .child(field)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(metrics::LAYOUT_THEME_EDITOR_CONTRAST)
                    .children(pill.map(|p| {
                        div()
                            .flex()
                            .items_center()
                            .h(metrics::text_rows(
                                metrics::LAYOUT_STATUS_PILL,
                                &[metrics::font_size_2xs()],
                            ))
                            .px(metrics::SPACE_4)
                            .rounded(metrics::radius_full())
                            .bg(soft)
                            .text_color(fg)
                            .text_size(metrics::font_size_2xs())
                            .font_weight(metrics::font_weight_bold())
                            .child(p)
                    })),
            )
    }

    fn theme_editor_aside(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let Some(json) = self.theme_editor.as_ref().map(|ui| ui.json) else {
            return div();
        };
        let tab = |this: &Self,
                   cx: &mut Context<Self>,
                   id: &'static str,
                   icon: IconName,
                   label: String,
                   on: bool,
                   to_json: bool| {
            let el = segment_icon(id, icon, label.clone(), on, &colors)
                .role(gpui::Role::Tab)
                .aria_selected(on)
                .when(this.a11y, |el| el.aria_label(label));
            this.wire(el, cx, move |v, _, cx| {
                if let Some(ui) = v.theme_editor.as_mut() {
                    ui.json = to_json;
                    cx.notify();
                }
            })
        };
        let tabs = segmented(
            [
                tab(
                    self,
                    cx,
                    "theme-editor-tab-preview",
                    IconName::Eye,
                    t!(l, "theme-editor-preview").into_owned(),
                    !json,
                    false,
                ),
                tab(
                    self,
                    cx,
                    "theme-editor-tab-json",
                    IconName::Code,
                    t!(l, "theme-editor-json").into_owned(),
                    json,
                    true,
                ),
            ],
            &colors,
        )
        .id("theme-editor-tabs")
        .role(gpui::Role::TabList)
        .self_start();
        let code = json.then(|| self.theme_editor_json(cx));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .min_h_0()
            .w(metrics::LAYOUT_THEME_EDITOR_ASIDE)
            .border_l(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(tokens.bg_sunken)
            .child(
                div()
                    .px(metrics::SPACE_6)
                    .pt(metrics::SPACE_5)
                    .flex()
                    .child(tabs),
            )
            .map(|d| {
                if json {
                    d.children(code)
                } else {
                    d.child(self.theme_editor_preview(l))
                }
            })
    }

    /// The miniature window painted with the drafted colours.
    fn theme_editor_preview(&self, l: &i18n::Localizer) -> gpui::Div {
        let Some(ui) = self.theme_editor.as_ref() else {
            return div();
        };
        let v = |k: &str| ui.draft.value(k);
        let row = |label: String, fg: Hsla, bg: Option<Hsla>, strong: bool| {
            div()
                .flex()
                .items_center()
                .mx(metrics::SPACE_2)
                .px(metrics::SPACE_3)
                .h(metrics::text_rows(
                    metrics::SPACE_7,
                    &[metrics::font_size_3xs()],
                ))
                .rounded(metrics::radius_xs())
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(metrics::font_size_3xs())
                .text_color(fg)
                .when_some(bg, |d, bg| d.bg(bg))
                .when(strong, |d| d.font_weight(metrics::font_weight_semibold()))
                .child(label)
        };
        let channel = |key: &str| format!("# {}", l.format("parla", key, None));
        let sidebar = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(metrics::SPACE_1)
            .w(metrics::LAYOUT_SETTINGS_PREVIEW_SIDEBAR)
            .py(metrics::SPACE_4)
            .bg(v("parla.sidebar_background"))
            .child(
                div()
                    .px(metrics::SPACE_4)
                    .pb(metrics::SPACE_3)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_bold())
                    .text_color(v("parla.sidebar_text_strong"))
                    .child(t!(l, "theme-editor-preview-workspace").into_owned()),
            )
            .child(row(
                t!(l, "theme-editor-preview-unreads").into_owned(),
                v("parla.sidebar_text"),
                None,
                false,
            ))
            .child(row(
                channel("theme-editor-preview-channel-1"),
                v("parla.sidebar_text_strong"),
                Some(v("parla.sidebar_active")),
                true,
            ))
            .child(row(
                channel("theme-editor-preview-channel-2"),
                v("parla.sidebar_text_strong"),
                None,
                true,
            ))
            .child(row(
                channel("theme-editor-preview-channel-3"),
                v("parla.sidebar_muted"),
                None,
                false,
            ));
        let pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(metrics::SPACE_4)
            .py(metrics::SPACE_4)
            .text_size(metrics::font_size_3xs())
            .text_color(v("text"))
            .child(
                div()
                    .px(metrics::SPACE_4)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_bold())
                    .child(channel("theme-editor-preview-channel-1")),
            )
            .child(
                div()
                    .px(metrics::SPACE_4)
                    .text_color(v("text.muted"))
                    .child(t!(l, "theme-editor-preview-message").into_owned()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .px(metrics::SPACE_4)
                    .py(metrics::SPACE_2)
                    .bg(v("parla.message_mention_background"))
                    .child(
                        div()
                            .px(metrics::SPACE_1)
                            .rounded(metrics::radius_xs())
                            .bg(v("parla.mention_background"))
                            .text_color(v("parla.mention_text"))
                            .font_weight(metrics::font_weight_semibold())
                            .child(t!(l, "theme-editor-preview-mention").into_owned()),
                    )
                    .child(t!(l, "theme-editor-preview-reply").into_owned()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .mx(metrics::SPACE_4)
                    .h(metrics::SPACE_8)
                    .rounded(metrics::radius_xs())
                    .border(metrics::border_width_hairline())
                    .border_color(v("parla.border_control"))
                    .bg(v("surface.background")),
            );
        div().px(metrics::SPACE_6).py(metrics::SPACE_5).child(
            div()
                .debug_selector(|| "theme-editor-preview".into())
                .flex()
                .h(metrics::LAYOUT_THEME_EDITOR_PREVIEW)
                .rounded(metrics::radius_control_lg())
                .overflow_hidden()
                .border(metrics::border_width_hairline())
                .border_color(v("border"))
                .shadow(components::controls::shadow(
                    components::controls::Shadow::Md,
                ))
                .bg(v("background"))
                .child(sidebar)
                .child(pane),
        )
    }

    /// The file Save writes, edited lines marked.
    fn theme_editor_json(&self, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let code = components::live_settings::code_font(cx);
        let Some(ui) = self.theme_editor.as_ref() else {
            return div();
        };
        let lines = ui.draft.json_lines();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .m(metrics::SPACE_6)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .rounded(metrics::radius_control_lg())
            .border(metrics::border_width_hairline())
            .border_color(tokens.code_border)
            .bg(colors.editor_background)
            .child(
                div()
                    .pb(metrics::SPACE_3)
                    .text_size(metrics::font_size_3xs())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(format!("themes/{}", ui.draft.file_name()).to_uppercase()),
            )
            .child(
                div()
                    .id("theme-editor-json")
                    .debug_selector(|| "theme-editor-json".into())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .font_family(code)
                    .text_size(metrics::font_size_2xs())
                    .text_color(colors.text)
                    .children(lines.into_iter().map(|(line, changed)| {
                        div()
                            .whitespace_nowrap()
                            .when(changed, |d| d.bg(tokens.message_mention_background))
                            .child(line)
                    })),
            )
    }
}

/// The Appearance page's "Customise theme" button.
pub(super) fn edit_button(
    view: &SettingsView,
    l: &i18n::Localizer,
    cx: &mut Context<SettingsView>,
) -> gpui::Stateful<gpui::Div> {
    let colors = *cx.theme().colors();
    let el = small_button_with_icon(
        "settings-theme-edit",
        IconName::Palette,
        t!(l, "settings-theme-edit").into_owned(),
        ButtonKind::Secondary,
        &colors,
    )
    .when(view.a11y, |el| {
        el.a11y_button(true, || t!(l, "settings-theme-edit").into_owned())
    })
    .debug_selector(|| "settings-theme-edit".into());
    view.wire(el, cx, |v, _, cx| v.open_theme_editor(cx))
}
