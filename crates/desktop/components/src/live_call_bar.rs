//! The live call bar above the timeline: who is in the conversation's live
//! live call, how long ago it started, and Join. Where no live call runs it draws
//! nothing; a live call starts from the header's Live call button. The duration label refreshes
//! once a minute through one one-shot timer that exists only while the bar is
//! painted with a live call (no polling, nothing while idle).

use std::time::Duration;

use domain::{ConversationId, LiveCall, Member, UserId};
use gpui::{
    App, Context, Entity, IntoElement, Render, SharedString, Subscription, Task, Window, div,
    prelude::*,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::badge::initials;
use crate::call_motion::{Marks, Roster, arrive, leave, quiet, resize, slide_down};
use crate::sidebar::best_name;

/// Most avatars the bar shows before "+N".
pub const MAX_AVATARS: usize = 5;
/// How often the "started N min ago" label refreshes while painted.
const TICK: Duration = Duration::from_secs(60);

/// What the bar needs from the session, so `components` does not depend on `parla`.
pub trait LiveCallSource {
    /// The live call of `c`, if any.
    fn live_call(&self, c: &ConversationId) -> Option<&LiveCall>;
    fn self_user(&self) -> Option<&UserId>;
    fn member(&self, u: &UserId) -> Option<&Member>;
    /// Opens the live call of `c` per the call settings.
    fn join_live_call(&mut self, c: ConversationId, cx: &mut App);
    /// Starts a live call in `c` where none runs (joins it where one does).
    fn start_live_call(&mut self, c: ConversationId, cx: &mut App) {
        self.join_live_call(c, cx);
    }
    /// The provider has live calls, so one can be started where none runs.
    fn can_start_live_call(&self) -> bool {
        false
    }
    /// The running call is this conversation's live call.
    fn in_call_here(&self, _c: &ConversationId, _cx: &App) -> bool {
        false
    }
    /// This conversation's live call is the one the app's call pill shows, so
    /// it draws no strip of its own above the timeline.
    fn call_in_pill(&self, _c: &ConversationId, _cx: &App) -> bool {
        false
    }
}

/// What the conversation's Live call button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveCallAction {
    /// No live call runs here.
    Start,
    /// A live call runs and the user is not in it.
    Join,
}

impl LiveCallAction {
    /// The button label.
    pub fn label(self, l: &i18n::Localizer) -> String {
        match self {
            Self::Start => t!(l, "live-call-bar-start").into_owned(),
            Self::Join => t!(l, "live-call-bar-join").into_owned(),
        }
    }
}

/// One participant avatar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Avatar {
    /// The participant's user id.
    pub id: SharedString,
    pub name: SharedString,
    pub initials: SharedString,
}

/// The bar as it is painted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarView {
    pub avatars: Vec<Avatar>,
    /// Participants beyond [`MAX_AVATARS`].
    pub more: usize,
    /// "Started 12 min ago".
    pub started: String,
    /// Join is offered (the user is not in the live call already).
    pub can_join: bool,
    /// Shown instead of Join when the user is in the live call elsewhere.
    pub note: Option<String>,
}

pub struct LiveCallBar<S: LiveCallSource + 'static> {
    session: Entity<S>,
    conversation: ConversationId,
    tick: Option<Task<()>>,
    /// Whether a call was drawn last time (`None`: nothing painted yet), so
    /// only one that starts while you look slides in.
    was_live: Option<bool>,
    entrance: Marks<()>,
    /// The bar drawn now slid in: it keeps the sliding wrapper.
    slides: bool,
    roster: Roster<Avatar>,
    _sub: Subscription,
}

/// The Live call button for `c`: Start where no live call runs, Join where one does;
/// none while the conversation's call is open here or the user is already in
/// the live call. The header's Live call button and the bar's Join use this check.
pub fn live_call_action<S: LiveCallSource>(
    s: &S,
    c: &ConversationId,
    cx: &App,
) -> Option<LiveCallAction> {
    if s.in_call_here(c, cx) {
        return None;
    }
    match s.live_call(c) {
        Some(h) => {
            let me_in = s.self_user().is_some_and(|me| h.participants.contains(me));
            (!me_in).then_some(LiveCallAction::Join)
        }
        None => s.can_start_live_call().then_some(LiveCallAction::Start),
    }
}

impl<S: LiveCallSource + 'static> LiveCallBar<S> {
    pub fn new(session: Entity<S>, conversation: ConversationId, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&session, |_, _, cx| cx.notify());
        Self {
            session,
            conversation,
            tick: None,
            was_live: None,
            entrance: Marks::default(),
            slides: false,
            roster: Roster::default(),
            _sub: sub,
        }
    }

    /// Shows another conversation's live call.
    pub fn set_conversation(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if self.conversation != c {
            self.conversation = c;
            self.tick = None;
            self.was_live = None;
            self.entrance.clear();
            self.slides = false;
            self.roster.reset();
            cx.notify();
        }
    }

    /// The bar's content; `None` when the conversation has no live call, or
    /// its call is the running one the app's pill already shows.
    pub fn view(&self, cx: &App) -> Option<BarView> {
        let s = self.session.read(cx);
        if s.call_in_pill(&self.conversation, cx) {
            return None;
        }
        let h = s.live_call(&self.conversation)?;
        let l = i18n::Translate::localizer(cx);
        let me_in = s.self_user().is_some_and(|me| h.participants.contains(me));
        let avatars = h
            .participants
            .iter()
            .take(MAX_AVATARS)
            .map(|u| {
                let name = s
                    .member(u)
                    .and_then(best_name)
                    .map(|n| n.to_string())
                    .unwrap_or_default();
                Avatar {
                    id: SharedString::from(u.0.clone()),
                    initials: SharedString::from(initials(&name)),
                    name: SharedString::from(name),
                }
            })
            .collect();
        let minutes = (crate::now_secs(cx) - h.started).max(0) / 60;
        let started = match minutes {
            0 => t!(l, "live-call-bar-started-now").into_owned(),
            1..=59 => t!(l, "live-call-bar-started-minutes", minutes = minutes).into_owned(),
            _ => t!(l, "live-call-bar-started-hours", hours = minutes / 60).into_owned(),
        };
        Some(BarView {
            avatars,
            more: h.participants.len().saturating_sub(MAX_AVATARS),
            started,
            can_join: !me_in && !s.in_call_here(&self.conversation, cx),
            note: (me_in && !s.in_call_here(&self.conversation, cx))
                .then(|| t!(l, "live-call-bar-self-in").into_owned()),
        })
    }

    /// [`live_call_action`] for this conversation: Start where no live call runs
    /// (offered by the header, not the bar), Join where one does.
    pub fn action(&self, cx: &App) -> Option<LiveCallAction> {
        live_call_action(self.session.read(cx), &self.conversation, cx)
    }

    /// Joins the live call; does nothing when there is none or the user is in it.
    pub fn join(&mut self, cx: &mut Context<Self>) {
        if self.action(cx) != Some(LiveCallAction::Join) {
            return;
        }
        let c = self.conversation.clone();
        self.session.update(cx, |s, cx| s.join_live_call(c, cx));
    }

    /// Starts a live call; does nothing when one runs or none can be started.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.action(cx) != Some(LiveCallAction::Start) {
            return;
        }
        let c = self.conversation.clone();
        self.session.update(cx, |s, cx| s.start_live_call(c, cx));
    }

    /// The minute timer is armed (tests).
    pub fn timer_armed(&self) -> bool {
        self.tick.is_some()
    }

    /// Arms the one-shot refresh while a live call is painted; drops it
    /// otherwise.
    fn sync_timer(&mut self, live: bool, cx: &mut Context<Self>) {
        if !live || crate::motion(cx) == crate::Motion::Frozen {
            self.tick = None;
        } else if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TICK).await;
                this.update(cx, |b, cx| {
                    // Cleared first: the repaint arms the next one if still live.
                    b.tick = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }
}

impl<S: LiveCallSource + 'static> LiveCallBar<S> {
    /// Marks a call that just started here and who came or went.
    fn sync_motion(&mut self, v: Option<&BarView>, window: &Window, cx: &mut Context<Self>) {
        let quiet = quiet(window, cx);
        let was = self.was_live.replace(v.is_some());
        let Some(v) = v else {
            self.entrance.clear();
            self.slides = false;
            self.roster.reset();
            return;
        };
        if was == Some(false) && !quiet {
            self.slides = true;
            self.entrance.start(
                (),
                (),
                metrics::duration_base(),
                |b: &mut Self| &mut b.entrance,
                cx,
            );
        }
        let s = self.session.read(cx);
        let own = s.self_user().map(|u| SharedString::from(u.0.clone()));
        let people = s.live_call(&self.conversation).map_or_else(Vec::new, |h| {
            h.participants
                .iter()
                .enumerate()
                .map(|(i, u)| (SharedString::from(u.0.clone()), v.avatars.get(i).cloned()))
                .collect()
        });
        self.roster.sync(
            people,
            own.as_ref(),
            was == Some(false),
            quiet,
            |b: &mut Self| &mut b.roster.arrived,
            |b: &mut Self| &mut b.roster.gone,
            cx,
        );
    }
}

impl<S: LiveCallSource + 'static> Render for LiveCallBar<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view(cx);
        self.sync_timer(view.is_some(), cx);
        self.sync_motion(view.as_ref(), window, cx);
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::Translate::localizer(&**cx);
        // No live call: nothing, not even an empty row. Starting one is
        // the header's Live call button (the pop-out's header has it too).
        let Some(v) = view else {
            return div().into_any_element();
        };
        // Overlapping avatar stack: circles ringed in the bar's ground.
        let mut avatars = div().flex().items_center();
        // The settled avatar; the arriving and leaving ones wrap it.
        let face = |selector: String, i: usize, a: &Avatar| {
            div()
                .id(("live-call-avatar", i))
                .debug_selector(move || selector)
                .size(metrics::LAYOUT_AVATAR_SM)
                .flex()
                .items_center()
                .justify_center()
                .rounded(metrics::radius_full())
                .border_2()
                .border_color(colors.elevated_surface_background)
                .bg(colors.element_selected)
                .text_size(metrics::font_size_3xs())
                .font_weight(metrics::font_weight_semibold())
                .child(a.initials.clone())
        };
        let overlap = |i: usize| {
            if i > 0 {
                -metrics::SPACE_3
            } else {
                metrics::SPACE_0
            }
        };
        for (i, a) in v.avatars.iter().enumerate() {
            avatars = avatars.child(arrive(
                face(format!("live-call-avatar-{i}"), i, a),
                self.roster.arrived.get(&a.id),
                metrics::LAYOUT_AVATAR_SM,
                overlap(i),
                format!("live-call-avatar-{i}-fading"),
                resize,
            ));
        }
        for (j, (epoch, a)) in self.roster.gone.iter().enumerate() {
            let i = v.avatars.len() + j;
            avatars = avatars.child(leave(
                face(format!("live-call-avatar-leaving-{j}"), i, a),
                epoch,
                overlap(i),
            ));
        }
        let mut bar = div()
            .debug_selector(|| "live-call-bar".to_string())
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .text_size(metrics::font_size_sm())
            .text_color(colors.text)
            .bg(colors.elevated_surface_background)
            .border_1()
            .border_color(colors.border)
            .rounded(metrics::radius_lg())
            .child(
                div()
                    .debug_selector(|| "live-call-live-dot".to_string())
                    .flex_none()
                    .size(metrics::SPACE_4)
                    .rounded(metrics::radius_full())
                    .bg(tokens.presence_active),
            )
            .child(
                div()
                    .font_weight(metrics::font_weight_bold())
                    .child(t!(l, "live-call-bar-title").into_owned()),
            )
            .child(avatars);
        if v.more > 0 {
            bar = bar.child(
                div()
                    .debug_selector(|| "live-call-more".to_string())
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(t!(l, "live-call-bar-more", count = v.more).into_owned()),
            );
        }
        bar = bar.child(
            div()
                .flex_1()
                .text_size(metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(v.started.clone()),
        );
        if let Some(n) = v.note.clone() {
            bar = bar.child(
                div()
                    .debug_selector(|| "live-call-self-in".to_string())
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(n),
            );
        }
        if v.can_join {
            bar = bar.child(
                div()
                    .id("live-call-join")
                    .debug_selector(|| "live-call-join".to_string())
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_2)
                    .rounded(metrics::radius_md())
                    .bg(theme.status().success)
                    .text_color(tokens.on_success)
                    .font_weight(metrics::font_weight_medium())
                    .cursor_pointer()
                    .hover(move |s| crate::controls::hover_fill(s, tokens.custom_success_hover()))
                    .child(t!(l, "live-call-bar-join").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.join(cx))),
            );
        }
        let root = div()
            .flex()
            .flex_none()
            .flex_col()
            .w_full()
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_3)
            .child(bar);
        if self.slides {
            slide_down(root, !self.entrance.is_empty())
        } else {
            root.into_any_element()
        }
    }
}
