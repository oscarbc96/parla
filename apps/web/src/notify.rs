//! Notifications and the tab title: the page seam. The decision is the shared
//! `domain::notify::decide` (see `session/notify.rs`); this is what shows its
//! answer. [`PageNotifier`] is what the app asks of the browser, so the host
//! tests run without one; `browser` (wasm only) is the real one, over the
//! `Notification` API and `document.title`.
//!
//! The permission is asked only from a click (the settings panel), never at
//! load. A refusal or a browser without notifications is quiet.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use domain::ConversationId;
use futures::channel::mpsc::UnboundedReceiver;
use futures::future::{FutureExt as _, LocalBoxFuture};
use gpui::{App, Global};

mod live;
pub use live::{ClickSink, LiveSet};

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
pub use browser::BrowserNotifier;

/// The product name in the tab title (not translated, like the page's own).
pub const APP_TITLE: &str = "Parla";

/// Whether the page may notify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Not asked yet.
    Default,
    Granted,
    /// Refused; only the browser's site settings can undo it.
    Denied,
    /// The browser has no notifications.
    Unsupported,
}

/// One notification to show, already in the user's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub title: String,
    pub body: String,
    /// One per conversation: a newer one replaces the older.
    pub conversation: ConversationId,
    pub silent: bool,
}

/// What the app asks of the browser.
pub trait PageNotifier {
    fn permission(&self) -> Permission;
    /// Asks the browser for the permission. Called from a click handler only;
    /// the answer comes back through the future.
    fn request_permission(&self) -> LocalBoxFuture<'static, Permission>;
    /// Shows `n`. A click on it focuses the tab and arrives on [`Self::clicks`].
    fn show(&self, n: &Shown);
    /// Closes the notifications still showing for the conversations `pick`
    /// accepts (read here or elsewhere).
    fn close_where(&self, pick: &dyn Fn(&ConversationId) -> bool);
    /// Closes every notification still showing (the session is over).
    fn clear(&self);
    /// Sets the tab title.
    fn set_title(&self, title: &str);
    /// The tab is visible and has the focus.
    fn tab_active(&self) -> bool;
    /// The conversations whose notification was clicked. A new call replaces
    /// the previous receiver (one session listens at a time).
    fn clicks(&self) -> UnboundedReceiver<ConversationId>;
}

/// The installed [`PageNotifier`]; without one the app notifies nothing.
#[derive(Clone)]
pub struct NotifierHandle(pub Rc<dyn PageNotifier>);

impl Global for NotifierHandle {}

/// Installs the page's notifier (before a session starts).
pub fn install(cx: &mut App, notifier: Rc<dyn PageNotifier>) {
    cx.set_global(NotifierHandle(notifier));
}

/// The installed notifier's permission; `None` without one.
pub fn permission(cx: &App) -> Option<Permission> {
    cx.try_global::<NotifierHandle>().map(|n| n.0.permission())
}

/// The tab title: the unread mention count like the dock badge, or the plain
/// name while notifications are paused (the paused badge carries no count).
pub fn tab_title(mentions: u32, paused: bool) -> String {
    if mentions > 0 && !paused {
        format!("({mentions}) {APP_TITLE}")
    } else {
        APP_TITLE.to_string()
    }
}

/// A [`PageNotifier`] in memory, for tests.
pub struct MemoryNotifier {
    permission: Cell<Permission>,
    /// What a request answers; granted unless set.
    answer: Cell<Permission>,
    requests: Cell<usize>,
    shown: RefCell<Vec<Shown>>,
    title: RefCell<Option<String>>,
    active: Cell<bool>,
    clicks: ClickSink,
}

impl MemoryNotifier {
    pub fn new(permission: Permission) -> Rc<Self> {
        Rc::new(Self {
            permission: Cell::new(permission),
            answer: Cell::new(Permission::Granted),
            requests: Cell::new(0),
            shown: RefCell::new(Vec::new()),
            title: RefCell::new(None),
            active: Cell::new(true),
            clicks: ClickSink::default(),
        })
    }

    pub fn shown(&self) -> Vec<Shown> {
        self.shown.borrow().clone()
    }

    pub fn title(&self) -> Option<String> {
        self.title.borrow().clone()
    }

    /// How many times the permission was asked for.
    pub fn requests(&self) -> usize {
        self.requests.get()
    }

    pub fn set_active(&self, active: bool) {
        self.active.set(active);
    }

    /// What the next permission request is answered with.
    pub fn answer_with(&self, p: Permission) {
        self.answer.set(p);
    }

    /// The user clicked the notification of `c`.
    pub fn click(&self, c: ConversationId) {
        self.clicks.send(c);
    }
}

impl PageNotifier for MemoryNotifier {
    fn permission(&self) -> Permission {
        self.permission.get()
    }

    fn request_permission(&self) -> LocalBoxFuture<'static, Permission> {
        self.requests.set(self.requests.get() + 1);
        let now = if self.permission.get() == Permission::Default {
            self.answer.get()
        } else {
            self.permission.get()
        };
        self.permission.set(now);
        async move { now }.boxed_local()
    }

    fn show(&self, n: &Shown) {
        let mut shown = self.shown.borrow_mut();
        shown.retain(|s| s.conversation != n.conversation);
        shown.push(n.clone());
    }

    fn close_where(&self, pick: &dyn Fn(&ConversationId) -> bool) {
        self.shown.borrow_mut().retain(|s| !pick(&s.conversation));
    }

    fn clear(&self) {
        self.shown.borrow_mut().clear();
    }

    fn set_title(&self, title: &str) {
        *self.title.borrow_mut() = Some(title.to_string());
    }

    fn tab_active(&self) -> bool {
        self.active.get()
    }

    fn clicks(&self) -> UnboundedReceiver<ConversationId> {
        self.clicks.listen()
    }
}
