use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use parla_ffi::{ParlaCore, ThemeChoice, ThemeImport};
use serde_json::{Value, json};

const TOKENS: &str = include_str!("../../../../docs/design/parla.tokens.json");

fn core() -> (tempfile::TempDir, Arc<ParlaCore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let core = open(&dir);
    (dir, core)
}

fn open(dir: &tempfile::TempDir) -> Arc<ParlaCore> {
    ParlaCore::new(dir.path().display().to_string()).expect("open core")
}

fn family(themes: &[(&str, &str, Value)]) -> Vec<u8> {
    let themes: Vec<Value> = themes
        .iter()
        .map(|(name, appearance, style)| {
            json!({ "name": name, "appearance": appearance, "style": style })
        })
        .collect();
    serde_json::to_vec(&json!({ "name": "F", "themes": themes })).unwrap()
}

fn import(core: &ParlaCore, bytes: Vec<u8>) -> Vec<String> {
    match core.import_theme(bytes) {
        ThemeImport::Imported { names } => names,
        ThemeImport::Rejected { message } => panic!("rejected: {message}"),
    }
}

fn rejected(core: &ParlaCore, bytes: Vec<u8>) -> String {
    match core.import_theme(bytes) {
        ThemeImport::Rejected { message } => message,
        ThemeImport::Imported { names } => panic!("imported {names:?}"),
    }
}

fn names(choices: &[ThemeChoice]) -> Vec<&str> {
    choices.iter().map(|c| c.name.as_str()).collect()
}

fn selected(choices: &[ThemeChoice]) -> &str {
    let mut marked = choices.iter().filter(|c| c.selected);
    let name = &marked.next().expect("one choice is selected").name;
    assert!(marked.next().is_none(), "only one choice is selected");
    name
}

#[test]
fn a_new_install_offers_only_parla_and_overrides_no_colour() {
    let (_dir, core) = core();
    let choices = core.theme_choices();
    assert_eq!(names(&choices.light), ["Parla Light"]);
    assert_eq!(names(&choices.dark), ["Parla Dark"]);
    assert_eq!(selected(&choices.light), "Parla Light");
    assert_eq!(choices.light[0].label, "Parla (default)");
    assert!(!choices.light[0].removable);
    assert!(core.theme_colors(false).is_empty());
    assert!(core.theme_colors(true).is_empty());
}

#[test]
fn an_imported_theme_is_offered_for_its_appearance_and_draws_once_picked() {
    let (_dir, core) = core();
    let file = family(&[
        (
            "Sea",
            "light",
            json!({ "background": "#102030", "text": "#abc8" }),
        ),
        ("Deep", "dark", json!({ "background": "#010203" })),
    ]);
    assert_eq!(import(&core, file), ["Sea", "Deep"]);
    let choices = core.theme_choices();
    assert_eq!(names(&choices.light), ["Parla Light", "Sea"]);
    assert_eq!(names(&choices.dark), ["Parla Dark", "Deep"]);
    assert!(choices.light[1].removable);
    // Importing picks nothing.
    assert_eq!(selected(&choices.light), "Parla Light");
    assert!(core.theme_colors(false).is_empty());

    core.select_theme(false, "Sea".into()).unwrap();
    assert_eq!(selected(&core.theme_choices().light), "Sea");
    let colors = core.theme_colors(false);
    // Values are 0xAARRGGBB.
    assert_eq!(colors["bgApp"], 0xff102030);
    assert_eq!(colors["textDefault"], 0x88aabbcc);
    // Keys the file does not set stay the generated ones.
    assert!(!colors.contains_key("bgSurface"));
    // The dark slot is its own.
    assert!(core.theme_colors(true).is_empty());
}

#[test]
fn a_missing_key_falls_back_as_on_the_desktop() {
    let (_dir, core) = core();
    import(
        &core,
        family(&[(
            "T",
            "dark",
            json!({
                "panel.background": "#111111",
                "text": "#ffffff",
                "text.accent": "#ff0000",
                "parla": { "signal": "#00ff00" },
                "syntax": { "keyword": { "color": "#0000ff" } },
            }),
        )]),
    );
    core.select_theme(true, "T".into()).unwrap();
    let colors = core.theme_colors(true);
    assert_eq!(colors["sidebarBg"], 0xff111111);
    assert_eq!(colors["sidebarRail"], 0xff111111);
    assert_eq!(colors["sidebarText"], 0xffffffff);
    // Sidebar hover is the sidebar text at 7%.
    assert_eq!(colors["sidebarHover"], 0x12ffffff);
    assert_eq!(colors["textLink"], 0xffff0000);
    assert_eq!(colors["signalDefault"], 0xff00ff00);
    assert_eq!(colors["signalText"], 0xffff0000);
    assert_eq!(colors["codeKeyword"], 0xff0000ff);
}

#[test]
fn keys_of_other_kinds_and_bad_colours_are_ignored() {
    let (_dir, core) = core();
    import(
        &core,
        family(&[(
            "T",
            "light",
            json!({
                "background": "#000000",
                "text": "red",
                "players": [1],
                "accents.wash": 0.2,
                "parla": { "avatar_lightness": 0.4, "radius.md": 9 },
                "font": { "ui": "Comic" },
            }),
        )]),
    );
    core.select_theme(false, "T".into()).unwrap();
    let colors = core.theme_colors(false);
    assert_eq!(colors["bgApp"], 0xff000000);
    assert!(!colors.contains_key("textDefault"));
}

/// Every colour key the desktop reads reaches every colour token of the apps.
#[test]
fn a_full_theme_overrides_every_mobile_colour_token() {
    let interface = [
        "background",
        "surface.background",
        "elevated_surface.background",
        "editor.background",
        "border",
        "border.focused",
        "border.strong",
        "text.on_accent",
        "accent.soft",
        "element.hover",
        "element.background",
        "element.selected",
        "element.active",
        "text",
        "text.muted",
        "text.accent",
        "scrollbar.thumb.background",
        "scrollbar.thumb.hover_background",
        "success",
        "warning",
        "error",
        "info",
        "info.background",
        "panel.background",
        "editor.document_highlight.read_background",
    ];
    let mut style: serde_json::Map<String, Value> = interface
        .iter()
        .map(|k| ((*k).to_string(), json!("#123456")))
        .collect();
    style.insert("parla".into(), json!({ "bg_overlay": "#123456", "danger_text": "#123456", "warning_text": "#123456", "avatar_text": "#123456", "switch_thumb": "#123456", "viewer_paper": "#123456" }));
    for i in 1..=8 {
        style["parla"][format!("chart_{i}")] = json!("#123456");
    }
    let (_dir, core) = core();
    import(&core, family(&[("Full", "light", Value::Object(style))]));
    core.select_theme(false, "Full".into()).unwrap();

    fn leaves(tree: &Value, prefix: &str, out: &mut BTreeSet<String>) {
        for (key, value) in tree.as_object().into_iter().flatten() {
            if key.starts_with('$') || value["$type"] == "shadow" {
                continue;
            }
            let path = format!("{prefix}{key}");
            if value.get("$value").is_some() {
                out.insert(camel(&path));
            } else {
                leaves(value, &format!("{path}."), out);
            }
        }
    }
    fn camel(path: &str) -> String {
        let mut out = String::new();
        let mut upper = false;
        for c in path.chars() {
            if c == '.' || c == '-' {
                upper = true;
            } else if upper {
                out.extend(c.to_uppercase());
                upper = false;
            } else {
                out.push(c);
            }
        }
        out
    }
    let tokens: Value = serde_json::from_str(TOKENS).unwrap();
    let mut want = BTreeSet::new();
    leaves(&tokens["theme"]["light"], "", &mut want);
    let got: BTreeSet<String> = core.theme_colors(false).keys().cloned().collect();
    assert_eq!(got, want);
}

#[test]
fn a_bad_file_is_refused_with_a_message_and_changes_nothing() {
    let (_dir, core) = core();
    import(
        &core,
        family(&[("Kept", "light", json!({ "background": "#000000" }))]),
    );
    core.select_theme(false, "Kept".into()).unwrap();
    let before = (core.theme_choices(), core.theme_colors(false));

    let mut big = family(&[("Big", "light", json!({}))]);
    big.resize(256 * 1024 + 1, b' ');
    assert_eq!(
        rejected(&core, big),
        "The theme file is larger than 256 KB."
    );
    for bytes in [
        b"not json".to_vec(),
        br#"{ "themes": [ { "name": "x" } ] }"#.to_vec(),
    ] {
        assert_eq!(rejected(&core, bytes), "This is not a Parla theme file.");
    }
    assert_eq!(rejected(&core, family(&[])), "The file holds no theme.");
    let many: Vec<(&str, &str, Value)> = (0..33).map(|_| ("x", "light", json!({}))).collect();
    assert_eq!(
        rejected(&core, family(&many)),
        "This is not a Parla theme file."
    );
    for name in ["", "  ", &"x".repeat(101)] {
        assert_eq!(
            rejected(&core, family(&[(name, "light", json!({}))])),
            "A theme in the file has no name, one that is too long, or one with control characters."
        );
    }
    for name in ["Parla Light", "Parla High Contrast Dark"] {
        assert_eq!(
            rejected(
                &core,
                family(&[("Ok", "light", json!({})), (name, "light", json!({}))])
            ),
            "A theme in the file has the name of a Parla theme."
        );
    }
    assert_eq!((core.theme_choices(), core.theme_colors(false)), before);
}

#[test]
fn the_refusal_is_in_the_app_language() {
    let (_dir, core) = core();
    core.set_locale("es".into());
    assert_eq!(
        rejected(&core, b"nope".to_vec()),
        "Este archivo no es un tema de Parla."
    );
}

#[test]
fn a_theme_and_its_choice_survive_a_restart() {
    let (dir, core) = core();
    import(
        &core,
        family(&[("T", "dark", json!({ "background": "#000000" }))]),
    );
    core.select_theme(true, "T".into()).unwrap();
    drop(core);
    let core = open(&dir);
    assert_eq!(selected(&core.theme_choices().dark), "T");
    assert_eq!(core.theme_colors(true)["bgApp"], 0xff000000);
}

#[test]
fn a_reimport_replaces_the_theme_of_the_same_name() {
    let (_dir, core) = core();
    import(
        &core,
        family(&[("T", "light", json!({ "background": "#000000" }))]),
    );
    core.select_theme(false, "T".into()).unwrap();
    import(
        &core,
        family(&[("T", "light", json!({ "background": "#ffffff" }))]),
    );
    assert_eq!(names(&core.theme_choices().light), ["Parla Light", "T"]);
    assert_eq!(core.theme_colors(false)["bgApp"], 0xffffffff);
}

#[test]
fn removing_the_picked_theme_goes_back_to_parla() {
    let (dir, core) = core();
    import(
        &core,
        family(&[("T", "light", json!({ "background": "#000000" }))]),
    );
    core.select_theme(false, "T".into()).unwrap();
    core.remove_theme(false, "T".into()).unwrap();
    let choices = core.theme_choices();
    assert_eq!(names(&choices.light), ["Parla Light"]);
    assert_eq!(selected(&choices.light), "Parla Light");
    assert!(core.theme_colors(false).is_empty());
    assert_eq!(
        std::fs::read_dir(dir.path().join("themes"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn only_a_theme_on_offer_can_be_picked() {
    let (_dir, core) = core();
    import(&core, family(&[("Night", "dark", json!({}))]));
    assert!(core.select_theme(false, "Night".into()).is_err());
    assert!(core.select_theme(false, "Missing".into()).is_err());
    assert!(core.remove_theme(false, "Parla Light".into()).is_err());
    let colors: HashMap<String, u32> = core.theme_colors(false);
    assert!(colors.is_empty());
}

/// How many files the theme store holds.
fn files(dir: &tempfile::TempDir) -> usize {
    std::fs::read_dir(dir.path().join("themes"))
        .unwrap()
        .count()
}

#[test]
fn removing_a_theme_keeps_the_others_of_its_file() {
    let (dir, core) = core();
    import(
        &core,
        family(&[
            ("Sea", "light", json!({ "background": "#102030" })),
            ("Deep", "dark", json!({ "background": "#010203" })),
        ]),
    );
    core.select_theme(false, "Sea".into()).unwrap();
    core.select_theme(true, "Deep".into()).unwrap();

    core.remove_theme(false, "Sea".into()).unwrap();
    drop(core);
    let core = open(&dir);
    let choices = core.theme_choices();
    assert_eq!(names(&choices.light), ["Parla Light"]);
    assert_eq!(selected(&choices.light), "Parla Light");
    assert_eq!(names(&choices.dark), ["Parla Dark", "Deep"]);
    assert_eq!(selected(&choices.dark), "Deep");
    assert_eq!(core.theme_colors(true)["bgApp"], 0xff010203);
    assert_eq!(files(&dir), 1);

    core.remove_theme(true, "Deep".into()).unwrap();
    assert_eq!(names(&core.theme_choices().dark), ["Parla Dark"]);
    assert_eq!(files(&dir), 0);
}

#[test]
fn a_light_and_a_dark_theme_of_one_name_are_removed_apart() {
    let (_dir, core) = core();
    import(
        &core,
        family(&[("Two", "light", json!({})), ("Two", "dark", json!({}))]),
    );
    core.select_theme(true, "Two".into()).unwrap();
    core.remove_theme(false, "Two".into()).unwrap();
    let choices = core.theme_choices();
    assert_eq!(names(&choices.light), ["Parla Light"]);
    assert_eq!(selected(&choices.dark), "Two");
    assert!(core.remove_theme(false, "Two".into()).is_err());
}

#[test]
fn a_removal_that_cannot_be_written_changes_nothing() {
    let (dir, core) = core();
    import(
        &core,
        family(&[
            ("Sea", "light", json!({ "background": "#102030" })),
            ("Deep", "dark", json!({})),
        ]),
    );
    core.select_theme(false, "Sea".into()).unwrap();
    let before = (core.theme_choices(), core.theme_colors(false));
    // A directory where the rewrite puts its temporary file.
    for entry in std::fs::read_dir(dir.path().join("themes")).unwrap() {
        std::fs::create_dir(entry.unwrap().path().with_extension("part")).unwrap();
    }
    assert!(core.remove_theme(false, "Sea".into()).is_err());
    assert_eq!((core.theme_choices(), core.theme_colors(false)), before);
}

#[test]
fn a_corrupt_stored_file_gives_the_default_theme() {
    let (dir, core) = core();
    import(
        &core,
        family(&[("T", "light", json!({ "background": "#000000" }))]),
    );
    core.select_theme(false, "T".into()).unwrap();
    drop(core);
    for entry in std::fs::read_dir(dir.path().join("themes")).unwrap() {
        std::fs::write(entry.unwrap().path(), b"{ \"themes\": [ \0\xff").unwrap();
    }
    let core = open(&dir);
    let choices = core.theme_choices();
    assert_eq!(names(&choices.light), ["Parla Light"]);
    assert_eq!(selected(&choices.light), "Parla Light");
    assert!(core.theme_colors(false).is_empty());
}

#[test]
fn names_are_trimmed_and_hold_no_control_or_bidi_characters() {
    let (_dir, core) = core();
    for name in [
        "a\nb",
        "a\u{0}b",
        "a\u{202e}b",
        "a\u{2066}b",
        "a\u{200f}b",
        "a\u{2028}b",
    ] {
        assert_eq!(
            rejected(&core, family(&[(name, "light", json!({}))])),
            "A theme in the file has no name, one that is too long, or one with control characters."
        );
    }
    assert_eq!(
        rejected(&core, family(&[(" Parla Light ", "light", json!({}))])),
        "A theme in the file has the name of a Parla theme."
    );
    assert_eq!(
        import(&core, family(&[("  Sea ", "light", json!({}))])),
        ["Sea"]
    );
    assert_eq!(names(&core.theme_choices().light), ["Parla Light", "Sea"]);
}
