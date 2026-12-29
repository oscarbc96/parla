//! The thread beside the conversation: the shared thread panel in the side
//! slot. A reply count opens it and the keyboard goes to its composer;
//! Escape and the close button close it and the keyboard goes back to the
//! conversation's composer; changing conversation closes it.

use components::{ThreadPanel, ThreadPanelEvent, ThreadSource};
use domain::MessageId;
use gpui::{App, Focusable as _};

use super::*;

/// The open thread.
pub(super) struct ThreadPane {
    pub(super) panel: Entity<ThreadPanel<WebSession>>,
    _sub: Subscription,
}

impl Shell {
    /// The open thread's panel, if any.
    pub fn thread_panel(&self) -> Option<&Entity<ThreadPanel<WebSession>>> {
        self.thread.as_ref().map(|t| &t.panel)
    }

    /// Whether a dropped or pasted file would be staged now: files are on, the
    /// session is live, a conversation is open and no overlay (the switcher, a
    /// dialog) holds the keyboard. The image viewer does not count: it covers
    /// the timeline but the draft behind it still takes files, and says why
    /// one is refused inside it.
    pub fn accepts_files(&self, cx: &App) -> bool {
        let s = self.session.read(cx);
        s.can_attach()
            && s.selected().is_some()
            && (self.overlay.is_none() || self.viewer.is_some())
            && self.settings.is_none()
    }

    /// Files dropped on the window or pasted: staged on the draft of the
    /// composer that has the keyboard (the thread's while it does, the
    /// conversation's otherwise).
    pub fn attach_files(&mut self, files: Vec<crate::attach::PickedFile>, cx: &mut Context<Self>) {
        if !self.accepts_files(cx) {
            return;
        }
        let Some(c) = self.session.read(cx).selected().cloned() else {
            return;
        };
        let thread = self
            .thread
            .as_ref()
            .filter(|_| !self.keyboard_in_main)
            .map(|t| t.panel.read(cx).root().ts.clone());
        self.session
            .update(cx, |s, cx| s.stage_files(c, thread, files, cx));
    }

    /// The open thread's composer, where the keyboard goes while it is open.
    pub(super) fn thread_composer_focus(&self, cx: &App) -> Option<FocusHandle> {
        let t = self.thread.as_ref()?;
        Some(t.panel.read(cx).composer().read(cx).focus_handle(cx))
    }

    /// Shows the thread under `root` beside the conversation (one at a time)
    /// and gives its composer the keyboard. Without the provider's threads
    /// nothing opens.
    pub(super) fn open_thread(
        &mut self,
        root: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let allowed = {
            let s = self.session.read(cx);
            s.state().caps.threads
                && self
                    .pane
                    .as_ref()
                    .is_some_and(|p| p.conversation == root.conversation)
        };
        if !allowed {
            return;
        }
        // The side slot holds one panel: the attendee list or a search makes
        // room.
        self.drop_attendees(cx);
        self.drop_search(cx);
        if self
            .thread
            .as_ref()
            .is_some_and(|t| *t.panel.read(cx).root() == root)
        {
            self.focus_thread(window, cx);
            return;
        }
        self.drop_thread(cx);
        let clock = settings::Settings::default().messages.clock;
        let session = self.session.clone();
        let r = root.clone();
        let caps_files = self.session.read(cx).state().caps.files;
        let draft = self.session.read(cx).thread_draft(&root).cloned();
        let panel = cx.new(|cx| {
            let mut p = ThreadPanel::new(session, r, clock, cx);
            // A browser tab has no second window to pop it out to.
            p.set_can_pop_out(false);
            // Thumbnails show as they come, as in the web timeline.
            if caps_files {
                p.set_inline_images(settings::InlineImages::Always, cx);
            }
            p
        });
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, ev: &ThreadPanelEvent, window, cx| {
                if let ThreadPanelEvent::Close(_) = ev {
                    this.close_thread(window, cx);
                }
            },
        );
        // What was typed here before the thread closed comes back.
        if let Some(d) = draft {
            let composer = panel.read(cx).composer().clone();
            composer.update(cx, |c, cx| c.set_composed(&d, cx));
        }
        self.side = Some(panel.clone().into());
        self.thread = Some(ThreadPane { panel, _sub: sub });
        self.focus_thread(window, cx);
        cx.notify();
    }

    /// After a press inside the side slot: where it landed on no control the
    /// thread panel holds the focus, and the composer takes it back.
    pub(super) fn keep_thread_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &self.thread else {
            return;
        };
        if t.panel.read(cx).focus_handle(cx).is_focused(window) {
            self.focus_thread(window, cx);
        }
    }

    /// Remembers which of the two composers holds the keyboard now (neither:
    /// the last answer stands), for `focus_pane` to give it back there.
    pub(super) fn note_composer(&mut self, window: &Window, cx: &App) {
        if self
            .thread_composer_focus(cx)
            .is_some_and(|h| h.is_focused(window))
        {
            self.keyboard_in_main = false;
        } else if let Some(p) = &self.pane
            && p.composer.read(cx).focus_handle(cx).is_focused(window)
        {
            self.keyboard_in_main = true;
        }
    }

    fn focus_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keyboard_in_main = false;
        if let Some(h) = self.thread_composer_focus(cx) {
            window.focus(&h, cx);
        }
    }

    /// Closes the thread and gives the keyboard back to the conversation's
    /// composer; false where none was open.
    pub(super) fn close_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.drop_thread(cx) {
            return false;
        }
        if self.overlay.is_none() && self.settings.is_none() {
            self.focus_pane(window, cx);
        }
        true
    }

    /// Takes the thread down without touching the keyboard (the conversation
    /// it belonged to is going, and the new pane takes focus itself).
    pub(super) fn drop_thread(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.thread.take() else {
            return false;
        };
        let root = t.panel.read(cx).root().clone();
        // The unsent reply is kept (in memory) for the next time it opens.
        let composer = t.panel.read(cx).composer().clone();
        let text = composer.update(cx, |c, cx| c.release_draft(cx));
        self.side = None;
        self.session.update(cx, |s, cx| {
            s.set_thread_draft(root.clone(), text, cx);
            ThreadSource::close_thread(s, root, cx)
        });
        cx.notify();
        true
    }
}
