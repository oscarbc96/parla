use std::path::Path;

use settings::*;

fn user(text: &str) -> Layer<'_> {
    Layer {
        path: Path::new("settings.json"),
        text,
    }
}

#[test]
fn defaults_match_spec() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert_eq!(s.performance.message_window, 200);
    assert_eq!(s.storage.cache_mb, 8);
    assert!(!s.mcp.enabled);
    assert_eq!(s.gifs.rating, "pg-13");
    assert_eq!(s.gifs.send_as, GifSendAs::Upload);
    assert_eq!(s.theme.mode, ThemeMode::System);
    assert_eq!(s.density, Density::Compact);
    assert_eq!(s.reduce_motion, ReduceMotion::System);
    assert!(s.calls.ring && s.calls.mute_on_join && !s.calls.camera_on_join);
    assert!(s.calls.dock_icon);
    assert_eq!(s.calls.ringtone, "parla-chime");
    assert_eq!(s.calls.join_with, JoinWith::Native);
    assert_eq!(s.calls.input_device, None);
    assert_eq!(s.calls.output_device, None);
    assert_eq!(s.calls.camera, None);
    assert!(s.updates.check);
    assert_eq!(s.updates.channel, UpdateChannel::Stable);
    assert_eq!(s.dock_icon, DockIcon::Always);
    assert!(!s.launch_at_login);
    assert!(s.windows.restore);
    assert!(s.notifications.show_preview);
    assert_eq!(s.notifications.sound, "subtle");
    assert_eq!(s.notifications.mention_sound, "subtle");
    assert!(!s.links.open_in_parla, "the link handler is opt-in");
}

#[test]
fn openh264_defaults_on_and_old_files_keep_working() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert!(s.calls.openh264, "Cisco OpenH264 video is on by default");
    // A user file written before the key existed still loads, with it on.
    let old = user(r#"{"calls":{"ring":false}}"#);
    let s = parse_layers(&[default_layer(), old]).unwrap();
    assert!(s.calls.openh264 && !s.calls.ring);
    let off = user(r#"{"calls":{"openh264":false}}"#);
    let s = parse_layers(&[default_layer(), off]).unwrap();
    assert!(!s.calls.openh264);
}

#[test]
fn links_open_in_parla_round_trips() {
    let u = user(r#"{"links":{"open_in_parla":true}}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert!(s.links.open_in_parla);
    let text = serde_json::to_string(&s).unwrap();
    let back = parse_layers(&[default_layer(), user(&text)]).unwrap();
    assert!(back.links.open_in_parla);
    let off = parse_layers(&[
        default_layer(),
        user(r#"{"links":{"open_in_parla":false}}"#),
    ])
    .unwrap();
    assert!(!off.links.open_in_parla);
}

#[test]
fn composer_external_editor_defaults_empty_and_round_trips() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert_eq!(
        s.composer.external_editor, "",
        "no editor command by default"
    );
    let u = user(r#"{"composer":{"external_editor":"zed --wait"}}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.composer.external_editor, "zed --wait");
    let text = serde_json::to_string(&s).unwrap();
    let back = parse_layers(&[default_layer(), user(&text)]).unwrap();
    assert_eq!(back.composer.external_editor, "zed --wait");
}

#[test]
fn dock_icon_never_and_window_restore_parse() {
    let u = user(r#"{"dock_icon":"never","windows":{"restore":false}}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.dock_icon, DockIcon::Never);
    assert!(!s.windows.restore);
}

#[test]
fn quiet_hours_days_parse_and_default_to_every_day() {
    let u = user(
        r#"{"notifications":{"show_preview":false,"quiet_hours":{"from":"20:00","to":"08:00","days":["mon","sun"]}}}"#,
    );
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert!(!s.notifications.show_preview);
    let q = s.notifications.quiet_hours.unwrap();
    assert_eq!(q.days, vec![Weekday::Mon, Weekday::Sun]);
    let u = user(r#"{"notifications":{"quiet_hours":{"from":"20:00","to":"08:00"}}}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert!(s.notifications.quiet_hours.unwrap().days.is_empty());
}

#[test]
fn schema_pointer_is_a_known_key() {
    assert!(unknown_keys(r#"{"$schema":"./settings.schema.json"}"#).is_empty());
}

#[test]
fn join_with_default_is_native_and_explicit_choices_are_kept() {
    // A settings file is layered over the defaults, so a user who never set
    // `calls.join_with` (the old default was `window`) moves to `native`.
    let none = parse_layers(&[default_layer(), user(r#"{"calls":{"ring":false}}"#)]).unwrap();
    assert_eq!(none.calls.join_with, JoinWith::Native);
    for (text, want) in [
        ("window", JoinWith::Window),
        ("browser", JoinWith::Browser),
        ("provider_app", JoinWith::ProviderApp),
        ("native", JoinWith::Native),
    ] {
        let body = format!(r#"{{"calls":{{"join_with":"{text}"}}}}"#);
        let s = parse_layers(&[default_layer(), user(&body)]).unwrap();
        assert_eq!(s.calls.join_with, want);
    }
}

#[test]
fn dock_icon_parses_with_window() {
    let u = user(r#"{"dock_icon":"with_window"}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.dock_icon, DockIcon::WithWindow);
}

#[test]
fn default_json_equals_rust_defaults() {
    assert_eq!(
        parse_layers(&[default_layer()]).unwrap(),
        Settings::default()
    );
}

#[test]
fn comments_and_trailing_commas_allowed() {
    let u = user("{ // c\n \"ui_font_size\": 16, }");
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.ui_font_size, 16.0);
}

#[test]
fn objects_merge_arrays_replace() {
    let u = user(r#"{"notifications":{"keywords":["b"]}}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.notifications.keywords, vec!["b".to_string()]);
    assert_eq!(s.notifications.desktop, DesktopNotifications::Mentions);
    let a = user(r#"{"notifications":{"keywords":["a"]}}"#);
    let b = user(r#"{"notifications":{"keywords":["b"]}}"#);
    let s = parse_layers(&[default_layer(), a, b]).unwrap();
    assert_eq!(s.notifications.keywords, vec!["b".to_string()]);
}

#[test]
fn workspace_layer_overrides_user() {
    let base = [default_layer(), user(r#"{"density":"cozy"}"#)];
    let ws = Layer {
        path: Path::new("workspaces/fake/W1.json"),
        text: r#"{"density":"compact"}"#,
    };
    let w1 = WorkspaceKey::new("fake", "W1");
    let s = effective_for(Some(&w1), &base, Some(ws)).unwrap();
    assert_eq!(s.density, Density::Compact);
    let s = effective_for(None, &base, Some(ws)).unwrap();
    assert_eq!(s.density, Density::Cozy);
}

#[test]
fn parse_error_has_line_and_col() {
    let err = parse_layers(&[default_layer(), user("{\n  \"a\": }")]).unwrap_err();
    match &err {
        SettingsError::Parse {
            path, line, col, ..
        } => {
            assert_eq!(path, Path::new("settings.json"));
            assert_eq!((*line, *col), (2, 8));
        }
        other => panic!("expected Parse, got {other:?}"),
    }
    assert!(err.to_string().starts_with("settings.json:2:8: "));
}

#[test]
fn type_error_has_pointer() {
    let err = parse_layers(&[default_layer(), user(r#"{"ui_font_size":"big"}"#)]).unwrap_err();
    match err {
        SettingsError::Type { path, pointer, .. } => {
            assert_eq!(path, Path::new("settings.json"));
            assert_eq!(pointer, "/ui_font_size");
        }
        other => panic!("expected Type, got {other:?}"),
    }
}

#[test]
fn unknown_keys_are_warnings() {
    let text = r#"{"nope":1,"gifs":{"x":2},"plugins":{"any":{"free":1}},"mcp":{"workspaces":{"fake/W1":{"bad":true}}}}"#;
    parse_layers(&[default_layer(), user(text)]).unwrap();
    assert_eq!(
        unknown_keys(text),
        vec![
            "/gifs/x",
            "/mcp/workspaces/fake~1W1/bad",
            "/nope",
            "/plugins/any/free"
        ]
    );
    assert!(unknown_keys("{").is_empty());
}

#[test]
fn call_devices_are_names_or_null_for_the_system_default() {
    let s = parse_layers(&[
        default_layer(),
        user(r#"{ "calls": { "input_device": "USB Mic", "output_device": null } }"#),
    ])
    .unwrap();
    assert_eq!(s.calls.input_device.as_deref(), Some("USB Mic"));
    assert_eq!(s.calls.output_device, None);
}

#[test]
fn the_camera_is_a_name_or_null_for_the_system_default() {
    let s = parse_layers(&[
        default_layer(),
        user(r#"{ "calls": { "camera": "FaceTime HD Camera" } }"#),
    ])
    .unwrap();
    assert_eq!(s.calls.camera.as_deref(), Some("FaceTime HD Camera"));
    let s = parse_layers(&[default_layer(), user(r#"{ "calls": { "camera": null } }"#)]).unwrap();
    assert_eq!(s.calls.camera, None);
}

#[test]
fn ui_font_size_is_clamped_to_its_bounds() {
    for (given, want) in [(2.0, 10.0), (14.0, 14.0), (80.0, 24.0)] {
        let text = format!("{{\"ui_font_size\": {given}}}");
        let u = user(&text);
        let s = parse_layers(&[default_layer(), u]).unwrap();
        assert_eq!(s.ui_font_size, want);
    }
}

#[test]
fn schema_bounds_ui_font_size() {
    let schema = settings::settings_schema();
    let p = &schema["properties"]["ui_font_size"];
    assert_eq!(p["minimum"], 10.0);
    assert_eq!(p["maximum"], 24.0);
}

#[test]
fn log_level_defaults_to_info_and_reads_the_file() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert_eq!(s.log.level, LogLevel::Info);
    let user = Layer {
        path: std::path::Path::new("settings.json"),
        text: r#"{"log":{"level":"debug"}}"#,
    };
    assert_eq!(
        parse_layers(&[default_layer(), user]).unwrap().log.level,
        LogLevel::Debug
    );
}

#[test]
fn idle_lock_is_off_and_crash_reports_ask_by_default() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert_eq!(s.storage.lock_after_minutes, 0, "off by default");
    assert_eq!(s.crash_reports, CrashReports::Ask);
    let user = Layer {
        path: std::path::Path::new("settings.json"),
        text: r#"{"storage":{"lock_after_minutes":15},"crash_reports":"local"}"#,
    };
    let s = parse_layers(&[default_layer(), user]).unwrap();
    assert_eq!(s.storage.lock_after_minutes, 15);
    assert_eq!(s.crash_reports, CrashReports::Local);
    let off = Layer {
        path: std::path::Path::new("settings.json"),
        text: r#"{"crash_reports":"off"}"#,
    };
    assert_eq!(
        parse_layers(&[default_layer(), off]).unwrap().crash_reports,
        CrashReports::Off
    );
}

#[test]
fn sidebar_sections_parse_from_a_workspace_layer() {
    let base = [default_layer()];
    let ws = Layer {
        path: Path::new("workspaces/fake/w1.json"),
        text: r#"{ "sidebar": { "sections": [
            { "id": 2, "name": "Focus", "conversations": ["C1", "D1"] },
            { "id": 5, "name": "Clients" }
        ] } }"#,
    };
    let key = WorkspaceKey::new("fake", "w1");
    let s = effective_for(Some(&key), &base, Some(ws)).unwrap();
    assert_eq!(
        s.sidebar.sections,
        vec![
            CustomSection {
                id: 2,
                name: "Focus".into(),
                conversations: vec!["C1".into(), "D1".into()],
                remote: None,
                dirty: false,
                edit_gen: 0,
            },
            CustomSection {
                id: 5,
                name: "Clients".into(),
                conversations: vec![],
                remote: None,
                dirty: false,
                edit_gen: 0,
            },
        ]
    );
    // The user-level options stay as they were.
    assert!(s.sidebar.show_unreads_section);
    assert!(parse_layers(&base).unwrap().sidebar.sections.is_empty());
}

#[test]
fn layer_value_reads_one_file_only() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("w1.json");
    assert_eq!(layer_value(&f, &["sidebar", "sort"]), None);
    std::fs::write(&f, "{ // note\n \"sidebar\": { \"sort\": \"recent\", } }").unwrap();
    assert_eq!(
        layer_value(&f, &["sidebar", "sort"]),
        Some(serde_json::json!("recent"))
    );
    assert_eq!(layer_value(&f, &["sidebar", "sections"]), None);
    std::fs::write(&f, "not json").unwrap();
    assert_eq!(layer_value(&f, &["sidebar"]), None);
}

#[test]
fn ai_is_off_and_local_by_default() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert!(!s.ai.enabled);
    assert_eq!(s.ai.provider, AiProvider::Ollama);
    assert_eq!(s.ai.endpoint, "http://localhost:11434");
    assert_eq!(s.ai.model, None);
    assert_eq!(s.ai.embeddings_model, None);
}

#[test]
fn ai_providers_parse_and_have_local_default_endpoints() {
    for (text, provider, endpoint) in [
        ("ollama", AiProvider::Ollama, "http://localhost:11434"),
        ("lmstudio", AiProvider::LmStudio, "http://localhost:1234/v1"),
        (
            "openai_compatible",
            AiProvider::OpenAiCompatible,
            "http://localhost:8080/v1",
        ),
    ] {
        let u = user_owned(format!(r#"{{"ai":{{"provider":"{text}","model":"m"}}}}"#));
        let s = parse_layers(&[default_layer(), u.layer()]).unwrap();
        assert_eq!(s.ai.provider, provider);
        assert_eq!(s.ai.model.as_deref(), Some("m"));
        assert_eq!(provider.default_endpoint(), endpoint);
    }
    assert!(parse_layers(&[default_layer(), user(r#"{"ai":{"provider":"mistral"}}"#)]).is_err());
}

#[test]
fn anthropic_is_a_cloud_provider_at_its_official_host() {
    let u = user(r#"{"ai":{"provider":"anthropic","cloud_consent":["anthropic"]}}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.ai.provider, AiProvider::Anthropic);
    assert!(AiProvider::Anthropic.is_cloud());
    assert!(!AiProvider::Ollama.is_cloud());
    assert_eq!(
        AiProvider::Anthropic.default_endpoint(),
        "https://api.anthropic.com/v1"
    );
    assert!(s.ai.has_consent(AiProvider::Anthropic));
}

#[test]
fn openai_and_google_are_cloud_providers_at_their_official_hosts() {
    for (text, provider, endpoint) in [
        ("openai", AiProvider::OpenAi, "https://api.openai.com/v1"),
        (
            "google",
            AiProvider::Google,
            "https://generativelanguage.googleapis.com/v1beta",
        ),
    ] {
        let u = user_owned(format!(
            r#"{{"ai":{{"provider":"{text}","cloud_consent":["{text}"],"model":"m"}}}}"#
        ));
        let s = parse_layers(&[default_layer(), u.layer()]).unwrap();
        assert_eq!(s.ai.provider, provider);
        assert_eq!(provider.id(), text);
        assert!(provider.is_cloud());
        assert_eq!(provider.default_endpoint(), endpoint);
        assert_eq!(s.ai.model.as_deref(), Some("m"));
        // Consent for another provider is not consent for this one.
        let u = user_owned(format!(
            r#"{{"ai":{{"provider":"{text}","cloud_consent":["anthropic"],"model":"m"}}}}"#
        ));
        let s = parse_layers(&[default_layer(), u.layer()]).unwrap();
        assert_eq!(s.ai.provider, AiProvider::Ollama);
        assert_eq!(s.ai.model, None);
    }
}

#[test]
fn a_cloud_provider_without_consent_reads_as_ollama() {
    // A file that names a cloud provider the user never agreed to (hand
    // edited, or the consent withdrawn) sends nothing there: the provider,
    // its endpoint and its model fall back to Ollama's defaults.
    let u = user(
        r#"{"ai":{"enabled":true,"provider":"anthropic","model":"claude-haiku-4-5",
            "endpoint":"https://api.anthropic.com/v1","embeddings_model":"e"}}"#,
    );
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert!(s.ai.enabled, "the switch stays as written");
    assert_eq!(s.ai.provider, AiProvider::Ollama);
    assert_eq!(s.ai.endpoint, "http://localhost:11434");
    assert_eq!(s.ai.model, None);
    assert_eq!(s.ai.embeddings_model, None);
    // With its consent it stays.
    let u = user(
        r#"{"ai":{"provider":"anthropic","cloud_consent":["anthropic"],"model":"claude-haiku-4-5"}}"#,
    );
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.ai.provider, AiProvider::Anthropic);
    assert_eq!(s.ai.model.as_deref(), Some("claude-haiku-4-5"));
}

#[test]
fn cloud_consent_is_empty_by_default_and_local_providers_need_none() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert!(s.ai.cloud_consent.is_empty());
    assert!(!s.ai.has_consent(AiProvider::Anthropic));
    assert!(s.ai.has_consent(AiProvider::Ollama));
    // A consent for a provider this version does not know is kept, not an error.
    let u = user(r#"{"ai":{"cloud_consent":["someday"]}}"#);
    let s = parse_layers(&[default_layer(), u]).unwrap();
    assert_eq!(s.ai.cloud_consent, ["someday"]);
    assert!(!s.ai.has_consent(AiProvider::Anthropic));
}

#[test]
fn an_ai_key_in_the_file_is_not_a_setting() {
    // The OpenAI-compatible key lives in the secret store; a hand-written
    // `api_key` is flagged and never read.
    let text = r#"{"ai":{"api_key":"sk-123"}}"#;
    parse_layers(&[default_layer(), user(text)]).unwrap();
    assert_eq!(unknown_keys(text), vec!["/ai/api_key"]);
}

struct Owned(String);

impl Owned {
    fn layer(&self) -> Layer<'_> {
        user(&self.0)
    }
}

fn user_owned(text: String) -> Owned {
    Owned(text)
}

#[test]
fn update_channel_parses_lowercase_and_round_trips() {
    let s = parse_layers(&[default_layer(), user(r#"{"updates":{"channel":"beta"}}"#)]).unwrap();
    assert_eq!(s.updates.channel, UpdateChannel::Beta);
    let text = serde_json::to_string(&s).unwrap();
    assert!(text.contains(r#""channel":"beta""#), "{text}");
    assert!(
        parse_layers(&[
            default_layer(),
            user(r#"{"updates":{"channel":"nightly"}}"#)
        ])
        .is_err()
    );
}

#[test]
fn a_section_link_round_trips_and_old_files_load_without_it() {
    let old: CustomSection =
        serde_json::from_str(r#"{ "id": 1, "name": "Focus", "conversations": ["C1"] }"#).unwrap();
    assert_eq!(old.remote, None);
    // Unlinked: the key is not written.
    assert!(!serde_json::to_string(&old).unwrap().contains("remote"));
    let linked = CustomSection {
        remote: Some("Ls1".into()),
        dirty: false,
        edit_gen: 0,
        ..old
    };
    let json = serde_json::to_string(&linked).unwrap();
    assert!(json.contains(r#""remote":"Ls1""#), "{json}");
    assert_eq!(
        serde_json::from_str::<CustomSection>(&json).unwrap(),
        linked
    );
}

#[test]
fn dirty_sections_and_deleted_ids_round_trip_and_are_not_written_when_empty() {
    let clean: CustomSection = serde_json::from_str(r#"{ "id": 1, "name": "Focus" }"#).unwrap();
    assert!(!clean.dirty);
    assert!(!serde_json::to_string(&clean).unwrap().contains("dirty"));
    let dirty = CustomSection {
        dirty: true,
        edit_gen: 0,
        ..clean
    };
    let json = serde_json::to_string(&dirty).unwrap();
    assert!(json.contains(r#""dirty":true"#), "{json}");
    assert_eq!(serde_json::from_str::<CustomSection>(&json).unwrap(), dirty);
    let s: settings::SidebarSettings =
        serde_json::from_str(r#"{ "deleted_sections": ["R2"] }"#).unwrap();
    assert_eq!(s.deleted_sections, ["R2"]);
    let none = settings::SidebarSettings::default();
    assert!(
        !serde_json::to_string(&none)
            .unwrap()
            .contains("deleted_sections")
    );
}

#[test]
fn the_section_id_high_water_mark_round_trips_and_is_not_written_when_unset() {
    let s: settings::SidebarSettings = serde_json::from_str(r#"{ "next_section_id": 7 }"#).unwrap();
    assert_eq!(s.next_section_id, 7);
    assert!(
        serde_json::to_string(&s)
            .unwrap()
            .contains(r#""next_section_id":7"#)
    );
    assert!(
        !serde_json::to_string(&settings::SidebarSettings::default())
            .unwrap()
            .contains("next_section_id")
    );
}

#[test]
fn app_icon_defaults_to_auto_and_reads_lowercase_names() {
    let s = parse_layers(&[default_layer()]).unwrap();
    assert_eq!(s.app_icon, AppIconStyle::Auto);
    for (name, want) in [
        ("auto", AppIconStyle::Auto),
        ("light", AppIconStyle::Light),
        ("dark", AppIconStyle::Dark),
        ("themed", AppIconStyle::Themed),
    ] {
        let text = format!(r#"{{"app_icon":"{name}"}}"#);
        let s = parse_layers(&[default_layer(), user(&text)]).unwrap();
        assert_eq!(s.app_icon, want);
        assert_eq!(want.as_str(), name);
        assert_eq!(serde_json::to_string(&want).unwrap(), format!("\"{name}\""));
    }
    assert_eq!(AppIconStyle::ALL.len(), 4);
}

#[test]
fn reduce_motion_parses_and_resolves() {
    let on = parse_layers(&[default_layer(), user(r#"{"reduce_motion": "on"}"#)]).unwrap();
    assert_eq!(on.reduce_motion, ReduceMotion::On);
    let off = parse_layers(&[default_layer(), user(r#"{"reduce_motion": "off"}"#)]).unwrap();
    assert_eq!(off.reduce_motion, ReduceMotion::Off);
    for os in [false, true] {
        assert_eq!(ReduceMotion::System.resolve(os), os);
        assert!(ReduceMotion::On.resolve(os));
        assert!(!ReduceMotion::Off.resolve(os));
    }
}
#[test]
fn mention_sound_defaults_for_old_files_and_loads_when_set() {
    let old = parse_layers(&[
        default_layer(),
        user(r#"{"notifications": {"sound": "pop"}}"#),
    ])
    .unwrap();
    assert_eq!(old.notifications.sound, "pop");
    assert_eq!(old.notifications.mention_sound, "subtle");
    let set = parse_layers(&[
        default_layer(),
        user(r#"{"notifications": {"mention_sound": "none"}}"#),
    ])
    .unwrap();
    assert_eq!(set.notifications.mention_sound, "none");
    assert_eq!(set.notifications.sound, "subtle");
}

#[test]
fn an_old_file_with_sound_off_keeps_every_sound_off() {
    // Before per-event sounds, `sound: "none"` silenced messages, mentions and
    // the ring. A file from then keeps all three silent.
    let old = parse_layers(&[
        default_layer(),
        user(r#"{"notifications": {"sound": "none"}}"#),
    ])
    .unwrap();
    assert_eq!(old.notifications.sound, "none");
    assert_eq!(old.notifications.mention_sound, "none");
    assert_eq!(old.calls.ringtone, "none");
    // A choice made in the new pickers wins.
    let chosen = parse_layers(&[
        default_layer(),
        user(
            r#"{"notifications": {"sound": "none", "mention_sound": "pop"},
                "calls": {"ringtone": "marimba"}}"#,
        ),
    ])
    .unwrap();
    assert_eq!(chosen.notifications.mention_sound, "pop");
    assert_eq!(chosen.calls.ringtone, "marimba");
}

/// PAR-262 migration: the global `ai.enabled` stays the master switch, but no
/// workspace is opted in for the user, and DMs are withheld from remote
/// providers.
#[test]
fn a_global_ai_setting_from_before_opt_in_turns_no_workspace_on() {
    let s = parse_layers(&[
        default_layer(),
        user(r#"{ "ai": { "enabled": true, "model": "llama3.1" } }"#),
    ])
    .unwrap();
    assert!(s.ai.enabled);
    assert!(s.ai.never_send_dms);
    assert!(s.ai.opted_in.is_empty());
    assert!(!s.ai.is_opted_in(&WorkspaceKey::new("fake", "W1")));
}

#[test]
fn a_workspace_is_on_only_once_listed() {
    let s = parse_layers(&[
        default_layer(),
        user(r#"{ "ai": { "opted_in": ["fake/W1"] } }"#),
    ])
    .unwrap();
    assert!(s.ai.is_opted_in(&WorkspaceKey::new("fake", "W1")));
    assert!(!s.ai.is_opted_in(&WorkspaceKey::new("fake", "W2")));
}
