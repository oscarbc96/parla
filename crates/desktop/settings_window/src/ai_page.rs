//! The AI page of the Settings window (the SettingsAI board): the master
//! switch, the provider (the local servers Ollama, LM Studio and any
//! OpenAI-compatible endpoint, then the Remote cloud cards: Anthropic, OpenAI
//! and Google), the endpoint (local servers only; a
//! cloud provider's host is fixed), the API key, the chat and embeddings
//! models, Test connection with the provider error card, and the privacy note.
//!
//! A cloud provider is chosen only after its one-time consent dialog, kept in
//! `ai.cloud_consent`. Nothing reaches a model server while the switch is
//! off. With it on, the models are listed once when the page opens or the
//! server changes, and again only on Refresh or Test connection: no polling,
//! no timer.

use ai::AiError;
use components::a11y::Named as _;
use components::ai_problem::{AiProblemActions, ai_problem_card};
use components::controls::{ButtonKind, button, compact, small_button_with_icon};
use components::icon::{Icon, IconName};
use components::settings_controls::{
    choice_card_with_art, disabled, notice, select, select_option, select_trigger, settings_row,
    switch, tag,
};
use components::text_input::{TextInput, TextInputEvent};
use gpui::{
    Context, Entity, Focusable as _, KeyDownEvent, SharedString, Subscription, Task, Window, div,
    prelude::*,
};
use settings::AiProvider;
use themes::{ActiveTheme as _, metrics};

use domain::SecretText;

use super::{SettingChange, SettingsView, json_text, owned};
use crate::ai_backend;
use crate::secret_store::AppSecrets;

/// One edit an AI page control makes.
#[derive(Clone, Debug, PartialEq)]
pub enum AiChange {
    Enabled(bool),
    Provider(AiProvider),
    Endpoint(String),
    Model(Option<String>),
    EmbeddingsModel(Option<String>),
    SemanticSearch(bool),
    /// The cloud providers the user consented to (`["anthropic"]`).
    CloudConsent(Vec<String>),
    NeverSendDms(bool),
    /// The workspaces (`<provider>/<id>`) opted in.
    OptedIn(Vec<String>),
}

impl SettingChange for AiChange {
    fn path(&self) -> Vec<String> {
        owned(match self {
            Self::Enabled(_) => &["ai", "enabled"],
            Self::Provider(_) => &["ai", "provider"],
            Self::Endpoint(_) => &["ai", "endpoint"],
            Self::Model(_) => &["ai", "model"],
            Self::EmbeddingsModel(_) => &["ai", "embeddings_model"],
            Self::SemanticSearch(_) => &["ai", "semantic_search"],
            Self::CloudConsent(_) => &["ai", "cloud_consent"],
            Self::NeverSendDms(_) => &["ai", "never_send_dms"],
            Self::OptedIn(_) => &["ai", "opted_in"],
        })
    }

    fn raw_json(&self) -> String {
        match self {
            Self::Enabled(v) | Self::SemanticSearch(v) | Self::NeverSendDms(v) => json_text(v),
            Self::Provider(v) => json_text(v),
            Self::Endpoint(v) => json_text(v),
            Self::Model(v) | Self::EmbeddingsModel(v) => json_text(v),
            Self::CloudConsent(v) | Self::OptedIn(v) => json_text(v),
        }
    }
}

/// What the page last heard from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiStatus {
    /// Not asked yet on this visit.
    Idle,
    /// A request is in flight.
    Checking,
    /// The server answered with this many models.
    Connected(usize),
    Failed(AiError),
}

/// Which model select is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelSelect {
    Chat,
    Embeddings,
}

/// The page's state, made on first show.
pub(super) struct AiUi {
    endpoint: Entity<TextInput>,
    /// The field holds the user's own unsaved typing.
    endpoint_dirty: bool,
    _endpoint_sub: Subscription,
    /// The models the server listed last.
    models: Vec<String>,
    status: AiStatus,
    open: Option<ModelSelect>,
    /// The models were asked for since the page opened or the server
    /// changed.
    asked: bool,
    /// Counts requests, so a late answer for an older server is dropped.
    generation: u64,
    _task: Option<Task<()>>,
    /// The API key field (OpenAI-compatible only): masked, emptied once
    /// saved; a saved key is never shown again.
    key: Entity<TextInput>,
    _key_sub: Subscription,
    /// The key name (`ai/<host>:<port>`) `key_saved` was read for.
    key_for: Option<String>,
    /// Whether a key is saved for `key_for`; `None` until read.
    key_saved: Option<bool>,
    /// The last Save or Remove failed.
    key_failed: bool,
    _key_task: Option<Task<()>>,
    /// Redraws the index table as the indexer reports.
    _index_sub: Option<Subscription>,
}

/// Dims a section that does nothing while AI is off, at the theme's strength.
fn dim_off(section: gpui::Div, on: bool, colors: &themes::ThemeColors) -> gpui::Div {
    if on {
        section
    } else {
        section.opacity(colors.opacity.disabled.unwrap_or(0.6))
    }
}

fn provider_icon(p: AiProvider) -> IconName {
    match p {
        AiProvider::Ollama => IconName::Server,
        AiProvider::LmStudio => IconName::Monitor,
        AiProvider::OpenAiCompatible => IconName::Link,
        AiProvider::Anthropic | AiProvider::OpenAi | AiProvider::Google => IconName::Globe,
    }
}

/// Whether the provider has an embeddings API Parla uses (Anthropic has
/// none).
fn offers_embeddings(p: AiProvider) -> bool {
    p != AiProvider::Anthropic
}

/// The address of a cloud provider's privacy policy, shown as plain text in
/// its consent dialog.
fn privacy_policy(p: AiProvider) -> &'static str {
    match p {
        AiProvider::Anthropic => "https://www.anthropic.com/legal/privacy",
        AiProvider::OpenAi => "https://openai.com/policies/privacy-policy",
        AiProvider::Google => "https://policies.google.com/privacy",
        AiProvider::Ollama | AiProvider::LmStudio | AiProvider::OpenAiCompatible => "",
    }
}

impl SettingsView {
    fn ai_ui(&mut self, endpoint: &str, l: &i18n::Localizer, cx: &mut Context<Self>) -> &mut AiUi {
        if self.ai.is_none() {
            let input = cx.new(TextInput::new);
            let placeholder = t!(l, "settings-ai-endpoint-placeholder").into_owned();
            input.update(cx, |t, cx| {
                t.set_single_line(true);
                t.set_placeholder(placeholder);
                t.set_text(endpoint, cx);
            });
            let sub = cx.subscribe(&input, |v, input, _: &TextInputEvent, cx| {
                if input.read(cx).user_edit()
                    && let Some(ui) = v.ai.as_mut()
                {
                    ui.endpoint_dirty = true;
                    cx.notify();
                }
            });
            let key = cx.new(TextInput::new);
            let key_placeholder = t!(l, "settings-ai-key-placeholder").into_owned();
            key.update(cx, |t, _| {
                t.set_masked(true);
                t.set_single_line(true);
                t.set_placeholder(key_placeholder);
            });
            // Save turns on as soon as there is something to save.
            let key_sub = cx.subscribe(&key, |_, _, _: &TextInputEvent, cx| cx.notify());
            let on = super::notify_view(cx.entity().downgrade());
            let index_sub = super::host(cx).observe_semantic_index(cx, on);
            super::host(cx).refresh_semantic_stats(cx);
            self.ai = Some(AiUi {
                _index_sub: index_sub,
                key,
                _key_sub: key_sub,
                key_for: None,
                key_saved: None,
                key_failed: false,
                _key_task: None,
                endpoint: input,
                endpoint_dirty: false,
                _endpoint_sub: sub,
                models: Vec::new(),
                status: AiStatus::Idle,
                open: None,
                asked: false,
                generation: 0,
                _task: None,
            });
        }
        self.ai.as_mut().expect("made above")
    }

    /// Asks the server for its models; with `test`, also checks that the
    /// chosen model is installed (Test connection). Does nothing while AI is
    /// off.
    fn ask_ai(&mut self, test: bool, cx: &mut Context<Self>) {
        let s = self.settings(cx).ai;
        if !s.enabled {
            return;
        }
        let Some(ui) = self.ai.as_mut() else {
            return;
        };
        ui.asked = true;
        ui.generation += 1;
        let generation = ui.generation;
        ui.status = AiStatus::Checking;
        // The key saved for this very endpoint, if it takes one.
        let lookup = ai_backend::key_name(&s)
            .and_then(|name| Some((cx.try_global::<AppSecrets>()?.clone(), name)));
        let model = if test { s.model.clone() } else { None };
        let handle = crate::runtime::handle(cx);
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let key = match lookup {
                Some((secrets, name)) => secrets.get(&name).await.ok().flatten(),
                None => None,
            };
            let made = this.update(cx, |_, cx| ai_backend::client(&s, key.as_ref(), cx));
            drop(key);
            let result = match made {
                Ok(Ok(client)) => {
                    let future = async move { ai::check(client.as_ref(), model.as_deref()).await };
                    match handle {
                        Some(handle) => handle
                            .spawn(future)
                            .await
                            .unwrap_or(Err(AiError::BadResponse)),
                        None => future.await,
                    }
                }
                Ok(Err(e)) => Err(e),
                Err(_) => return,
            };
            this.update(cx, |v, cx| {
                let Some(ui) = v.ai.as_mut() else {
                    return;
                };
                if ui.generation != generation {
                    return;
                }
                ui.status = match result {
                    Ok(models) => {
                        ui.models = models.into_iter().map(|m| m.id).collect();
                        AiStatus::Connected(ui.models.len())
                    }
                    Err(e) => AiStatus::Failed(e),
                };
                cx.notify();
            })
            .ok();
        });
        if let Some(ui) = self.ai.as_mut() {
            ui._task = Some(task);
        }
    }

    /// The server changed: forget what the old one said, and ask the new one
    /// on the next draw.
    fn ai_server_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(ui) = self.ai.as_mut() {
            ui.generation += 1;
            ui.models.clear();
            ui.status = AiStatus::Idle;
            ui.asked = false;
            ui._task = None;
        }
        cx.notify();
    }

    /// A provider card was pressed: a cloud provider without consent asks
    /// first; the others are chosen at once. Public for the visual scenarios.
    pub fn press_ai_provider(
        &mut self,
        p: AiProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = self.settings(cx).ai;
        if s.has_consent(p) {
            self.choose_ai_provider(p, cx);
            return;
        }
        let l = i18n::gpui::localizer(cx);
        let company = ai_backend::provider_name(&l, p);
        let body = [
            t!(l, "settings-ai-consent-body", company = company.clone()).into_owned(),
            t!(
                l,
                "settings-ai-consent-policy",
                company = company.clone(),
                url = privacy_policy(p)
            )
            .into_owned(),
        ]
        .join("\n\n");
        self.confirm(
            t!(l, "settings-ai-consent-title", company = company.clone()).into_owned(),
            body,
            t!(l, "settings-ai-consent-confirm", company = company).into_owned(),
            false,
            Some(IconName::Globe),
            crate::app_confirm::Extras {
                subtitle: Some(t!(l, "settings-ai-consent-subtitle").into_owned()),
                ..Default::default()
            },
            window,
            cx,
            move |v, _, cx| v.consent_and_choose(p, cx),
        );
    }

    /// The user agreed in the consent dialog: remember it, then choose `p`.
    fn consent_and_choose(&mut self, p: AiProvider, cx: &mut Context<Self>) {
        let mut consent = self.settings(cx).ai.cloud_consent;
        if !consent.iter().any(|c| c == p.id()) {
            consent.push(p.id().to_owned());
            self.apply(AiChange::CloudConsent(consent), cx);
        }
        self.choose_ai_provider(p, cx);
    }

    fn choose_ai_provider(&mut self, p: AiProvider, cx: &mut Context<Self>) {
        let s = self.settings(cx).ai;
        if s.provider == p {
            return;
        }
        self.apply(AiChange::Provider(p), cx);
        if !offers_embeddings(p) && s.embeddings_model.is_some() {
            self.apply(AiChange::EmbeddingsModel(None), cx);
        }
        self.apply(AiChange::Endpoint(p.default_endpoint().into()), cx);
        if let Some(ui) = self.ai.as_mut() {
            ui.endpoint_dirty = false;
            let input = ui.endpoint.clone();
            input.update(cx, |t, cx| t.set_text(p.default_endpoint(), cx));
        }
        self.ai_server_changed(cx);
    }

    fn save_ai_endpoint(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.ai.as_ref().map(|u| u.endpoint.clone()) else {
            return;
        };
        let value = input.read(cx).text().trim().to_owned();
        if let Some(ui) = self.ai.as_mut() {
            ui.endpoint_dirty = false;
        }
        if value.is_empty() || value == self.settings(cx).ai.endpoint {
            cx.notify();
            return;
        }
        self.apply(AiChange::Endpoint(value), cx);
        self.ai_server_changed(cx);
    }

    /// Reads whether a key is saved for the server the settings name, once
    /// per server (the index entry only, never the value).
    fn refresh_ai_key(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let Some(ui) = self.ai.as_mut() else {
            return;
        };
        if ui.key_for == name {
            return;
        }
        ui.key_for = name.clone();
        ui.key_saved = None;
        ui.key_failed = false;
        ui._key_task = None;
        let (Some(name), Some(secrets)) = (name, cx.try_global::<AppSecrets>().cloned()) else {
            return;
        };
        ui._key_task = Some(cx.spawn(async move |this, cx| {
            let saved = secrets
                .names()
                .await
                .map(|names| names.contains(&name))
                .ok();
            this.update(cx, |v, cx| {
                if let Some(ui) = v.ai.as_mut()
                    && ui.key_for.as_deref() == Some(name.as_str())
                {
                    ui.key_saved = saved;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Save: keeps the typed key in the keychain under the server's name and
    /// empties the field. Nothing is written to `settings.json`.
    fn save_ai_key(&mut self, cx: &mut Context<Self>) {
        let s = self.settings(cx).ai;
        let (Some(name), Some(ui)) = (ai_backend::key_name(&s), self.ai.as_ref()) else {
            return;
        };
        let input = ui.key.clone();
        let key = SecretText::new(input.read(cx).text().trim());
        if key.expose().is_empty() {
            return;
        }
        let secrets = cx.try_global::<AppSecrets>().cloned();
        let task = cx.spawn(async move |this, cx| {
            let saved = match secrets {
                Some(secrets) => secrets.set(&name, key).await.is_ok(),
                None => false,
            };
            this.update(cx, |v, cx| {
                if saved {
                    input.update(cx, |t, cx| t.set_text("", cx));
                    super::host(cx).restart_semantic_index(cx);
                }
                if let Some(ui) = v.ai.as_mut() {
                    ui.key_failed = !saved;
                    if saved && ui.key_for.as_deref() == Some(name.as_str()) {
                        ui.key_saved = Some(true);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(ui) = self.ai.as_mut() {
            ui._key_task = Some(task);
        }
    }

    /// Remove: deletes the server's saved key.
    fn remove_ai_key(&mut self, cx: &mut Context<Self>) {
        let s = self.settings(cx).ai;
        let Some(name) = ai_backend::key_name(&s) else {
            return;
        };
        let secrets = cx.try_global::<AppSecrets>().cloned();
        let task = cx.spawn(async move |this, cx| {
            let removed = match secrets {
                Some(secrets) => secrets.delete(&name).await.is_ok(),
                None => false,
            };
            this.update(cx, |v, cx| {
                if removed {
                    super::host(cx).restart_semantic_index(cx);
                }
                if let Some(ui) = v.ai.as_mut() {
                    ui.key_failed = !removed;
                    if removed && ui.key_for.as_deref() == Some(name.as_str()) {
                        ui.key_saved = Some(false);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(ui) = self.ai.as_mut() {
            ui._key_task = Some(task);
        }
    }

    fn toggle_ai_select(&mut self, which: ModelSelect, cx: &mut Context<Self>) {
        if let Some(ui) = self.ai.as_mut() {
            ui.open = if ui.open == Some(which) {
                None
            } else {
                Some(which)
            };
        }
        cx.notify();
    }

    pub(super) fn ai_page(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let s = self.settings(cx).ai;
        let on = s.enabled;

        // The endpoint field follows the file unless the user is typing.
        let ui = self.ai_ui(&s.endpoint, l, cx);
        let input = ui.endpoint.clone();
        let dirty = ui.endpoint_dirty;
        if !dirty && input.read(cx).text() != s.endpoint {
            input.update(cx, |t, cx| t.set_text(&s.endpoint, cx));
        }
        if on && !self.ai.as_ref().is_some_and(|u| u.asked) {
            self.ask_ai(false, cx);
        }
        // An OpenAI-compatible server and the cloud providers take a key; a
        // cloud provider's host is fixed, so it has no endpoint field.
        let cloud = s.provider.is_cloud();
        let wants_key = cloud || s.provider == AiProvider::OpenAiCompatible;
        if wants_key {
            self.refresh_ai_key(ai_backend::key_name(&s), cx);
        }
        let ui = self.ai.as_ref().expect("made above");
        let status = ui.status.clone();
        let models = ui.models.clone();
        let open = ui.open;
        let key_input = ui.key.clone();
        let key_saved = ui.key_saved == Some(true);
        let key_failed = ui.key_failed;

        let master = self.wire(
            switch("settings-ai-enabled", on, &colors, tokens.switch_thumb).a11y_switch(
                self.a11y,
                || t!(l, "settings-ai-enabled").into_owned(),
                on,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).ai.enabled;
                v.apply(AiChange::Enabled(on), cx);
                if on {
                    v.ask_ai(false, cx);
                } else {
                    v.ai_server_changed(cx);
                }
            },
        );
        let master_body = settings_row(
            t!(l, "settings-ai-enabled").into_owned(),
            Some(t!(l, "settings-ai-enabled-help").into_owned().into()),
            master,
            &colors,
            subtle,
        );

        // Providers: the local servers, then the Remote cloud cards (the ones
        // not offered yet are drawn but do nothing).
        let mut local_grid = div().grid().grid_cols(3).gap(metrics::SPACE_4);
        let mut cloud_grid = div().grid().grid_cols(3).gap(metrics::SPACE_4);
        for p in AiProvider::ALL {
            let id = p.id();
            let selected = s.provider == p;
            let (tag_text, ground) = if p.is_cloud() {
                (t!(l, "settings-ai-tag-remote"), tokens.warning_soft)
            } else if p == AiProvider::OpenAiCompatible {
                (t!(l, "settings-ai-tag-custom"), tokens.info_soft)
            } else {
                (t!(l, "settings-ai-tag-local"), tokens.success_soft)
            };
            let art = div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_3)
                .child(
                    Icon::new(provider_icon(p))
                        .size(metrics::ICON_SIZE_MD)
                        .color(colors.text_muted),
                )
                .child(tag(tag_text.into_owned(), ground, colors.text))
                .into_any_element();
            let description = ai_backend::short_endpoint(if selected {
                ai_backend::endpoint(&s)
            } else {
                p.default_endpoint()
            });
            let card = choice_card_with_art(
                format!("settings-ai-provider-{id}"),
                ai_backend::provider_name(l, p),
                description,
                Some(art),
                selected,
                &colors,
                subtle,
            )
            .a11y_radio(self.a11y, || ai_backend::provider_name(l, p), selected);
            let card = self.wire(card, cx, move |v, window, cx| {
                v.press_ai_provider(p, window, cx)
            });
            if p.is_cloud() {
                cloud_grid = cloud_grid.child(card);
            } else {
                local_grid = local_grid.child(card);
            }
        }
        let providers_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .child(local_grid)
            .child(cloud_grid);

        // Connection: endpoint, models, Test connection and its result.
        let focused = input.focus_handle(cx).is_focused(window);
        let field = div()
            .debug_selector(|| "settings-ai-endpoint".into())
            .flex()
            .items_center()
            .min_h(metrics::SPACE_10)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_2)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(if focused {
                gpui::transparent_black()
            } else {
                tokens.border_control
            })
            .bg(colors.surface_background)
            .font_family(components::live_settings::code_font(cx))
            .text_size(metrics::font_size_sm())
            .when(focused, |d| d.shadow(components::controls::ring(&colors)))
            .w(metrics::LAYOUT_FIELD_MD)
            .child(input)
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "enter" {
                    v.save_ai_endpoint(cx);
                    cx.stop_propagation();
                }
            }));
        let save = self.wire(
            compact(button(
                "settings-ai-endpoint-save",
                t!(l, "settings-ai-endpoint-save").into_owned(),
                ButtonKind::Secondary,
                dirty,
                &colors,
            ))
            .debug_selector(|| "settings-ai-endpoint-save".into()),
            cx,
            |v, _, cx| v.save_ai_endpoint(cx),
        );
        let endpoint_control = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_3)
            .child(field)
            .when(dirty, |d| d.child(save));

        let key_row = wants_key.then(|| {
            let focused = key_input.focus_handle(cx).is_focused(window);
            let typed = !key_input.read(cx).text().trim().is_empty();
            let field = div()
                .debug_selector(|| "settings-ai-key".into())
                .flex()
                .items_center()
                .min_h(metrics::SPACE_10)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_2)
                .rounded(metrics::radius_md())
                .border(metrics::border_width_hairline())
                .border_color(if focused {
                    gpui::transparent_black()
                } else {
                    tokens.border_control
                })
                .bg(colors.surface_background)
                .text_size(metrics::font_size_sm())
                .when(focused, |d| d.shadow(components::controls::ring(&colors)))
                .w(metrics::LAYOUT_FIELD_MD)
                .child(key_input.clone())
                .on_key_down(cx.listener(|v, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "enter" {
                        v.save_ai_key(cx);
                        cx.stop_propagation();
                    }
                }));
            let save = compact(button(
                "settings-ai-key-save",
                t!(l, "settings-ai-key-save").into_owned(),
                ButtonKind::Primary,
                typed,
                &colors,
            ))
            .debug_selector(|| "settings-ai-key-save".into());
            let save = if typed {
                self.wire(save, cx, |v, _, cx| v.save_ai_key(cx))
            } else {
                disabled(save, l)
            };
            let remove = compact(button(
                "settings-ai-key-remove",
                t!(l, "settings-ai-key-remove").into_owned(),
                ButtonKind::Secondary,
                key_saved,
                &colors,
            ))
            .debug_selector(|| "settings-ai-key-remove".into());
            let remove = if key_saved {
                self.wire(remove, cx, |v, _, cx| v.remove_ai_key(cx))
            } else {
                disabled(remove, l)
            };
            let control = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(metrics::SPACE_3)
                .child(field)
                .child(save)
                .child(remove)
                .when(key_saved, |d| {
                    d.child(
                        tag(
                            t!(l, "settings-ai-key-saved").into_owned(),
                            tokens.success_soft,
                            colors.text,
                        )
                        .debug_selector(|| "settings-ai-key-saved".into()),
                    )
                });
            let help = if key_failed {
                t!(l, "settings-ai-key-failed")
            } else if key_saved {
                t!(l, "settings-ai-key-saved-help")
            } else if cloud {
                t!(
                    l,
                    "settings-ai-key-help-cloud",
                    company = ai_backend::provider_name(l, s.provider),
                    host = ai_backend::short_endpoint(ai_backend::endpoint(&s))
                )
            } else {
                t!(l, "settings-ai-key-help")
            };
            settings_row(
                t!(l, "settings-ai-key").into_owned(),
                Some(help.into_owned().into()),
                control,
                &colors,
                subtle,
            )
        });

        let chat_select = self.ai_model_select(
            window,
            l,
            cx,
            ModelSelect::Chat,
            s.model.clone(),
            &models,
            open == Some(ModelSelect::Chat),
            on,
        );
        let embeddings_select = self.ai_model_select(
            window,
            l,
            cx,
            ModelSelect::Embeddings,
            s.embeddings_model.clone(),
            &models,
            open == Some(ModelSelect::Embeddings),
            on,
        );
        let refresh = small_button_with_icon(
            "settings-ai-refresh",
            IconName::Refresh,
            t!(l, "settings-ai-refresh").into_owned(),
            ButtonKind::Secondary,
            &colors,
        )
        .flex_none()
        .when(self.a11y, |el| {
            el.a11y_button(true, || t!(l, "settings-ai-refresh").into_owned())
        })
        .debug_selector(|| "settings-ai-refresh".into());
        let refresh = if on {
            self.wire(refresh, cx, |v, _, cx| v.ask_ai(false, cx))
        } else {
            disabled(refresh, l).opacity(colors.opacity.disabled.unwrap_or(0.5))
        };
        let test = compact(button(
            "settings-ai-test",
            t!(l, "settings-ai-test").into_owned(),
            ButtonKind::Primary,
            on,
            &colors,
        ))
        .debug_selector(|| "settings-ai-test".into());
        let test = if on {
            self.wire(test, cx, |v, _, cx| v.ask_ai(true, cx))
        } else {
            disabled(test, l)
        };

        let status_colors = *cx.theme().status();
        let status_line = match &status {
            AiStatus::Connected(n) => Some((
                "settings-ai-status-connected",
                t!(l, "settings-ai-status-connected", count = *n).into_owned(),
                status_colors.success,
            )),
            AiStatus::Checking => Some((
                "settings-ai-status-checking",
                t!(l, "settings-ai-status-checking").into_owned(),
                subtle,
            )),
            AiStatus::Idle if !on => Some((
                "settings-ai-status-off",
                t!(l, "settings-ai-status-off").into_owned(),
                subtle,
            )),
            _ => None,
        };
        let status_line = status_line.map(|(selector, text, dot)| {
            div()
                .debug_selector(move || selector.to_string())
                .flex()
                .items_center()
                .gap(metrics::SPACE_3)
                .child(
                    div()
                        .flex_none()
                        .size(metrics::SPACE_3)
                        .rounded(metrics::radius_full())
                        .bg(dot),
                )
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(text),
                )
        });
        let problem = match &status {
            AiStatus::Failed(e) => {
                let this = cx.entity();
                let retry_this = this.clone();
                // "Check API key" goes to the key field (the card draws it
                // only for a refused key); this page needs no "AI settings".
                let to_key = wants_key.then(|| {
                    let key_input = key_input.clone();
                    std::rc::Rc::new(move |window: &mut Window, cx: &mut gpui::App| {
                        let handle = key_input.focus_handle(cx);
                        window.focus(&handle, cx);
                    }) as components::ai_problem::AiAction
                });
                let actions = AiProblemActions {
                    open_settings: None,
                    check_key: to_key,
                    retry: Some(std::rc::Rc::new(move |_, cx| {
                        retry_this.update(cx, |v, cx| v.ask_ai(true, cx));
                    })),
                    other_model: Some(std::rc::Rc::new(move |_, cx| {
                        this.update(cx, |v, cx| v.toggle_ai_select(ModelSelect::Chat, cx));
                    })),
                };
                Some(ai_problem_card(
                    "settings-ai-test",
                    &ai_backend::problem(e, &s, l),
                    actions,
                    cx,
                ))
            }
            _ => None,
        };
        let connection_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .when(!cloud, |d| {
                d.child(settings_row(
                    t!(l, "settings-ai-endpoint").into_owned(),
                    Some(t!(l, "settings-ai-endpoint-help").into_owned().into()),
                    endpoint_control,
                    &colors,
                    subtle,
                ))
            })
            .children(key_row)
            .child(settings_row(
                t!(l, "settings-ai-model").into_owned(),
                Some(t!(l, "settings-ai-model-help").into_owned().into()),
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(chat_select)
                    .child(refresh),
                &colors,
                subtle,
            ))
            .when(offers_embeddings(s.provider), |d| {
                d.child(settings_row(
                    t!(l, "settings-ai-embeddings").into_owned(),
                    Some(t!(l, "settings-ai-embeddings-help").into_owned().into()),
                    embeddings_select,
                    &colors,
                    subtle,
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .pt(metrics::SPACE_2)
                    .child(test)
                    .children(status_line),
            )
            .children(problem);

        let never_dms = self.wire(
            switch(
                "settings-ai-never-dms",
                s.never_send_dms,
                &colors,
                tokens.switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-ai-never-dms").into_owned(),
                s.never_send_dms,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).ai.never_send_dms;
                v.apply(AiChange::NeverSendDms(on), cx);
            },
        );
        let workspaces_body = self.ai_workspaces(&s, l, cx);

        // Privacy: local only, and a warning when the endpoint is not; a
        // cloud provider names the company the messages go to.
        let remote = !ai::is_local_endpoint(ai_backend::endpoint(&s));
        let privacy_body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .child(settings_row(
                t!(l, "settings-ai-never-dms").into_owned(),
                Some(t!(l, "settings-ai-never-dms-help").into_owned().into()),
                never_dms,
                &colors,
                subtle,
            ))
            .child(
                div()
                    .debug_selector(|| "settings-ai-local-note".into())
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_4)
                    .child(
                        Icon::new(IconName::Shield)
                            .size(metrics::ICON_SIZE_MD)
                            .color(colors.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::font_size_sm())
                            .text_color(colors.text_muted)
                            .child(t!(l, "settings-ai-local-note").into_owned()),
                    ),
            )
            .when(remote && !cloud, |d| {
                d.child(notice(
                    "settings-ai-remote-warning",
                    t!(
                        l,
                        "settings-ai-remote-warning",
                        endpoint = ai_backend::short_endpoint(&s.endpoint)
                    )
                    .into_owned(),
                    tokens.warning_soft,
                    &colors,
                ))
            })
            .when(cloud, |d| {
                d.child(notice(
                    "settings-ai-cloud-warning",
                    t!(
                        l,
                        "settings-ai-cloud-warning",
                        company = ai_backend::provider_name(l, s.provider),
                        host = ai_backend::short_endpoint(ai_backend::endpoint(&s))
                    )
                    .into_owned(),
                    tokens.warning_soft,
                    &colors,
                ))
            });

        let connection = Self::section(
            l,
            "settings-ai-connection-title",
            "settings-ai-connection-desc",
            connection_body,
            false,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .child(Self::page_header(
                t!(l, "settings-ai-title").into_owned(),
                Some(t!(l, "settings-ai-subtitle").into_owned()),
                &colors,
            ))
            .child(div().h(metrics::SPACE_4))
            .child(Self::section(
                l,
                "settings-ai-switch-title",
                "settings-ai-switch-desc",
                master_body,
                true,
                cx,
            ))
            .child({
                let workspaces = Self::section(
                    l,
                    "settings-ai-workspaces-title",
                    "settings-ai-workspaces-desc",
                    workspaces_body,
                    false,
                    cx,
                );
                dim_off(workspaces, on, &colors)
            })
            .child(Self::section(
                l,
                "settings-ai-providers-title",
                "settings-ai-providers-desc",
                providers_body,
                false,
                cx,
            ))
            .child(dim_off(connection, on, &colors))
            .child({
                let semantic = Self::section(
                    l,
                    "settings-ai-semantic-title",
                    "settings-ai-semantic-desc",
                    self.ai_semantic(&s, l, cx),
                    false,
                    cx,
                );
                dim_off(semantic, on, &colors)
            })
            .child(Self::section(
                l,
                "settings-ai-privacy-title",
                "settings-ai-privacy-desc",
                privacy_body,
                false,
                cx,
            ))
            .pb(metrics::SPACE_8)
    }

    /// A model select: closed it shows the choice; open it lists what the
    /// server listed last (Refresh asks again).
    #[allow(clippy::too_many_arguments)]
    fn ai_model_select(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
        which: ModelSelect,
        chosen: Option<String>,
        models: &[String],
        open: bool,
        on: bool,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let (id, change): (&'static str, fn(Option<String>) -> AiChange) = match which {
            ModelSelect::Chat => ("settings-ai-model", AiChange::Model),
            ModelSelect::Embeddings => ("settings-ai-embeddings", AiChange::EmbeddingsModel),
        };
        let shown = chosen
            .clone()
            .unwrap_or_else(|| t!(l, "settings-ai-model-none").into_owned());
        let trigger = select_trigger(id, shown.clone(), open, &colors)
            .debug_selector(move || id.into())
            .when(self.a11y, |el| {
                let name = l.format("parla", id, None).into_owned();
                el.a11y_select(true, || name, || shown, open)
            });
        let trigger = if on {
            self.wire(trigger, cx, move |v, _, cx| v.toggle_ai_select(which, cx))
        } else {
            disabled(trigger, l)
        };
        let options = (open && on).then(|| {
            let mut options = Vec::new();
            for (i, name) in models.iter().enumerate() {
                let selected = chosen.as_deref() == Some(name.as_str());
                let option_id = format!("{id}-{i}");
                let el = select_option(option_id.clone(), name.clone(), selected, &colors)
                    .debug_selector(move || option_id.clone())
                    .when(self.a11y, |el| {
                        el.a11y_option(true, || name.clone(), selected)
                    });
                let name = name.clone();
                options.push(self.wire(el, cx, move |v, _, cx| {
                    v.apply(change(Some(name.clone())), cx);
                    if let Some(ui) = v.ai.as_mut() {
                        ui.open = None;
                    }
                    cx.notify();
                }));
            }
            if options.is_empty() {
                let el = select_option(
                    format!("{id}-empty"),
                    t!(l, "settings-ai-no-models").into_owned(),
                    false,
                    &colors,
                )
                .when(self.a11y, |el| {
                    el.a11y_option(true, || t!(l, "settings-ai-no-models").into_owned(), false)
                });
                options.push(disabled(el, l));
            }
            options
        });
        let this = cx.entity();
        select(
            id,
            trigger,
            options,
            &colors,
            move |_, cx| {
                this.update(cx, |v, cx| {
                    if let Some(ui) = v.ai.as_mut() {
                        ui.open = None;
                    }
                    cx.notify();
                })
            },
            window,
            cx,
        )
    }
}

impl SettingsView {
    /// One "Opt in" row per signed-in workspace.
    fn ai_workspaces(
        &mut self,
        s: &settings::AiSettings,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let accounts = super::host(cx).account_infos(cx);
        let mut body = div()
            .debug_selector(|| "settings-ai-workspaces".into())
            .w_full()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4);
        if accounts.is_empty() {
            return body.child(
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(t!(l, "settings-ai-workspaces-none").into_owned()),
            );
        }
        for a in accounts {
            let key = a.key.to_string();
            let name = a.name.to_string();
            let on = s.opted_in.contains(&key);
            let label = t!(l, "settings-ai-opt-in", workspace = name.clone()).into_owned();
            let toggle = switch(
                format!("settings-ai-opt-{key}"),
                on,
                &colors,
                tokens.switch_thumb,
            )
            .a11y_switch(self.a11y, move || label.clone(), on);
            let toggle = self.wire(toggle, cx, move |v, _, cx| {
                let mut list = v.settings(cx).ai.opted_in;
                match list.iter().position(|k| *k == key) {
                    Some(at) => {
                        list.remove(at);
                    }
                    None => list.push(key.clone()),
                }
                v.apply(AiChange::OptedIn(list), cx);
            });
            body = body.child(settings_row(name, None, toggle, &colors, subtle));
        }
        body
    }

    /// Semantic search: the switch (usable with AI on, an embeddings model
    /// and, for a cloud provider, its consent), what it sends, and the
    /// per-workspace index table with Pause/Resume and Remove index.
    fn ai_semantic(
        &mut self,
        s: &settings::AiSettings,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use crate::IndexState;
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let usable = s.enabled
            && !s.opted_in.is_empty()
            && offers_embeddings(s.provider)
            && s.embeddings_model.as_deref().is_some_and(|m| !m.is_empty())
            && s.has_consent(s.provider);
        let toggle = switch(
            "settings-ai-semantic",
            s.semantic_search,
            &colors,
            tokens.switch_thumb,
        )
        .a11y_switch(
            self.a11y,
            || t!(l, "settings-ai-semantic").into_owned(),
            s.semantic_search,
        );
        let toggle = if usable || s.semantic_search {
            self.wire(toggle, cx, |v, _, cx| {
                let on = !v.settings(cx).ai.semantic_search;
                v.apply(AiChange::SemanticSearch(on), cx);
            })
        } else {
            disabled(toggle, l).opacity(colors.opacity.disabled.unwrap_or(0.5))
        };
        let help = if usable {
            t!(l, "settings-ai-semantic-help", cap = store::VECTOR_CAP)
        } else if !offers_embeddings(s.provider) {
            t!(
                l,
                "settings-ai-semantic-no-api",
                company = ai_backend::provider_name(l, s.provider)
            )
        } else {
            t!(l, "settings-ai-semantic-needs")
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .child(settings_row(
                t!(l, "settings-ai-semantic").into_owned(),
                Some(help.into_owned().into()),
                toggle,
                &colors,
                subtle,
            ));
        if s.provider.is_cloud() && offers_embeddings(s.provider) {
            body = body.child(notice(
                "settings-ai-semantic-cloud",
                t!(
                    l,
                    "settings-ai-semantic-cloud",
                    company = ai_backend::provider_name(l, s.provider),
                    cap = store::VECTOR_CAP
                )
                .into_owned(),
                tokens.warning_soft,
                &colors,
            ));
        }
        let rows = super::host(cx).semantic_rows(cx);
        let any_stored = rows.iter().any(|r| r.stats.bytes > 0);
        if rows.is_empty() || !(s.semantic_search || any_stored) {
            return body;
        }
        let mut table = div()
            .debug_selector(|| "settings-ai-index".into())
            .flex()
            .flex_col();
        let last = rows.len() - 1;
        for (i, r) in rows.into_iter().enumerate() {
            let percent = components::index_progress::percent(r.stats.indexed, r.stats.total);
            let removing = r.state == IndexState::Removing;
            let done = !removing
                && (r.state == IndexState::Done || (r.stats.total > 0 && r.stats.complete()));
            // A failed removal paused the workspace first.
            let paused = matches!(r.state, IndexState::Paused | IndexState::RemoveFailed);
            let indexed_text = match &r.state {
                IndexState::Failed(_) => t!(l, "settings-ai-index-failed").into_owned(),
                IndexState::RemoveFailed => t!(l, "settings-ai-index-remove-failed").into_owned(),
                IndexState::Removing => t!(l, "settings-ai-index-removing").into_owned(),
                _ => t!(
                    l,
                    "settings-ai-index-count",
                    indexed = r.stats.indexed,
                    total = r.stats.total,
                    size = components::files::format_size(r.stats.bytes, l)
                )
                .into_owned(),
            };
            // Name and count over the bar; the buttons beside it, or
            // under it when the page is narrow.
            let progress = div()
                .flex_1()
                .min_w(metrics::LAYOUT_FIELD_SM)
                .flex()
                .flex_col()
                .gap(metrics::SPACE_2)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(metrics::SPACE_4)
                        .child(div().min_w_0().truncate().child(r.name.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_size(metrics::font_size_xs())
                                .text_color(
                                    if matches!(
                                        r.state,
                                        IndexState::Failed(_) | IndexState::RemoveFailed
                                    ) {
                                        cx.theme().status().error
                                    } else {
                                        subtle
                                    },
                                )
                                .child(indexed_text),
                        ),
                )
                .child(components::index_progress::index_bar(
                    f32::from(percent) / 100.0,
                    done,
                    cx,
                ));
            let opted_in = s.opted_in.contains(&r.workspace.to_string());
            let ws = r.workspace.clone();
            let pause_id = format!("settings-ai-index-pause-{i}");
            let pause = compact(button(
                SharedString::from(pause_id.clone()),
                if paused {
                    t!(l, "settings-ai-index-resume").into_owned()
                } else {
                    t!(l, "settings-ai-index-pause").into_owned()
                },
                ButtonKind::Secondary,
                s.semantic_search,
                &colors,
            ))
            .debug_selector(move || pause_id.clone());
            let pause = if s.semantic_search {
                self.wire(pause, cx, move |_, _, cx| {
                    super::host(cx).set_semantic_paused(&ws, !paused, cx)
                })
            } else {
                disabled(pause, l)
            };
            let ws = r.workspace.clone();
            let remove_id = format!("settings-ai-index-remove-{i}");
            let remove = self.wire(
                compact(button(
                    SharedString::from(remove_id.clone()),
                    t!(l, "settings-ai-index-remove").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                ))
                .debug_selector(move || remove_id.clone()),
                cx,
                move |_, _, cx| super::host(cx).remove_semantic_index(&ws, cx),
            );
            let row_id = format!("settings-ai-index-row-{i}");
            table = table.child(
                div()
                    .debug_selector(move || row_id.clone())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .py(metrics::SPACE_4)
                    .when(i != last, |d| {
                        d.border_b(metrics::border_width_hairline())
                            .border_color(tokens.border_subtle)
                    })
                    .text_size(metrics::font_size_sm())
                    .child(progress)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .gap(metrics::SPACE_2)
                            .when(!removing, |d| {
                                d.children(opted_in.then_some(pause)).child(remove)
                            }),
                    )
                    .when(removing, |d| {
                        let live_id = format!("settings-ai-index-removing-{i}");
                        d.child(
                            div()
                                .id(("settings-ai-index-removing", i))
                                .debug_selector(move || live_id.clone())
                                .role(gpui::Role::Status)
                                .aria_label(t!(l, "settings-ai-index-removing").into_owned())
                                .a11y_synthetic_children(components::a11y::polite_live_region)
                                .absolute()
                                .size_0()
                                .overflow_hidden(),
                        )
                    }),
            );
        }
        body.child(table)
    }
}
