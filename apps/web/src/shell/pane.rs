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
    pub(super) fn sync_pane(&mut self, cx: &mut Context<Self>) {
        let selected = self.session.read(cx).selected().cloned();
        if self.pane.as_ref().map(|p| &p.conversation) == selected.as_ref() {
            return;
        }
        let Some(c) = selected else {
            self.pane = None;
            cx.notify();
            return;
        };
        let clock = settings::Settings::default().messages.clock;
        let session = self.session.clone();
        let timeline = cx.new(|cx| Timeline::new(session.clone(), c.clone(), clock, cx));
        let composer = cx.new(|cx| Composer::new(session.clone(), c.clone(), cx));
        // Without a call port there is nothing to join: no bar, no timer.
        let huddles = session
            .read(cx)
            .has_port()
            .then(|| cx.new(|cx| HuddleBar::new(session.clone(), c.clone(), cx)));
        let mut subs = Vec::new();
        let (s, followed) = (session.clone(), timeline.clone());
        subs.push(
            cx.subscribe(&composer, move |_, composer, ev: &ComposerEvent, cx| {
                if let ComposerEvent::Submit { body } = ev {
                    let c = composer.read(cx).conversation().clone();
                    s.update(cx, |s, cx| {
                        let text = s.encode(body);
                        s.send(c, text, cx)
                    });
                    followed.update(cx, |t, cx| t.follow_latest(cx));
                }
            }),
        );
        // Threads and delete confirmation arrive with their panels.
        subs.push(cx.subscribe(&timeline, |this, _, ev: &TimelineEvent, cx| {
            this.on_timeline_event(ev, cx)
        }));
        self.pane = Some(Pane {
            conversation: c.clone(),
            timeline,
            composer,
            huddles,
            _subs: subs,
        });
        cx.notify();
    }
}
