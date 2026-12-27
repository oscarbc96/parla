//! The cross-workspace catch-up over two fake workspaces and a scripted
//! model: one card per workspace, only the messages of the chosen period,
//! "Needs your reply" without any model call, bounded requests one at a
//! time, and the request in flight cancelled when the view closes.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::support::*;
use ai::{AiClient, AiError, ChatRequest, Model, Role, Tokens};
use components::ai_problem::AiProblem;
use components::catch_up::{CatchUpStatus, SummaryState};
use components::catch_up_all::{
    ActionItems, CatchUpAll, CatchUpAllData, CatchUpPeriod, WorkspaceChip,
};
use domain::test_support::{FakeProvider, conv, member, msg, ts, uid};
use domain::{Capabilities, ConversationKind, InboxThread};
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::future::BoxFuture;
use gpui::{BorrowAppContext as _, TestAppContext};
use parla::ai_backend::AiClients;
use parla::removal::AppDirs;
use parla::root_view::RootView;
use parla::secret_store::{AppSecrets, MemoryKeychain};
use store::{MemoryStore, Store};

const AI_ON: &str = r#"{ "locale": "en", "ai": { "enabled": true, "model": "llama3.1", "opted_in": ["fake/w1", "fake/w2"] } }"#;
/// The pinned clock: 1700100000 (2023-11-16 02:00 UTC).
const NOW: i64 = 1_700_100_000;

#[derive(Clone, Copy)]
enum Mode {
    /// Each conversation: a decision bullet naming it; action items.
    Answer,
    Fail(fn() -> AiError),
    /// The answer never ends (to see it cancelled).
    Hang,
}

type Hold = (usize, futures::channel::oneshot::Receiver<()>);

#[derive(Clone)]
struct Fake {
    /// Holds the answer to the nth request (from 0) until the sender fires.
    hold: Arc<Mutex<Option<Hold>>>,
    mode: Arc<Mutex<Mode>>,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
    dropped: Arc<AtomicUsize>,
    clients: Arc<AtomicUsize>,
}

impl Fake {
    fn new(mode: Mode) -> Self {
        Self {
            hold: Arc::default(),
            mode: Arc::new(Mutex::new(mode)),
            requests: Arc::new(Mutex::new(Vec::new())),
            dropped: Arc::new(AtomicUsize::new(0)),
            clients: Arc::new(AtomicUsize::new(0)),
        }
    }
    fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
    /// The user text of every summary request (the action items one left out).
    fn summaries(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(user_text)
            .filter(|t| t.starts_with('#'))
            .collect()
    }
}

struct DropGuard(Arc<AtomicUsize>);

impl Drop for DropGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn user_text(r: &ChatRequest) -> String {
    r.messages
        .iter()
        .filter(|m| m.role == Role::User)
        .map(|m| m.content.clone())
        .collect()
}

impl AiClient for Fake {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async { Ok(vec![]) }.boxed()
    }
    fn chat(&self, request: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        let text = user_text(&request);
        let nth = {
            let mut r = self.requests.lock().unwrap();
            r.push(request);
            r.len() - 1
        };
        let hold = {
            let mut h = self.hold.lock().unwrap();
            h.take_if(|(n, _)| *n == nth).map(|(_, rx)| rx)
        };
        let mode = *self.mode.lock().unwrap();
        let dropped = self.dropped.clone();
        async move {
            if let Some(h) = hold {
                let _ = h.await;
            }
            match mode {
                Mode::Fail(e) => Err(e()),
                Mode::Hang => {
                    let guard = DropGuard(dropped);
                    let s = futures::stream::pending::<Result<String, AiError>>().map(move |t| {
                        let _ = &guard;
                        t
                    });
                    Ok(s.boxed())
                }
                Mode::Answer => {
                    let answer = match text.lines().next() {
                        Some(head) if head.starts_with('#') => {
                            format!("- [decision] Settled in {head}\n- Second point of {head}\n")
                        }
                        _ => "- Reply to Bob\n- Review the plan\n".to_string(),
                    };
                    let tokens: Vec<Result<String, AiError>> = answer
                        .split_inclusive(' ')
                        .map(|t| Ok(t.to_string()))
                        .collect();
                    Ok(futures::stream::iter(tokens).boxed())
                }
            }
        }
        .boxed()
    }
    fn embed(&self, _: &str, _: Vec<String>) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        async { Err(AiError::BadResponse) }.boxed()
    }
}

fn t(secs: i64) -> String {
    format!("{secs}.000000")
}

/// w1: `general` (Bob mentions me an hour ago) and `random` (an hour ago);
/// `old` (unread, three days ago: only the Week period reads it). w2: a
/// direct message from Bob and `plans` (both an hour ago), and a followed
/// thread with two new replies.
fn providers() -> Vec<Arc<FakeProvider>> {
    let hour_ago = NOW - 3600;
    let days_ago = NOW - 3 * 86_400;
    let read = t(NOW - 10 * 86_400);
    let make = |id: &str| {
        let p = Arc::new(
            FakeProvider::new(id, uid("u1")).with_capabilities(Capabilities {
                thread_inbox: true,
                ..Capabilities::default()
            }),
        );
        p.add_member(member("u1", "Me"));
        p.add_member(member("u2", "Bob"));
        p
    };
    let unread = |p: &FakeProvider, id: &str, name: &str, at: i64, mentions: u32| {
        let mut c = conv(id, name);
        c.unread = true;
        c.mentions = mentions;
        c.last_read = Some(ts(&read));
        c.latest = Some(ts(&t(at)));
        p.add_conversation(c);
    };
    let w1 = make("w1");
    unread(&w1, "C1", "general", hour_ago, 1);
    unread(&w1, "C2", "random", hour_ago + 1, 0);
    unread(&w1, "C3", "old", days_ago, 0);
    let mut ask = msg("C1", &t(hour_ago), "can you check the launch notes");
    ask.author = Some(uid("u2"));
    ask.mentions = Arc::from([domain::Mention::User(uid("u1"))]);
    w1.add_message(ask);
    let mut lunch = msg("C2", &t(hour_ago + 1), "lunch at noon");
    lunch.author = Some(uid("u2"));
    w1.add_message(lunch);
    let mut plan = msg("C3", &t(days_ago), "the old plan");
    plan.author = Some(uid("u2"));
    w1.add_message(plan);
    let w2 = make("w2");
    let mut dm = conv("D9", "Bob");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    dm.unread = true;
    dm.last_read = Some(ts(&read));
    dm.latest = Some(ts(&t(hour_ago)));
    w2.add_conversation(dm);
    let mut hi = msg("D9", &t(hour_ago), "are you free tomorrow");
    hi.author = Some(uid("u2"));
    w2.add_message(hi);
    unread(&w2, "C5", "plans", hour_ago, 0);
    let mut p5 = msg("C5", &t(hour_ago), "roadmap moved");
    p5.author = Some(uid("u2"));
    w2.add_message(p5);
    let mut root = msg("C5", &t(hour_ago - 60), "notarisation retry");
    root.author = Some(uid("u2"));
    w2.add_message(root.clone());
    w2.set_thread_inbox(vec![InboxThread {
        root: root.id.clone(),
        unread_replies: 2,
        mentions: 0,
        latest: ts(&t(hour_ago)),
    }]);
    vec![w1, w2]
}

fn setup(cx: &mut TestAppContext, settings: &str, fake: &Fake, ps: Vec<Arc<FakeProvider>>) -> Env {
    let e = env_with(cx, settings, ps);
    let fake = fake.clone();
    cx.update(|cx| {
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(AppSecrets::new(Arc::new(MemoryKeychain::new())));
        cx.set_global(components::NowGlobal(Arc::new(domain::FixedNow(
            jiff::Timestamp::from_second(NOW).unwrap(),
        ))));
        components::set_time_zone(cx, jiff::tz::TimeZone::UTC);
        cx.set_global(AiClients::new(move |_| {
            fake.clients.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(fake.clone()) as Arc<dyn AiClient>)
        }));
        cx.set_global(AppDirs {
            data: e.data.clone(),
            cache: e.cache.clone(),
        });
    });
    e
}

type View<'a> = (gpui::Entity<RootView>, &'a mut gpui::VisualTestContext);

fn window<'a>(cx: &'a mut TestAppContext, e: &Env) -> View<'a> {
    let r = e.registry.clone();
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|window, cx| RootView::new(&r, st, window, cx));
    let shown = view.clone();
    settle_visual_until(vcx, |vcx| {
        shown.read_with(vcx, |v, _| v.session().is_some())
    });
    // Both workspaces have bootstrapped (their conversations are known).
    let ws = vcx.update(|_, cx| cx.global::<parla::workspaces::WorkspacesHandle>().0.clone());
    settle_visual_until(vcx, |vcx| {
        ws.read_with(vcx, |w, cx| {
            w.sessions().count() == 2
                && w.sessions()
                    .all(|s| s.read(cx).sync_progress().directory.is_some())
        })
    });
    (view, vcx)
}

fn data(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) -> CatchUpAllData {
    view.read_with(cx, |v, cx| {
        v.catch_up_all_view(cx)
            .expect("the catch-up is open")
            .read(cx)
            .data()
            .clone()
    })
}

/// Opens the view and waits until `done` holds for what it shows.
fn open_until(
    view: &gpui::Entity<RootView>,
    cx: &mut gpui::VisualTestContext,
    done: impl Fn(&CatchUpAllData) -> bool,
) -> CatchUpAllData {
    cx.dispatch_action(CatchUpAll);
    wait(view, cx, done)
}

fn wait(
    view: &gpui::Entity<RootView>,
    cx: &mut gpui::VisualTestContext,
    done: impl Fn(&CatchUpAllData) -> bool,
) -> CatchUpAllData {
    let v = view.clone();
    settle_visual_until(cx, |cx| {
        v.read_with(cx, |v, cx| {
            v.catch_up_all_view(cx)
                .is_some_and(|c| done(c.read(cx).data()))
        })
    });
    data(view, cx)
}

fn ready(d: &CatchUpAllData) -> bool {
    d.status == CatchUpStatus::Ready
}

#[gpui::test]
async fn one_card_per_workspace_with_replies_actions_and_threads(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let e = setup(cx, AI_ON, &fake, providers());
    let (view, cx) = window(cx, &e);
    let d = open_until(&view, cx, ready);
    let names: Vec<&str> = d.workspaces.iter().map(|w| &*w.name).collect();
    assert_eq!(names, ["w1", "w2"]);
    let w1 = &d.workspaces[0];
    assert_eq!(w1.state, SummaryState::Done);
    assert_eq!(w1.conversations, 2, "the old conversation is outside 24h");
    assert_eq!(w1.messages, 2);
    let sources: Vec<&str> = w1.bullets.iter().map(|b| &*b.source).collect();
    assert_eq!(sources, ["#general", "#general", "#random", "#random"]);
    assert_eq!(
        &*w1.bullets[0].text, "Settled in #general",
        "the mark is taken off"
    );
    assert_eq!(w1.chip, WorkspaceChip::Reply(1), "Bob asked me in general");
    let w2 = &d.workspaces[1];
    assert_eq!(w2.chip, WorkspaceChip::Reply(1), "Bob wrote to me directly");
    // Needs your reply: the mention and the direct message, no model involved.
    let replies: Vec<(&str, &str)> = d.replies.iter().map(|r| (&*r.author, &*r.text)).collect();
    assert_eq!(
        replies,
        [
            ("Bob", "can you check the launch notes"),
            ("Bob", "are you free tomorrow")
        ]
    );
    assert_eq!(
        d.actions,
        ActionItems::Ready(vec!["Reply to Bob".into(), "Review the plan".into()])
    );
    assert_eq!(d.threads.len(), 1, "{:?}", d.threads);
    assert_eq!(d.threads[0].replies, 2);
    assert_eq!(&*d.threads[0].title, "notarisation retry");
    // One request per conversation, each with only its own text, then one
    // for the action items over the summaries.
    let sums = fake.summaries();
    assert_eq!(sums.len(), 4, "{sums:?}");
    assert!(sums[0].contains("launch notes") && !sums[0].contains("lunch"));
    assert!(sums.iter().all(|s| !s.contains("old plan")));
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 5);
    assert!(user_text(&reqs[4]).contains("w1: Settled in #general"));
}

#[gpui::test]
async fn the_period_picks_which_messages_are_read(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let e = setup(cx, AI_ON, &fake, providers());
    let (view, cx) = window(cx, &e);
    let d = open_until(&view, cx, ready);
    assert_eq!(d.period, CatchUpPeriod::Day);
    assert!(fake.summaries().iter().all(|s| !s.contains("old plan")));
    let v = view.read_with(cx, |v, cx| v.catch_up_all_view(cx).cloned().unwrap());
    let before = fake.requests().len();
    v.update(cx, |v, cx| v.set_period(CatchUpPeriod::Week, cx));
    let d = wait(&view, cx, |d| {
        ready(d) && d.workspaces[0].conversations == 3
    });
    assert_eq!(d.period, CatchUpPeriod::Week);
    let week: Vec<String> = fake.summaries()[before..].to_vec();
    assert!(week.iter().any(|s| s.contains("the old plan")), "{week:?}");
    // Today (since midnight UTC, 2 hours ago) still has the hour-old ones.
    v.update(cx, |v, cx| v.set_period(CatchUpPeriod::Today, cx));
    let d = wait(&view, cx, |d| {
        ready(d) && d.period == CatchUpPeriod::Today && d.workspaces[0].conversations == 2
    });
    assert_eq!(d.workspaces[0].messages, 2);
}

#[gpui::test]
async fn ai_off_still_lists_who_needs_a_reply(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let e = setup(cx, r#"{ "locale": "en" }"#, &fake, providers());
    let (view, cx) = window(cx, &e);
    let d = open_until(&view, cx, |d| d.replies.len() == 2);
    assert_eq!(d.status, CatchUpStatus::Problem(AiProblem::Off));
    assert_eq!(fake.clients.load(Ordering::SeqCst), 0, "no client is made");
    assert!(fake.requests().is_empty(), "no model call");
    assert!(
        d.workspaces
            .iter()
            .all(|w| w.state == SummaryState::Skipped && w.bullets.is_empty())
    );
    assert_eq!(d.actions, ActionItems::Omitted);
}

#[gpui::test]
async fn closing_cancels_the_request_in_flight(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Hang);
    let e = setup(cx, AI_ON, &fake, providers());
    let (view, cx) = window(cx, &e);
    let f = fake.clone();
    cx.dispatch_action(CatchUpAll);
    settle_visual_until(cx, |_| !f.requests().is_empty());
    for _ in 0..10 {
        cx.run_until_parked();
    }
    assert_eq!(fake.requests().len(), 1, "one request at a time");
    assert_eq!(fake.dropped.load(Ordering::SeqCst), 0);
    cx.dispatch_action(CatchUpAll);
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |v, cx| v.catch_up_all_view(cx).is_none()),
        "asking again closes it"
    );
    assert_eq!(
        fake.dropped.load(Ordering::SeqCst),
        1,
        "the answer is dropped"
    );
    for _ in 0..10 {
        cx.run_until_parked();
    }
    assert_eq!(fake.requests().len(), 1, "nothing more is asked");
}

#[gpui::test]
async fn a_failing_server_shows_the_card(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Fail(|| AiError::NotReachable));
    let e = setup(cx, AI_ON, &fake, providers());
    let (view, cx) = window(cx, &e);
    let d = open_until(&view, cx, |d| matches!(d.status, CatchUpStatus::Problem(_)));
    assert_eq!(
        d.status,
        CatchUpStatus::Problem(AiProblem::NotReachable {
            provider: "Ollama".into(),
            endpoint: "localhost:11434".into(),
        })
    );
    assert_eq!(fake.requests().len(), 1, "stops at the first failure");
    // Regenerate once the server answers.
    *fake.mode.lock().unwrap() = Mode::Answer;
    let v = view.read_with(cx, |v, cx| v.catch_up_all_view(cx).cloned().unwrap());
    v.update(cx, |v, cx| v.regenerate(cx));
    wait(&view, cx, ready);
}

#[gpui::test]
async fn requests_are_bounded_per_workspace(cx: &mut TestAppContext) {
    use parla::catch_up::{MAX_MESSAGES, MAX_PROMPT_CHARS};
    use parla::catch_up_all::MAX_PER_WORKSPACE;
    let fake = Fake::new(Mode::Answer);
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_member(member("u2", "Bob"));
    let long = "word ".repeat(400);
    let n = MAX_MESSAGES + 10;
    for i in 0..(MAX_PER_WORKSPACE + 2) {
        let id = format!("C{i}");
        let mut c = conv(&id, &format!("chan{i}"));
        c.unread = true;
        c.last_read = Some(ts(&t(NOW - 7200)));
        c.latest = Some(ts(&t(NOW - 7200 + n as i64)));
        p.add_conversation(c);
        for k in 1..=n {
            let mut m = msg(&id, &t(NOW - 7200 + k as i64), &long);
            m.author = Some(uid("u2"));
            p.add_message(m);
        }
    }
    let e = setup(cx, AI_ON, &fake, vec![p]);
    let r = e.registry.clone();
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&r, st, window, cx));
    let shown = view.clone();
    settle_visual_until(cx, |cx| {
        shown.read_with(cx, |v, cx| {
            v.session()
                .is_some_and(|s| s.read(cx).sync_progress().directory.is_some())
        })
    });
    let d = open_until(&view, cx, ready);
    assert_eq!(d.workspaces[0].conversations as usize, MAX_PER_WORKSPACE);
    let sums = fake.summaries();
    assert_eq!(sums.len(), MAX_PER_WORKSPACE);
    for s in &sums {
        assert!(s.chars().count() <= MAX_PROMPT_CHARS, "{}", s.len());
        assert!(s.lines().count() <= MAX_MESSAGES + 1);
    }
    assert!(d.workspaces[0].messages as usize <= MAX_PER_WORKSPACE * MAX_MESSAGES);
}

#[gpui::test]
async fn a_workspace_that_did_not_opt_in_is_not_summarised(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let e = setup(cx, &AI_ON.replace(r#", "fake/w2""#, ""), &fake, providers());
    let (view, cx) = window(cx, &e);
    let d = open_until(&view, cx, ready);
    assert_eq!(d.workspaces[1].state, SummaryState::Skipped);
    assert!(d.workspaces[1].bullets.is_empty());
    assert!(!d.workspaces[0].bullets.is_empty());
}

/// Opens the catch-up, changes the settings while request `nth` is in
/// flight, lets it answer and waits for the run to end.
fn change_mid_run(
    cx: &mut TestAppContext,
    before: &str,
    nth: usize,
    after: &str,
    then: impl FnOnce(&Fake, CatchUpAllData),
) {
    let fake = Fake::new(Mode::Answer);
    let e = setup(cx, before, &fake, providers());
    let (release, hold) = futures::channel::oneshot::channel();
    *fake.hold.lock().unwrap() = Some((nth, hold));
    let (view, cx) = window(cx, &e);
    let f = fake.clone();
    cx.dispatch_action(CatchUpAll);
    settle_visual_until(cx, |_| f.requests().len() == nth + 1);
    std::fs::write(e.config.join("settings.json"), after).unwrap();
    cx.update(|_, cx| cx.update_global::<settings::SettingsStore, _>(|s, _| s.reload()));
    cx.run_until_parked();
    release.send(()).unwrap();
    let d = wait(&view, cx, |d| d.status != CatchUpStatus::Generating);
    for _ in 0..10 {
        cx.run_until_parked();
    }
    then(&fake, d);
}

#[gpui::test]
async fn turning_ai_off_mid_run_sends_nothing_more(cx: &mut TestAppContext) {
    let off = AI_ON.replace("\"enabled\": true", "\"enabled\": false");
    change_mid_run(cx, AI_ON, 0, &off, |fake, d| {
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(d.status, CatchUpStatus::Problem(AiProblem::Off));
        assert_eq!(d.actions, ActionItems::Omitted);
    });
}

#[gpui::test]
async fn a_workspace_opted_out_mid_run_sends_nothing_more_of_it(cx: &mut TestAppContext) {
    let w2_only = AI_ON.replace("\"fake/w1\",", "");
    assert_ne!(w2_only, AI_ON);
    change_mid_run(cx, AI_ON, 0, &w2_only, |fake, d| {
        let later: Vec<String> = fake.requests()[1..].iter().map(user_text).collect();
        assert!(!later.is_empty(), "the other workspace goes on");
        assert!(
            later
                .iter()
                .all(|t| !t.contains("general") && !t.contains("random")),
            "{later:?}"
        );
        assert_eq!(d.status, CatchUpStatus::Ready);
    });
}

#[gpui::test]
async fn the_dm_switch_turned_on_mid_run_keeps_the_dm_out(cx: &mut TestAppContext) {
    // A remote server with DMs allowed, then the switch goes on.
    let allowed = AI_ON.replace(
        "\"enabled\": true",
        "\"enabled\": true, \"endpoint\": \"http://models.example.com:11434\", \"never_send_dms\": false",
    );
    let withheld = allowed.replace("\"never_send_dms\": false", "\"never_send_dms\": true");
    assert_ne!(allowed, withheld);
    change_mid_run(cx, &allowed, 0, &withheld, |fake, d| {
        let sent: Vec<String> = fake.requests().iter().map(user_text).collect();
        assert!(sent.len() > 1, "channels go on: {sent:?}");
        assert!(
            sent.iter().all(|t| !t.contains("are you free tomorrow")),
            "{sent:?}"
        );
        assert_eq!(d.status, CatchUpStatus::Ready);
    });
}

#[gpui::test]
async fn turning_ai_off_during_a_later_request_sends_nothing_more(cx: &mut TestAppContext) {
    let off = AI_ON.replace("\"enabled\": true", "\"enabled\": false");
    change_mid_run(cx, AI_ON, 1, &off, |fake, d| {
        assert_eq!(fake.requests().len(), 2);
        assert_eq!(d.status, CatchUpStatus::Problem(AiProblem::Off));
    });
}

/// The account goes before the media cache, so a removal can fail with the
/// workspace already gone; the run must have stopped sending it by then.
#[gpui::test]
async fn a_workspace_removed_mid_run_sends_nothing_more_of_it(cx: &mut TestAppContext) {
    let fake = Fake::new(Mode::Answer);
    let e = setup(cx, AI_ON, &fake, providers());
    let media = e.cache.join("media/fake/w1");
    let (release, hold) = futures::channel::oneshot::channel();
    *fake.hold.lock().unwrap() = Some((0, hold));
    let (_view, cx) = window(cx, &e);
    let f = fake.clone();
    cx.dispatch_action(CatchUpAll);
    settle_visual_until(cx, |_| f.requests().len() == 1);
    // A file where the media directory belongs: that step of the removal fails.
    let _ = std::fs::remove_dir_all(&media);
    std::fs::create_dir_all(media.parent().unwrap()).unwrap();
    std::fs::write(&media, b"x").unwrap();
    let ws = cx.update(|_, cx| cx.global::<parla::workspaces::WorkspacesHandle>().0.clone());
    let removal = ws.update(cx, |w, cx| {
        w.remove(&settings::WorkspaceKey::new("fake", "w1"), cx)
    });
    cx.run_until_parked();
    let _ = release.send(());
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(removal.await.is_err());
    let later: Vec<String> = fake.requests()[1..].iter().map(user_text).collect();
    assert!(
        later
            .iter()
            .all(|t| !t.contains("general") && !t.contains("random")),
        "{later:?}"
    );
}
