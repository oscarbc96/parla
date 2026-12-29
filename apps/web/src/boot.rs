//! The browser entry: reads the page's boot configuration, fetches the fonts,
//! opens the one window and hands it the root view. Nothing here polls: the
//! address bar and the colour scheme reach the app through events.

use gpui::{AppContext as _, WindowOptions};
use wasm_bindgen::prelude::*;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};

use std::rc::Rc;
use std::sync::Arc;

use domain::ChatProvider;

use crate::attach::{PickedFile, files_of_data_transfer, has_files};
use crate::device_store;
use crate::dom::{LocalStorage, MemoryStorage, SettingsStorage};
use crate::settings_state::SettingsState;
use crate::update::AppPage;
use crate::web_settings::settings_changed;
use crate::{BootConfig, Callback, Mode, Resume, RootEvent, Route, Started, Starter, WebRoot};

/// `sessionStorage` key the boot script leaves the OAuth answer's query in.
const CALLBACK_KEY: &str = "parla-callback";

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    spawn_local(async {
        if let Err(error) = run().await {
            fail(&format!("{error:?}"));
        }
    });
}

fn meta(document: &web_sys::Document, name: &str) -> Option<String> {
    let selector = format!("meta[name=\"{name}\"]");
    document
        .query_selector(&selector)
        .ok()
        .flatten()
        .and_then(|m| m.get_attribute("content"))
}

async fn fetch_bytes(window: &web_sys::Window, url: &str) -> Result<Vec<u8>, JsValue> {
    response_bytes(window.fetch_with_str(url), url).await
}

async fn response_bytes(request: js_sys::Promise, url: &str) -> Result<Vec<u8>, JsValue> {
    let response: web_sys::Response = JsFuture::from(request).await?.dyn_into()?;
    if !response.ok() {
        return Err(JsValue::from_str(&format!("{url}: {}", response.status())));
    }
    let buffer = JsFuture::from(response.array_buffer()?).await?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}

/// The OAuth answer the boot script stored, taken out of storage so it is read once.
fn take_callback(window: &web_sys::Window) -> Option<Callback> {
    let storage = window.session_storage().ok().flatten()?;
    let query = storage.get_item(CALLBACK_KEY).ok().flatten()?;
    let _ = storage.remove_item(CALLBACK_KEY);
    Callback::parse(&query)
}

async fn run() -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let origin = window.location().origin()?;
    let config = BootConfig::from_page(
        meta(&document, "parla-mode").as_deref(),
        &meta(&document, "parla-base").unwrap_or_default(),
        &origin,
    )
    .map_err(|e| JsValue::from_str(&format!("{e:?}")))?;
    if !config.loads_app() {
        return Ok(());
    }
    native_web::install_fetch();
    let flow = native_web::WebSignIn::new(
        &config.callback_url(),
        Arc::new(native_web::SessionStorage),
        Arc::new(native_web::BrowserNavigator),
        Arc::new(native_web::WebRuntime),
    );
    let initial = Route::from_fragment(&window.location().hash()?);
    // The answer holds a one-time code: only its kind is ever logged.
    // One is for a real app: the demo leaves it alone.
    let keeps = config.keeps_choices();
    let answer = keeps.then(|| take_callback(&window)).flatten();
    let refused = matches!(answer, Some(Callback::Denied { .. }));
    let resume = match config.mode {
        #[cfg(feature = "demo")]
        Mode::Demo => Resume::Demo,
        #[cfg(not(feature = "demo"))]
        Mode::Demo => return Err(JsValue::from_str("this build carries no demo")),
        _ => {
            let kept: Vec<String> = flow.accounts().into_iter().map(|a| a.workspace).collect();
            Resume::from_boot(answer, &config.callback_url(), &kept, &initial)
        }
    };
    if refused && matches!(resume, Resume::Kept(_)) {
        // A refusal nobody checked does not end a kept session; the sign-in
        // it answered is over either way, so its verifier goes.
        flow.clear_pending();
    }
    // Removing a database by name needs no open store: the root asks it
    // whenever a session ends.
    let eraser: device_store::Eraser = Rc::new(|name| {
        // The name holds the workspace, server and user: not logged.
        store_indexeddb::IdbStore::delete_database_detached_or(name, |e| {
            log::warn!("could not remove the device database: {e}");
        })
    });
    let starter: Starter = {
        let flow = flow.clone();
        Rc::new(move |ws, cx| {
            let flow = flow.clone();
            let executor = cx.background_executor().clone();
            cx.spawn(async move |cx| {
                let provider = flow.start(&ws, native_web::transport()).await?;
                let provider = provider as Arc<dyn ChatProvider>;
                // The call engine is a separate module, fetched on the first
                // join: installing the port costs nothing until then.
                let port = Rc::new(crate::call_module::ModulePort::new(provider.clone()));
                cx.update(|cx| port.follow_theme(cx));
                let port: crate::call::SharedPort = port;
                // The browser's own database; memory when it refuses it, takes
                // too long, or the tab holds no row naming it. The app starts
                // either way.
                let (store, kept) = match device_store::database_for(&flow.accounts(), &ws) {
                    Some(name) => {
                        let opener = async move {
                            store_indexeddb::IdbStore::open(&name, native::codec())
                                .await
                                .map(|s| Arc::new(s) as Arc<dyn store::Store>)
                        };
                        let timeout = executor.timer(device_store::OPEN_TIMEOUT);
                        let (store, kept) = device_store::open_store(opener, timeout, |e| {
                            store_indexeddb::is_unavailable(e) || store_indexeddb::is_blocked(e)
                        })
                        .await;
                        if kept == device_store::Kept::Device {
                            // After the open and detached: a slow prune costs
                            // space, never the copy.
                            let now = web_time::SystemTime::now()
                                .duration_since(web_time::UNIX_EPOCH)
                                .map_or(0, |d| d.as_secs());
                            executor
                                .spawn(device_store::prune_old(store.clone(), ws.clone(), now))
                                .detach();
                        }
                        (store, kept)
                    }
                    None => (
                        Arc::new(store::MemoryStore::default()) as Arc<dyn store::Store>,
                        device_store::Kept::Memory,
                    ),
                };
                Ok(Started {
                    provider,
                    encoder: native::encoder(),
                    parser: native::parser(),
                    port: Some(port),
                    store,
                    durable: kept == device_store::Kept::Device,
                })
            })
        })
    };

    #[cfg(feature = "demo")]
    let starter = if config.mode == Mode::Demo {
        let now = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        crate::demo::starter(now)
    } else {
        starter
    };

    // The text system starts without fonts: fetch them (in parallel) before
    // the window opens. The meta lists the hashed file names.
    let urls: Vec<String> = meta(&document, "parla-fonts")
        .unwrap_or_default()
        .split(',')
        .filter(|n| !n.is_empty())
        .map(|n| config.asset_url(n))
        .collect();
    let fonts = futures::future::try_join_all(urls.iter().map(|u| fetch_bytes(&window, u)))
        .await?
        .into_iter()
        .map(std::borrow::Cow::Owned)
        .collect::<Vec<_>>();

    let (routes_tx, mut routes_rx) = futures::channel::mpsc::unbounded::<Route>();
    let on_hash = Closure::<dyn FnMut()>::new({
        let window = window.clone();
        move || {
            if let Ok(hash) = window.location().hash() {
                let _ = routes_tx.unbounded_send(Route::from_fragment(&hash));
            }
        }
    });
    window.add_event_listener_with_callback("hashchange", on_hash.as_ref().unchecked_ref())?;
    on_hash.forget();

    // Another tab changed the settings: the browser tells this one through the
    // `storage` event (it never fires in the tab that wrote).
    let (settings_tx, mut settings_rx) = futures::channel::mpsc::unbounded::<()>();
    let on_storage =
        Closure::<dyn FnMut(web_sys::StorageEvent)>::new(move |e: web_sys::StorageEvent| {
            // Only this browser's `localStorage` holds the settings (the same
            // event also reports `sessionStorage` writes); `None` key: cleared.
            let local = e
                .storage_area()
                .zip(web_sys::window().and_then(|w| w.local_storage().ok().flatten()))
                .is_some_and(|(a, l)| a == l);
            if settings_changed(local, e.key().as_deref()) {
                let _ = settings_tx.unbounded_send(());
            }
        });
    window.add_event_listener_with_callback("storage", on_storage.as_ref().unchecked_ref())?;
    on_storage.forget();

    // Files dropped on the page or pasted from the clipboard. The page's own
    // default for a dropped file is to open it and leave the app, so a drag
    // of files is always claimed; the session decides whether to take them.
    let (files_tx, mut files_rx) = futures::channel::mpsc::unbounded::<Vec<PickedFile>>();
    let on_dragover = Closure::<dyn FnMut(web_sys::DragEvent)>::new(|e: web_sys::DragEvent| {
        if has_files(e.data_transfer()) {
            e.prevent_default();
        }
    });
    window.add_event_listener_with_callback("dragover", on_dragover.as_ref().unchecked_ref())?;
    on_dragover.forget();
    let on_drop = Closure::<dyn FnMut(web_sys::DragEvent)>::new({
        let tx = files_tx.clone();
        move |e: web_sys::DragEvent| {
            if has_files(e.data_transfer()) {
                e.prevent_default();
                let _ = tx.unbounded_send(files_of_data_transfer(e.data_transfer()));
            }
        }
    });
    window.add_event_listener_with_callback("drop", on_drop.as_ref().unchecked_ref())?;
    on_drop.forget();
    let on_paste =
        Closure::<dyn FnMut(web_sys::ClipboardEvent)>::new(move |e: web_sys::ClipboardEvent| {
            let data = e.clipboard_data();
            let has_text = data
                .as_ref()
                .and_then(|d| d.get_data("text/plain").ok())
                .is_some_and(|t| !t.is_empty());
            let files = files_of_data_transfer(data);
            // A clipboard with text pastes the text, the editor's own. Files
            // alone are claimed here, in the capture phase, so the editor's
            // own listener never reads the blob (it has no size check) and
            // never sees the paste twice; only while something can take them.
            if crate::attach::claims_paste(has_text, files.len(), crate::attach::accepting()) {
                e.prevent_default();
                e.stop_propagation();
                let _ = files_tx.unbounded_send(files);
            }
        });
    window.add_event_listener_with_callback_and_bool(
        "paste",
        on_paste.as_ref().unchecked_ref(),
        true,
    )?;
    on_paste.forget();

    // The build this tab runs and where its page is read again after a reconnect.
    let page = Rc::new(BrowserPage {
        url: config.base_path().to_owned(),
        wasm: meta(&document, "parla-wasm"),
    });

    gpui_platform::single_threaded_web().run(move |cx| {
        if let Err(error) = cx.text_system().add_fonts(fonts) {
            log::error!("could not load the fonts: {error:#}");
        }
        // The settings the browser kept: the theme and the language apply from the
        // first frame (the page's own storage; nothing leaves the browser).
        let storage: Rc<dyn SettingsStorage> = if keeps {
            Rc::new(LocalStorage)
        } else {
            Rc::new(MemoryStorage::default())
        };
        SettingsState::start(
            cx,
            storage,
            &[
                components::catalog(),
                ::media::catalog(),
                native::catalog(),
                crate::catalog(),
            ],
            None,
        );
        components::init(cx);
        configure_a11y(keeps, cx);
        crate::update::install(cx, page);
        crate::notify::install(cx, Rc::new(crate::notify::BrowserNotifier::new()));
        let opening = cx.open_window(WindowOptions::default(), move |window, cx| {
            window
                .observe_window_appearance(move |window, cx| {
                    SettingsState::follow_appearance(cx, window.appearance());
                })
                .detach();
            SettingsState::follow_appearance(cx, window.appearance());
            let root = cx.new(|cx| WebRoot::new(config, flow, starter, eraser, window, cx));
            root.update(cx, |root, cx| {
                root.set_route(initial, cx);
                root.resume(resume, cx);
            });
            cx.subscribe(&root, |_, event: &RootEvent, _| match event {
                RootEvent::Navigated(route) => set_fragment(route),
            })
            .detach();
            let weak = root.downgrade();
            let weak_root = root.downgrade();
            let weak_files = root.downgrade();
            cx.spawn(async move |cx| {
                use futures::StreamExt as _;
                while let Some(files) = files_rx.next().await {
                    if weak_files
                        .update(cx, |root, cx| root.attach_files(files, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            cx.spawn(async move |cx| {
                use futures::StreamExt as _;
                while settings_rx.next().await.is_some() {
                    if weak_root
                        .update(cx, |_, cx| SettingsState::reload(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            cx.spawn(async move |cx| {
                use futures::StreamExt as _;
                while let Some(route) = routes_rx.next().await {
                    if weak
                        .update(cx, |root, cx| root.set_route(route, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            root
        });
        // The window opens in a later turn.
        cx.spawn(async move |cx| match opening.await {
            Ok(_) => {
                cx.update(|cx| cx.activate(true));
                hide_loader();
            }
            Err(error) => {
                log::error!("could not open the window: {error:#}");
                fail("window");
            }
        })
        .detach();
    });
    Ok(())
}

/// The tab's own page, asked for past the HTTP cache: a static host's headers
/// must not hide an update.
struct BrowserPage {
    url: String,
    wasm: Option<String>,
}

impl AppPage for BrowserPage {
    fn running(&self) -> Option<String> {
        self.wasm.clone()
    }

    fn served(&self, cx: &mut gpui::App) -> gpui::Task<Option<String>> {
        let url = self.url.clone();
        cx.spawn(async move |_| {
            let window = web_sys::window()?;
            let init = web_sys::RequestInit::new();
            init.set_cache(web_sys::RequestCache::NoStore);
            let request = window.fetch_with_str_and_init(&url, &init);
            let bytes = response_bytes(request, &url).await.ok()?;
            String::from_utf8(bytes).ok()
        })
    }

    fn reload(&self) {
        if let Some(window) = web_sys::window() {
            let _ = window.location().reload();
        }
    }
}

/// Puts the open place in the address bar (a new history entry only when it differs).
fn set_fragment(route: &Route) {
    if let Some(window) = web_sys::window() {
        let location = window.location();
        let wanted = route.to_fragment();
        if location.hash().ok().as_deref() != Some(wanted.as_str()) {
            let _ = location.set_hash(&wanted);
        }
    }
}

/// The first frame is drawn: the loader goes.
fn hide_loader() {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("boot"))
    {
        el.remove();
    }
}

/// Tells the loader the app could not start (boot.js shows its own words).
fn fail(detail: &str) {
    log::error!("startup failed: {detail}");
    if let Some(window) = web_sys::window()
        && let Ok(event) = web_sys::Event::new("parla-failed")
    {
        let _ = window.dispatch_event(&event);
    }
}

/// Hands the accessibility bridge its button label (in the user's language) and
/// the remembered choice, before the window opens. The bridge stays off until
/// the user presses the button, or on a later visit when they did before
/// (`keeps`: the page remembers it).
fn configure_a11y(keeps: bool, cx: &gpui::App) {
    let storage = web_sys::window()
        .filter(|_| keeps)
        .and_then(|w| w.local_storage().ok().flatten());
    let stored = storage
        .as_ref()
        .and_then(|s| s.get_item(crate::a11y_pref::STORAGE_KEY).ok().flatten());
    let enable_label = i18n::gpui::localizer(cx)
        .text(&i18n::LocalizedText::new("web", "a11y-enable"))
        .into_owned();
    let input_label = i18n::gpui::localizer(cx)
        .text(&i18n::LocalizedText::new("web", "a11y-text-input"))
        .into_owned();
    a11y_dom::configure(a11y_dom::Config {
        enable_label,
        input_label,
        remembered: crate::a11y_pref::remembered(stored.as_deref()),
        on_enable: Rc::new(move || {
            if let Some(storage) = &storage {
                let _ = storage.set_item(crate::a11y_pref::STORAGE_KEY, crate::a11y_pref::ENABLED);
            }
        }),
    });
}
