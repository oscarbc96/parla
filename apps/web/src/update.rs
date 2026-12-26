//! A tab left open keeps running the old build. When the socket comes back (a
//! server update restarts it) the page is read again; if it names another module,
//! a toast offers a reload. Nothing polls and there is no timer. The reload
//! itself is the shell's (`shell::reload`), which loses nothing without saying.

use std::rc::Rc;

use gpui::{App, Context, Global, Task, WeakEntity};
use i18n::LocalizedText;

use crate::session::{SessionEvent, WebSession};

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
struct Offer {
    page: Rc<dyn AppPage>,
    /// The server runs another build.
    available: bool,
    /// The user was joining or in a call when last looked.
    in_call: bool,
}

impl Global for Offer {}

/// Installs the page (before a session starts). Without one nothing is checked.
pub fn install(cx: &mut App, page: Rc<dyn AppPage>) {
    cx.set_global(Offer {
        page,
        available: false,
        in_call: false,
    });
}

/// Offers a reload when the served page runs another build than this tab.
pub(crate) fn check(cx: &mut Context<WebSession>) {
    let Some(Offer { page, .. }) = cx.try_global::<Offer>().cloned() else {
        return;
    };
    let Some(running) = page.running() else {
        return;
    };
    let served = page.served(cx);
    cx.spawn(async move |session, cx| {
        let html = served.await;
        let Some(served) = html.as_deref().and_then(wasm_of) else {
            return;
        };
        if file_name(served) != file_name(&running) {
            session
                .update(cx, |s, cx| {
                    cx.global_mut::<Offer>().available = true;
                    // During a call the offer waits for its end.
                    if s.call_state().active().is_none() {
                        offer(cx.weak_entity(), cx);
                    }
                })
                .ok();
        }
    })
    .detach();
}

/// Withdraws the offer while a call is joining or running (a reload would drop
/// it) and makes it again when the call ends.
pub(crate) fn call_changed(s: &mut WebSession, cx: &mut Context<WebSession>) {
    let in_call = s.call_state().active().is_some();
    let Some(known) = cx.try_global::<Offer>() else {
        return;
    };
    if known.in_call == in_call {
        return;
    }
    let available = known.available;
    cx.global_mut::<Offer>().in_call = in_call;
    match (available, in_call) {
        (true, true) => withdraw(cx),
        (true, false) => offer(cx.weak_entity(), cx),
        (false, _) => {}
    }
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

/// Ids are spelled out as `LocalizedText::new` at each use: the catalog check
/// finds them that way.
fn text(message: LocalizedText, cx: &App) -> String {
    i18n::gpui::localizer(cx).text(&message).into_owned()
}

fn toast(cx: &App) -> components::Toast {
    components::Toast::new(
        components::ToastKind::Update,
        text(LocalizedText::new("web", "new-version"), cx),
    )
    .key(KEY)
    .persistent()
}

/// A button that asks the shell to reload.
fn ask(session: WeakEntity<WebSession>, anyway: bool) -> impl Fn(&mut App) {
    move |cx| {
        session
            .update(cx, |_, cx| cx.emit(SessionEvent::Reload { anyway }))
            .ok();
    }
}

fn offer(session: WeakEntity<WebSession>, cx: &mut App) {
    let t = toast(cx).primary_action(
        "new-version-reload",
        text(LocalizedText::new("web", "new-version-reload"), cx),
        ask(session, false),
    );
    components::Toasts::upsert(cx, t);
}

/// What a reload would discard, with the choice to do it or keep working.
pub(crate) fn warn(session: WeakEntity<WebSession>, unsent_text: bool, files: bool, cx: &mut App) {
    let detail = match (unsent_text, files) {
        (true, true) => LocalizedText::new("web", "new-version-loses-both"),
        (false, true) => LocalizedText::new("web", "new-version-loses-files"),
        _ => LocalizedText::new("web", "new-version-loses-text"),
    };
    let t = toast(cx)
        .detail(text(detail, cx))
        .primary_action(
            "new-version-anyway",
            text(LocalizedText::new("web", "new-version-anyway"), cx),
            ask(session, true),
        )
        .sticky_action(
            "new-version-keep",
            text(LocalizedText::new("web", "new-version-keep"), cx),
            withdraw,
        );
    components::Toasts::upsert(cx, t);
}

/// The draft could not be written: the page stays, and says so.
pub(crate) fn not_saved(session: WeakEntity<WebSession>, cx: &mut App) {
    let t = toast(cx)
        .detail(text(LocalizedText::new("web", "new-version-not-saved"), cx))
        .primary_action(
            "new-version-reload",
            text(LocalizedText::new("web", "new-version-reload"), cx),
            ask(session, false),
        );
    components::Toasts::upsert(cx, t);
}

pub(crate) fn withdraw(cx: &mut App) {
    components::Toasts::remove(cx, KEY);
}

pub(crate) fn reload(cx: &mut App) {
    if let Some(page) = cx.try_global::<Offer>().map(|o| o.page.clone()) {
        page.reload();
    }
}
