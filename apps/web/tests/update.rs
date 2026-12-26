//! A new build on the server: looked for when the socket comes back, offered as a
//! toast with Reload.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use domain::ProviderEvent;
use domain::test_support::FakeProvider;
use gpui::{App, Modifiers, Task, TestAppContext, VisualTestContext};
use native_web::MemoryKeyValue;
use parla_web::update::{self, AppPage};
use parla_web::{BootConfig, Resume, WebRoot};
use settings::WorkspaceKey;

use crate::support::{fake, flow, no_eraser, starter};

const INDEX: &str = include_str!("../web/index.html");

/// The page the server sends for a build whose module is `wasm`.
fn index(wasm: &str) -> String {
    INDEX.replace("@PATH@", "/app/").replace("@WASM@", wasm)
}

struct Page {
    served: Option<String>,
    fetches: Cell<u32>,
    reloads: Cell<u32>,
}

impl AppPage for Page {
    fn running(&self) -> Option<String> {
        Some("/app/assets/parla-aaaa.wasm".into())
    }
    fn served(&self, _: &mut App) -> Task<Option<String>> {
        self.fetches.set(self.fetches.get() + 1);
        Task::ready(self.served.clone())
    }
    fn reload(&self) {
        self.reloads.set(self.reloads.get() + 1);
    }
}

fn shell(
    cx: &mut TestAppContext,
    served: Option<String>,
) -> (Rc<Page>, Arc<FakeProvider>, &mut VisualTestContext) {
    let page = Rc::new(Page {
        served,
        fetches: Cell::new(0),
        reloads: Cell::new(0),
    });
    let installed = page.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        i18n::gpui::add_catalog(cx, native::catalog());
        update::install(cx, installed);
    });
    let provider = fake();
    let kv = Arc::new(MemoryKeyValue::default());
    let config = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "https://chat.example.com",
    )
    .unwrap();
    let (flow, starter) = (flow(kv), starter(Ok(provider.clone())));
    let (root, cx) = cx
        .add_window_view(|window, cx| WebRoot::new(config, flow, starter, no_eraser(), window, cx));
    root.update(cx, |r, cx| {
        r.resume(Resume::Kept(WorkspaceKey::new("fake", "w1")), cx)
    });
    cx.run_until_parked();
    (page, provider, cx)
}

fn reconnect(provider: &FakeProvider, cx: &mut VisualTestContext) {
    provider.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    provider.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
}

fn offered(cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| {
        components::Toasts::stacks(cx)
            .iter()
            .flat_map(|s| s.read(cx).visible())
            .filter(|t| t.key.as_deref() == Some("new-version"))
            .count()
    })
}

#[gpui::test]
fn a_new_build_after_a_reconnect_is_offered_once_and_reload_loads_it(cx: &mut TestAppContext) {
    let (page, provider, cx) = shell(cx, Some(index("parla-bbbb.wasm")));
    assert_eq!(page.fetches.get(), 0, "nothing looks before a reconnect");
    reconnect(&provider, cx);
    reconnect(&provider, cx);
    assert_eq!(offered(cx), 1);
    let reload = cx
        .debug_bounds("new-version-reload")
        .expect("the Reload button is drawn");
    cx.simulate_click(reload.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(page.reloads.get(), 1);
}

#[gpui::test]
fn the_same_build_offers_nothing(cx: &mut TestAppContext) {
    let (page, provider, cx) = shell(cx, Some(index("parla-aaaa.wasm")));
    reconnect(&provider, cx);
    assert_eq!(page.fetches.get(), 1);
    assert_eq!(offered(cx), 0);
}

#[gpui::test]
fn an_unreadable_answer_offers_nothing(cx: &mut TestAppContext) {
    for served in [None, Some("<html>a proxy error page</html>".to_string())] {
        let (_, provider, cx) = shell(cx, served);
        reconnect(&provider, cx);
        assert_eq!(offered(cx), 0);
    }
}
