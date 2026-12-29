//! Custom sidebar sections are kept in the workspace's settings file, and the
//! sidebar popover writes the same `settings.json` keys as the Appearance page.

use components::SidebarOption;
use parla::sidebar_sections::{option_edit, write_sections};
use settings::{ConfigPaths, CustomSection, Density, SettingsStore, SidebarSort, WorkspaceKey};

fn focus() -> CustomSection {
    CustomSection {
        id: 1,
        name: "Focus".into(),
        conversations: vec!["C1".into()],
        remote: None,
        dirty: false,
        edit_gen: 0,
    }
}

#[test]
fn sections_go_to_the_workspace_file_and_keep_its_other_keys() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    let key = WorkspaceKey::new("fake", "w1");
    // A first write creates the folder and the file.
    assert!(write_sections(&paths, &key, &[focus()]).unwrap());
    let file = paths.workspace_file(&key);
    std::fs::write(
        &file,
        "{\n  // my colour\n  \"accent\": \"#336699\",\n  \"sidebar\": { \"sections\": [] }\n}\n",
    )
    .unwrap();
    assert!(write_sections(&paths, &key, &[focus()]).unwrap());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("// my colour"), "{text}");
    let store = SettingsStore::load(paths.clone());
    let s = store.for_workspace(&key);
    assert_eq!(s.sidebar.sections, vec![focus()]);
    assert_eq!(s.accent.as_deref(), Some("#336699"));
    // Other workspaces and the user file do not see them.
    assert!(
        store
            .for_workspace(&WorkspaceKey::new("fake", "w2"))
            .sidebar
            .sections
            .is_empty()
    );
    assert!(store.current().sidebar.sections.is_empty());
}

#[test]
fn popover_options_use_the_appearance_keys() {
    assert_eq!(
        option_edit(SidebarOption::ShowUnreads(false)),
        (
            &["sidebar", "show_unreads_section"][..],
            "false".to_string()
        )
    );
    assert_eq!(
        option_edit(SidebarOption::Sort(SidebarSort::Recent)),
        (&["sidebar", "sort"][..], "\"recent\"".to_string())
    );
    assert_eq!(
        option_edit(SidebarOption::Density(Density::Cozy)),
        (&["density"][..], "\"cozy\"".to_string())
    );
}

mod app {
    use std::sync::Arc;

    use components::{SidebarRow, SidebarSource};
    use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, uid};
    use gpui::TestAppContext;
    use parla::providers::ProviderRegistry;
    use parla::root_view::RootView;
    use settings::{ConfigPaths, SettingsStore, SidebarSort};
    use store::{MemoryStore, Store};

    fn headers_and_rows(rows: &[SidebarRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                SidebarRow::Header { label, .. } => format!("#{label}"),
                SidebarRow::Conversation { label, .. } => label.to_string(),
                SidebarRow::ShowMore { label, .. } => label.to_string(),
            })
            .collect()
    }

    #[gpui::test]
    async fn the_row_menu_moves_a_conversation_into_a_section(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = Arc::new(FakeProvider::new("w1", uid("u1")));
        p.add_conversation(conv("C1", "general"));
        p.add_conversation(conv("C2", "random"));
        p.add_member(member("u1", "Me"));
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(
            &paths,
            &ws,
            &[settings::CustomSection {
                id: 1,
                name: "Focus".into(),
                conversations: Vec::new(),
                remote: None,
                dirty: false,
                edit_gen: 0,
            }],
        )
        .unwrap();
        cx.update(|cx| {
            parla::init_without_watcher(cx, paths.clone());
            i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        });
        let mut registry = ProviderRegistry::new();
        registry.add(FakeFactory::default().with_provider(p));
        let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
        let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
        cx.run_until_parked();
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        let sidebar = view.read_with(cx, |v, _| v.sidebar().unwrap().clone());
        assert_eq!(
            headers_and_rows(&session.read_with(cx, SidebarSource::rows)),
            ["#Focus", "#Channels", "general", "random"]
        );
        sidebar.update(cx, |_, cx| {
            cx.emit(components::SidebarEvent::ContextMenu {
                conversation: cid("C1"),
                position: gpui::point(gpui::px(100.0), gpui::px(100.0)),
            })
        });
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let targets = move_targets(&view, cx);
        let ix = targets
            .iter()
            .position(|l| l == "Focus")
            .unwrap_or_else(|| panic!("no Focus: {targets:?}"));
        let b = cx
            .debug_bounds(Box::leak(format!("notify-sub-extra-{ix}").into_boxed_str()))
            .expect("move entry");
        cx.simulate_click(b.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            headers_and_rows(&session.read_with(cx, SidebarSource::rows)),
            ["#Focus", "general", "#Channels", "random"]
        );
        let text = std::fs::read_to_string(paths.workspace_file(&ws)).unwrap();
        assert!(text.contains("\"C1\""), "{text}");
        // Back to Channels from the same menu.
        sidebar.update(cx, |_, cx| {
            cx.emit(components::SidebarEvent::ContextMenu {
                conversation: cid("C1"),
                position: gpui::point(gpui::px(100.0), gpui::px(100.0)),
            })
        });
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let targets = move_targets(&view, cx);
        assert!(!targets.iter().any(|l| l == "Focus"), "{targets:?}");
        assert!(targets.iter().any(|l| l == "Channels"), "{targets:?}");
        // The popover's sort goes to settings.json and applies at once.
        session.update(cx, |s, cx| {
            s.sidebar_option_now(components::SidebarOption::Sort(SidebarSort::Recent), cx)
        });
        cx.run_until_parked();
        let sort = cx.update(|_, cx| cx.global::<SettingsStore>().current().sidebar.sort);
        assert_eq!(sort, SidebarSort::Recent);
    }

    /// Opens the row menu's "Move to" submenu and returns its entries.
    fn move_targets(
        view: &gpui::Entity<RootView>,
        cx: &mut gpui::VisualTestContext,
    ) -> Vec<String> {
        let ix = view.read_with(cx, |v, cx| {
            let labels = v.notify_menu().unwrap().read(cx).extra_labels();
            labels
                .iter()
                .position(|l| l == "Move to")
                .unwrap_or_else(|| panic!("no Move to: {labels:?}"))
        });
        let b = cx
            .debug_bounds(Box::leak(format!("notify-extra-{ix}").into_boxed_str()))
            .expect("Move to row");
        cx.simulate_click(b.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            v.notify_menu()
                .unwrap()
                .read(cx)
                .submenu_labels(ix)
                .into_iter()
                .map(|l| l.to_string())
                .collect()
        })
    }

    async fn start<'a>(
        cx: &'a mut TestAppContext,
        paths: &ConfigPaths,
        p: Arc<FakeProvider>,
    ) -> (
        gpui::Entity<RootView>,
        &'a mut gpui::VisualTestContext,
        Arc<MemoryStore>,
    ) {
        cx.update(|cx| {
            parla::init_without_watcher(cx, paths.clone());
            i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        });
        let mut registry = ProviderRegistry::new();
        registry.add(FakeFactory::default().with_provider(p));
        let store = Arc::new(MemoryStore::default());
        let st: Arc<dyn Store> = store.clone();
        let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
        cx.run_until_parked();
        (view, cx, store)
    }

    fn provider() -> Arc<FakeProvider> {
        let p = Arc::new(FakeProvider::new("w1", uid("u1")));
        let mut a = conv("C1", "general");
        a.latest = Some(domain::test_support::ts("1.000000"));
        let mut b = conv("C2", "random");
        b.latest = Some(domain::test_support::ts("9.000000"));
        p.add_conversation(a);
        p.add_conversation(b);
        p.add_member(member("u1", "Me"));
        p
    }

    fn redraw(cx: &mut gpui::VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    fn drag(cx: &mut gpui::VisualTestContext, from: &str, to: &str) {
        let at = |cx: &mut gpui::VisualTestContext, s: &str| {
            cx.debug_bounds(Box::leak(s.to_string().into_boxed_str()))
                .unwrap_or_else(|| panic!("{s} not drawn"))
                .center()
        };
        let (a, b) = (at(cx, from), at(cx, to));
        let none = gpui::Modifiers::none();
        cx.simulate_mouse_down(a, gpui::MouseButton::Left, none);
        cx.simulate_mouse_move(
            gpui::point(a.x, a.y + gpui::px(6.0)),
            gpui::MouseButton::Left,
            none,
        );
        redraw(cx);
        cx.simulate_mouse_move(b, gpui::MouseButton::Left, none);
        redraw(cx);
        cx.simulate_mouse_up(b, gpui::MouseButton::Left, none);
        redraw(cx);
    }

    /// The whole flow through the real window and host: Organise sidebar
    /// from the workspace menu, new sections from the field, rows and
    /// sections dragged into place, and the result read back after a
    /// restart (a fresh settings store).
    #[gpui::test]
    async fn organise_mode_creates_moves_and_reorders_through_the_host(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        std::fs::write(&paths.settings, r#"{ "locale": "en" }"#).unwrap();
        let p = provider();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        let (view, cx, _) = start(cx, &paths, p).await;
        cx.update(|window, _| window.activate_window());
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        let sidebar = view.read_with(cx, |v, _| v.sidebar().unwrap().clone());
        redraw(cx);
        // Organise sidebar, from the workspace menu.
        sidebar.update(cx, |_, cx| {
            cx.emit(components::SidebarEvent::WorkspaceMenu {
                position: gpui::point(gpui::px(100.0), gpui::px(60.0)),
            })
        });
        redraw(cx);
        let labels = view.read_with(cx, |v, cx| {
            v.notify_menu()
                .unwrap()
                .read(cx)
                .extra_labels()
                .into_iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
        });
        let ix = labels
            .iter()
            .position(|l| l == "Organise sidebar")
            .unwrap_or_else(|| panic!("no Organise sidebar: {labels:?}"));
        let b = cx
            .debug_bounds(Box::leak(format!("notify-extra-{ix}").into_boxed_str()))
            .expect("organise entry");
        cx.simulate_click(b.center(), gpui::Modifiers::none());
        redraw(cx);
        assert!(sidebar.read_with(cx, |s, _| s.organising()));
        let field = sidebar.read_with(cx, |s, _| s.new_section_input().unwrap().clone());
        let focused =
            cx.update(|w, cx| gpui::Focusable::focus_handle(field.read(cx), cx).is_focused(w));
        assert!(focused, "the New section field has the keyboard");
        // Type two names into the field; Enter creates each.
        cx.simulate_input("Focus");
        cx.simulate_keystrokes("enter");
        redraw(cx);
        cx.simulate_input("Clients");
        cx.simulate_keystrokes("enter");
        redraw(cx);
        let rows = |cx: &mut gpui::VisualTestContext| {
            headers_and_rows(&session.read_with(cx, SidebarSource::rows))
        };
        assert_eq!(
            rows(cx),
            ["#Focus", "#Clients", "#Channels", "general", "random"],
            "sections created from the field"
        );
        // A row dragged onto a section's header joins it.
        drag(cx, "sidebar-row-C1", "sidebar-section-custom-2");
        assert_eq!(
            rows(cx),
            ["#Focus", "#Clients", "general", "#Channels", "random"],
            "row moved by drag"
        );
        // A section dragged onto another takes its place.
        drag(cx, "sidebar-section-custom-2", "sidebar-section-custom-1");
        assert_eq!(
            rows(cx),
            ["#Clients", "general", "#Focus", "#Channels", "random"],
            "section reordered by drag"
        );
        // A row dragged onto Channels goes home.
        drag(cx, "sidebar-row-C1", "sidebar-section-channels");
        assert_eq!(
            rows(cx),
            ["#Clients", "#Focus", "#Channels", "general", "random"],
            "row moved back by drag"
        );
        // Restart: a fresh store reads the same order and membership.
        drag(cx, "sidebar-row-C2", "sidebar-section-custom-1");
        let store = SettingsStore::load(paths.clone());
        let got: Vec<(u32, String, Vec<String>)> = store
            .for_workspace(&ws)
            .sidebar
            .sections
            .into_iter()
            .map(|s| (s.id, s.name, s.conversations))
            .collect();
        assert_eq!(
            got,
            vec![
                (2, "Clients".to_string(), vec![]),
                (1, "Focus".to_string(), vec!["C2".to_string()]),
            ]
        );
    }

    /// The provider's futures need Tokio: a connect sync and a section edit
    /// must run them on the runtime, not on GPUI's executor ("there is no
    /// reactor running" took the app down).
    #[gpui::test]
    async fn section_sync_runs_provider_calls_on_the_tokio_runtime(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        cx.executor().allow_parking();
        cx.update(|cx| {
            parla::runtime::init_runtime(cx);
        });
        let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(
            domain::Capabilities {
                sidebar_sections: true,
                ..Default::default()
            },
        ));
        p.add_conversation(conv("C1", "general"));
        p.add_member(member("u1", "Me"));
        p.set_sections(vec![domain::RemoteSection {
            id: domain::RemoteSectionId("R1".into()),
            name: "Remote".into(),
            conversations: vec![cid("C1")],
        }]);
        p.set_needs_runtime(true);
        let ws = domain::ChatProvider::workspace(&*p).clone();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        // The runtime opens the session off the test executor: wait for it.
        let mut session = None;
        for _ in 0..200 {
            session = view.read_with(cx, |v, _| v.session().cloned());
            if session.is_some() {
                break;
            }
            cx.executor()
                .timer(std::time::Duration::from_millis(10))
                .await;
            cx.run_until_parked();
        }
        let session = session.expect("the session did not open");
        // The sections sync runs on connect.
        p.push_event(domain::ProviderEvent::Connected { reconnect: false });
        let names = |paths: &ConfigPaths| -> Vec<String> {
            SettingsStore::load(paths.clone())
                .for_workspace(&ws)
                .sidebar
                .sections
                .into_iter()
                .map(|s| s.name)
                .collect()
        };
        // Tokio's work lands on GPUI's executor later: wait for it, bounded.
        let wait = async |cx: &mut gpui::VisualTestContext, done: &dyn Fn() -> bool| {
            for _ in 0..400 {
                cx.run_until_parked();
                if done() {
                    return;
                }
                cx.executor()
                    .timer(std::time::Duration::from_millis(5))
                    .await;
            }
        };
        wait(cx, &|| names(&paths) == ["Remote"]).await;
        assert_eq!(names(&paths), ["Remote"], "the connect sync merged");
        session.update(cx, |s, cx| {
            s.section_op_now(
                components::SectionOp::Create {
                    name: "Focus".into(),
                },
                cx,
            )
        });
        wait(cx, &|| p.sections().len() == 2).await;
        let sent: Vec<String> = p.sections().into_iter().map(|s| s.name).collect();
        assert_eq!(sent, ["Remote", "Focus"], "the edit reached the provider");
    }

    #[gpui::test]
    async fn a_deleted_section_takes_its_fold_with_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = provider();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        let (view, cx, store) = start(cx, &paths, p).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        let op = |name: &str| components::SectionOp::Create { name: name.into() };
        session.update(cx, |s, cx| s.section_op_now(op("Focus"), cx));
        cx.run_until_parked();
        let folded = components::SidebarSection::Custom(1);
        session.update(cx, |s, cx| s.toggle_section_now(folded, cx));
        cx.run_until_parked();
        assert!(
            store
                .sidebar_collapsed(&ws)
                .await
                .unwrap()
                .contains("section:1")
        );
        session.update(cx, |s, cx| {
            s.section_op_now(components::SectionOp::Delete { id: 1 }, cx)
        });
        cx.run_until_parked();
        assert!(store.sidebar_collapsed(&ws).await.unwrap().is_empty());
        // A new section gets a fresh id (ids are never reused) and opens
        // unfolded.
        session.update(cx, |s, cx| s.section_op_now(op("Clients"), cx));
        cx.run_until_parked();
        let rows = session.read_with(cx, SidebarSource::rows);
        assert!(rows.iter().any(|r: &SidebarRow| matches!(
            r,
            SidebarRow::Header { section, collapsed: false, .. }
                if *section == components::SidebarSection::Custom(2)
        )));
    }

    #[gpui::test]
    async fn only_the_workspace_layer_is_copied_into_the_workspace_file(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        std::fs::write(
            &paths.settings,
            r#"{ "sidebar": { "sections": [{ "id": 7, "name": "Everywhere", "conversations": [] }] } }"#,
        )
        .unwrap();
        let p = provider();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        let (view, cx, _) = start(cx, &paths, p).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        session.update(cx, |s, cx| {
            s.section_op_now(
                components::SectionOp::Create {
                    name: "Mine".into(),
                },
                cx,
            )
        });
        cx.run_until_parked();
        let got = parla::sidebar_sections::workspace_sections(&paths, &ws);
        assert_eq!(
            got,
            vec![settings::CustomSection {
                id: 1,
                name: "Mine".into(),
                conversations: vec![],
                remote: None,
                dirty: false,
                edit_gen: 0,
            }]
        );
    }

    #[gpui::test]
    async fn popover_options_apply_to_the_rows_at_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        // A reload applies `locale`: pin English so the headers read the same.
        std::fs::write(&paths.settings, r#"{ "locale": "en" }"#).unwrap();
        let p = provider();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        let (view, cx, _) = start(cx, &paths, p).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        let rows = |cx: &mut gpui::VisualTestContext| {
            headers_and_rows(&session.read_with(cx, SidebarSource::rows))
        };
        assert_eq!(rows(cx), ["#Channels", "general", "random"]);
        session.update(cx, |s, cx| {
            s.sidebar_option_now(components::SidebarOption::Sort(SidebarSort::Recent), cx)
        });
        cx.run_until_parked();
        assert_eq!(rows(cx), ["#Channels", "random", "general"]);
        assert_eq!(
            session.read_with(cx, |s, cx| s.sidebar_options(cx)),
            (true, SidebarSort::Recent)
        );
        // A workspace file that sets the sort wins; the popover writes there.
        std::fs::create_dir_all(paths.workspace_file(&ws).parent().unwrap()).unwrap();
        std::fs::write(
            paths.workspace_file(&ws),
            r#"{ "sidebar": { "sort": "alphabetical" } }"#,
        )
        .unwrap();
        cx.update(|_, cx| {
            cx.global_mut::<SettingsStore>().note_workspace_changed();
            cx.refresh_windows();
        });
        session.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(
            session.read_with(cx, |s, cx| s.sidebar_options(cx)).1,
            SidebarSort::Alphabetical
        );
        session.update(cx, |s, cx| {
            s.sidebar_option_now(components::SidebarOption::Sort(SidebarSort::Recent), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            settings::layer_value(&paths.workspace_file(&ws), &["sidebar", "sort"]),
            Some(serde_json::json!("recent"))
        );
        assert_eq!(rows(cx), ["#Channels", "random", "general"]);
    }

    // ---- sync with a provider that keeps sections ------------------------

    use domain::test_support::Call;
    use domain::{
        Capabilities, ConversationId, ProviderEvent, RemoteSection, RemoteSectionId, SectionChange,
    };

    fn rid(s: &str) -> RemoteSectionId {
        RemoteSectionId(s.into())
    }

    fn remote(id: &str, name: &str, convs: &[&str]) -> RemoteSection {
        RemoteSection {
            id: rid(id),
            name: name.into(),
            conversations: convs.iter().map(|c| cid(c)).collect(),
        }
    }

    fn local(id: u32, name: &str, convs: &[&str], link: Option<&str>) -> settings::CustomSection {
        settings::CustomSection {
            id,
            name: name.into(),
            conversations: convs.iter().map(|c| c.to_string()).collect(),
            remote: link.map(String::from),
            dirty: false,
            edit_gen: 0,
        }
    }

    /// A provider that keeps sections.
    fn syncing() -> Arc<FakeProvider> {
        let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            sidebar_sections: true,
            ..Default::default()
        });
        p.add_conversation(conv("C1", "general"));
        p.add_conversation(conv("C2", "random"));
        p.add_member(member("u1", "Me"));
        Arc::new(p)
    }

    /// The sections in the file, without their edit counters.
    fn file(paths: &ConfigPaths, p: &FakeProvider) -> Vec<settings::CustomSection> {
        parla::sidebar_sections::workspace_sections(paths, domain::ChatProvider::workspace(p))
            .into_iter()
            .map(|s| settings::CustomSection { edit_gen: 0, ..s })
            .collect()
    }

    #[gpui::test]
    async fn connecting_merges_the_provider_sections_and_pushes_the_local_ones(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(
            &paths,
            &ws,
            &[
                local(1, "focus", &["C1"], None),
                local(2, "Mine", &["C2"], None),
            ],
        )
        .unwrap();
        p.set_sections(vec![
            remote("R1", "Focus", &["C2"]),
            remote("R2", "Other", &[]),
        ]);
        let (_view, cx, _) = start(cx, &paths, p.clone()).await;
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        // The provider wins: Focus (adopted, local id kept) holds C2 as it
        // says; Mine is kept after the provider's and pushed. C2 is in Focus
        // remotely, so Mine ends up empty.
        assert_eq!(
            file(&paths, &p),
            vec![
                local(1, "Focus", &["C2"], Some("R1")),
                local(3, "Other", &[], Some("R2")),
                local(2, "Mine", &[], Some("S1")),
            ]
        );
        assert_eq!(
            p.calls(),
            vec![Call::CreateSection {
                name: "Mine".into(),
                before: None
            }]
        );
        assert_eq!(p.sections().last().unwrap().name, "Mine");
        // A reconnect finds everything linked and sends nothing more.
        p.push_event(ProviderEvent::Connected { reconnect: true });
        cx.run_until_parked();
        assert_eq!(p.calls().len(), 1);
        assert_eq!(file(&paths, &p).len(), 3);
    }

    #[gpui::test]
    async fn edits_are_sent_to_the_provider_and_the_new_id_is_kept(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        let op = |o: components::SectionOp, cx: &mut gpui::VisualTestContext| {
            session.update(cx, |s, cx| s.section_op_now(o, cx));
            cx.run_until_parked();
        };
        let create = |n: &str| components::SectionOp::Create { name: n.into() };
        op(create("Focus"), cx);
        op(create("Clients"), cx);
        assert_eq!(
            file(&paths, &p),
            vec![
                local(1, "Focus", &[], Some("S1")),
                local(2, "Clients", &[], Some("S2")),
            ]
        );
        op(
            components::SectionOp::MoveConversation {
                conversation: "C1".into(),
                to: Some(1),
            },
            cx,
        );
        op(
            components::SectionOp::Rename {
                id: 2,
                name: "Customers".into(),
            },
            cx,
        );
        op(components::SectionOp::Reorder { id: 2, to: 0 }, cx);
        op(components::SectionOp::Delete { id: 1 }, cx);
        assert_eq!(
            p.calls(),
            vec![
                Call::CreateSection {
                    name: "Focus".into(),
                    before: None
                },
                Call::CreateSection {
                    name: "Clients".into(),
                    before: None
                },
                Call::MoveSectionConversation {
                    conversation: cid("C1"),
                    from: None,
                    to: Some(rid("S1"))
                },
                Call::RenameSection {
                    id: rid("S2"),
                    name: "Customers".into()
                },
                Call::MoveSection {
                    id: rid("S2"),
                    before: Some(rid("S1"))
                },
                Call::DeleteSection(rid("S1")),
            ]
        );
        assert_eq!(
            p.sections()
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["Customers"]
        );
        assert_eq!(
            file(&paths, &p),
            vec![local(2, "Customers", &[], Some("S2"))]
        );
    }

    #[gpui::test]
    async fn a_refused_call_leaves_the_local_edit(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        // The create is refused, and so is the sync that retries it.
        for _ in 0..2 {
            p.fail_next(
                domain::test_support::Op::Sections,
                domain::ProviderError::Network("down".into()),
            );
        }
        session.update(cx, |s, cx| {
            s.section_op_now(
                components::SectionOp::Create {
                    name: "Focus".into(),
                },
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(file(&paths, &p), vec![dirty_local(1, "Focus", &[], None)]);
        assert!(p.calls().is_empty());
    }

    #[gpui::test]
    async fn live_changes_from_the_provider_reach_the_file(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (_view, cx, _) = start(cx, &paths, p.clone()).await;
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        let change = |c: SectionChange, cx: &mut gpui::VisualTestContext| {
            p.push_event(ProviderEvent::SectionChanged(c));
            cx.run_until_parked();
        };
        change(
            SectionChange::Upserted {
                id: rid("R2"),
                name: "Clients".into(),
                before: Some(rid("R1")),
            },
            cx,
        );
        change(
            SectionChange::ConversationsAdded {
                id: rid("R1"),
                conversations: vec![ConversationId("C1".into())],
            },
            cx,
        );
        change(
            SectionChange::Upserted {
                id: rid("R1"),
                name: "Deep work".into(),
                before: None,
            },
            cx,
        );
        assert_eq!(
            file(&paths, &p),
            vec![
                local(2, "Clients", &[], Some("R2")),
                local(1, "Deep work", &["C1"], Some("R1")),
            ]
        );
        change(SectionChange::Deleted { id: rid("R2") }, cx);
        assert_eq!(file(&paths, &p).len(), 1);
        // Nothing of this went back to the provider.
        assert!(p.calls().is_empty());
    }

    #[gpui::test]
    async fn without_the_capability_sections_stay_local(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = provider();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.push_event(ProviderEvent::Connected { reconnect: false });
        session.update(cx, |s, cx| {
            s.section_op_now(
                components::SectionOp::Create {
                    name: "Focus".into(),
                },
                cx,
            )
        });
        p.push_event(ProviderEvent::SectionChanged(SectionChange::Deleted {
            id: rid("S1"),
        }));
        cx.run_until_parked();
        assert_eq!(file(&paths, &p), vec![local(1, "Focus", &[], None)]);
        assert!(p.calls().is_empty());
    }

    // ---- offline edits, ordering, races ------------------------------------

    use domain::test_support::Op;

    fn deleted(paths: &ConfigPaths, p: &FakeProvider) -> Vec<String> {
        parla::sidebar_sections::workspace_deleted(paths, domain::ChatProvider::workspace(p))
    }

    fn create(n: &str) -> components::SectionOp {
        components::SectionOp::Create { name: n.into() }
    }

    fn net() -> domain::ProviderError {
        domain::ProviderError::Network("down".into())
    }

    #[gpui::test]
    async fn offline_edits_of_linked_sections_are_sent_on_reconnect(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        p.set_sections(vec![
            remote("R1", "Focus", &[]),
            remote("R2", "Clients", &[]),
        ]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![
                local(1, "Focus", &[], Some("R1")),
                local(2, "Clients", &[], Some("R2"))
            ]
        );
        // Offline: the rename and the delete are refused, and so is the sync
        // that retries each.
        for _ in 0..4 {
            p.fail_next(Op::Sections, net());
        }
        session.update(cx, |s, cx| {
            s.section_op_now(
                components::SectionOp::Rename {
                    id: 1,
                    name: "Deep".into(),
                },
                cx,
            )
        });
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.section_op_now(components::SectionOp::Delete { id: 2 }, cx)
        });
        cx.run_until_parked();
        assert!(p.calls().is_empty());
        let f = file(&paths, &p);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].name.as_str(), f[0].dirty), ("Deep", true), "{f:?}");
        assert_eq!(deleted(&paths, &p), ["R2"]);
        // Back online: the provider gets them; nothing is reverted or revived.
        p.push_event(ProviderEvent::Connected { reconnect: true });
        cx.run_until_parked();
        assert_eq!(file(&paths, &p), vec![local(1, "Deep", &[], Some("R1"))]);
        assert!(deleted(&paths, &p).is_empty());
        assert_eq!(
            p.calls(),
            vec![
                Call::DeleteSection(rid("R2")),
                Call::RenameSection {
                    id: rid("R1"),
                    name: "Deep".into()
                },
            ]
        );
        assert_eq!(p.sections(), vec![remote("R1", "Deep", &[])]);
        // A third connect has nothing left to send.
        p.push_event(ProviderEvent::Connected { reconnect: true });
        cx.run_until_parked();
        assert_eq!(p.calls().len(), 2);
    }

    #[gpui::test]
    async fn edits_made_while_a_create_is_in_flight_follow_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        p.hold(Op::SectionCreate);
        session.update(cx, |s, cx| s.section_op_now(create("Focus"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.section_op_now(
                components::SectionOp::Rename {
                    id: 1,
                    name: "Deep".into(),
                },
                cx,
            );
            s.section_op_now(
                components::SectionOp::MoveConversation {
                    conversation: "C1".into(),
                    to: Some(1),
                },
                cx,
            );
        });
        cx.run_until_parked();
        // The provider's echo of the create, under the old name, arrives
        // before the answer: it must not add a second section.
        p.push_event(ProviderEvent::SectionChanged(SectionChange::Upserted {
            id: rid("S1"),
            name: "Focus".into(),
            before: None,
        }));
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![dirty_local(1, "Deep", &["C1"], None)]
        );
        p.release();
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Deep", &["C1"], Some("S1"))]
        );
        assert_eq!(
            p.calls(),
            vec![
                Call::CreateSection {
                    name: "Focus".into(),
                    before: None
                },
                Call::RenameSection {
                    id: rid("S1"),
                    name: "Deep".into()
                },
                Call::MoveSectionConversation {
                    conversation: cid("C1"),
                    from: None,
                    to: Some(rid("S1"))
                },
            ]
        );
        assert_eq!(p.sections().len(), 1);
    }

    #[gpui::test]
    async fn deleting_a_section_whose_create_is_in_flight_deletes_it_again(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        p.hold(Op::SectionCreate);
        session.update(cx, |s, cx| s.section_op_now(create("Focus"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.section_op_now(components::SectionOp::Delete { id: 1 }, cx)
        });
        cx.run_until_parked();
        // The answer lands for a section that is gone; the delete is refused,
        // and so is the sync that retries it.
        p.fail_next(Op::Sections, net());
        p.fail_next(Op::Sections, net());
        p.release();
        cx.run_until_parked();
        assert!(file(&paths, &p).is_empty());
        assert_eq!(
            deleted(&paths, &p),
            ["S1"],
            "kept until the provider agrees"
        );
        // Its echo does not bring it back.
        p.push_event(ProviderEvent::SectionChanged(SectionChange::Upserted {
            id: rid("S1"),
            name: "Focus".into(),
            before: None,
        }));
        cx.run_until_parked();
        assert!(file(&paths, &p).is_empty());
        // The next connect replays the delete.
        p.push_event(ProviderEvent::Connected { reconnect: true });
        cx.run_until_parked();
        assert!(deleted(&paths, &p).is_empty());
        assert!(p.sections().is_empty());
        assert!(file(&paths, &p).is_empty());
        assert_eq!(p.calls().last(), Some(&Call::DeleteSection(rid("S1"))));
    }

    #[gpui::test]
    async fn a_sync_while_one_runs_is_coalesced(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Mine", &[], None)]).unwrap();
        let (_view, cx, _) = start(cx, &paths, p.clone()).await;
        p.hold(Op::SectionCreate);
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        p.push_event(ProviderEvent::Connected { reconnect: true });
        p.push_event(ProviderEvent::Connected { reconnect: true });
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(
            p.calls(),
            vec![Call::CreateSection {
                name: "Mine".into(),
                before: None
            }],
            "one create, not one per connect"
        );
        assert_eq!(file(&paths, &p), vec![local(1, "Mine", &[], Some("S1"))]);
    }

    #[gpui::test]
    async fn a_push_sends_the_conversations_the_section_holds_when_it_is_linked(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Mine", &["C1"], None)]).unwrap();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.hold(Op::SectionCreate);
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        // Moved in while the create is in flight.
        session.update(cx, |s, cx| {
            s.section_op_now(
                components::SectionOp::MoveConversation {
                    conversation: "C2".into(),
                    to: Some(1),
                },
                cx,
            )
        });
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        let fill = |c: &str| Call::MoveSectionConversation {
            conversation: cid(c),
            from: None,
            to: Some(rid("S1")),
        };
        assert_eq!(
            p.calls(),
            vec![
                Call::CreateSection {
                    name: "Mine".into(),
                    before: None
                },
                fill("C1"),
                fill("C2"),
                // The queued move still runs: it is idempotent.
                fill("C2"),
            ]
        );
        assert_eq!(p.sections()[0].conversations, vec![cid("C1"), cid("C2")]);
        assert!(!file(&paths, &p)[0].dirty);
    }

    #[gpui::test]
    async fn an_empty_answer_is_a_list_like_any_other_and_a_failed_read_changes_nothing(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &["C1"], Some("R1"))]).unwrap();
        let (_view, cx, _) = start(cx, &paths, p.clone()).await;
        // A failed read never merges: nothing is removed or created.
        p.fail_next(Op::Sections, net());
        p.fail_next(Op::Sections, net());
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Focus", &["C1"], Some("R1"))]
        );
        assert!(p.calls().is_empty());
        // The provider answers with none: the provider wins, the clean
        // linked section is removed and nothing is created.
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        assert!(file(&paths, &p).is_empty());
        assert!(p.calls().is_empty());
    }

    #[gpui::test]
    async fn without_the_capability_a_linked_section_is_neither_sent_nor_changed(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = provider();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &["C1"], Some("R1"))]).unwrap();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.push_event(ProviderEvent::Connected { reconnect: false });
        // Live changes do not touch it.
        p.push_event(ProviderEvent::SectionChanged(SectionChange::Upserted {
            id: rid("R1"),
            name: "Theirs".into(),
            before: None,
        }));
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Focus", &["C1"], Some("R1"))]
        );
        // Edits are saved and sent nowhere, and nothing is marked or kept.
        for op in [
            components::SectionOp::Rename {
                id: 1,
                name: "Mine".into(),
            },
            components::SectionOp::MoveConversation {
                conversation: "C1".into(),
                to: None,
            },
            components::SectionOp::Delete { id: 1 },
        ] {
            session.update(cx, |s, cx| s.section_op_now(op, cx));
            cx.run_until_parked();
        }
        assert_eq!(
            p.section_attempts(),
            0,
            "no section call without the capability"
        );
        assert!(deleted(&paths, &p).is_empty());
        assert!(file(&paths, &p).is_empty());
    }

    // ---- local edits survive the provider's echoes and failures ----------

    fn dirty_local(
        id: u32,
        name: &str,
        convs: &[&str],
        link: Option<&str>,
    ) -> settings::CustomSection {
        settings::CustomSection {
            dirty: true,
            ..local(id, name, convs, link)
        }
    }

    fn rename(id: u32, name: &str) -> components::SectionOp {
        components::SectionOp::Rename {
            id,
            name: name.into(),
        }
    }

    fn put(id: u32, conversation: &str) -> components::SectionOp {
        components::SectionOp::MoveConversation {
            conversation: conversation.into(),
            to: Some(id),
        }
    }

    fn upsert(id: &str, name: &str, before: Option<&str>) -> ProviderEvent {
        ProviderEvent::SectionChanged(SectionChange::Upserted {
            id: rid(id),
            name: name.into(),
            before: before.map(rid),
        })
    }

    fn connect(p: &FakeProvider) {
        p.push_event(ProviderEvent::Connected { reconnect: true });
    }

    #[gpui::test]
    async fn a_stale_echo_of_an_earlier_rename_does_not_undo_a_later_one(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        p.echo_section_writes(true);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        p.hold(Op::Sections);
        session.update(cx, |s, cx| s.section_op_now(rename(1, "X"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.section_op_now(rename(1, "Y"), cx));
        cx.run_until_parked();
        // The echo of the first rename arrives after the second edit.
        p.push_event(upsert("R1", "X", None));
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(file(&paths, &p), vec![local(1, "Y", &[], Some("R1"))]);
        assert_eq!(p.sections(), vec![remote("R1", "Y", &[])]);
    }

    #[gpui::test]
    async fn a_stale_echo_of_an_earlier_reorder_does_not_undo_a_later_one(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(
            &paths,
            &ws,
            &[
                local(1, "A", &[], Some("R1")),
                local(2, "B", &[], Some("R2")),
                local(3, "C", &[], Some("R3")),
            ],
        )
        .unwrap();
        p.set_sections(vec![
            remote("R1", "A", &[]),
            remote("R2", "B", &[]),
            remote("R3", "C", &[]),
        ]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        p.hold(Op::Sections);
        let reorder = |to| components::SectionOp::Reorder { id: 1, to };
        session.update(cx, |s, cx| s.section_op_now(reorder(2), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.section_op_now(reorder(1), cx));
        cx.run_until_parked();
        // The echo of the first reorder (A last) arrives late.
        p.push_event(upsert("R1", "A", None));
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        let ids = |v: Vec<settings::CustomSection>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(file(&paths, &p)), [2, 1, 3]);
        let order: Vec<_> = p.sections().into_iter().map(|s| s.id.0).collect();
        assert_eq!(order, ["R2", "R1", "R3"]);
        assert!(file(&paths, &p).iter().all(|s| !s.dirty));
    }

    #[gpui::test]
    async fn a_failed_read_does_not_forget_what_failed_before(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        // The rename is refused, and the sync that follows cannot read.
        p.fail_next(Op::Sections, net());
        p.fail_next(Op::Sections, net());
        session.update(cx, |s, cx| s.section_op_now(rename(1, "Deep"), cx));
        cx.run_until_parked();
        connect(&p);
        cx.run_until_parked();
        // A later job succeeds for the same section.
        session.update(cx, |s, cx| s.section_op_now(put(1, "C1"), cx));
        cx.run_until_parked();
        connect(&p);
        cx.run_until_parked();
        assert_eq!(
            p.sections(),
            vec![remote("R1", "Deep", &["C1"])],
            "{:?}",
            p.calls()
        );
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Deep", &["C1"], Some("R1"))]
        );
    }

    #[gpui::test]
    async fn a_failure_followed_by_a_job_that_works_still_sends_the_rest(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        // The rename is refused and so is the one retry sync's read.
        p.fail_next(Op::Sections, net());
        p.fail_next(Op::Sections, net());
        session.update(cx, |s, cx| s.section_op_now(rename(1, "Deep"), cx));
        cx.run_until_parked();
        assert!(p.calls().is_empty());
        // A later job for the section works: the rename is still owed.
        session.update(cx, |s, cx| s.section_op_now(put(1, "C2"), cx));
        cx.run_until_parked();
        assert!(file(&paths, &p)[0].dirty, "{:?}", file(&paths, &p));
        connect(&p);
        cx.run_until_parked();
        assert_eq!(p.sections(), vec![remote("R1", "Deep", &["C2"])]);
        assert_eq!(
            p.calls(),
            vec![
                Call::MoveSectionConversation {
                    conversation: cid("C2"),
                    from: None,
                    to: Some(rid("R1"))
                },
                Call::RenameSection {
                    id: rid("R1"),
                    name: "Deep".into()
                },
            ]
        );
        assert!(!file(&paths, &p)[0].dirty);
    }

    #[gpui::test]
    async fn a_failed_dirty_push_is_not_forgotten_by_a_later_job(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[dirty_local(1, "Deep", &["C1"], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        // The read and the rename go through, the conversation is refused,
        // and so is the retry sync's read.
        p.fail_after(Op::Sections, 2, net());
        p.fail_next(Op::Sections, net());
        connect(&p);
        cx.run_until_parked();
        assert_eq!(p.sections(), vec![remote("R1", "Deep", &[])]);
        // A later job for the same section works.
        session.update(cx, |s, cx| s.section_op_now(put(1, "C2"), cx));
        cx.run_until_parked();
        connect(&p);
        cx.run_until_parked();
        let mut held = p.sections()[0].conversations.clone();
        held.sort();
        assert_eq!(held, vec![cid("C1"), cid("C2")], "{:?}", p.calls());
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Deep", &["C1", "C2"], Some("R1"))]
        );
    }

    #[gpui::test]
    async fn an_edit_made_during_a_push_is_kept_when_its_job_fails(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[dirty_local(1, "Deep", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        // The read is held; then the push is held once the read is let go.
        p.hold(Op::Sections);
        connect(&p);
        cx.run_until_parked();
        p.release();
        p.hold(Op::Sections);
        cx.run_until_parked();
        // The user edits while the push is in flight; its job and the retry
        // sync's read fail.
        p.fail_next(Op::Sections, net());
        p.fail_next(Op::Sections, net());
        session.update(cx, |s, cx| s.section_op_now(rename(1, "Deeper"), cx));
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        let f = file(&paths, &p);
        assert_eq!((f[0].name.as_str(), f[0].dirty), ("Deeper", true), "{f:?}");
        connect(&p);
        cx.run_until_parked();
        assert_eq!(p.sections(), vec![remote("R1", "Deeper", &[])]);
        assert_eq!(file(&paths, &p), vec![local(1, "Deeper", &[], Some("R1"))]);
    }

    #[gpui::test]
    async fn a_failed_move_after_a_create_keeps_the_conversation(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        p.hold(Op::SectionCreate);
        session.update(cx, |s, cx| s.section_op_now(create("Focus"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.section_op_now(put(1, "C1"), cx));
        cx.run_until_parked();
        // The move is refused, and so is the retry sync's read.
        p.fail_next(Op::Sections, net());
        p.fail_next(Op::Sections, net());
        p.release();
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p)[0].conversations,
            ["C1"],
            "{:?}",
            file(&paths, &p)
        );
        connect(&p);
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Focus", &["C1"], Some("S1"))]
        );
        assert_eq!(p.sections(), vec![remote("S1", "Focus", &["C1"])]);
    }

    #[gpui::test]
    async fn a_failed_fill_leaves_the_section_dirty_and_is_sent_next_time(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Mine", &["C1"], None)]).unwrap();
        let (_view, cx, _) = start(cx, &paths, p.clone()).await;
        // Read and create go through, the fill is refused, and so is the
        // retry sync's read.
        p.fail_after(Op::Sections, 2, net());
        p.fail_next(Op::Sections, net());
        connect(&p);
        cx.run_until_parked();
        let f = file(&paths, &p);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].remote.as_deref(), f[0].dirty), (Some("S1"), true));
        connect(&p);
        cx.run_until_parked();
        assert_eq!(
            p.calls(),
            vec![
                Call::CreateSection {
                    name: "Mine".into(),
                    before: None
                },
                Call::MoveSectionConversation {
                    conversation: cid("C1"),
                    from: None,
                    to: Some(rid("S1"))
                },
            ]
        );
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Mine", &["C1"], Some("S1"))]
        );
    }

    #[gpui::test]
    async fn an_empty_answer_removes_linked_sections_and_pushes_unlinked_ones(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(
            &paths,
            &ws,
            &[
                local(1, "Focus", &["C1"], Some("R1")),
                local(2, "Mine", &[], None),
            ],
        )
        .unwrap();
        let (_view, cx, _) = start(cx, &paths, p.clone()).await;
        connect(&p);
        cx.run_until_parked();
        connect(&p);
        cx.run_until_parked();
        assert_eq!(
            p.calls(),
            vec![Call::CreateSection {
                name: "Mine".into(),
                before: None
            }]
        );
        assert_eq!(file(&paths, &p), vec![local(2, "Mine", &[], Some("S1"))]);
    }

    #[gpui::test]
    async fn another_clients_new_section_during_our_create_is_applied(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        p.hold(Op::SectionCreate);
        session.update(cx, |s, cx| s.section_op_now(create("Focus"), cx));
        cx.run_until_parked();
        p.push_event(upsert("X9", "Theirs", None));
        cx.run_until_parked();
        // Our own create's echo is still not added twice.
        p.push_event(upsert("S1", "Focus", None));
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![
                local(1, "Focus", &[], Some("S1")),
                local(2, "Theirs", &[], Some("X9"))
            ]
        );
    }

    #[gpui::test]
    async fn a_create_answered_with_a_taken_id_merges_into_its_holder(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        p.hold(Op::SectionCreate);
        session.update(cx, |s, cx| s.section_op_now(create("Focus"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.section_op_now(put(1, "C1"), cx));
        cx.run_until_parked();
        // Another section already holds the id the create will answer with.
        p.push_event(upsert("S1", "Theirs", None));
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![local(2, "Theirs", &["C1"], Some("S1"))]
        );
        connect(&p);
        cx.run_until_parked();
        let creates = p
            .calls()
            .into_iter()
            .filter(|c| matches!(c, Call::CreateSection { .. }))
            .count();
        assert_eq!(creates, 1, "not created again on every connect");
    }

    #[gpui::test]
    async fn queued_jobs_run_before_a_sync_that_was_asked_for_meanwhile(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        p.hold(Op::Sections);
        session.update(cx, |s, cx| s.section_op_now(rename(1, "X"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.section_op_now(rename(1, "Y"), cx));
        cx.run_until_parked();
        connect(&p);
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        let rename_to = |n: &str| Call::RenameSection {
            id: rid("R1"),
            name: n.into(),
        };
        assert_eq!(p.calls(), vec![rename_to("X"), rename_to("Y")]);
        assert_eq!(file(&paths, &p), vec![local(1, "Y", &[], Some("R1"))]);
    }

    #[gpui::test]
    async fn a_conversation_put_in_taken_out_and_put_in_again_during_a_push_stays_in(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Mine", &["C1"], None)]).unwrap();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.hold(Op::SectionCreate);
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.section_op_now(put(1, "C2"), cx);
            s.section_op_now(
                components::SectionOp::MoveConversation {
                    conversation: "C2".into(),
                    to: None,
                },
                cx,
            );
            s.section_op_now(put(1, "C2"), cx);
        });
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(
            file(&paths, &p),
            vec![local(1, "Mine", &["C1", "C2"], Some("S1"))]
        );
        assert_eq!(p.sections()[0].conversations, vec![cid("C1"), cid("C2")]);
    }

    #[gpui::test]
    async fn a_section_id_is_never_reused_while_its_create_is_in_flight(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        p.hold(Op::SectionCreate);
        session.update(cx, |s, cx| s.section_op_now(create("Foo"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.section_op_now(components::SectionOp::Delete { id: 1 }, cx);
            s.section_op_now(create("Food"), cx);
        });
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        let names: Vec<_> = p.sections().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["Food"], "the provider's Foo was deleted");
        assert_eq!(file(&paths, &p), vec![local(2, "Food", &[], Some("S2"))]);
    }

    #[gpui::test]
    async fn a_live_change_ignored_while_a_job_runs_is_fetched_after_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        p.hold(Op::Sections);
        session.update(cx, |s, cx| s.section_op_now(rename(1, "X"), cx));
        cx.run_until_parked();
        // Another client adds C9 meanwhile.
        p.set_sections(vec![remote("R1", "X", &["C9"])]);
        p.push_event(ProviderEvent::SectionChanged(
            SectionChange::ConversationsAdded {
                id: rid("R1"),
                conversations: vec![cid("C9")],
            },
        ));
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(file(&paths, &p), vec![local(1, "X", &["C9"], Some("R1"))]);
    }

    #[gpui::test]
    async fn a_delete_job_whose_tombstone_a_sync_already_cleared_is_dropped(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        // A sync has read the provider's sections when the user deletes.
        p.hold(Op::Sections);
        connect(&p);
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.section_op_now(components::SectionOp::Delete { id: 1 }, cx)
        });
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        assert_eq!(p.calls(), vec![Call::DeleteSection(rid("R1"))]);
        // One read and one delete: the queued job is not sent again.
        assert_eq!(p.section_attempts(), 2);
        assert!(deleted(&paths, &p).is_empty());
        assert!(file(&paths, &p).is_empty());
    }

    #[gpui::test]
    async fn a_fill_leaves_the_section_dirty_while_a_queued_move_still_touches_it(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Mine", &["C1"], None)]).unwrap();
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        p.hold(Op::Sections);
        p.hold(Op::SectionCreate);
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
        // The read, then the create, then each fill call, one at a time.
        p.release_oldest();
        cx.run_until_parked();
        session.update(cx, |s, cx| s.section_op_now(put(1, "C2"), cx));
        cx.run_until_parked();
        for _ in 0..3 {
            p.release_oldest();
            cx.run_until_parked();
        }
        // The fill is done and the queued move waits for its answer: the
        // section is still waiting for that move.
        assert!(file(&paths, &p)[0].dirty);
        p.release();
        cx.run_until_parked();
        assert!(!file(&paths, &p)[0].dirty);
    }

    #[gpui::test]
    async fn a_live_adopt_of_a_queued_create_takes_the_providers_conversations(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (view, cx, _) = start(cx, &paths, p.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        connect(&p);
        cx.run_until_parked();
        // A rename is in flight; the create of "Work" waits behind it.
        p.hold(Op::Sections);
        session.update(cx, |s, cx| s.section_op_now(rename(1, "Home"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.section_op_now(create("Work"), cx));
        cx.run_until_parked();
        // Another client creates "Work" holding C1 and C2.
        p.set_sections(vec![
            remote("R1", "Home", &[]),
            remote("R9", "Work", &["C1", "C2"]),
        ]);
        p.push_event(upsert("R9", "Work", None));
        cx.run_until_parked();
        p.release();
        cx.run_until_parked();
        connect(&p);
        cx.run_until_parked();
        assert_eq!(
            p.sections(),
            vec![
                remote("R1", "Home", &[]),
                remote("R9", "Work", &["C1", "C2"])
            ]
        );
        let f = file(&paths, &p);
        assert_eq!(f[1], local(2, "Work", &["C1", "C2"], Some("R9")), "{f:?}");
    }

    #[gpui::test]
    async fn refetches_do_not_start_a_new_failure_burst(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        let p = syncing();
        let ws = domain::ChatProvider::workspace(&*p).clone();
        super::write_sections(&paths, &ws, &[dirty_local(1, "Focus", &[], Some("R1"))]).unwrap();
        p.set_sections(vec![remote("R1", "Focus", &[])]);
        let (_view, cx, _) = start(cx, &paths, p.clone()).await;
        let before = p.section_attempts();
        for _ in 0..12 {
            p.fail_next(Op::Sections, net());
        }
        p.hold(Op::Sections);
        connect(&p);
        cx.run_until_parked();
        // The first read fails and asks for one retry, which fails too.
        p.release_oldest();
        cx.run_until_parked();
        // Each ignored echo of the dirty section asks for a refetch, which
        // fails as well; none of them may earn another retry.
        for _ in 0..3 {
            p.push_event(upsert("R1", "Other", None));
            cx.run_until_parked();
            p.release_oldest();
            cx.run_until_parked();
        }
        p.release();
        cx.run_until_parked();
        assert_eq!(p.section_attempts() - before, 5);
    }
}
