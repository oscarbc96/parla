//! The open conversation's views.

use super::*;

pub(super) struct Pane {
    pub(super) conversation: ConversationId,
    pub(super) timeline: Entity<Timeline<WebSession>>,
    pub(super) composer: Entity<Composer<WebSession>>,
    /// Draws nothing where the conversation has no live huddle.
    pub(super) huddles: Option<Entity<HuddleBar<WebSession>>>,
    pub(super) _subs: Vec<Subscription>,
}

impl Shell {
    /// Builds the pane of the selected conversation when it changed.
    pub(super) fn sync_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.session.read(cx).selected().cloned();
        if self.pane.as_ref().map(|p| &p.conversation) == selected.as_ref() {
            return;
        }
        // The dialog and the editor belong to the pane that is leaving.
        self.close_delete(false, window, cx);
        if let Some(old) = &self.pane {
            old.timeline
                .update(cx, |t, cx| t.set_inline_editor(None, cx));
        }
        let Some(c) = selected else {
            self.pane = None;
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
        let composer = cx.new(|cx| {
            let mut c = Composer::new(session.clone(), c.clone(), cx);
            // Edits happen in the timeline row.
            c.set_inline_edits(true);
            c
        });
        // Without a call port there is nothing to join: no bar, no timer.
        let huddles = session
            .read(cx)
            .has_port()
            .then(|| cx.new(|cx| HuddleBar::new(session.clone(), c.clone(), cx)));
        let mut subs = Vec::new();
        let (s, followed) = (session.clone(), timeline.clone());
        subs.push(cx.subscribe_in(
            &composer,
            window,
            move |this, composer, ev: &ComposerEvent, window, cx| match ev {
                ComposerEvent::Submit { body } => {
                    let c = composer.read(cx).conversation().clone();
                    s.update(cx, |s, cx| {
                        let text = s.encode(body);
                        s.send(c, text, cx)
                    });
                    followed.update(cx, |t, cx| t.follow_latest(cx));
                }
                // Up on an empty composer edits the last message in place.
                ComposerEvent::EditRequested { id, text } => {
                    this.start_edit(id.clone(), text, window, cx)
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
            timeline,
            composer,
            huddles,
            _subs: subs,
        });
        // The switcher's restore point was the old composer.
        self.close_switcher(window, cx);
        if self.overlay.is_none() && self.settings.is_none() {
            self.focus_pane(window, cx);
        }
        cx.notify();
    }
}
