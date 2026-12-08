//! The browser's notifier: the `Notification` API and `document.title`.
//! Nothing here polls: a click arrives through the notification's own event.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use domain::ConversationId;
use futures::channel::mpsc::UnboundedReceiver;
use futures::future::{FutureExt as _, LocalBoxFuture};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Notification, NotificationOptions, NotificationPermission};

use super::{ClickSink, LiveSet, PageNotifier, Permission, Shown};

/// Notifications kept alive with their handlers, one per conversation; past
/// this the oldest are closed (a bound, not a cache).
const MAX_LIVE: usize = 32;

type Handler = Closure<dyn FnMut()>;
type Live = Rc<RefCell<LiveSet<Entry>>>;

/// A notification with the handlers its events call.
struct Entry {
    notification: Notification,
    _on_click: Handler,
    _on_close: Handler,
}

impl Entry {
    /// Closes it without its handlers firing.
    fn dismiss(self) {
        self.notification.set_onclick(None);
        self.notification.set_onclose(None);
        self.notification.close();
    }
}

pub struct BrowserNotifier {
    live: Live,
    /// Read when a notification is clicked, not when it is shown: a session
    /// that restarted since still hears it.
    clicks: ClickSink,
}

impl Default for BrowserNotifier {
    fn default() -> Self {
        Self {
            live: Rc::new(RefCell::new(LiveSet::new(MAX_LIVE))),
            clicks: ClickSink::default(),
        }
    }
}

impl BrowserNotifier {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Safari without the home-screen app has no `Notification` at all, and
/// touching it would throw.
fn supported() -> bool {
    web_sys::window().is_some_and(|w| {
        js_sys::Reflect::has(&w, &JsValue::from_str("Notification")).unwrap_or(false)
    })
}

fn read() -> Permission {
    if !supported() {
        return Permission::Unsupported;
    }
    match Notification::permission() {
        NotificationPermission::Granted => Permission::Granted,
        NotificationPermission::Denied => Permission::Denied,
        _ => Permission::Default,
    }
}

impl PageNotifier for BrowserNotifier {
    fn permission(&self) -> Permission {
        read()
    }

    fn request_permission(&self) -> LocalBoxFuture<'static, Permission> {
        if read() != Permission::Default {
            let now = read();
            return async move { now }.boxed_local();
        }
        // The call happens now, inside the click; only the answer is awaited.
        let promise = Notification::request_permission();
        async move {
            if let Ok(promise) = promise {
                let _ = JsFuture::from(promise).await;
            }
            read()
        }
        .boxed_local()
    }

    fn show(&self, n: &Shown) {
        if read() != Permission::Granted {
            return;
        }
        let opts = NotificationOptions::new();
        opts.set_body(&n.body);
        opts.set_silent(Some(n.silent));
        // The tag makes a newer notification of a conversation replace the older.
        opts.set_tag(&n.conversation.0);
        let Ok(notification) = Notification::new_with_options(&n.title, &opts) else {
            return;
        };
        let conversation = n.conversation.clone();
        let serial = Rc::new(Cell::new(0u64));
        // The entry leaves the set after the event handler returned: a handler
        // must not free itself while it runs.
        let forget = {
            let (live, conversation, serial) =
                (self.live.clone(), conversation.clone(), serial.clone());
            move || {
                let (live, conversation, serial) =
                    (live.clone(), conversation.clone(), serial.get());
                wasm_bindgen_futures::spawn_local(async move {
                    let gone = live.borrow_mut().remove(&conversation, serial);
                    drop(gone);
                });
            }
        };
        let this = notification.clone();
        let sink = self.clicks.clone();
        let on_click: Handler = {
            let (conversation, forget) = (conversation.clone(), forget.clone());
            Closure::new(move || {
                if let Some(w) = web_sys::window() {
                    let _ = w.focus();
                }
                this.close();
                sink.send(conversation.clone());
                forget();
            })
        };
        let on_close: Handler = Closure::new(forget);
        notification.set_onclick(Some(on_click.as_ref().unchecked_ref()));
        notification.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        let (id, out) = self.live.borrow_mut().insert(
            conversation,
            Entry {
                notification,
                _on_click: on_click,
                _on_close: on_close,
            },
        );
        serial.set(id);
        for old in out {
            old.dismiss();
        }
    }

    fn close_where(&self, pick: &dyn Fn(&ConversationId) -> bool) {
        let gone = self.live.borrow_mut().take_where(pick);
        for e in gone {
            e.dismiss();
        }
    }

    fn clear(&self) {
        let gone = self.live.borrow_mut().take_all();
        for e in gone {
            e.dismiss();
        }
    }

    fn set_title(&self, title: &str) {
        if let Some(d) = web_sys::window().and_then(|w| w.document()) {
            d.set_title(title);
        }
    }

    fn tab_active(&self) -> bool {
        web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|d| !d.hidden() && d.has_focus().unwrap_or(false))
    }

    fn clicks(&self) -> UnboundedReceiver<ConversationId> {
        self.clicks.listen()
    }
}
