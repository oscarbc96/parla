//! The open conversation's views.

use super::*;

pub(super) struct Pane {
    pub(super) conversation: ConversationId,
    /// The composer has shown the saved draft (it can then be cleared on
    /// purpose). Until then an empty composer says nothing about the draft.
    pub(super) shown_draft: bool,
    pub(super) timeline: Entity<Timeline<WebSession>>,
    pub(super) composer: Entity<Composer<WebSession>>,
    /// Draws nothing where the conversation has no live live_call.
    pub(super) live_calls: Option<Entity<LiveCallBar<WebSession>>>,
    pub(super) _subs: Vec<Subscription>,
}

impl Shell {
    /// Builds the pane of the selected conversation when it changed.
    pub(super) fn sync_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.session.read(cx).selected().cloned();
        if self.pane.as_ref().map(|p| &p.conversation) == selected.as_ref() {
            self.restore_late_draft(cx);
            return;
        }
        // The thread belongs to the conversation that is leaving.
        self.drop_thread(cx);
        // The viewer shows the old conversation's images: it closes, and the
        // keyboard goes to the new conversation's composer (the handle it
        // would give back to may be gone with the old pane).
        if self.viewer.is_some() {
            self.drop_viewer(cx);
            self.overlay = None;
            self.restore_focus = None;
            self.with_window(cx, |s, window, cx| s.focus_composer(window, cx));
        }
        // The dialog and the editor belong to the pane that is leaving.
        self.close_delete(false, window, cx);
        if let Some(old) = &self.pane {
            old.timeline.update(cx, |t, cx| t.set_editing(None, cx));
        }
        // What was typed stays with the conversation that is being left. A
        // blank composer that never showed the saved draft (it had not
        // arrived) must not delete it.
        if let Some(old) = self.pane.take() {
            let text = old.composer.update(cx, |c, cx| c.release_draft(cx));
            if old.shown_draft || !text.text.trim().is_empty() {
                self.session
                    .update(cx, |s, cx| s.set_draft(&old.conversation, text, cx));
            }
        }
        let Some(c) = selected else {
            // The switcher's restore point was the dropped composer.
            self.close_switcher(window, cx);
            if self.overlay.is_none() && self.settings.is_none() {
                self.focus_pane(window, cx);
            }
            cx.notify();
            return;
        };
        let clock = settings::Settings::default().messages.clock;
        let session = self.session.clone();
        let timeline = cx.new(|cx| Timeline::new(session.clone(), c.clone(), clock, cx));
        // A link to a message of this server opens in the app, others in a
        // new tab.
        let shell = cx.weak_entity();
        timeline.update(cx, |t, _| {
            t.set_open_url(std::rc::Rc::new(move |url, _, cx| {
                let ours = shell
                    .update(cx, |s, cx| s.open_link(&url, cx))
                    .unwrap_or(false);
                if !ours {
                    cx.open_url(&url);
                }
            }));
        });
        // Thumbnails show as they come: the web client has no setting for it yet.
        if session.read(cx).state().caps.files {
            timeline.update(cx, |t, cx| {
                t.set_inline_images(settings::InlineImages::Always, cx)
            });
        }
        let composer = cx.new(|cx| {
            let mut c = Composer::new(session.clone(), c.clone(), cx);
            // The browser app has no filesystem to stage files in, whatever
            // features the build was unified with: files are staged as bytes
            // in memory through the session's own chooser (see `attach`).
            c.clear_upload_dir(cx);
            c
        });
        let shown_draft = session.read(cx).draft(&c).is_some_and(|d| {
            composer.update(cx, |comp, cx| comp.set_composed(&d, cx));
            true
        });
        // Without a call port there is nothing to join: no bar, no timer.
        let live_calls = session
            .read(cx)
            .has_port()
            .then(|| cx.new(|cx| LiveCallBar::new(session.clone(), c.clone(), cx)));
        let mut subs = Vec::new();
        let (s, followed) = (session.clone(), timeline.clone());
        subs.push(cx.subscribe_in(
            &composer,
            window,
            move |_, composer, ev: &ComposerEvent, _, cx| match ev {
                ComposerEvent::Submit { body } => {
                    let c = composer.read(cx).conversation().clone();
                    s.update(cx, |s, cx| {
                        let text = s.encode(body);
                        s.send(c, text, cx)
                    });
                    followed.update(cx, |t, cx| t.follow_latest(cx));
                }
                ComposerEvent::SubmitEdit { id, body } => {
                    s.update(cx, |s, cx| {
                        let text = s.encode(body);
                        components::TimelineSource::edit(s, id.clone(), text, cx)
                    });
                }
                // The message being edited is marked and scrolled into view.
                ComposerEvent::EditingChanged(id) => {
                    followed.update(cx, |t, cx| t.set_editing(id.clone(), cx));
                }
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &timeline,
            window,
            |this, _, ev: &TimelineEvent, window, cx| this.on_timeline_event(ev, window, cx),
        ));
        self.pane = Some(Pane {
            conversation: c.clone(),
            shown_draft,
            timeline,
            composer,
            live_calls,
            _subs: subs,
        });
        // The switcher's restore point was the old composer.
        self.close_switcher(window, cx);
        if self.overlay.is_none() && self.settings.is_none() {
            self.focus_pane(window, cx);
        }
        cx.notify();
    }

    /// The saved drafts arrived after the conversation opened: its composer
    /// gets its draft, unless the user already typed something.
    fn restore_late_draft(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self.pane.as_mut().filter(|p| !p.shown_draft) else {
            return;
        };
        let Some(d) = self.session.read(cx).draft(&pane.conversation) else {
            return;
        };
        if !pane.composer.read(cx).text(cx).is_empty() {
            return;
        }
        pane.composer.update(cx, |c, cx| c.set_composed(&d, cx));
        pane.shown_draft = true;
    }
}
