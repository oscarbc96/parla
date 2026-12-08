//! Mirrors GPUI's accessibility tree into ARIA elements in the page, so a
//! screen reader can read the canvas app (web client design, 4.1).
//!
//! [`Mirror`] is the pure core: a [`accesskit::TreeUpdate`] in, a list of DOM
//! [`Op`]s out, tested on the host. [`Backend`] runs the operations against a
//! page; the browser implementation is the wasm-only `web` module, which the
//! patched `gpui-fast-web` window drives (`third_party/gpui/patches`).
//!
//! The bridge starts off: a browser cannot tell that a screen reader is
//! running, and building the tree every frame costs. The page shows an
//! "Enable accessibility" button first in the DOM; [`configure`] gives it its
//! label and a remembered choice.
//!
//! Known limits: there is no way back once the bridge is on (no
//! deactivation; a reload with the choice cleared turns it off); every frame
//! whose tree changed rebuilds the views in O(n) of the tree size; and the
//! button's label is read once when the window opens, so a language switch
//! before the button is pressed leaves it stale.

mod backend;
mod config;
mod mirror;
pub mod roles;
mod view;

#[cfg(target_arch = "wasm32")]
mod web;

pub use backend::{Backend, Table, apply};
pub use config::{Config, configure, current};
pub use mirror::{INPUT_ATTRS, Mirror, Op};
pub use view::{Announce, Id, Rect, Tag, View};
#[cfg(target_arch = "wasm32")]
pub use web::{Callbacks, KeySource, WebA11y, in_mirror, route_key};
