use std::cell::RefCell;
use std::rc::Rc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{Method, Request, Response};
use parla_client_plugin_sdk::host::ui::ImageFormat;
use parla_client_plugin_sdk::testing::{FakeHost, UiCall};
use parla_client_plugin_sdk::types::Context;
use parla_client_plugin_sdk::view::{Event, NodeKind, ViewTree};

use super::*;

const MANIFEST: &str = include_str!("../plugin.toml");
const VECTORS: &str = include_str!("../tests/fixtures/share-vectors.json");
const VIEW: &str = "link-1";

fn vectors() -> (String, Vec<u8>) {
    let v: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    let key = v["key"].as_str().unwrap().to_owned();
    let blob = STANDARD.decode(v["v2"].as_str().unwrap()).unwrap();
    (key, blob)
}

fn snapshot_url() -> String {
    format!("https://excalidraw.com/#json=abc123,{}", vectors().0)
}

const ROOM_URL: &str = "https://excalidraw.com/#room=00112233445566778899,AAECAwQFBgcICQoLDA0ODw";

fn load_catalog(fake: &FakeHost) {
    for line in include_str!("../i18n/en.ftl").lines() {
        if line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once(" = ") {
            fake.set_string(key, value);
        }
    }
}

fn host() -> FakeHost {
    let fake = FakeHost::from_manifest(MANIFEST);
    fake.add_view(VIEW);
    load_catalog(&fake);
    fake
}

fn ctx() -> Context {
    Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    }
}

type Seen = Rc<RefCell<Vec<Request>>>;

/// The JSON store answers the fixture blob for `abc123`.
fn serve_store(fake: &FakeHost) -> Seen {
    let seen: Seen = Rc::default();
    let log = seen.clone();
    let blob = vectors().1;
    fake.on_http(move |request| {
        log.borrow_mut().push(request.clone());
        Ok(Response {
            status: 200,
            headers: Vec::new(),
            body: blob.clone(),
        })
    });
    seen
}

fn render(url: &str) -> Result<Rendered, Error> {
    Excalidraw::render(VIEW.into(), "excalidraw".into(), url.into(), ctx())
}

fn nodes(tree: &ViewTree) -> Vec<&NodeKind> {
    tree.nodes.iter().map(|n| &n.kind).collect()
}

fn button_ids(tree: &ViewTree) -> Vec<String> {
    tree.nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Button(_)))
        .filter_map(|n| n.id.clone())
        .collect()
}

fn button_verbs(tree: &ViewTree) -> Vec<String> {
    button_ids(tree)
        .iter()
        .map(|id| id.split('|').next().unwrap().to_owned())
        .collect()
}

fn image_src(tree: &ViewTree) -> Option<String> {
    tree.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Image(i) => Some(i.src.clone()),
        _ => None,
    })
}

fn all_text(tree: &ViewTree) -> String {
    let mut out = String::new();
    for kind in nodes(tree) {
        match kind {
            NodeKind::Heading(s) | NodeKind::Label(s) | NodeKind::Caption(s) => {
                out.push_str(s);
                out.push('\n');
            }
            NodeKind::Text(spans) => {
                for s in spans {
                    out.push_str(&s.text);
                }
                out.push('\n');
            }
            NodeKind::Button(b) => {
                out.push_str(&b.label);
                out.push('\n');
            }
            _ => {}
        }
    }
    out
}

fn click(tree: &ViewTree, verb: &str) -> Result<(), Error> {
    let id = button_ids(tree)
        .into_iter()
        .find(|id| id.starts_with(&format!("{verb}|")))
        .unwrap_or_else(|| panic!("no {verb} button"));
    Excalidraw::view_event(VIEW.into(), Event::Click(id))
}

#[test]
fn a_shared_scene_card_has_a_thumbnail_and_every_action() {
    let fake = host();
    let seen = serve_store(&fake);
    let rendered = render(&snapshot_url()).unwrap();
    let tree = rendered.tree;
    assert_eq!(image_src(&tree).as_deref(), Some("view:thumb"));
    assert_eq!(
        button_verbs(&tree),
        ["open-panel", "open-window", "open-browser"]
    );
    let text = all_text(&tree);
    assert!(text.contains("Shared whiteboard"), "{text}");
    assert!(text.contains("Open in panel") && text.contains("Open in browser"));
    assert!(matches!(
        fake.ui_calls().as_slice(),
        [UiCall::SetImage { key, format: ImageFormat::Svg, bytes, .. }]
            if key == "thumb" && bytes.starts_with(b"<svg")
    ));
    assert!(rendered.cache_seconds >= 30);
    assert!(parla_client_plugin_sdk::view::validate(&tree).is_ok());
    // One request, to the store, with the id only.
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, Method::Get);
    assert_eq!(seen[0].url, "https://json.excalidraw.com/api/v2/abc123");
}

#[test]
fn the_key_never_leaves_the_plugin() {
    let fake = host();
    let seen = serve_store(&fake);
    let key = vectors().0;
    let _ = render(&snapshot_url()).unwrap();
    for request in seen.borrow().iter() {
        assert!(!request.url.contains(&key));
        assert!(
            request
                .headers
                .iter()
                .all(|(n, v)| !n.contains(&key) && !v.contains(&key))
        );
        assert!(request.body.is_none());
    }
    for (_, line) in fake.logs() {
        assert!(!line.contains(&key), "{line}");
    }
}

#[test]
fn without_web_the_panel_and_window_actions_are_hidden() {
    let fake = host();
    fake.set_web_available(false);
    serve_store(&fake);
    let tree = render(&snapshot_url()).unwrap().tree;
    assert_eq!(button_verbs(&tree), ["open-browser"]);
    let tree = render(ROOM_URL).unwrap().tree;
    assert_eq!(button_verbs(&tree), ["open-browser"]);
}

#[test]
fn a_failed_fetch_gives_the_card_without_a_thumbnail() {
    for failure in [
        Err(Error::Offline),
        Ok(Response {
            status: 404,
            headers: Vec::new(),
            body: b"{}".to_vec(),
        }),
        Ok(Response {
            status: 200,
            headers: Vec::new(),
            body: b"not a scene".to_vec(),
        }),
    ] {
        let fake = host();
        let failure = RefCell::new(Some(failure));
        fake.on_http(move |_| failure.borrow_mut().take().unwrap());
        let rendered = render(&snapshot_url()).unwrap();
        assert_eq!(image_src(&rendered.tree), None);
        assert_eq!(
            button_verbs(&rendered.tree),
            ["open-panel", "open-window", "open-browser"]
        );
        assert!(all_text(&rendered.tree).contains("Shared whiteboard"));
        assert!(
            fake.ui_calls()
                .iter()
                .all(|c| !matches!(c, UiCall::SetImage { .. }))
        );
        assert!(rendered.cache_seconds >= 30);
    }
}

#[test]
fn a_room_card_says_live_and_makes_no_request() {
    let fake = host();
    let seen = serve_store(&fake);
    let tree = render(ROOM_URL).unwrap().tree;
    assert!(seen.borrow().is_empty());
    assert_eq!(image_src(&tree), None);
    assert!(all_text(&tree).contains("Live whiteboard"));
    assert_eq!(
        button_verbs(&tree),
        ["open-panel", "open-window", "open-browser"]
    );
}

#[test]
fn other_links_and_renderer_ids_are_not_ours() {
    let _fake = host();
    assert!(matches!(
        render("https://excalidraw.com/"),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        render("https://excalidraw.com/#room=zz,bad"),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        Excalidraw::render(VIEW.into(), "other".into(), ROOM_URL.into(), ctx()),
        Err(Error::NotFound)
    ));
}

#[test]
fn the_buttons_open_the_page_in_a_panel_a_window_and_the_browser() {
    let fake = host();
    let tree = render(ROOM_URL).unwrap().tree;
    click(&tree, "open-panel").unwrap();
    click(&tree, "open-window").unwrap();
    click(&tree, "open-browser").unwrap();
    let calls = fake.ui_calls();
    assert!(matches!(
        &calls[0],
        UiCall::OpenWebPanel { panel, page, .. }
            if panel == "board" && page.url == ROOM_URL && page.title == "Whiteboard"
    ));
    assert!(matches!(
        &calls[1],
        UiCall::OpenWebWindow { page, .. } if page.url == ROOM_URL
    ));
    assert!(matches!(&calls[2], UiCall::OpenUrl { url } if url == ROOM_URL));
}

#[test]
fn a_www_link_opens_on_the_granted_host() {
    let fake = host();
    let url = ROOM_URL.replace("https://excalidraw.com", "https://www.excalidraw.com");
    let tree = render(&url).unwrap().tree;
    click(&tree, "open-panel").unwrap();
    assert!(matches!(
        &fake.ui_calls()[0],
        UiCall::OpenWebPanel { page, .. } if page.url == ROOM_URL
    ));
}

#[test]
fn a_click_id_that_is_not_a_whiteboard_link_does_nothing() {
    let fake = host();
    for id in [
        "open-panel|https://evil.example/#room=00112233445566778899,AAECAwQFBgcICQoLDA0ODw",
        "open-panel|",
        "open-panel",
        "mystery|x",
    ] {
        Excalidraw::view_event(VIEW.into(), Event::Click(id.into())).unwrap();
    }
    assert!(fake.ui_calls().is_empty());
}

#[test]
fn slash_puts_a_new_live_room_link_in_the_draft_and_opens_the_panel() {
    let fake = host();
    let result =
        Excalidraw::run_slash(VIEW.into(), "/excalidraw".into(), String::new(), ctx()).unwrap();
    let slash::SlashResult::ReplaceDraft(draft) = result else {
        panic!("expected the draft to be replaced");
    };
    let Some(link::Link::Room { .. }) = link::parse(&draft, None) else {
        panic!("not a room link: {draft}");
    };
    assert!(draft.starts_with("https://excalidraw.com/#room="));
    assert!(matches!(
        fake.ui_calls().as_slice(),
        [UiCall::OpenWebPanel { page, .. }] if page.url == draft
    ));
    // A second call makes a different room.
    let again =
        Excalidraw::run_slash(VIEW.into(), "/excalidraw".into(), String::new(), ctx()).unwrap();
    assert_ne!(again, slash::SlashResult::ReplaceDraft(draft));
}

#[test]
fn slash_without_web_only_fills_the_draft() {
    let fake = host();
    fake.set_web_available(false);
    let result =
        Excalidraw::run_slash(VIEW.into(), "excalidraw".into(), String::new(), ctx()).unwrap();
    assert!(matches!(result, slash::SlashResult::ReplaceDraft(_)));
    assert!(fake.ui_calls().is_empty());
}

#[test]
fn slash_ignores_other_names() {
    let _fake = host();
    assert!(matches!(
        Excalidraw::run_slash(VIEW.into(), "/other".into(), String::new(), ctx()),
        Err(Error::NotFound)
    ));
}

fn keys_of(ftl: &str) -> Vec<String> {
    let mut keys: Vec<String> = ftl
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once(" = "))
        .map(|(key, _)| key.to_owned())
        .collect();
    keys.sort();
    keys
}

#[test]
fn every_locale_has_the_same_keys_and_real_translations() {
    let en = include_str!("../i18n/en.ftl");
    let es = include_str!("../i18n/es.ftl");
    let ca = include_str!("../i18n/ca.ftl");
    assert_eq!(keys_of(en), keys_of(es));
    assert_eq!(keys_of(en), keys_of(ca));
    for (name, text) in [("es", es), ("ca", ca)] {
        let same = en
            .lines()
            .filter(|l| !l.starts_with('#') && l.contains(" = "))
            .filter(|l| text.lines().any(|o| o == *l))
            .count();
        assert!(same <= 1, "{name} repeats {same} English lines");
    }
}

#[test]
fn every_key_the_code_asks_for_is_in_the_catalog() {
    let known = keys_of(include_str!("../i18n/en.ftl"));
    for file in [include_str!("cards.rs"), include_str!("lib.rs")] {
        for call in ["strings::t(\"", "strings::ta(\""] {
            for piece in file.split(call).skip(1) {
                let key = piece.split('"').next().unwrap();
                assert!(known.iter().any(|k| k == key), "missing key `{key}`");
            }
        }
    }
}

#[test]
fn the_manifest_grants_only_what_the_plugin_uses() {
    let manifest: toml::Value = toml::from_str(MANIFEST).unwrap();
    let caps = &manifest["capabilities"];
    let hosts = |key: &str| -> Vec<String> {
        caps[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h.as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(hosts("network"), ["json.excalidraw.com"]);
    assert_eq!(hosts("web"), ["excalidraw.com"]);
    assert_eq!(caps["panel"].as_bool(), Some(true));
    assert_eq!(caps["windows"].as_bool(), Some(true));
    assert_eq!(manifest["id"].as_str(), Some("excalidraw"));
    assert_eq!(manifest["api"].as_str(), Some("0.2"));
    let panels = manifest["panels"].as_array().unwrap();
    assert!(panels.iter().any(|p| p["id"].as_str() == Some("board")));
    let activation: Vec<&str> = manifest["activation"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert_eq!(
        activation,
        ["render:excalidraw", "slash:/excalidraw", "panel:board"]
    );
}
