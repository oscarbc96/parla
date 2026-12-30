//! Search: the shared panel in the side slot (one panel at a time, so it
//! replaces an open thread). Cmd+Shift+F (Ctrl+Shift+F elsewhere, the
//! desktop's shortcut) or the sidebar's Search button opens it, Escape and
//! its close button close it. Choosing a hit shows its conversation scrolled
//! to the message (the address follows) and closes the panel. Without the
//! provider's server search there is no entry.

use components::{SearchPanel, SearchPanelEvent};
use domain::{ConversationId, MessageId, UserId};
use gpui::{App, Focusable as _};

use super::*;

/// The open search.
pub(super) struct SearchPane {
    panel: Entity<SearchPanel<WebSession>>,
    _sub: Subscription,
    /// The sidebar button opened it, so closing returns the keyboard there.
    from_button: bool,
}

impl Shell {
    /// The open search panel, if any.
    pub fn search_panel(&self) -> Option<&Entity<SearchPanel<WebSession>>> {
        self.search.as_ref().map(|s| &s.panel)
    }

    /// Whether the provider can be searched (the entry is offered).
    pub(super) fn can_search(&self, cx: &App) -> bool {
        use components::SearchSource as _;
        self.session.read(cx).remote_search()
    }

    /// Cmd+Shift+F (Ctrl+Shift+F elsewhere): opens the search, or closes it;
    /// whether it did (the browser keeps the key when it did not).
    pub(super) fn search_shortcut(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &ev.keystroke;
        if k.key != "f" || !k.modifiers.secondary(cx) || !k.modifiers.shift || k.modifiers.alt {
            return false;
        }
        self.toggle_search(false, window, cx)
    }

    /// Opens the search, or closes it; false where it cannot open (another
    /// dialog has the window, the list is not known, the provider cannot search).
    pub(super) fn toggle_search(
        &mut self,
        from_button: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.search.is_some() {
            self.close_search(window, cx);
            return true;
        }
        if self.overlay.is_some()
            || self.settings.is_some()
            || !self.session.read(cx).ready()
            || !self.can_search(cx)
        {
            return false;
        }
        // The side slot holds one panel.
        self.drop_thread(cx);
        self.drop_attendees(cx);
        let session = self.session.clone();
        let panel = cx.new(|cx| {
            let mut p = SearchPanel::new(session, cx);
            // The slot has no room for the context pane.
            p.set_context_width(None);
            p
        });
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, ev: &SearchPanelEvent, window, cx| match ev {
                SearchPanelEvent::Open(id) => this.open_hit(id.clone(), window, cx),
                SearchPanelEvent::OpenConversation(c) => this.open_found(c.clone(), window, cx),
                SearchPanelEvent::OpenPerson(u) => this.open_person(u.clone(), window, cx),
                // No panes: the host never asks for split clicks.
                SearchPanelEvent::OpenInSplit(_) => {}
                SearchPanelEvent::Close => {
                    this.close_search(window, cx);
                }
            },
        );
        let focus = panel.read(cx).focus_handle(cx);
        self.side = Some(panel.clone().into());
        self.search = Some(SearchPane {
            panel,
            _sub: sub,
            from_button,
        });
        window.focus(&focus, cx);
        cx.notify();
        true
    }

    /// Closes the search and gives the keyboard back: to the Search button
    /// when it opened the panel, else to the conversation.
    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let to_button = self.search.as_ref().is_some_and(|s| s.from_button);
        if !self.drop_search(cx) {
            return false;
        }
        if self.overlay.is_none() && self.settings.is_none() {
            if to_button {
                window.focus(&self.search_button, cx);
            } else {
                self.focus_pane(window, cx);
            }
        }
        true
    }

    /// Closes the search for a destination: the keyboard goes to the
    /// conversation shown.
    fn close_search_to_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drop_search(cx) && self.overlay.is_none() && self.settings.is_none() {
            self.focus_pane(window, cx);
        }
    }

    /// Takes the search down without touching the keyboard.
    pub(super) fn drop_search(&mut self, cx: &mut Context<Self>) -> bool {
        if self.search.take().is_none() {
            return false;
        }
        self.side = None;
        // The next opening starts empty: no old hit to open, no old note.
        self.session.update(cx, |s, cx| {
            s.drop_search();
            cx.notify();
        });
        cx.notify();
        true
    }

    /// Shows the hit's conversation with the message brought into view and
    /// highlighted; the address names the message.
    fn open_hit(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        // A conversation the list does not have has no place to open: the
        // panel stays.
        if !self.session.read(cx).knows(&id.conversation) {
            return;
        }
        self.close_search_to_pane(window, cx);
        self.opened_at = Some(id.clone());
        self.session.update(cx, |s, cx| s.open_at(id, cx));
    }

    /// Opens a conversation of the list; the server's others have no place
    /// to open in the browser app.
    fn open_found(&mut self, c: ConversationId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session.read(cx).knows(&c) {
            return;
        }
        self.close_search_to_pane(window, cx);
        self.session.update(cx, |s, cx| s.open(c, cx));
    }

    /// Opens the direct message with a person, which the session asks the
    /// provider for when there is none yet; nothing where it cannot.
    fn open_person(&mut self, u: UserId, window: &mut Window, cx: &mut Context<Self>) {
        let opened = self.session.update(cx, |s, cx| s.open_direct(u, cx));
        if opened {
            self.close_search_to_pane(window, cx);
        }
    }
}
