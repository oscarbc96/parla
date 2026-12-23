//! Menus whose own button toggles them.
//!
//! An open menu closes on a press outside it (`on_mouse_down_out`, which runs
//! in the capture phase of the mouse-down). When that press lands on the
//! menu's own button, the button's handler runs later in the same press (its
//! `on_mouse_down`) or on the mouse-up (its click) and would open the menu
//! again. A flag cleared with `window.defer` does not stop the click: the
//! deferred call runs before the mouse-up arrives.
//!
//! [`JustClosed`] remembers which menu the press closed until the next press
//! starts: the view's root clears it in `capture_any_mouse_down` (painted
//! before the menu, so it runs before the menu's press-outside), the menu's
//! press-outside marks it, and the button skips its toggle when it was its
//! own menu that closed.

/// Which menu the current press closed from outside. `K` names the menu when
/// a view has several (a person, a reminder, a picker); `()` when it has one.
#[derive(Debug)]
pub struct JustClosed<K = ()>(Option<K>);

impl<K> Default for JustClosed<K> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K: PartialEq> JustClosed<K> {
    /// A press outside closed menu `key`: call it from the menu's
    /// `on_mouse_down_out` when it closes the menu.
    pub fn closed(&mut self, key: K) {
        self.0 = Some(key);
    }

    /// For the button of menu `key`: true when this press closed that menu,
    /// so the button must leave it closed. Forgets the mark either way.
    pub fn take(&mut self, key: &K) -> bool {
        self.0.take().as_ref() == Some(key)
    }

    /// Whether a mark is waiting for its button or the next press.
    pub fn is_marked(&self) -> bool {
        self.0.is_some()
    }

    /// A new press started: call it from the view root's
    /// `capture_any_mouse_down`, so a mark from an earlier press that never
    /// reached a button does not swallow a later one.
    pub fn clear(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::JustClosed;

    #[test]
    fn only_the_closed_menus_button_is_skipped_and_only_once() {
        let mut j = JustClosed::default();
        j.closed(1);
        assert!(!j.take(&2));
        assert!(!j.take(&1), "a take forgets the mark");
        j.closed(1);
        assert!(j.take(&1));
        assert!(!j.take(&1));
        j.closed(1);
        j.clear();
        assert!(!j.take(&1));
    }
}
