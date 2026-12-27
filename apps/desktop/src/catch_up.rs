//! The single-workspace catch-up's work: which unread conversations it
//! reads (bounded), what it sends to the model chosen in Settings › AI, and
//! how the streamed answers become the bullets [`CatchUpView`] shows.
//!
//! Nothing runs until the user opens the view or presses Regenerate: no
//! timer, no background work. Only the workspace's own message text goes to
//! the configured endpoint, one conversation per request, and nothing is
//! written to disk: the summaries live in the view, for as long as it is open.
//! Dropping the [`CatchUpRun`] (closing the view) cancels the request in
//! flight.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use ai::{AiClient, AiError, ChatMessage, ChatRequest, Role};
use components::ai_problem::AiProblem;
use components::catch_up::{
    CatchUpChannel, CatchUpData, CatchUpPerson, CatchUpStatus, CatchUpTopics, CatchUpView,
    SummaryState,
};
use domain::{
    Conversation, ConversationId, ConversationKind, DeliveryState, Mention, Message, UserId,
    WorkspaceState,
};
use futures::StreamExt as _;
use gpui::{App, AsyncApp, Entity, SharedString, Task, WeakEntity};
use settings::{AiSettings, SettingsStore, WorkspaceKey};

use crate::session::WorkspaceSession;

/// At most this many conversations are summarised (mentions first, then the
/// newest).
pub const MAX_CHANNELS: usize = 10;
/// At most this many unread messages of one conversation are read.
pub const MAX_MESSAGES: usize = 50;
/// The longest text sent for one conversation, in characters (about 2000
/// tokens): the oldest messages are left out first.
pub const MAX_PROMPT_CHARS: usize = 8000;
/// The longest single message line, in characters.
const MAX_MESSAGE_CHARS: usize = 600;
/// Bullets kept per conversation.
const MAX_BULLETS: usize = 3;
/// The longest bullet, in characters.
const MAX_BULLET_CHARS: usize = 280;
/// Topics kept.
const MAX_TOPICS: usize = 4;
/// People listed under "Mentioned you".
const MAX_PEOPLE: usize = 6;

/// What the model is told for each conversation. `{lang}` becomes the UI
/// language's tag.
const SUMMARY_PROMPT: &str = "You summarise unread chat messages for the person reading them. \
The first line names the conversation; each other line is one message as \"author: text\". \
Answer with two or three short bullet points, one per line, each starting with \"- \". \
Name decisions, open questions and anything asked of the reader. \
No introduction and no closing line. Write in the language with the BCP 47 tag {lang}.";

/// What the model is told for the "Top topics" row.
const TOPICS_PROMPT: &str = "Each line is a conversation, its unread message count and its summary. \
List the main topics across them, at most four, most discussed first. \
Answer one topic per line as \"topic | number of messages\", the topic two to four words long. \
No other text. Write in the language with the BCP 47 tag {lang}.";

/// The work of one catch-up. Dropping it cancels whatever is in flight.
pub struct CatchUpRun {
    _task: Task<()>,
    io: Io,
}

impl CatchUpRun {
    pub(crate) fn new(task: Task<()>, io: Io) -> Self {
        Self { _task: task, io }
    }
}

impl Drop for CatchUpRun {
    fn drop(&mut self) {
        self.io.abort();
    }
}

/// The request on the I/O runtime right now, so a drop can abort it. Tests
/// run without a runtime: their requests live inside the task and go with it.
#[derive(Clone, Default)]
pub(crate) struct Io {
    handle: Option<tokio::runtime::Handle>,
    current: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
}

impl Io {
    pub(crate) fn new(cx: &App) -> Self {
        Self {
            handle: crate::runtime::handle(cx),
            current: Arc::default(),
        }
    }

    fn abort(&self) {
        if let Some(h) = self.current.lock().ok().and_then(|mut c| c.take()) {
            h.abort();
        }
    }

    /// Runs `fut` on the I/O runtime (or here, without one).
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        fut: impl Future<Output = T> + Send + 'static,
    ) -> Option<T> {
        match &self.handle {
            Some(h) => {
                let j = h.spawn(fut);
                if let Ok(mut c) = self.current.lock() {
                    *c = Some(j.abort_handle());
                }
                j.await.ok()
            }
            None => Some(fut.await),
        }
    }

    /// Starts a chat and forwards its tokens; the receiver ends with the
    /// answer. The returned task (without a runtime) must be kept alive.
    pub(crate) fn chat(
        &self,
        client: Arc<dyn AiClient>,
        request: ChatRequest,
        cx: &AsyncApp,
    ) -> (
        futures::channel::mpsc::Receiver<Result<String, AiError>>,
        Option<Task<()>>,
    ) {
        let (mut tx, rx) = futures::channel::mpsc::channel(32);
        let forward = async move {
            use futures::SinkExt as _;
            match client.chat(request).await {
                Ok(mut tokens) => {
                    while let Some(t) = tokens.next().await {
                        let failed = t.is_err();
                        if tx.send(t).await.is_err() || failed {
                            break;
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                }
            }
        };
        match &self.handle {
            Some(h) => {
                let j = h.spawn(forward);
                if let Ok(mut c) = self.current.lock() {
                    *c = Some(j.abort_handle());
                }
                (rx, None)
            }
            None => (rx, Some(cx.background_executor().spawn(forward))),
        }
    }
}

/// One unread message as the model reads it.
#[derive(Clone, Debug)]
pub(crate) struct Line {
    pub(crate) author: String,
    pub(crate) author_id: Option<UserId>,
    pub(crate) text: String,
    pub(crate) mentions_me: bool,
    /// When it was sent, in Unix seconds.
    pub(crate) at: Option<i64>,
}

/// A conversation picked for the catch-up.
struct Pick {
    conversation: ConversationId,
    label: String,
    kind: ConversationKind,
    last_read: Option<domain::MessageTs>,
    /// The unread messages the window holds; `None` when they must be fetched.
    held: Option<Vec<Line>>,
}

/// The unread conversations worth reading, mentions first, then the newest.
fn picks(state: &WorkspaceState) -> Vec<&Conversation> {
    let mut all: Vec<&Conversation> = state
        .conversations
        .values()
        .filter(|c| c.unread && !c.is_archived && (!state.is_muted(c) || c.mentions > 0))
        .collect();
    all.sort_by(|a, b| {
        b.mentions
            .cmp(&a.mentions)
            .then_with(|| b.latest.cmp(&a.latest))
    });
    all.truncate(MAX_CHANNELS);
    all
}

fn mentions_me(m: &Message, me: Option<&UserId>) -> bool {
    m.mentions.iter().any(|x| match x {
        Mention::User(u) => Some(u) == me,
        Mention::Broadcast(_) => true,
        Mention::Group(_) => false,
    })
}

/// `m` as a line: the author's name and the plain text on one line, cut at
/// [`MAX_MESSAGE_CHARS`].
pub(crate) fn line(m: &Message, s: &WorkspaceSession) -> Line {
    use components::TimelineSource as _;
    let state = s.state();
    let author = m
        .author
        .as_ref()
        .and_then(|u| state.members.get(u))
        .and_then(components::sidebar::best_name)
        .map(|n| n.to_string())
        .unwrap_or_default();
    let plain = s.content().parse_text(&m.text).plain_text();
    let text: String = plain
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_MESSAGE_CHARS)
        .collect();
    Line {
        author,
        author_id: m.author.clone(),
        text,
        mentions_me: mentions_me(m, state.self_user.as_ref()),
        at: secs(&m.id.ts),
    }
}

/// The whole seconds of a message time.
pub(crate) fn secs(ts: &domain::MessageTs) -> Option<i64> {
    ts.0.split('.').next()?.parse().ok()
}

/// The text sent for one conversation: its name, then the newest messages
/// that fit in [`MAX_PROMPT_CHARS`], oldest first.
pub(crate) fn conversation_text(label: &str, lines: &[Line]) -> String {
    let head = ["#", label].concat();
    let mut used = head.chars().count();
    let mut kept: Vec<String> = Vec::new();
    for l in lines.iter().rev().take(MAX_MESSAGES) {
        let one = [l.author.as_str(), ": ", l.text.as_str()].concat();
        let n = one.chars().count() + 1;
        if used + n > MAX_PROMPT_CHARS {
            break;
        }
        used += n;
        kept.push(one);
    }
    kept.reverse();
    std::iter::once(head)
        .chain(kept)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The bullets of a (possibly partial) answer: one per non-empty line, the
/// list marker taken off, at most [`MAX_BULLETS`].
pub fn parse_bullets(answer: &str) -> Vec<SharedString> {
    parse_list(answer, MAX_BULLETS)
}

/// The items of a (possibly partial) list answer: one per non-empty line,
/// the list marker taken off, at most `max`, each cut at a bullet's length.
pub(crate) fn parse_list(answer: &str, max: usize) -> Vec<SharedString> {
    answer
        .lines()
        .map(strip_marker)
        .filter(|l| !l.is_empty())
        .take(max)
        .map(|l| {
            let mut s: String = l.chars().take(MAX_BULLET_CHARS).collect();
            if l.chars().count() > MAX_BULLET_CHARS {
                s.push('\u{2026}');
            }
            s.into()
        })
        .collect()
}

fn strip_marker(l: &str) -> &str {
    let l = l.trim();
    let l = l.strip_prefix(['-', '*', '\u{2022}']).unwrap_or_else(|| {
        let digits = l.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 {
            l[digits..].strip_prefix(['.', ')']).unwrap_or(l)
        } else {
            l
        }
    });
    l.trim()
}

/// "topic | count" lines; the count is capped at `total`.
pub fn parse_topics(answer: &str, total: u32) -> Vec<(SharedString, u32)> {
    answer
        .lines()
        .filter_map(|l| {
            let (name, count) = strip_marker(l).rsplit_once('|')?;
            let count: u32 = count.trim().trim_end_matches('.').parse().ok()?;
            let name = name.trim().trim_matches(['"', '#', '*']).trim();
            (!name.is_empty() && count > 0).then(|| {
                let name: String = name.chars().take(MAX_BULLET_CHARS).collect();
                (SharedString::from(name), count.min(total.max(1)))
            })
        })
        .take(MAX_TOPICS)
        .collect()
}

pub(crate) fn prompt(template: &str, lang: &str) -> String {
    template.replace("{lang}", lang)
}

pub(crate) fn request(model: &str, system: String, user: String) -> ChatRequest {
    ChatRequest {
        model: model.to_owned(),
        messages: vec![
            ChatMessage {
                role: Role::System,
                content: system,
            },
            ChatMessage {
                role: Role::User,
                content: user,
            },
        ],
    }
}

/// Who mentioned the user, and who wrote to them directly.
fn people(
    picks: &[(ConversationId, String, ConversationKind)],
    lines: &HashMap<ConversationId, Vec<Line>>,
    me: Option<&UserId>,
    l: &i18n::Localizer,
) -> Vec<CatchUpPerson> {
    // (name, mentions, conversation label, conversation), in first-seen order.
    let mut seen: Vec<(String, u32, String, ConversationId)> = Vec::new();
    for (c, label, kind) in picks {
        let Some(ls) = lines.get(c) else {
            continue;
        };
        let direct = matches!(kind, ConversationKind::Direct);
        for x in ls {
            if x.author.is_empty() || x.author_id.as_ref() == me {
                continue;
            }
            if !(direct || x.mentions_me) {
                continue;
            }
            match seen.iter_mut().find(|p| p.0 == x.author) {
                Some(p) => p.1 += u32::from(!direct),
                None => seen.push((
                    x.author.clone(),
                    u32::from(!direct),
                    if direct {
                        String::new()
                    } else {
                        ["#", label.as_str()].concat()
                    },
                    c.clone(),
                )),
            }
        }
    }
    seen.into_iter()
        .take(MAX_PEOPLE)
        .map(|(name, count, label, conversation)| CatchUpPerson {
            initials: components::badge::initials_shared(&name),
            detail: components::catch_up::person_detail(l, count, &label),
            name: name.into(),
            conversation,
        })
        .collect()
}

fn set(view: &WeakEntity<CatchUpView>, cx: &mut AsyncApp, f: impl FnOnce(&mut CatchUpData)) {
    view.update(cx, |v, cx| v.update_data(f, cx)).ok();
}

fn channel(d: &mut CatchUpData, c: &ConversationId) -> Option<usize> {
    d.channels.iter().position(|x| x.conversation == *c)
}

/// What the view starts from, read from the session at once.
struct Snapshot {
    name: String,
    picked: Vec<Pick>,
    latest: HashMap<ConversationId, Option<domain::MessageTs>>,
    mentions: HashMap<ConversationId, u32>,
    me: Option<UserId>,
}

fn snapshot(s: &WorkspaceSession, cx: &App) -> Snapshot {
    let state = s.state();
    let convs = picks(state);
    Snapshot {
        name: state.name.to_string(),
        picked: convs
            .iter()
            .map(|c| {
                let held: Vec<Line> = domain::unread_previews(state, &c.id, MAX_MESSAGES)
                    .into_iter()
                    .map(|m| line(m, s))
                    .collect();
                Pick {
                    conversation: c.id.clone(),
                    label: s.label_of(&c.id, cx),
                    kind: c.kind,
                    last_read: c.last_read.clone(),
                    held: (!held.is_empty()).then_some(held),
                }
            })
            .collect(),
        latest: convs
            .iter()
            .map(|c| (c.id.clone(), c.latest.clone()))
            .collect(),
        mentions: convs.iter().map(|c| (c.id.clone(), c.mentions)).collect(),
        me: state.self_user.clone(),
    }
}

/// Fills `view` for the workspace of `session` and, when AI is on with a
/// model chosen, starts summarising. `None` when nothing is sent (AI off,
/// no model): the view shows why. A bad endpoint shows up from the task.
pub fn start(
    view: &Entity<CatchUpView>,
    session: &Entity<WorkspaceSession>,
    cx: &mut App,
) -> Option<CatchUpRun> {
    let ai = cx.global::<SettingsStore>().current().ai.clone();
    let l = i18n::gpui::localizer(cx);
    let snap = snapshot(session.read(cx), cx);
    let provider = session.read(cx).provider.clone();
    let workspace = session.read(cx).state().workspace.clone();
    let model = match ready_model(&ai).and_then(|m| opted_in(&ai, &workspace).map(|()| m)) {
        Ok(m) => m,
        Err(p) => {
            fill(
                view,
                &snap,
                &ai,
                CatchUpStatus::Problem(p),
                SummaryState::Skipped,
                &l,
                cx,
            );
            return None;
        }
    };
    let lookup = key_lookup(&ai, cx);
    fill(
        view,
        &snap,
        &ai,
        CatchUpStatus::Generating,
        SummaryState::Waiting,
        &l,
        cx,
    );
    let lang = l.locale().to_string();
    let io = Io::new(cx);
    let weak = view.downgrade();
    let session = session.downgrade();
    let task_io = io.clone();
    let Snapshot { picked, me, .. } = snap;
    let task = cx.spawn(async move |cx: &mut AsyncApp| {
        let client = match make_client(&ai, lookup, cx).await {
            Ok(c) => c,
            Err(p) => {
                set(&weak, cx, |d| {
                    for ch in &mut d.channels {
                        ch.state = SummaryState::Skipped;
                    }
                    d.status = CatchUpStatus::Problem(p);
                });
                return;
            }
        };
        run(
            weak, session, workspace, picked, me, ai, model, lang, client, provider, task_io, cx,
        )
        .await;
    });
    Some(CatchUpRun::new(task, io))
}

/// The chat model to use, or why nothing can be sent (AI off, no model).
pub(crate) fn ready_model(ai: &AiSettings) -> Result<String, AiProblem> {
    if !ai.enabled {
        return Err(AiProblem::Off);
    }
    ai.model
        .clone()
        .filter(|m| !m.trim().is_empty())
        .ok_or(AiProblem::NoModel)
}

/// Nothing of a workspace that did not opt in is sent.
pub(crate) fn opted_in(ai: &AiSettings, workspace: &WorkspaceKey) -> Result<(), AiProblem> {
    if ai.is_opted_in(workspace) {
        Ok(())
    } else {
        Err(AiProblem::NotOptedIn)
    }
}

/// The settings as they are now, for a run started under `started` that
/// reads `workspace`: asked before every fetch and request, so a change
/// reaches a run in flight.
pub(crate) fn current(
    started: &AiSettings,
    workspace: &WorkspaceKey,
    cx: &mut AsyncApp,
) -> Result<AiSettings, Option<AiProblem>> {
    let now = cx.update(|cx| cx.global::<SettingsStore>().current().ai.clone());
    crate::ai_backend::still_allowed(started, &now)?;
    opted_in(&now, workspace).map_err(Some)?;
    Ok(now)
}

/// Ends the run: what is not summarised yet is skipped.
fn stop(view: &WeakEntity<CatchUpView>, problem: Option<AiProblem>, cx: &mut AsyncApp) {
    set(view, cx, |d| {
        for ch in &mut d.channels {
            if ch.state != SummaryState::Done {
                ch.state = SummaryState::Skipped;
            }
        }
        d.topics = CatchUpTopics::Omitted;
        d.status = problem.map_or(CatchUpStatus::Ready, CatchUpStatus::Problem);
    });
}

/// Where the key saved for this very endpoint is read from, if its server
/// takes one: read in the task, since the keychain answers asynchronously.
pub(crate) fn key_lookup(
    ai: &AiSettings,
    cx: &App,
) -> Option<(crate::secret_store::AppSecrets, String)> {
    let name = crate::ai_backend::key_name(ai)?;
    Some((
        cx.try_global::<crate::secret_store::AppSecrets>()?.clone(),
        name,
    ))
}

/// Reads the key (if any), builds the client with it and drops the key.
pub(crate) async fn make_client(
    ai: &AiSettings,
    lookup: Option<(crate::secret_store::AppSecrets, String)>,
    cx: &mut AsyncApp,
) -> Result<Arc<dyn AiClient>, AiProblem> {
    let key = match lookup {
        Some((secrets, name)) => secrets.get(&name).await.ok().flatten(),
        None => None,
    };
    let made = cx.update(|cx| {
        crate::ai_backend::client(ai, key.as_ref(), cx)
            .map_err(|e| crate::ai_backend::problem(&e, ai, &i18n::gpui::localizer(cx)))
    });
    drop(key);
    made
}

/// The unread messages of a conversation the window does not hold: one
/// page from the provider (after `last_read`), the user's own and unsent
/// ones left out. Nothing fetched is stored.
pub(crate) async fn fetch_unread(
    io: &Io,
    provider: Arc<dyn domain::ChatProvider>,
    session: &WeakEntity<WorkspaceSession>,
    conversation: ConversationId,
    last_read: Option<domain::MessageTs>,
    me: Option<UserId>,
    cx: &mut AsyncApp,
) -> Vec<Line> {
    let page = io
        .run(async move {
            match last_read {
                Some(after) => provider
                    .history_between(&conversation, after, None, MAX_MESSAGES as u32)
                    .await
                    .map(|mut p| {
                        p.messages.reverse();
                        p.messages
                    }),
                None => provider
                    .history(&conversation, None, MAX_MESSAGES as u32)
                    .await
                    .map(|p| p.messages),
            }
        })
        .await;
    let msgs = match page {
        Some(Ok(m)) => m,
        _ => Vec::new(),
    };
    session
        .read_with(cx, |s, _| {
            msgs.iter()
                .filter(|m| m.state == DeliveryState::Delivered)
                .filter(|m| me.is_none() || m.author != me)
                .map(|m| line(m, s))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

/// Sends `request` and collects the answer, calling `on_token` with the
/// answer so far after every token.
pub(crate) async fn ask(
    io: &Io,
    client: Arc<dyn AiClient>,
    request: ChatRequest,
    cx: &mut AsyncApp,
    mut on_token: impl FnMut(&str, &mut AsyncApp),
) -> Result<String, AiError> {
    let (mut rx, _forward) = io.chat(client, request, cx);
    let mut answer = String::new();
    while let Some(t) = rx.next().await {
        answer.push_str(&t?);
        on_token(&answer, cx);
    }
    Ok(answer)
}

/// The view's first state: every picked conversation, the held counts and
/// the people known so far.
fn fill(
    view: &Entity<CatchUpView>,
    snap: &Snapshot,
    ai: &AiSettings,
    status: CatchUpStatus,
    summary: SummaryState,
    l: &i18n::Localizer,
    cx: &mut App,
) {
    let held: HashMap<ConversationId, Vec<Line>> = snap
        .picked
        .iter()
        .filter_map(|p| Some((p.conversation.clone(), p.held.clone()?)))
        .collect();
    let keys: Vec<(ConversationId, String, ConversationKind)> = snap
        .picked
        .iter()
        .map(|p| (p.conversation.clone(), p.label.clone(), p.kind))
        .collect();
    let mut data = CatchUpData::new(snap.name.clone());
    data.model = ai.model.clone().map(Into::into);
    data.local = ai::is_local_endpoint(crate::ai_backend::endpoint(ai));
    data.company = crate::ai_backend::company(l, ai.provider).map(Into::into);
    data.status = status;
    data.people = people(&keys, &held, snap.me.as_ref(), l);
    data.channels = snap
        .picked
        .iter()
        .map(|p| CatchUpChannel {
            conversation: p.conversation.clone(),
            label: p.label.clone().into(),
            kind: p.kind,
            messages: p.held.as_ref().map_or(0, |h| h.len() as u32),
            mentions: snap.mentions.get(&p.conversation).copied().unwrap_or(0),
            latest: snap.latest.get(&p.conversation).cloned().flatten(),
            state: summary,
            bullets: Vec::new(),
        })
        .collect();
    view.update(cx, |v, cx| v.update_data(|d| *d = data, cx));
}

#[allow(clippy::too_many_arguments)]
async fn run(
    view: WeakEntity<CatchUpView>,
    session: WeakEntity<WorkspaceSession>,
    workspace: WorkspaceKey,
    picked: Vec<Pick>,
    me: Option<UserId>,
    ai: AiSettings,
    model: String,
    lang: String,
    client: Arc<dyn AiClient>,
    provider: Arc<dyn domain::ChatProvider>,
    io: Io,
    cx: &mut AsyncApp,
) {
    let keys: Vec<(ConversationId, String, ConversationKind)> = picked
        .iter()
        .map(|p| (p.conversation.clone(), p.label.clone(), p.kind))
        .collect();
    let mut lines: HashMap<ConversationId, Vec<Line>> = HashMap::new();
    let mut summaries: Vec<(ConversationKind, String, u32, Vec<SharedString>)> = Vec::new();
    let system = prompt(SUMMARY_PROMPT, &lang);
    for p in picked {
        let c = p.conversation.clone();
        if let Err(problem) = current(&ai, &workspace, cx) {
            return stop(&view, problem, cx);
        }
        // The unread messages: held ones, else one page from the provider.
        let ls = match p.held {
            Some(h) => h,
            None => {
                fetch_unread(
                    &io,
                    provider.clone(),
                    &session,
                    c.clone(),
                    p.last_read.clone(),
                    me.clone(),
                    cx,
                )
                .await
            }
        };
        let count = ls.len() as u32;
        lines.insert(c.clone(), ls.clone());
        let found = cx.update(|cx| people(&keys, &lines, me.as_ref(), &i18n::gpui::localizer(cx)));
        set(&view, cx, |d| {
            d.people = found;
            if let Some(i) = channel(d, &c) {
                d.channels[i].messages = count;
                d.channels[i].state = if count == 0 {
                    SummaryState::Done
                } else {
                    SummaryState::Writing
                };
            }
        });
        if count == 0 {
            continue;
        }
        let now = match current(&ai, &workspace, cx) {
            Ok(now) => now,
            Err(problem) => return stop(&view, problem, cx),
        };
        if !crate::ai_backend::may_send(&now, p.kind) {
            set(&view, cx, |d| {
                if let Some(i) = channel(d, &c) {
                    d.channels[i].state = SummaryState::Skipped;
                }
            });
            continue;
        }
        let req = request(&model, system.clone(), conversation_text(&p.label, &ls));
        let streamed = ask(&io, client.clone(), req, cx, |answer, cx| {
            let bullets = parse_bullets(answer);
            set(&view, cx, |d| {
                if let Some(i) = channel(d, &c) {
                    d.channels[i].bullets = bullets;
                }
            });
        })
        .await;
        let answer = match streamed {
            Ok(a) => a,
            Err(e) => {
                let problem =
                    cx.update(|cx| crate::ai_backend::problem(&e, &ai, &i18n::gpui::localizer(cx)));
                return stop(&view, Some(problem), cx);
            }
        };
        let bullets = parse_bullets(&answer);
        summaries.push((p.kind, p.label.clone(), count, bullets.clone()));
        set(&view, cx, |d| {
            if let Some(i) = channel(d, &c) {
                d.channels[i].bullets = bullets;
                d.channels[i].state = SummaryState::Done;
            }
        });
    }
    // One more request over the summaries, for the "Top topics" row.
    let now = match current(&ai, &workspace, cx) {
        Ok(now) => now,
        Err(problem) => return stop(&view, problem, cx),
    };
    let summarised: Vec<_> = summaries
        .iter()
        .filter(|s| !s.3.is_empty() && crate::ai_backend::may_send(&now, s.0))
        .collect();
    if summarised.len() >= 2 {
        set(&view, cx, |d| d.topics = CatchUpTopics::Pending);
        let total: u32 = summarised.iter().map(|s| s.2).sum();
        let text = summarised
            .iter()
            .map(|(_, label, n, bullets)| {
                let joined = bullets
                    .iter()
                    .map(|b| b.as_ref())
                    .collect::<Vec<_>>()
                    .join("; ");
                ["#", label, " (", &n.to_string(), " messages): ", &joined].concat()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let req = request(&model, prompt(TOPICS_PROMPT, &lang), text);
        let answer = ask(&io, client.clone(), req, cx, |_, _| {}).await;
        let ok = answer.is_ok();
        let answer = answer.unwrap_or_default();
        let topics = if ok {
            parse_topics(&answer, total)
        } else {
            Vec::new()
        };
        set(&view, cx, |d| {
            d.topics = if topics.is_empty() {
                CatchUpTopics::Omitted
            } else {
                CatchUpTopics::Ready(topics)
            }
        });
    }
    set(&view, cx, |d| d.status = CatchUpStatus::Ready);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bullets_lose_their_markers_and_stop_at_three() {
        let b = parse_bullets("- one\n* two\n\n3. three\n- four");
        assert_eq!(b, ["one", "two", "three"]);
    }

    #[test]
    fn topics_parse_and_cap_counts() {
        let t = parse_topics("- Launch plan | 3\nnoise\n\"Notes\" | 40\n", 10);
        assert_eq!(t, [("Launch plan".into(), 3), ("Notes".into(), 10)]);
    }

    #[test]
    fn conversation_text_keeps_the_newest_within_budget() {
        let l = |t: &str| Line {
            author: "A".into(),
            author_id: None,
            text: t.into(),
            mentions_me: false,
            at: None,
        };
        let big = "x".repeat(MAX_MESSAGE_CHARS);
        let lines: Vec<Line> = (0..40).map(|_| l(&big)).chain([l("newest")]).collect();
        let text = conversation_text("general", &lines);
        assert!(text.starts_with("#general\n"));
        assert!(text.ends_with("A: newest"));
        assert!(text.chars().count() <= MAX_PROMPT_CHARS);
    }
}
