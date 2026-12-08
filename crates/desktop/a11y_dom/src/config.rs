//! What the page hands the bridge before the window opens.

use std::cell::RefCell;
use std::rc::Rc;

/// The opt-in button and the remembered choice.
#[derive(Clone)]
pub struct Config {
    /// The visible name of the "Enable accessibility" button (already in the
    /// user's language).
    pub enable_label: String,
    /// What the hidden text input is called when the window has no title and
    /// the tree names nothing (already in the user's language).
    pub input_label: String,
    /// The user turned it on before (on a previous visit): start on, no button.
    pub remembered: bool,
    /// Called once when the user presses the button, so the page can remember it.
    pub on_enable: Rc<dyn Fn()>,
}

thread_local! {
    static CONFIG: RefCell<Option<Config>> = const { RefCell::new(None) };
}

/// Sets what the bridge uses when the window opens. Without it the button has
/// an English label and the choice is not remembered.
pub fn configure(config: Config) {
    CONFIG.with(|c| *c.borrow_mut() = Some(config));
}

/// The configuration set by [`configure`], or the defaults.
pub fn current() -> Config {
    CONFIG
        .with(|c| c.borrow().clone())
        .unwrap_or_else(|| Config {
            enable_label: "Enable accessibility".to_owned(),
            input_label: "Text input".to_owned(),
            remembered: false,
            on_enable: Rc::new(|| {}),
        })
}
