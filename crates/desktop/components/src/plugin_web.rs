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
//! panel is not the one on show, while a host overlay is open and while a
//! `components::popover::Popover` (the header's menu among them) is open.
//! Overlays built another way (the timeline and composer pickers, the call
//! bar, the submenu menus) are not tracked and may sit behind the page.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Window, WindowId};

/// What the host draws a page with. Every call is on the UI thread.
pub trait WebSurface {
    /// Moves and sizes the surface; `bounds` are in logical window pixels.
    fn set_bounds(&self, bounds: Bounds<Pixels>);
    /// Shows or hides the surface.
    fn set_visible(&self, visible: bool);
    /// Loads `url` in the surface.
    fn load_url(&self, url: &str);
    /// Gives the surface the keyboard, where it can take it.
    fn focus(&self) {}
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
    /// A `components::popover::Popover` is open in the window (set at paint).
    menu_open: bool,
    /// The app is locked: its cover is up and nothing may float above it.
    locked: bool,
    /// The window the surface was made in; it alone paints and syncs it.
    owner: Option<WindowId>,
    /// The panel moved to a window of its own that has not bound the body
    /// yet: no window may make a surface until it does.
    held: bool,
}

impl Inner {
    fn visible(&self) -> bool {
        self.shown
            && !self.covered
            && !self.menu_open
            && !self.locked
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
            locked: false,
            owner: None,
            held: false,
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

    /// Gives the page the keyboard, once it is shown.
    pub fn focus(&self) {
        let inner = self.0.borrow();
        if let (Some(surface), true) = (&inner.surface, inner.visible()) {
            surface.focus();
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

    /// A popover opened or closed in the window (paint sets it too).
    pub fn set_menu_open(&self, open: bool) {
        let mut inner = self.0.borrow_mut();
        if inner.menu_open != open {
            inner.menu_open = open;
            inner.apply_visibility();
        }
    }

    /// The app is locked (or unlocked again): a locked app shows no page.
    pub fn set_locked(&self, locked: bool) {
        let mut inner = self.0.borrow_mut();
        if inner.locked != locked {
            inner.locked = locked;
            inner.apply_visibility();
        }
    }

    /// The window the surface was made in, if any window has painted it.
    pub fn owner(&self) -> Option<WindowId> {
        self.0.borrow().owner
    }

    /// Hands the body to `window` (the pop-out window of its panel): the
    /// next paint there makes the surface, and no other window may.
    pub fn bind(&self, window: WindowId) {
        let mut inner = self.0.borrow_mut();
        inner.owner = Some(window);
        inner.held = false;
    }

    /// The panel left for a window of its own: the surface goes and no
    /// window makes another until [`Self::bind`] names the new one.
    pub fn hold(&self) {
        self.release();
        let mut inner = self.0.borrow_mut();
        inner.owner = None;
        inner.held = true;
        // An overlay of the window it left says nothing about the new one.
        inner.covered = false;
    }

    /// What `window`'s render says about the body: `docked` when the panel is
    /// the one in that window's right column, `covered` when an overlay of
    /// that window is up. A body another window owns is left alone, and a
    /// body this window owns but no longer docks is hidden.
    pub fn sync_docked(&self, window: WindowId, docked: bool, covered: bool) {
        let mut inner = self.0.borrow_mut();
        if inner.owner.is_some_and(|owner| owner != window) {
            return;
        }
        if !docked && inner.owner != Some(window) {
            return;
        }
        let changed = inner.shown != docked || inner.covered != covered;
        inner.shown = docked;
        inner.covered = covered;
        if changed {
            inner.apply_visibility();
        }
    }

    /// The panel is docked again (its window never opened or closed): the
    /// surface goes and the next window to draw the body, the docked one,
    /// may make its own.
    pub fn unhold(&self) {
        self.release();
        self.0.borrow_mut().held = false;
    }

    /// Drops the surface (its memory goes back); the next paint makes a new
    /// one, in whichever window then draws the body.
    pub fn release(&self) {
        let mut inner = self.0.borrow_mut();
        inner.surface = None;
        inner.failed = false;
        inner.bounds = None;
        if !inner.held {
            inner.owner = None;
        }
    }

    /// The body was painted at `bounds`: makes the surface the first time
    /// and keeps it on the bounds.
    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let id = window.window_handle().window_id();
        // Only a paint that makes the surface clones the url and the factory.
        let (made_with, make) = {
            let mut inner = self.0.borrow_mut();
            // A surface belongs to the window it was made in.
            if inner.held || inner.owner.is_some_and(|owner| owner != id) {
                return;
            }
            inner.owner = Some(id);
            let make = inner.surface.is_none() && !inner.failed;
            (
                make.then(|| (inner.factory.clone(), inner.url.clone())),
                make,
            )
        };
        // The factory runs with no borrow held.
        let made = made_with.map(|(factory, url)| factory(&url, window, cx));
        let mut inner = self.0.borrow_mut();
        if let Some(made) = made {
            match made {
                Some(surface) => inner.surface = Some(surface),
                None => inner.failed = true,
            }
        }
        // Any `components::popover::Popover` open in this window floats above
        // the page: the page hides while one is (the panel repaints when the
        // count moves, see `PluginPanel::new`). Overlays that do not use
        // `Popover` (the timeline and composer pickers, the call bar, the
        // submenu menus) are not counted here.
        let popovers = crate::popover::OpenPopovers::any_in(id, cx);
        let covered_changed = inner.menu_open != popovers;
        inner.menu_open = popovers;
        let moved = inner.bounds != Some(bounds);
        inner.bounds = Some(bounds);
        if let Some(surface) = &inner.surface
            && (moved || make)
        {
            surface.set_bounds(bounds);
            surface.set_visible(inner.visible());
        } else if covered_changed {
            inner.apply_visibility();
        }
    }
}
