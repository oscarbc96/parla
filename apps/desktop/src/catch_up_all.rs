//! The cross-workspace catch-up's work: for the chosen period, which unread
//! conversations of each workspace it reads (bounded), what it sends to the
//! model chosen in Settings › AI, and how the answers become the cards
//! [`CatchUpAllView`] shows. "Needs your reply" and "Threads you follow"
//! come from data the app already holds, with no model call.
//!
//! It reuses the single-workspace catch-up's gathering, prompting and
//! streaming ([`crate::catch_up`]). Nothing runs until the user opens the
//! view, picks a period or presses Regenerate: no timer, no background
//! work. Requests go one at a time, workspace after workspace, and nothing
//! is written to disk. Dropping the [`CatchUpRun`] (closing the view)
//! cancels the request in flight.

use std::sync::Arc;

use ai::AiClient;
use components::ai_problem::AiProblem;
use components::catch_up::{CatchUpStatus, SummaryState};
use components::catch_up_all::{
    ActionItems, CatchUpAllData, CatchUpAllView, CatchUpBullet, CatchUpPeriod, CatchUpWorkspace,
    FollowedThread, NeedsReply, WorkspaceChip,
};
use components::{CollectionsSource as _, WorkspaceTag};
use domain::{Conversation, ConversationId, ConversationKind, MessageTs, UserId, WorkspaceState};
use gpui::{App, AsyncApp, Entity, SharedString, WeakEntity};
use settings::{AiSettings, SettingsStore, WorkspaceKey};

use crate::catch_up::{
    CatchUpRun, Io, Line, MAX_MESSAGES, ask, conversation_text, current, fetch_unread, key_lookup,
    line, make_client, parse_list, prompt, ready_model, request, secs,
};
use crate::session::WorkspaceSession;
use crate::workspaces::Workspaces;

/// At most this many conversations of one workspace are summarised
/// (mentions first, then the newest).
pub const MAX_PER_WORKSPACE: usize = 5;
/// Bullets kept per conversation on a workspace card.
const BULLETS_PER_CONVERSATION: usize = 2;
/// Rows under "Needs your reply", across workspaces.
const MAX_REPLIES: usize = 8;
/// Followed threads listed per workspace.
const MAX_THREADS: usize = 5;
/// Action items kept.
const MAX_ACTIONS: usize = 5;
/// Below this many messages, with nothing for the user, a workspace is "Quiet".
const QUIET_BELOW: u32 = 10;
/// The longest reply or thread line, in characters.
const MAX_LINE_CHARS: usize = 140;
/// What the model writes before a bullet that records a decision.
const DECISION_MARK: &str = "[decision]";

/// What the model is told for each conversation. `{lang}` becomes the UI
/// language's tag.
const SUMMARY_PROMPT: &str = "You summarise unread chat messages for the person reading them. \
The first line names the conversation; each other line is one message as \"author: text\". \
Answer with one or two short bullet points, one per line, each starting with \"- \". \
Start a bullet with [decision] when it records a decision that was made. \
Name open questions and anything asked of the reader. \
No introduction and no closing line. Write in the language with the BCP 47 tag {lang}.";

/// What the model is told for "Your action items".
const ACTIONS_PROMPT: &str = "Each line is a summary of chat messages as \"workspace: summary\". \
List the tasks the reader should do, at most five, most urgent first. \
Answer one task per line, each starting with \"- \", in a few words. \
If there is none, answer with nothing. \
No other text. Write in the language with the BCP 47 tag {lang}.";

/// A conversation picked for the summary.
struct Pick {
    conversation: ConversationId,
    label: String,
    kind: ConversationKind,
    mentions: u32,
    last_read: Option<MessageTs>,
    /// The held unread messages of the period; `None` when they must be fetched.
    held: Option<Vec<Line>>,
}

/// One workspace as read when the run starts.
struct Plan {
    tag: WorkspaceTag,
    session: WeakEntity<WorkspaceSession>,
    provider: Arc<dyn domain::ChatProvider>,
    me: Option<UserId>,
    picks: Vec<Pick>,
    /// Whether AI is opted in here; nothing of the workspace is sent if not.
    opted_in: bool,
}

/// The unread conversations of the period worth reading, mentions first,
/// then the newest.
fn picks(state: &WorkspaceState, cutoff: i64) -> Vec<&Conversation> {
    let mut all: Vec<&Conversation> = state
        .conversations
        .values()
        .filter(|c| c.unread && !c.is_archived && (!state.is_muted(c) || c.mentions > 0))
        .filter(|c| {
            c.latest
                .as_ref()
                .and_then(secs)
                .is_some_and(|t| t >= cutoff)
        })
        .collect();
    all.sort_by(|a, b| {
        b.mentions
            .cmp(&a.mentions)
            .then_with(|| b.latest.cmp(&a.latest))
    });
    all.truncate(MAX_PER_WORKSPACE);
    all
}

/// Only the messages sent in the period.
fn in_period(lines: Vec<Line>, cutoff: i64) -> Vec<Line> {
    lines
        .into_iter()
        .filter(|l| l.at.is_some_and(|t| t >= cutoff))
        .collect()
}

fn one_line(text: &str) -> SharedString {
    let mut s: String = text.chars().take(MAX_LINE_CHARS).collect();
    if text.chars().count() > MAX_LINE_CHARS {
        s.push('\u{2026}');
    }
    s.into()
}

fn sigil(label: &str, kind: ConversationKind) -> String {
    match kind {
        ConversationKind::Direct | ConversationKind::Group => label.to_owned(),
        _ => ["#", label].concat(),
    }
}

/// The row of a conversation awaiting the user's reply: a direct message,
/// or a mention of the user, the newest such message shown. `None` when the
/// conversation asks nothing of the user.
fn reply_of(
    tag: &WorkspaceTag,
    p: &Pick,
    lines: &[Line],
    me: Option<&UserId>,
    l: &i18n::Localizer,
) -> Option<NeedsReply> {
    let direct = matches!(p.kind, ConversationKind::Direct | ConversationKind::Group);
    if !direct && p.mentions == 0 {
        return None;
    }
    let newest = lines
        .iter()
        .rev()
        .filter(|x| !x.author.is_empty() && x.author_id.as_ref() != me)
        .find(|x| direct || x.mentions_me)?;
    let place = if direct {
        // "Direct message", as the single-workspace catch-up says it.
        components::catch_up::person_detail(l, 0, "").to_string()
    } else {
        sigil(&p.label, p.kind)
    };
    Some(NeedsReply {
        key: tag.key.clone(),
        workspace: tag.name.clone(),
        conversation: p.conversation.clone(),
        author: newest.author.clone().into(),
        initials: components::badge::initials_shared(&newest.author),
        text: one_line(&newest.text),
        detail: [place.as_str(), tag.name.as_ref()].join(" \u{b7} ").into(),
    })
}

/// The followed threads of a workspace with new replies in the period.
fn threads_of(
    tag: &WorkspaceTag,
    s: &WorkspaceSession,
    cutoff: i64,
    cx: &App,
) -> Vec<FollowedThread> {
    let Some(page) = s.thread_inbox() else {
        return Vec::new();
    };
    page.items
        .iter()
        .filter(|t| t.unread_replies > 0 && secs(&t.latest).is_some_and(|at| at >= cutoff))
        .take(MAX_THREADS)
        .map(|t| {
            let title = match s.referenced(&t.root) {
                Some(m) => {
                    let plain = s.content().parse_text(&m.text).plain_text();
                    plain.split_whitespace().collect::<Vec<_>>().join(" ")
                }
                None => String::new(),
            };
            let title = if title.is_empty() {
                s.label_of(&t.root.conversation, cx)
            } else {
                title
            };
            FollowedThread {
                key: tag.key.clone(),
                root: t.root.clone(),
                title: one_line(&title),
                replies: t.unread_replies,
                workspace: tag.name.clone(),
            }
        })
        .collect()
}

fn plan(tag: WorkspaceTag, session: &Entity<WorkspaceSession>, cutoff: i64, cx: &App) -> Plan {
    let s = session.read(cx);
    let state = s.state();
    let settings = cx.global::<SettingsStore>().current();
    Plan {
        opted_in: settings.ai.is_opted_in(&state.workspace),
        picks: picks(state, cutoff)
            .into_iter()
            .map(|c| {
                let held: Vec<Line> = domain::unread_previews(state, &c.id, MAX_MESSAGES)
                    .into_iter()
                    .map(|m| line(m, s))
                    .collect();
                Pick {
                    conversation: c.id.clone(),
                    label: s.label_of(&c.id, cx),
                    kind: c.kind,
                    mentions: c.mentions,
                    last_read: c.last_read.clone(),
                    held: (!held.is_empty()).then(|| in_period(held, cutoff)),
                }
            })
            .collect(),
        tag,
        session: session.downgrade(),
        provider: s.provider.clone(),
        me: state.self_user.clone(),
    }
}

fn set(view: &WeakEntity<CatchUpAllView>, cx: &mut AsyncApp, f: impl FnOnce(&mut CatchUpAllData)) {
    view.update(cx, |v, cx| v.update_data(f, cx)).ok();
}

fn card<'a>(d: &'a mut CatchUpAllData, key: &WorkspaceKey) -> Option<&'a mut CatchUpWorkspace> {
    d.workspaces.iter_mut().find(|w| w.key == *key)
}

/// The chip of a finished workspace.
fn chip(replies: u32, decision: bool, messages: u32) -> WorkspaceChip {
    if replies > 0 {
        WorkspaceChip::Reply(replies)
    } else if decision {
        WorkspaceChip::Decision
    } else if messages < QUIET_BELOW {
        WorkspaceChip::Quiet(messages)
    } else {
        WorkspaceChip::None
    }
}

/// The bullets of one conversation's answer, and whether one records a decision.
fn bullets_of(answer: &str, p: &Pick) -> (Vec<CatchUpBullet>, bool) {
    let mut decision = false;
    let source: SharedString = sigil(&p.label, p.kind).into();
    let bullets = parse_list(answer, BULLETS_PER_CONVERSATION)
        .into_iter()
        .filter_map(|b| {
            let text = match b.get(..DECISION_MARK.len()) {
                Some(head) if head.eq_ignore_ascii_case(DECISION_MARK) => {
                    decision = true;
                    b[DECISION_MARK.len()..].trim().to_owned()
                }
                _ => b.to_string(),
            };
            (!text.is_empty()).then(|| CatchUpBullet {
                text: text.into(),
                source: source.clone(),
                conversation: p.conversation.clone(),
            })
        })
        .collect();
    (bullets, decision)
}

/// Fills `view` with every workspace for `period` and, when AI is on with a
/// model chosen, starts summarising. `None` when nothing is sent (AI off,
/// no model): the view shows why. A bad endpoint shows up from the task.
pub fn start(
    view: &Entity<CatchUpAllView>,
    workspaces: &Entity<Workspaces>,
    period: CatchUpPeriod,
    cx: &mut App,
) -> Option<CatchUpRun> {
    let ai = cx.global::<SettingsStore>().current().ai.clone();
    let l = i18n::gpui::localizer(cx);
    let cutoff = period.cutoff(components::now(cx), &components::time_zone(cx));
    let sessions = workspaces.read(cx).tagged_sessions(cx);
    // The followed threads come from each workspace's thread list: ask for
    // the ones not loaded yet (once; later opens find them).
    for (_, s) in &sessions {
        if s.read(cx).state().caps.thread_inbox {
            s.update(cx, |s, cx| s.apply(domain::Input::OpenThreadInbox, cx));
        }
    }
    let plans: Vec<Plan> = sessions
        .iter()
        .map(|(tag, s)| plan(tag.clone(), s, cutoff, cx))
        .collect();
    let threads: Vec<FollowedThread> = sessions
        .iter()
        .flat_map(|(tag, s)| threads_of(tag, s.read(cx), cutoff, cx))
        .collect();
    // Nothing is sent when no workspace opted in.
    let model = ready_model(&ai).and_then(|m| {
        if plans.iter().any(|p| p.opted_in) {
            Ok(m)
        } else {
            Err(AiProblem::NotOptedIn)
        }
    });
    let mut data = CatchUpAllData::new(period);
    data.model = ai.model.clone().map(Into::into);
    data.local = ai::is_local_endpoint(crate::ai_backend::endpoint(&ai));
    data.company =
        crate::ai_backend::company(&i18n::gpui::localizer(cx), ai.provider).map(Into::into);
    data.threads = threads;
    data.status = match &model {
        Ok(_) => CatchUpStatus::Generating,
        Err(p) => CatchUpStatus::Problem(p.clone()),
    };
    data.workspaces = plans
        .iter()
        .map(|p| {
            let held: u32 = p
                .picks
                .iter()
                .filter_map(|x| x.held.as_ref())
                .map(|h| h.len() as u32)
                .sum();
            CatchUpWorkspace {
                key: p.tag.key.clone(),
                name: p.tag.name.clone(),
                initials: components::badge::initials_shared(&p.tag.name),
                accent: p.tag.accent,
                messages: held,
                conversations: p.picks.len() as u32,
                state: if p.picks.is_empty() {
                    SummaryState::Done
                } else {
                    if model.is_ok() && p.opted_in {
                        SummaryState::Waiting
                    } else {
                        SummaryState::Skipped
                    }
                },
                bullets: Vec::new(),
                chip: if p.picks.is_empty() {
                    WorkspaceChip::Quiet(0)
                } else {
                    WorkspaceChip::None
                },
            }
        })
        .collect();
    data.replies = plans
        .iter()
        .flat_map(|p| {
            p.picks
                .iter()
                .filter_map(|x| reply_of(&p.tag, x, x.held.as_deref()?, p.me.as_ref(), &l))
        })
        .take(MAX_REPLIES)
        .collect();
    view.update(cx, |v, cx| v.update_data(|d| *d = data, cx));
    // Without a model the run still reads the messages, for "Needs your
    // reply", but asks nothing.
    let model = model.ok();
    let lookup = key_lookup(&ai, cx);
    let lang = l.locale().to_string();
    let io = Io::new(cx);
    let weak = view.downgrade();
    let task_io = io.clone();
    let task = cx.spawn(async move |cx: &mut AsyncApp| {
        let client = match &model {
            None => None,
            Some(m) => match make_client(&ai, lookup, cx).await {
                Ok(c) => Some((m.clone(), c)),
                Err(p) => {
                    set(&weak, cx, |d| {
                        for w in &mut d.workspaces {
                            if w.state != SummaryState::Done {
                                w.state = SummaryState::Skipped;
                            }
                        }
                        d.status = CatchUpStatus::Problem(p);
                    });
                    return;
                }
            },
        };
        run(weak, plans, cutoff, ai, client, lang, task_io, cx).await;
    });
    Some(CatchUpRun::new(task, io))
}

/// Reads every workspace's picked conversations in turn and, with a model
/// (`client`: its name and client), summarises them one request at a time.
#[allow(clippy::too_many_arguments)]
async fn run(
    view: WeakEntity<CatchUpAllView>,
    plans: Vec<Plan>,
    cutoff: i64,
    ai: AiSettings,
    client: Option<(String, Arc<dyn AiClient>)>,
    lang: String,
    io: Io,
    cx: &mut AsyncApp,
) {
    let system = prompt(SUMMARY_PROMPT, &lang);
    // "workspace: bullet" lines for the action items, with where each is from.
    let mut digest: Vec<(WorkspaceKey, ConversationKind, String)> = Vec::new();
    let mut replies: Vec<NeedsReply> = Vec::new();
    for plan in plans {
        let key = plan.tag.key.clone();
        if plan.picks.is_empty() {
            continue;
        }
        // A workspace that did not opt in is read for "Needs your reply" only.
        let summariser = client.as_ref().filter(|_| plan.opted_in);
        if summariser.is_some() {
            set(&view, cx, |d| {
                if let Some(w) = card(d, &key) {
                    w.state = SummaryState::Writing;
                }
            });
        }
        let mut done: Vec<CatchUpBullet> = Vec::new();
        let (mut messages, mut decision, mut asked) = (0u32, false, 0u32);
        let mut withdrawn = false;
        for p in &plan.picks {
            let lines = match &p.held {
                Some(h) => h.clone(),
                None => {
                    let fetched = fetch_unread(
                        &io,
                        plan.provider.clone(),
                        &plan.session,
                        p.conversation.clone(),
                        p.last_read.clone(),
                        plan.me.clone(),
                        cx,
                    )
                    .await;
                    in_period(fetched, cutoff)
                }
            };
            let reply = cx.update(|cx| {
                reply_of(
                    &plan.tag,
                    p,
                    &lines,
                    plan.me.as_ref(),
                    &i18n::gpui::localizer(cx),
                )
            });
            asked += u32::from(reply.is_some());
            replies.extend(reply);
            messages += lines.len() as u32;
            let (total, shown) = (messages, replies.clone());
            set(&view, cx, |d| {
                if let Some(w) = card(d, &key) {
                    w.messages = total;
                }
                d.replies = shown.into_iter().take(MAX_REPLIES).collect();
            });
            let Some((model, client)) = summariser else {
                continue;
            };
            // Read again: the settings may have changed since the run began.
            let Ok(now) = current(&ai, &key, cx) else {
                withdrawn = true;
                continue;
            };
            if lines.is_empty() || !crate::ai_backend::may_send(&now, p.kind) {
                continue;
            }
            let req = request(model, system.clone(), conversation_text(&p.label, &lines));
            let before = done.clone();
            let streamed = ask(&io, client.clone(), req, cx, |answer, cx| {
                let mut shown = before.clone();
                shown.extend(bullets_of(answer, p).0);
                set(&view, cx, |d| {
                    if let Some(w) = card(d, &key) {
                        w.bullets = shown;
                    }
                });
            })
            .await;
            let answer = match streamed {
                Ok(a) => a,
                Err(e) => {
                    let problem = cx.update(|cx| {
                        crate::ai_backend::problem(&e, &ai, &i18n::gpui::localizer(cx))
                    });
                    set(&view, cx, |d| {
                        for w in &mut d.workspaces {
                            if w.state != SummaryState::Done {
                                w.state = SummaryState::Skipped;
                            }
                        }
                        d.actions = ActionItems::Omitted;
                        d.status = CatchUpStatus::Problem(problem);
                    });
                    return;
                }
            };
            let (bullets, decided) = bullets_of(&answer, p);
            decision |= decided;
            for b in &bullets {
                let line = [plan.tag.name.as_ref(), ": ", b.text.as_ref()].concat();
                digest.push((key.clone(), p.kind, line));
            }
            done.extend(bullets);
        }
        let threads = plan
            .session
            .read_with(cx, |s, cx| threads_of(&plan.tag, s, cutoff, cx))
            .unwrap_or_default();
        set(&view, cx, |d| {
            if let Some(w) = card(d, &key) {
                w.bullets = done;
                if withdrawn {
                    w.state = SummaryState::Skipped;
                } else if summariser.is_some() {
                    w.state = SummaryState::Done;
                }
                w.chip = chip(asked, decision, messages);
            }
            d.threads.retain(|t| t.key != key);
            d.threads.extend(threads);
        });
    }
    let Some((model, client)) = &client else {
        return;
    };
    // One more request over the summaries, for "Your action items".
    let digest: Vec<String> = digest
        .into_iter()
        .filter(|(ws, kind, _)| {
            current(&ai, ws, cx).is_ok_and(|now| crate::ai_backend::may_send(&now, *kind))
        })
        .map(|(_, _, line)| line)
        .collect();
    let now = cx.update(|cx| cx.global::<SettingsStore>().current().ai.clone());
    let problem = crate::ai_backend::still_allowed(&ai, &now).err().flatten();
    if digest.is_empty() {
        set(&view, cx, |d| d.actions = ActionItems::Omitted);
    } else {
        set(&view, cx, |d| d.actions = ActionItems::Pending);
        let req = request(model, prompt(ACTIONS_PROMPT, &lang), digest.join("\n"));
        let items = ask(&io, client.clone(), req, cx, |_, _| {})
            .await
            .map(|a| parse_list(&a, MAX_ACTIONS))
            .unwrap_or_default();
        set(&view, cx, |d| {
            d.actions = if items.is_empty() {
                ActionItems::Omitted
            } else {
                ActionItems::Ready(items)
            }
        });
    }
    set(&view, cx, |d| {
        d.status = problem.map_or(CatchUpStatus::Ready, CatchUpStatus::Problem)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(label: &str) -> Pick {
        Pick {
            conversation: ConversationId(label.into()),
            label: label.into(),
            kind: ConversationKind::Channel,
            mentions: 0,
            last_read: None,
            held: None,
        }
    }

    #[test]
    fn decision_marks_are_taken_off_and_noted() {
        let (b, decided) = bullets_of(
            "- [Decision] Ship Monday\n- Lunch at noon\n- extra",
            &pick("x"),
        );
        assert!(decided);
        let texts: Vec<&str> = b.iter().map(|b| b.text.as_ref()).collect();
        assert_eq!(texts, ["Ship Monday", "Lunch at noon"]);
        assert_eq!(b[0].source.as_ref(), "#x");
    }

    #[test]
    fn chips_prefer_replies_then_decisions_then_quiet() {
        assert_eq!(chip(2, true, 40), WorkspaceChip::Reply(2));
        assert_eq!(chip(0, true, 40), WorkspaceChip::Decision);
        assert_eq!(chip(0, false, 6), WorkspaceChip::Quiet(6));
        assert_eq!(chip(0, false, 40), WorkspaceChip::None);
    }
}
