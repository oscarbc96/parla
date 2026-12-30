//! A plugin's panel wired to the window: `ui.open-panel` shows it in the
//! right column, and what the user does in it (a tab, Close) reaches the
//! root view while the root view is being updated.

use std::sync::{Arc, Mutex};

use client_plugin_host::backend::{ApiError, HttpRequest, HttpResponse, UiReply, UiRequest};
use client_plugin_view::{Node, NodeKind, ViewEvent, ViewTree};
use components::plugin_panel::{PluginPanel, PluginPanelEvent};
use domain::test_support::{FakeFactory, FakeProvider, conv, member, uid};
use futures::future::BoxFuture;
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::plugin_window::PluginWindow;
use parla::plugins::backend::Transport;
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::previews::LinkPreviews;
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::{PluginUiHandle, StopGen, UiBridge, UiSink as _};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

const PLUGIN: &str = "github";

struct NoHttp;

impl Transport for NoHttp {
    fn fetch<'a>(
        &'a self,
        _plugin: &str,
        _request: HttpRequest,
        _max_body: usize,
    ) -> BoxFuture<'a, Result<HttpResponse, ApiError>> {
        Box::pin(async { Err(ApiError::Offline) })
    }
}

/// The app's plugin globals over scratch directories: the UI entity and its
/// bridge, the preview cache and a manager with nothing installed.
fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths.clone());
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        parla::plugins::ui::install(cx);
        LinkPreviews::install(cx);
        let secrets = Arc::new(MemorySecrets::new());
        let config = ManagerConfig::new(dir.path().join("cache"), paths.settings.clone())
            .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
            .with_plugins_dir(paths.plugins_dir.clone());
        cx.set_global(PluginManager::with_parts(
            config,
            secrets.clone(),
            secrets,
            Arc::new(NoHttp),
        ));
    });
    dir
}

fn window(cx: &mut TestAppContext) -> (Entity<RootView>, &mut VisualTestContext) {
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.session().is_some()));
    (view, vcx)
}

fn tree() -> ViewTree {
    ViewTree {
        nodes: vec![Node {
            id: Some("title".into()),
            parent: None,
            kind: NodeKind::Heading("A pull request".into()),
        }],
        header: None,
    }
}

/// Opens a panel the way a guest's `ui.open-panel` does: through the bridge
/// to the UI thread. Answers the host-assigned view id.
fn open_panel(cx: &mut VisualTestContext) -> String {
    open_panel_with(tree(), cx)
}

fn open_panel_with(tree: ViewTree, cx: &mut VisualTestContext) -> String {
    open_panel_of(PLUGIN, tree, cx)
}

/// `open_panel_with` for a plugin of the test's choosing.
fn open_panel_of(plugin: &str, tree: ViewTree, cx: &mut VisualTestContext) -> String {
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(
        plugin,
        UiRequest::OpenPanel {
            panel_id: "pull-request".into(),
            tree,
        },
    );
    cx.run_until_parked();
    match futures::executor::block_on(call) {
        Ok(UiReply::View(view)) => view,
        other => panic!("no panel: {other:?}"),
    }
}

fn shown(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<Entity<PluginPanel>> {
    view.read_with(cx, |v, cx| v.plugin_panel(cx).cloned())
}

fn has_panel(id: &str, cx: &mut VisualTestContext) -> bool {
    let id = id.to_owned();
    cx.update(|_, cx| cx.global::<PluginUiHandle>().0.read(cx).has_panel(&id))
}

type Seen = Arc<Mutex<Vec<(String, ViewEvent)>>>;

/// Records every view event the window hands to the plugins.
fn observe(cx: &mut VisualTestContext) -> Seen {
    let seen = Seen::default();
    let log = seen.clone();
    cx.update(|_, cx| {
        cx.global::<LinkPreviews>()
            .observe_events(move |view, event| {
                log.lock().unwrap().push((view.clone(), event.clone()));
            })
    });
    seen
}

/// Closing from the panel is heard by two subscribers, as in the app: the
/// plugin UI entity (it drops the panel) and the window (it tells the plugin
/// and empties its right column). Neither may update itself a second time.
#[gpui::test]
async fn a_tab_and_close_in_the_panel_reach_the_window(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    assert!(shown(&view, cx).is_none());

    let id = open_panel(cx);
    let panel = shown(&view, cx).expect("the panel is in the right column");
    assert_eq!(panel.read_with(cx, |p, _| p.view_id().clone()), id);
    assert!(has_panel(&id, cx));

    // A tab change in the panel: the window hears it while it is updated.
    panel.update(cx, |_, cx| {
        cx.emit(PluginPanelEvent::View(ViewEvent::Tab {
            node: "tabs".into(),
            index: 1,
        }))
    });
    cx.run_until_parked();
    assert!(shown(&view, cx).is_some(), "a view event closes nothing");
    let tab = ViewEvent::Tab {
        node: "tabs".into(),
        index: 1,
    };
    assert_eq!(*seen.lock().unwrap(), [(id.clone(), tab.clone())]);

    panel.update(cx, |_, cx| cx.emit(PluginPanelEvent::Close));
    cx.run_until_parked();
    assert!(shown(&view, cx).is_none(), "Close empties the right column");
    assert!(!has_panel(&id, cx), "and the panel is gone");
    let closed = [(id.clone(), tab), (id.clone(), ViewEvent::Closed)];
    assert_eq!(*seen.lock().unwrap(), closed, "the plugin is told once");

    // A second Close from the same panel (a late click) changes nothing.
    panel.update(cx, |_, cx| cx.emit(PluginPanelEvent::Close));
    cx.run_until_parked();
    assert!(shown(&view, cx).is_none());
    assert_eq!(*seen.lock().unwrap(), closed);
}

/// The plugin closes its own panel with `ui.close`: the window drops it, and
/// the plugin is not told what it already knows.
#[gpui::test]
async fn a_panel_closed_by_its_plugin_leaves_the_window(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let id = open_panel(cx);
    let panel = shown(&view, cx).expect("the panel is shown");

    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(PLUGIN, UiRequest::Close { view: id.clone() });
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(call), Ok(UiReply::Done));
    assert!(shown(&view, cx).is_none());
    assert!(!has_panel(&id, cx));
    assert!(seen.lock().unwrap().is_empty());

    // Closing it again, from either side, is harmless.
    let call = bridge.call(PLUGIN, UiRequest::Close { view: id.clone() });
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(call), Ok(UiReply::Done));
    panel.update(cx, |_, cx| cx.emit(PluginPanelEvent::Close));
    cx.run_until_parked();
    assert!(shown(&view, cx).is_none());
    assert!(seen.lock().unwrap().is_empty());
}

#[gpui::test]
async fn a_second_panel_replaces_the_first_and_closes_alone(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let first = open_panel(cx);
    let second = open_panel(cx);
    assert_ne!(first, second);
    let panel = shown(&view, cx).expect("the newer panel is shown");
    assert_eq!(panel.read_with(cx, |p, _| p.view_id().clone()), second);

    panel.update(cx, |_, cx| cx.emit(PluginPanelEvent::Close));
    cx.run_until_parked();
    assert!(shown(&view, cx).is_none());
    assert!(!has_panel(&second, cx));
}

fn link(id: &str, url: &str) -> Node {
    Node {
        id: Some(id.into()),
        parent: Some(0),
        kind: NodeKind::Text(vec![client_plugin_view::Span {
            text: format!("Link {id}"),
            bold: false,
            italic: false,
            code: false,
            link: Some(url.into()),
        }]),
    }
}

/// A link span in a plugin's panel is opened under the rule of the plugin's
/// own `ui.open-url`: https, exactly a host of its manifest, no user and no
/// port. Anything else does not leave the app.
#[gpui::test]
async fn a_link_in_the_panel_opens_only_on_the_plugins_hosts(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_view, cx) = window(cx);
    const GOOD: &str = "https://github.com/northwind/parla/pull/385";
    let refused = [
        ("other", "https://example.org/northwind/parla"),
        ("lookalike", "https://github.com.evil.example/x"),
        ("plain", "http://github.com/northwind/parla"),
        ("user", "https://github.com@evil.example/x"),
        ("userinfo", "https://someone@github.com/northwind/parla"),
        ("port", "https://github.com:8443/northwind/parla"),
        ("mail", "mailto:someone@example.org"),
    ];
    let mut nodes = vec![Node {
        id: None,
        parent: None,
        kind: NodeKind::Column,
    }];
    nodes.push(link("good", GOOD));
    for (id, url) in refused {
        nodes.push(link(id, url));
    }
    open_panel_with(
        ViewTree {
            nodes,
            header: None,
        },
        cx,
    );
    cx.run_until_parked();

    let click = |id: &str, cx: &mut VisualTestContext| {
        let selector: &'static str = Box::leak(format!("pv-{id}").into_boxed_str());
        let b = cx.debug_bounds(selector).expect("the link text is drawn");
        cx.simulate_click(
            gpui::Point::new(b.left() + gpui::px(4.0), b.center().y),
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
    };
    for (id, url) in refused {
        click(id, cx);
        assert_eq!(cx.opened_url(), None, "{url} must not open");
    }
    click("good", cx);
    assert_eq!(cx.opened_url().as_deref(), Some(GOOD));
}

/// A view event is the plugin's whether or not one of its link cards is
/// cached: after a post the cards are dropped, and the panel's tabs and
/// Close must still be delivered. Delivery ends by repainting the session.
#[gpui::test]
async fn a_panel_event_is_delivered_without_any_cached_card(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let id = open_panel(cx);
    let panel = shown(&view, cx).expect("the panel is shown");
    // What a successful post does: the plugin's cards are forgotten.
    cx.update(|_, cx| cx.global::<UiBridge>().clone())
        .wrote(PLUGIN);
    cx.run_until_parked();

    let delivered = cx.update(|_, cx| cx.global::<LinkPreviews>().delivered());
    panel.update(cx, |_, cx| {
        cx.emit(PluginPanelEvent::View(ViewEvent::Tab {
            node: "tabs".into(),
            index: 1,
        }))
    });
    cx.run_until_parked();
    let now = cx.update(|_, cx| cx.global::<LinkPreviews>().delivered());
    assert_eq!(now, delivered + 1, "the tab reaches the plugin manager");

    // An id that is no plugin's view is still dropped.
    let _ = id;
    cx.update(|_, cx| {
        let previews = cx.global::<LinkPreviews>().clone();
        let manager = cx.global::<PluginManager>().clone();
        let plugins = settings::PluginsSettings::default();
        previews.event(
            &manager,
            &plugins,
            &"no-colon".to_owned(),
            ViewEvent::Refresh,
            std::sync::Arc::new(|_: &mut gpui::App| {}),
            cx,
        );
    });
    cx.run_until_parked();
    let after = cx.update(|_, cx| cx.global::<LinkPreviews>().delivered());
    assert_eq!(after, now);
}

// The view in a window of its own.

fn heading(text: &str) -> ViewTree {
    ViewTree {
        nodes: vec![Node {
            id: Some("title".into()),
            parent: None,
            kind: NodeKind::Heading(text.into()),
        }],
        header: None,
    }
}

fn popped(id: &str, cx: &mut VisualTestContext) -> Option<gpui::WindowHandle<PluginWindow>> {
    let id = id.to_owned();
    cx.update(|_, cx| parla::plugin_window::find(&id, cx))
}

fn events_of(seen: &Seen, wanted: &ViewEvent) -> usize {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(_, event)| event == wanted)
        .count()
}

/// Opens a panel and presses its "Pop out into a window" button.
fn pop_out(
    view: &Entity<RootView>,
    cx: &mut VisualTestContext,
) -> (
    String,
    Entity<PluginPanel>,
    gpui::WindowHandle<PluginWindow>,
) {
    let id = open_panel(cx);
    let panel = shown(view, cx).expect("the panel is in the right column");
    let button = cx
        .debug_bounds("plugin-panel-pop-out")
        .expect("the panel has a pop out button");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let window = popped(&id, cx).expect("a window shows the view");
    (id, panel, window)
}

/// The header button moves the view into its own window: the right column
/// is free again, the plugin is told, its updates still arrive, what the
/// user does there goes back as view events, and closing the window tells
/// the plugin once.
#[gpui::test]
async fn popping_a_panel_out_moves_it_into_its_own_window(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let (id, panel, popped_window) = pop_out(&view, cx);

    assert!(shown(&view, cx).is_none(), "the right column is free");
    assert!(has_panel(&id, cx), "the view lives on");
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    assert_eq!(cx.update(|_, cx| parla::plugin_window::count(cx)), 1);
    assert_eq!(
        *seen.lock().unwrap(),
        [(id.clone(), ViewEvent::PoppedOut)],
        "the plugin is told, and nothing was closed"
    );
    // The window shows that very panel, drawn as a window's content.
    let root = popped_window.entity(cx).unwrap();
    assert_eq!(root.read_with(cx, |w, _| w.panel().clone()), panel);
    assert!(panel.read_with(cx, |p, _| p.is_windowed()));
    assert_eq!(
        root.read_with(cx, |w, cx| w.title(cx)),
        "A pull request - GitHub"
    );

    // An update from the plugin reaches it.
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(
        PLUGIN,
        UiRequest::Update {
            view: id.clone(),
            tree: heading("Another pull request"),
        },
    );
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(call), Ok(UiReply::Done));
    let title = panel.read_with(cx, |p, _| match &p.tree().unwrap().nodes[0].kind {
        NodeKind::Heading(text) => text.clone(),
        other => panic!("{other:?}"),
    });
    assert_eq!(title, "Another pull request");
    assert_eq!(
        root.read_with(cx, |w, cx| w.title(cx)),
        "Another pull request - GitHub"
    );

    // What the user does in the window goes back to the plugin.
    let tab = ViewEvent::Tab {
        node: "tabs".into(),
        index: 2,
    };
    panel.update(cx, |_, cx| cx.emit(PluginPanelEvent::View(tab.clone())));
    cx.run_until_parked();
    assert_eq!(events_of(&seen, &tab), 1);
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 0);

    // Pressing pop out for a view that has a window opens no second one.
    let again = cx.update(|_, cx| {
        let session = view.read(cx).session().unwrap().clone();
        parla::plugin_window::pop_out(&id, &session, cx, |_, _| {
            panic!("an open window is brought forward, nothing opens")
        })
    });
    assert!(
        matches!(again, parla::plugin_window::PopOut::Existing(h) if h == popped_window),
        "the open window comes forward"
    );
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    assert_eq!(events_of(&seen, &ViewEvent::PoppedOut), 1);

    // The user closes the window: `Closed`, once, and the view is gone.
    drop(root);
    cx.update(|_, cx| {
        popped_window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap()
    });
    cx.run_until_parked();
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 1);
    assert!(popped(&id, cx).is_none());
    assert!(!has_panel(&id, cx));
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(cx.update(|_, cx| parla::plugin_window::count(cx)), 0);
    assert!(shown(&view, cx).is_none());

    // A late Close from the dropped panel changes nothing.
    panel.update(cx, |_, cx| cx.emit(PluginPanelEvent::Close));
    cx.run_until_parked();
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 1);
}

/// Closing from inside the window (the Close action) closes the window and
/// tells the plugin once.
#[gpui::test]
async fn closing_from_inside_the_plugin_window_tells_the_plugin_once(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let (id, panel, _) = pop_out(&view, cx);

    panel.update(cx, |_, cx| cx.emit(PluginPanelEvent::Close));
    cx.run_until_parked();
    assert!(popped(&id, cx).is_none(), "the window is closed");
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 1);
    assert!(!has_panel(&id, cx));
}

/// The plugin closes its own popped-out view: the window goes, and the
/// plugin is not told what it already knows.
#[gpui::test]
async fn a_view_closed_by_its_plugin_takes_its_window_with_it(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let (id, _panel, _) = pop_out(&view, cx);

    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(PLUGIN, UiRequest::Close { view: id.clone() });
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(call), Ok(UiReply::Done));
    cx.run_until_parked();
    assert!(popped(&id, cx).is_none());
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert!(!has_panel(&id, cx));
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 0);
}

/// A panel opened while another view is in its window goes to the right
/// column as usual; the two close independently.
#[gpui::test]
async fn a_new_panel_opens_beside_a_popped_out_view(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let (first, _panel, _) = pop_out(&view, cx);

    let second = open_panel(cx);
    assert_ne!(first, second);
    let docked = shown(&view, cx).expect("the new panel is in the right column");
    assert_eq!(docked.read_with(cx, |p, _| p.view_id().clone()), second);
    assert!(!docked.read_with(cx, |p, _| p.is_windowed()));
    assert!(popped(&first, cx).is_some());

    docked.update(cx, |_, cx| cx.emit(PluginPanelEvent::Close));
    cx.run_until_parked();
    assert!(shown(&view, cx).is_none());
    assert!(popped(&first, cx).is_some(), "the window stays");
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|(view, event)| view == &second && event == &ViewEvent::Closed)
            .count(),
        1
    );
    assert!(has_panel(&first, cx));
}

/// A link in the popped-out window is held to the same hosts.
#[gpui::test]
async fn a_link_in_the_plugin_window_opens_only_on_the_plugins_hosts(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    const GOOD: &str = "https://github.com/northwind/parla/pull/385";
    let nodes = vec![
        Node {
            id: None,
            parent: None,
            kind: NodeKind::Column,
        },
        link("good", GOOD),
        link("other", "https://example.org/northwind/parla"),
    ];
    let id = open_panel_with(
        ViewTree {
            nodes,
            header: None,
        },
        cx,
    );
    let button = cx.debug_bounds("plugin-panel-pop-out").unwrap();
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let popped_window = popped(&id, cx).expect("a window shows the view");
    assert!(shown(&view, cx).is_none());

    let mut wcx = VisualTestContext::from_window(popped_window.into(), cx);
    wcx.run_until_parked();
    for (node, opens) in [("pv-other", false), ("pv-good", true)] {
        let b = wcx
            .debug_bounds(node)
            .expect("the link is drawn in the window");
        wcx.simulate_click(
            gpui::Point::new(b.left() + gpui::px(4.0), b.center().y),
            gpui::Modifiers::none(),
        );
        wcx.run_until_parked();
        assert_eq!(wcx.opened_url().is_some(), opens, "{node}");
    }
    assert_eq!(wcx.opened_url().as_deref(), Some(GOOD));
}

/// A plugin that is disabled (the settings switch) or goes away (uninstall,
/// crash: the manager's `stopped`) loses the panel it left open, docked or
/// popped out, without being told; a panel of another plugin stays, and a
/// late `update` of the closed view opens nothing.
#[gpui::test]
async fn stopping_a_plugin_closes_its_panels_and_keeps_another_plugins(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let (popped_id, _panel, _) = pop_out(&view, cx);
    let docked_id = open_panel(cx);
    let other_id = open_panel_of("standup-notes", tree(), cx);
    // The other plugin's panel replaced the docked one: closed for good, and
    // told `Closed` once (the way the user closing it is).
    assert!(!has_panel(&docked_id, cx) && has_panel(&other_id, cx));
    assert!(popped(&popped_id, cx).is_some());
    let replaced = events_of(&seen, &ViewEvent::Closed);
    assert_eq!(replaced, 1);

    // The other plugin's panel is the one docked now; stopping the first
    // plugin closes its window and its (undocked) panel, not this one.
    cx.update(|_, cx| parla::plugins::ui::stop_plugin(PLUGIN, cx));
    cx.run_until_parked();
    assert!(popped(&popped_id, cx).is_none(), "the window went");
    assert!(!has_panel(&popped_id, cx));
    assert!(!has_panel(&docked_id, cx));
    assert!(has_panel(&other_id, cx), "another plugin's panel stays");
    let shown_panel = shown(&view, cx).expect("the other plugin's panel stays docked");
    assert_eq!(
        shown_panel.read_with(cx, |p, _| p.view_id().clone()),
        other_id
    );
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(
        events_of(&seen, &ViewEvent::Closed),
        replaced,
        "nobody is told of the stop"
    );

    // A late update from the old instance does not bring the view back.
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(
        PLUGIN,
        UiRequest::Update {
            view: popped_id.clone(),
            tree: tree(),
        },
    );
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(call), Ok(UiReply::Done));
    assert!(!has_panel(&popped_id, cx));

    // The manager's `stopped` (uninstall, crash, reload) reaches the same.
    bridge.stopped("standup-notes");
    cx.run_until_parked();
    assert!(!has_panel(&other_id, cx));
    assert!(shown(&view, cx).is_none());
    assert_eq!(events_of(&seen, &ViewEvent::Closed), replaced);
}

/// A call of an instance made before the plugin stopped is refused on the UI
/// thread too, where the stop is applied: no panel opens afterwards. A new
/// instance (re-enabled plugin) has a fresh guard and opens panels again.
#[gpui::test]
async fn a_late_open_panel_of_a_stopped_instance_is_refused(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_view, cx) = window(cx);
    let generation = StopGen::default();
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let open = |guard| {
        bridge.call_guarded(
            PLUGIN,
            UiRequest::OpenPanel {
                panel_id: "pull-request".into(),
                tree: tree(),
            },
            guard,
        )
    };
    let old = generation.guard();
    let call = open(old.clone());
    cx.run_until_parked();
    let Ok(UiReply::View(first)) = futures::executor::block_on(call) else {
        panic!("a live instance opens its panel");
    };
    assert!(has_panel(&first, cx));

    generation.bump();
    let late = open(old);
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(late), Err(ApiError::Cancelled));

    let again = open(generation.guard());
    cx.run_until_parked();
    assert!(matches!(
        futures::executor::block_on(again),
        Ok(UiReply::View(_))
    ));
}

/// Turning a plugin off by editing `settings.json` (the entry says
/// `enabled: false`, or is gone) closes its panels like the switch does;
/// another plugin's stay, and turning it on again works.
#[gpui::test]
async fn editing_the_settings_file_to_disable_a_plugin_closes_its_panels(cx: &mut TestAppContext) {
    let dir = init(cx);
    let (_view, cx) = window(cx);
    let file = ConfigPaths::at(dir.path()).settings;
    let write = |plugins: serde_json::Value, cx: &mut VisualTestContext| {
        std::fs::write(&file, serde_json::json!({ "plugins": plugins }).to_string()).unwrap();
        cx.update(|_, cx| {
            cx.global_mut::<settings::SettingsStore>().reload();
        });
        cx.run_until_parked();
    };
    let on =
        serde_json::json!({ PLUGIN: { "enabled": true }, "standup-notes": { "enabled": true } });
    write(on.clone(), cx);
    let mine = open_panel(cx);
    let other = open_panel_of("standup-notes", tree(), cx);
    assert!(
        !has_panel(&mine, cx),
        "replaced by the other plugin's panel"
    );
    assert!(has_panel(&other, cx));

    write(
        serde_json::json!({ PLUGIN: { "enabled": false }, "standup-notes": { "enabled": true } }),
        cx,
    );
    assert!(!has_panel(&mine, cx), "disabled in the file");
    assert!(has_panel(&other, cx), "another plugin stays");

    // A missing entry counts as disabled.
    write(serde_json::json!({ PLUGIN: { "enabled": true } }), cx);
    let again = open_panel(cx);
    assert!(has_panel(&again, cx), "enabled again, it opens panels");
    write(serde_json::json!({}), cx);
    assert!(!has_panel(&again, cx));
    assert!(!has_panel(&other, cx));
}

/// The manager's `reloaded` closes a plugin's panels without telling the
/// plugin (declining stale write prompts is covered in `write_confirm_window`).
#[gpui::test]
async fn a_reload_closes_the_plugins_panels(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_view, cx) = window(cx);
    let seen = observe(cx);
    let mine = open_panel(cx);
    let other = open_panel_of("standup-notes", tree(), cx);
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    bridge.reloaded(PLUGIN);
    cx.run_until_parked();
    assert!(!has_panel(&mine, cx));
    assert!(has_panel(&other, cx));
    // Only the replacement told its plugin; the reload tells nobody.
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 1);
}

/// `ui.open-window` opens a window with the view's panel and nothing else:
/// traffic-light chrome on macOS, no rail or sidebar, the right column
/// untouched, sized inside the plugin window tokens. The plugin closing the
/// view closes the window without being told `Closed`.
#[gpui::test]
async fn a_plugin_window_is_the_panel_alone_with_window_chrome(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(
        PLUGIN,
        UiRequest::OpenWindow {
            title: "Files".into(),
            width: Some(10_000),
            height: None,
            tree: heading("A pull request"),
        },
    );
    cx.run_until_parked();
    let id = match futures::executor::block_on(call) {
        Ok(UiReply::View(id)) => id,
        other => panic!("no window: {other:?}"),
    };
    let handle = popped(&id, cx).expect("a window shows the view");
    assert!(shown(&view, cx).is_none(), "the right column is untouched");
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    let root = handle.entity(cx).unwrap();
    let panel = root.read_with(cx, |w, _| w.panel().clone());
    let chrome = panel
        .read_with(cx, |p, _| p.window_chrome().cloned())
        .unwrap();
    assert_eq!(chrome.lights, cfg!(target_os = "macos"));
    // A window of the plugin's is not "popped out": the plugin is told nothing.
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(
        root.read_with(cx, |w, cx| w.title(cx)),
        "A pull request - GitHub"
    );

    // The plugin closes the view: the window goes, `Closed` is not sent.
    drop(root);
    let call = bridge.call(PLUGIN, UiRequest::Close { view: id.clone() });
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(call), Ok(UiReply::Done));
    assert!(popped(&id, cx).is_none());
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 0);
}

/// Every main window hears `ui.open-window`; only one opens the window.
#[gpui::test]
async fn two_main_windows_open_a_plugin_window_once(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_first, _) = window(cx);
    let (_second, cx) = window(cx);
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(
        PLUGIN,
        UiRequest::OpenWindow {
            title: "Files".into(),
            width: None,
            height: None,
            tree: heading("A pull request"),
        },
    );
    cx.run_until_parked();
    let id = match futures::executor::block_on(call) {
        Ok(UiReply::View(id)) => id,
        other => panic!("no window: {other:?}"),
    };
    assert!(popped(&id, cx).is_some());
    assert_eq!(cx.update(|_, cx| parla::plugin_window::count(cx)), 1);
    // Two main windows and one plugin window.
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 3);
}

/// A request that cannot open a window (no panel behind the view) closes
/// the view and tells the plugin.
#[gpui::test]
async fn a_window_that_cannot_open_tells_the_plugin_closed(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let seen = observe(cx);
    let session = view.read_with(cx, |v, _| v.session().cloned());
    cx.update(|_, cx| {
        parla::plugin_window::open_plugin_window(
            &"gone".to_string(),
            None,
            None,
            session.as_ref(),
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(events_of(&seen, &ViewEvent::Closed), 1);
    assert_eq!(cx.update(|_, cx| parla::plugin_window::count(cx)), 0);
}

#[test]
fn a_plugin_window_is_sized_between_the_popout_and_the_plugin_tokens() {
    use parla::plugin_window::plugin_window_size as size;
    use themes::metrics::*;
    let both = |w, h| {
        let s = size(w, h);
        (s.width, s.height)
    };
    assert_eq!(
        both(None, None),
        (LAYOUT_WINDOW_PLUGIN_WIDTH, LAYOUT_WINDOW_PLUGIN_HEIGHT)
    );
    assert_eq!(
        both(Some(10), Some(10)),
        (LAYOUT_WINDOW_POPOUT_WIDTH, LAYOUT_WINDOW_POPOUT_HEIGHT)
    );
    assert_eq!(
        both(Some(5000), Some(5000)),
        (LAYOUT_WINDOW_PLUGIN_WIDTH, LAYOUT_WINDOW_PLUGIN_HEIGHT)
    );
    assert_eq!(
        both(Some(1000), Some(750)),
        (gpui::px(1000.0), gpui::px(750.0))
    );
}

mod web_surfaces {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use client_plugin_host::backend::WebPage;
    use components::plugin_web::{WebFactory, WebSurface};

    use super::*;

    /// What the fake web views did: how many were made, how many live, in
    /// which window each was made, and whether the last one is shown.
    #[derive(Default)]
    pub struct Stats {
        pub made: Cell<usize>,
        pub live: Cell<usize>,
        pub windows: RefCell<Vec<gpui::WindowId>>,
        pub shown: Cell<bool>,
    }

    struct Fake(Rc<Stats>);

    impl WebSurface for Fake {
        fn set_bounds(&self, _: gpui::Bounds<gpui::Pixels>) {}
        fn set_visible(&self, visible: bool) {
            self.0.shown.set(visible);
        }
        fn load_url(&self, _: &str) {}
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.0.live.set(self.0.live.get() - 1);
        }
    }

    pub fn factory(stats: &Rc<Stats>) -> WebFactory {
        let stats = stats.clone();
        Rc::new(move |_, window, _| {
            stats.made.set(stats.made.get() + 1);
            stats.live.set(stats.live.get() + 1);
            stats
                .windows
                .borrow_mut()
                .push(window.window_handle().window_id());
            Some(Box::new(Fake(stats.clone())) as Box<dyn WebSurface>)
        })
    }

    /// Opens a web panel the way the plugin UI does, with a fake surface.
    pub fn open(stats: &Rc<Stats>, cx: &mut VisualTestContext) -> String {
        let handle = cx.update(|_, cx| cx.global::<PluginUiHandle>().clone());
        let factory = factory(stats);
        let view = cx.update(|_, cx| {
            handle.0.update(cx, |ui, cx| {
                ui.open_web_with(
                    PLUGIN,
                    WebPage {
                        url: "https://example.org/".into(),
                        title: "Page".into(),
                        header: None,
                    },
                    None,
                    factory,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        view
    }

    #[gpui::test]
    async fn replacing_the_right_column_closes_a_web_panel_for_good(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let (view, cx) = window(cx);
        let seen = observe(cx);
        let stats = Rc::new(Stats::default());
        let mut previous: Option<String> = None;
        for round in 1..=4 {
            let id = open(&stats, cx);
            assert_eq!(stats.live.get(), 1, "round {round}: one live surface");
            assert_eq!(stats.made.get(), round);
            if let Some(old) = previous.replace(id) {
                assert!(!has_panel(&old, cx), "round {round}: the old panel is gone");
                assert_eq!(
                    events_of_view(&seen, &old, &ViewEvent::Closed),
                    1,
                    "round {round}: the plugin was told"
                );
            }
        }
        // Another view in the right column closes it the same way.
        let last = previous.unwrap();
        view.update_in(cx, |v, window, cx| v.open_search(window, cx));
        cx.run_until_parked();
        assert_eq!(stats.live.get(), 0, "no web view is left");
        assert!(!has_panel(&last, cx));
        assert_eq!(events_of_view(&seen, &last, &ViewEvent::Closed), 1);
    }

    fn events_of_view(seen: &Seen, view: &str, wanted: &ViewEvent) -> usize {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|(v, event)| v == view && event == wanted)
            .count()
    }

    /// A native page floats above everything drawn, so a pane the zoom hides
    /// has to hide it.
    #[gpui::test]
    async fn a_page_in_a_pane_hidden_by_the_zoom_is_hidden(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let (_view, cx) = window(cx);
        let stats = Rc::new(Stats::default());
        let _id = open(&stats, cx);
        split_pane(cx);
        assert!(stats.shown.get(), "docked in the left pane");
        let zoom = if cfg!(target_os = "macos") {
            "cmd-alt-enter"
        } else {
            "ctrl-alt-enter"
        };
        cx.simulate_keystrokes(zoom);
        cx.run_until_parked();
        assert!(!stats.shown.get(), "its pane is not drawn");
        cx.simulate_keystrokes(zoom);
        cx.run_until_parked();
        assert!(stats.shown.get(), "back with the zoom over");
        focus_left_pane(cx);
        cx.simulate_keystrokes(zoom);
        cx.run_until_parked();
        assert!(stats.shown.get(), "the zoomed pane's own page stays");
    }

    #[gpui::test]
    async fn the_lock_hides_every_page_and_unlock_shows_them_again(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let (_view, cx) = window(cx);
        let stats = Rc::new(Stats::default());
        let _id = open(&stats, cx);
        assert!(stats.shown.get());
        cx.update(|_, cx| parla::plugins::ui::set_locked(true, cx));
        cx.run_until_parked();
        assert!(!stats.shown.get(), "hidden under the cover");
        // A repaint of the window while locked does not bring it back.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(!stats.shown.get());
        cx.update(|_, cx| parla::plugins::ui::set_locked(false, cx));
        cx.run_until_parked();
        assert!(stats.shown.get(), "shown again after unlock");
    }

    #[gpui::test]
    async fn popping_out_makes_one_surface_in_the_new_window_only(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let (view, cx) = window(cx);
        let stats = Rc::new(Stats::default());
        let id = open(&stats, cx);
        let main_window = cx.update(|window, _| window.window_handle().window_id());
        assert_eq!(*stats.windows.borrow(), vec![main_window]);
        let button = cx
            .debug_bounds("plugin-panel-pop-out")
            .expect("the panel has a pop out button");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let popped_window = popped(&id, cx).expect("a window shows the view");
        assert!(shown(&view, cx).is_none());
        let windows = stats.windows.borrow().clone();
        assert_eq!(windows.len(), 2, "exactly one new surface: {windows:?}");
        assert_eq!(windows[1], popped_window.window_id());
        assert_ne!(windows[1], main_window);
        assert_eq!(stats.live.get(), 1, "none is left in the main window");
    }
}

/// Splits the window and leaves the new, empty pane focused.
fn split_pane(cx: &mut VisualTestContext) {
    let mac = cfg!(target_os = "macos");
    cx.simulate_keystrokes(if mac { "cmd-d" } else { "ctrl-alt-d" });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
}

fn focus_left_pane(cx: &mut VisualTestContext) {
    let mac = cfg!(target_os = "macos");
    cx.simulate_keystrokes(if mac { "cmd-alt-left" } else { "ctrl-alt-left" });
    cx.run_until_parked();
}

#[gpui::test]
async fn a_second_plugin_panel_moves_to_its_pane_and_closes_the_first(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let first = open_panel(cx);
    split_pane(cx);
    let second = open_panel_of("linear", tree(), cx);
    assert!(
        shown(&view, cx).is_some(),
        "the focused pane has the new one"
    );
    assert!(has_panel(&second, cx));
    focus_left_pane(cx);
    assert!(shown(&view, cx).is_none(), "one plugin panel per window");
    assert!(!has_panel(&first, cx));
}

#[gpui::test]
async fn a_plugin_closes_its_panel_in_a_pane_without_focus(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let id = open_panel(cx);
    split_pane(cx);
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    let call = bridge.call(PLUGIN, UiRequest::Close { view: id.clone() });
    cx.run_until_parked();
    assert_eq!(futures::executor::block_on(call), Ok(UiReply::Done));
    focus_left_pane(cx);
    assert!(
        shown(&view, cx).is_none(),
        "the panel is gone from its pane"
    );
}
