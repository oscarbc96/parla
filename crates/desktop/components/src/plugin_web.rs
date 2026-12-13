//! The body of a plugin panel or window that shows a web page.
//!
//! The page is drawn by a native surface the host provides (a child web view
//! on macOS) behind the small [`WebSurface`] trait, so this crate links no web
//! engine and tests use a fake. The surface is made lazily on the first paint
//! of the body (it needs the window), follows the body's bounds on every paint
//! (layout and resize, no timers) and is dropped with the body, with the
//! panel's window change or when the panel closes.
//!
//! A native view sits above everything GPUI draws, so it is hidden while the
//! panel is not the one on show, while a host overlay is open and while the
//! header's menu is open.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Window};

/// What the host draws a page with. Every call is on the UI thread.
pub trait WebSurface {
    /// Moves and sizes the surface; `bounds` are in logical window pixels.
    fn set_bounds(&self, bounds: Bounds<Pixels>);
    /// Shows or hides the surface.
    fn set_visible(&self, visible: bool);
    /// Loads `url` in the surface.
    fn load_url(&self, url: &str);
}

/// Makes the surface for the page at `url` in `window`, or `None` when it
/// cannot (the body stays empty and is not retried until the next
/// [`WebBody::release`]).
pub type WebFactory = Rc<dyn Fn(&str, &mut Window, &mut App) -> Option<Box<dyn WebSurface>>>;

struct Inner {
    url: String,
    factory: WebFactory,
    surface: Option<Box<dyn WebSurface>>,
    failed: bool,
    bounds: Option<Bounds<Pixels>>,
    /// Whether this panel is the one on show (the right column shows one).
    shown: bool,
    /// A host overlay (a dialog, a menu, the switcher) is open.
    covered: bool,
    /// The header's More menu is open.
    menu_open: bool,
}

impl Inner {
    fn visible(&self) -> bool {
        self.shown
            && !self.covered
            && !self.menu_open
            && self
                .bounds
                .is_some_and(|b| b.size.width > Pixels::ZERO && b.size.height > Pixels::ZERO)
    }

    fn apply_visibility(&self) {
        if let Some(surface) = &self.surface {
            surface.set_visible(self.visible());
        }
    }
}

/// The shared state of one page body. Cloning shares it.
#[derive(Clone)]
pub struct WebBody(Rc<RefCell<Inner>>);

impl WebBody {
    pub fn new(url: impl Into<String>, factory: WebFactory) -> Self {
        Self(Rc::new(RefCell::new(Inner {
            url: url.into(),
            factory,
            surface: None,
            failed: false,
            bounds: None,
            shown: true,
            covered: false,
            menu_open: false,
        })))
    }

    /// The page the body shows (or will show once its surface exists).
    pub fn url(&self) -> String {
        self.0.borrow().url.clone()
    }

    /// Whether a surface exists now.
    pub fn has_surface(&self) -> bool {
        self.0.borrow().surface.is_some()
    }

    /// Whether the surface is shown right now.
    pub fn is_visible(&self) -> bool {
        let inner = self.0.borrow();
        inner.surface.is_some() && inner.visible()
    }

    /// Loads `url`; before the surface exists it is the page it opens with.
    pub fn navigate(&self, url: &str) {
        let mut inner = self.0.borrow_mut();
        inner.url = url.to_owned();
        if let Some(surface) = &inner.surface {
            surface.load_url(url);
        }
    }

    /// Whether this panel is the one on show.
    pub fn set_shown(&self, shown: bool) {
        let mut inner = self.0.borrow_mut();
        if inner.shown != shown {
            inner.shown = shown;
            inner.apply_visibility();
        }
    }

    /// A host overlay is open (or closed again).
    pub fn set_covered(&self, covered: bool) {
        let mut inner = self.0.borrow_mut();
        if inner.covered != covered {
            inner.covered = covered;
            inner.apply_visibility();
        }
    }

    /// The header's More menu opened or closed.
    pub fn set_menu_open(&self, open: bool) {
        let mut inner = self.0.borrow_mut();
        if inner.menu_open != open {
            inner.menu_open = open;
            inner.apply_visibility();
        }
    }

    /// Drops the surface (its memory goes back); the next paint makes a new
    /// one, in whichever window then draws the body.
    pub fn release(&self) {
        let mut inner = self.0.borrow_mut();
        inner.surface = None;
        inner.failed = false;
        inner.bounds = None;
    }

    /// The body was painted at `bounds`: makes the surface the first time
    /// and keeps it on the bounds.
    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let (factory, url, make) = {
            let inner = self.0.borrow();
            (
                inner.factory.clone(),
                inner.url.clone(),
                inner.surface.is_none() && !inner.failed,
            )
        };
        // The factory runs with no borrow held.
        let made = make.then(|| factory(&url, window, cx));
        let mut inner = self.0.borrow_mut();
        if let Some(made) = made {
            match made {
                Some(surface) => inner.surface = Some(surface),
                None => inner.failed = true,
            }
        }
        let moved = inner.bounds != Some(bounds);
        inner.bounds = Some(bounds);
        if let Some(surface) = &inner.surface {
            if moved || make {
                surface.set_bounds(bounds);
                surface.set_visible(inner.visible());
            }
        }
    }
}
