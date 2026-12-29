//! The dialog an app opens, through the app: its text links open like links in
//! messages.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, uid};
use domain::{Block, Form, FormField, FormFieldKind, FormId, Inline, ProviderEvent, Style};
use gpui::TestAppContext;
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn form() -> Form {
    Form {
        id: FormId("f1".into()),
        title: "Lunch".into(),
        submit: None,
        close: None,
        app_name: None,
        custom_emoji: vec![],
        literal_texts: vec![],
        fields: vec![FormField {
            block_id: "i".into(),
            action_id: "".into(),
            label: "".into(),
            optional: true,
            hint: None,
            kind: FormFieldKind::Info(vec![Block::Paragraph(vec![Inline::Link {
                url: "https://example.test/menu".into(),
                label: Some("See this week's menu".into()),
                style: Style::default(),
            }])]),
        }],
    }
}

#[gpui::test]
async fn clicking_a_link_in_an_app_dialog_opens_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    let p = Arc::new(p);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| {
        components::SidebarSource::open(s, cid("C1"), cx)
    });
    cx.run_until_parked();
    p.push_event(ProviderEvent::FormOpened(form()));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let body = cx.debug_bounds("app-form-body").expect("the dialog");
    cx.simulate_click(
        body.origin + gpui::point(gpui::px(8.0), gpui::px(8.0)),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.test/menu")
    );
}
