//! The plugin install consent dialog: what it draws, and that Escape cancels
//! (as does Enter on the initial Cancel focus) while a click on Install accepts.

use std::cell::RefCell;
use std::rc::Rc;

use components::icon::IconName;
use components::plugin_install::{
    CapabilityRisk, CapabilityRow, PackageCheck, PluginInstallDialog, PluginInstallEvent,
    PluginInstallInfo,
};
use gpui::{
    Entity, Focusable, KeyDownEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext,
};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn info() -> PluginInstallInfo {
    PluginInstallInfo {
        name: "Sample previews".into(),
        version: "0.1.0".into(),
        authors: Some("Ada Lindqvist".into()),
        repository: Some("github.com/ada/sample".into()),
        source_url: Some("https://github.com/ada/sample".into()),
        glyph: IconName::Bell,
        official: true,
        check: PackageCheck::Verified,
        rows: vec![
            CapabilityRow {
                icon: IconName::Globe,
                title: "Connect to 2 hosts".into(),
                detail: None,
                code: "network · api.example.com, cdn.example.com".into(),
                risk: CapabilityRisk::Medium,
            },
            CapabilityRow {
                icon: IconName::Pencil,
                title: "Run gh".into(),
                detail: Some("Only the commands in plugin.toml".into()),
                code: "exec · gh".into(),
                risk: CapabilityRisk::Writes,
            },
        ],
        data_only: false,
        memory_mb: 16,
        reuses_data: false,
        toml: "id = \"sample\"\n# a comment\n\n[capabilities]\nnetwork = []\n".into(),
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<PluginInstallDialog>, &mut VisualTestContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| PluginInstallDialog::new(info(), cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        let h = d.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    vcx.run_until_parked();
    (d, vcx)
}

fn events(
    d: &Entity<PluginInstallDialog>,
    vcx: &mut VisualTestContext,
) -> Rc<RefCell<Vec<PluginInstallEvent>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    vcx.update(|_, cx| {
        cx.subscribe(d, move |_, e: &PluginInstallEvent, _| {
            l.borrow_mut().push(*e)
        })
        .detach()
    });
    log
}

fn key(vcx: &mut VisualTestContext, k: &'static str) {
    vcx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse(k).unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
}

#[gpui::test]
fn draws_the_header_rows_note_and_manifest(cx: &mut TestAppContext) {
    let (_d, vcx) = open(cx);
    for sel in [
        "plugin-install-dialog",
        "plugin-install-official",
        "plugin-install-verified",
        "plugin-install-repository",
        "plugin-install-cap-0",
        "plugin-install-cap-1",
        "plugin-install-sandbox",
        "plugin-install-manifest",
        "plugin-install-cancel",
        "plugin-install-confirm",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
    assert!(vcx.debug_bounds("plugin-install-cap-2").is_none());
    assert!(vcx.debug_bounds("plugin-install-unverified").is_none());
}

#[gpui::test]
fn escape_cancels(cx: &mut TestAppContext) {
    let (d, vcx) = open(cx);
    let log = events(&d, vcx);
    key(vcx, "escape");
    assert_eq!(*log.borrow(), [PluginInstallEvent::Cancel]);
}

#[gpui::test]
fn enter_on_the_initial_focus_cancels(cx: &mut TestAppContext) {
    // The focus starts on Cancel, as in every confirmation: a stray Enter
    // installs nothing.
    let (d, vcx) = open(cx);
    let log = events(&d, vcx);
    key(vcx, "enter");
    assert_eq!(*log.borrow(), [PluginInstallEvent::Cancel]);
}

#[gpui::test]
fn clicking_install_accepts_and_cancel_declines(cx: &mut TestAppContext) {
    let (d, vcx) = open(cx);
    let log = events(&d, vcx);
    let b = vcx.debug_bounds("plugin-install-confirm").unwrap();
    vcx.simulate_click(b.center(), Modifiers::none());
    let b = vcx.debug_bounds("plugin-install-cancel").unwrap();
    vcx.simulate_click(b.center(), Modifiers::none());
    assert_eq!(
        *log.borrow(),
        [PluginInstallEvent::Install, PluginInstallEvent::Cancel]
    );
}

/// View source opens the manifest's repository and does not answer the
/// dialog; without a repository it is not drawn.
#[gpui::test]
fn view_source_opens_the_repository(cx: &mut TestAppContext) {
    let (d, vcx) = open(cx);
    let log = events(&d, vcx);
    let b = vcx
        .debug_bounds("plugin-install-view-source")
        .expect("View source is drawn");
    vcx.simulate_click(b.center(), Modifiers::none());
    assert_eq!(
        vcx.opened_url().as_deref(),
        Some("https://github.com/ada/sample")
    );
    assert!(log.borrow().is_empty(), "the dialog stays open");
}

#[gpui::test]
fn view_source_is_hidden_without_a_repository(cx: &mut TestAppContext) {
    init(cx);
    let mut i = info();
    i.repository = None;
    i.source_url = None;
    let (_d, vcx) = cx.add_window_view(|_, cx| PluginInstallDialog::new(i, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("plugin-install-view-source").is_none());
    assert!(vcx.debug_bounds("plugin-install-confirm").is_some());
}
