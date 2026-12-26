//! A tab left open keeps running the old build. When the socket comes back (a
//! server update restarts it) the page is read again; if it names another module,
//! a toast offers a reload. Nothing polls and there is no timer.

use std::rc::Rc;

use gpui::{App, Global, Task};

/// The toast's key: one offer at a time.
const KEY: &str = "new-version";

/// The page this tab was loaded from (the browser in the app, a fake in tests).
pub trait AppPage {
    /// The `parla-wasm` address of the build this tab runs.
    fn running(&self) -> Option<String>;
    /// The page as the server sends it now; `None` when it cannot be read.
    fn served(&self, cx: &mut App) -> Task<Option<String>>;
    /// Loads the page again.
    fn reload(&self);
}

#[derive(Clone)]
struct PageHandle(Rc<dyn AppPage>);

impl Global for PageHandle {}

/// Installs the page (before a session starts). Without one nothing is checked.
pub fn install(cx: &mut App, page: Rc<dyn AppPage>) {
    cx.set_global(PageHandle(page));
}

/// Offers a reload when the served page runs another build than this tab.
pub(crate) fn check(cx: &mut App) {
    let Some(PageHandle(page)) = cx.try_global::<PageHandle>().cloned() else {
        return;
    };
    let Some(running) = page.running() else {
        return;
    };
    let served = page.served(cx);
    cx.spawn(async move |cx| {
        let html = served.await;
        let Some(served) = html.as_deref().and_then(wasm_of) else {
            return;
        };
        if file_name(served) != file_name(&running) {
            cx.update(|cx| offer(page, cx));
        }
    })
    .detach();
}

/// The content of the page's `parla-wasm` meta.
fn wasm_of(html: &str) -> Option<&str> {
    let (_, rest) = html.split_once("name=\"parla-wasm\" content=\"")?;
    rest.split_once('"').map(|(value, _)| value)
}

/// Asset names carry the content hash; the path before them may be written
/// differently (a proxy prefix).
fn file_name(address: &str) -> &str {
    address.rsplit('/').next().unwrap_or(address)
}

fn offer(page: Rc<dyn AppPage>, cx: &mut App) {
    let l = i18n::gpui::localizer(cx);
    let title = l.text(&i18n::LocalizedText::new("web", "new-version"));
    let reload = l.text(&i18n::LocalizedText::new("web", "new-version-reload"));
    let toast = components::Toast::new(components::ToastKind::Update, title.into_owned())
        .key(KEY)
        .persistent()
        .primary_action("new-version-reload", reload.into_owned(), move |_| {
            page.reload()
        });
    components::Toasts::upsert(cx, toast);
}
