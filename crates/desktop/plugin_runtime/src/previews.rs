//! Link previews under messages (spec 10.8).
//!
//! The timeline asks for the previews of a visible message on each frame;
//! this service is the cache behind that call. It keeps at most 64 entries
//! per plugin, one render per URL in flight, and shows an expired entry
//! while it re-renders. Renders run off the UI thread and answer on it;
//! nothing is polled.

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use client_plugin_host::renderer::MIN_CACHE_SECONDS;
use client_plugin_view::{ViewEvent, ViewId, ViewTree};
use components::plugin_view::LinkGate;
use components::timeline::{LinkPreview, LinkPreviewState};
use domain::{Block, ContentParser, ConversationId, Inline, Message, MessageId};
use gpui::{App, Global, SharedString};
use lru::LruCache;
use settings::PluginsSettings;

use super::PluginManager;
use super::manager::on_runtime;

/// Draws the conversation that shows a card again. The app builds it once
/// per session or window from the session's weak handle (an entity update
/// that notifies: gpui-fast stamps a bare `cx.notify(id)` as unchanged, so a
/// held Timeline row would keep its "Loading" card).
pub type Notify = Arc<dyn Fn(&mut App) + Send + Sync>;

/// Runs once a view event's call to its plugin ended, with how it ended.
pub type EventDone = Box<dyn FnOnce(Result<(), String>, &mut App)>;

fn notify_session(session: &Notify, cx: &mut App) {
    session(cx);
}

/// Bounded cache per plugin, by URL.
const MAX_PER_PLUGIN: usize = 64;

/// Cards drawn under a message by themselves: its first links.
const AUTO_CARDS: usize = 3;
/// Most cards under one message, counting the ones asked for from its menu.
const MAX_CARDS: usize = 6;
/// Links of a message looked at, in document order.
const LINK_SCAN: usize = 16;
/// Messages whose extra links were asked for that are remembered.
const MAX_ASKED: usize = 64;
/// Messages whose links are remembered, least recently drawn out first.
pub const MAX_URL_ENTRIES: usize = 512;

/// The plugin that creates GitHub issues from a message, and the `gh`
/// program an older package of it posts through.
pub const ISSUE_PLUGIN: &str = "github";
pub const ISSUE_PROGRAM: &str = "gh";
/// What the app hands that plugin (its `issue-draft` form): the message's
/// text, its link and each of its links.
pub const ISSUE_DRAFT_FORM: &str = "issue-draft";
pub const ISSUE_DRAFT_TEXT: &str = "text";
pub const ISSUE_DRAFT_LINK: &str = "link";
pub const ISSUE_DRAFT_URL: &str = "url";
/// The form a plugin's message action hands the message over in (see
/// [`message_handoff`]): `action` is the entry's id, then the fields of the
/// issue form.
pub const MESSAGE_ACTION_FORM: &str = "message-action";
/// The `action` field of [`MESSAGE_ACTION_FORM`].
pub const MESSAGE_ACTION_ID: &str = "action";

/// The state kept for one URL.
#[derive(Clone)]
struct Entry {
    view: ViewId,
    state: State,
    expires: Instant,
    /// The conversation showing this card, woken when a refresh comes due.
    session: Option<Notify>,
}

#[derive(Clone)]
enum State {
    Loading,
    Tree(Arc<ViewTree>),
    /// The timeline shows its own localised "Failed" line for an empty why.
    Failed(SharedString),
}

impl State {
    fn public(&self) -> LinkPreviewState {
        match self {
            Self::Loading => LinkPreviewState::Loading,
            Self::Tree(tree) => LinkPreviewState::Ready(tree.clone()),
            Self::Failed(why) => LinkPreviewState::Failed(why.clone()),
        }
    }
}

#[derive(Default)]
struct PluginCache {
    entries: HashMap<String, Entry>,
    /// Oldest first, so eviction is O(1).
    order: VecDeque<String>,
    /// The links this plugin's cards may open, built once from its manifest
    /// (the cache is dropped with the instance when its settings change).
    links: Option<LinkGate>,
    /// Views of entries pushed out by [`Self::put`], whose pictures the next
    /// [`LinkPreviews::start_queued`] frees.
    evicted: Vec<ViewId>,
}

impl PluginCache {
    fn links(&mut self, manifest: &client_plugin_host::manifest::Manifest) -> LinkGate {
        self.links
            .get_or_insert_with(|| super::ui::OpenUrlHosts::from_manifest(manifest).gate())
            .clone()
    }

    fn view(&self, plugin: &str) -> ViewId {
        super::ui::next_view_id(plugin)
    }

    fn get(&self, url: &str) -> Option<&Entry> {
        self.entries.get(url)
    }

    fn put(&mut self, url: &str, entry: Entry) {
        if !self.entries.contains_key(url) {
            self.order.push_back(url.to_owned());
            while self.order.len() > MAX_PER_PLUGIN {
                let Some(old) = self.order.pop_front() else {
                    break;
                };
                if let Some(gone) = self.entries.remove(&old) {
                    self.evicted.push(gone.view);
                }
            }
        }
        self.entries.insert(url.to_owned(), entry);
    }
}

/// Links the user asked to preview from a message's menu (past the cards
/// drawn by themselves), by message; the oldest message goes first.
#[derive(Default)]
struct Asked {
    by_message: HashMap<MessageId, Vec<SharedString>>,
    order: VecDeque<MessageId>,
}

impl Asked {
    fn of(&self, id: &MessageId) -> &[SharedString] {
        self.by_message.get(id).map_or(&[], Vec::as_slice)
    }

    fn add(&mut self, id: &MessageId, urls: Vec<SharedString>) {
        if urls.is_empty() {
            return;
        }
        match self.by_message.get_mut(id) {
            Some(list) => list.extend(urls),
            None => {
                self.by_message.insert(id.clone(), urls);
                self.order.push_back(id.clone());
                while self.order.len() > MAX_ASKED {
                    let Some(old) = self.order.pop_front() else {
                        break;
                    };
                    self.by_message.remove(&old);
                }
            }
        }
    }
}

/// The links of the messages drawn lately, so a frame does not parse each
/// visible message again to find them. An entry is of a message while its
/// text and extension are the very ones it was read from (compared by
/// identity, as the timeline's parse cache does) and its edit stamp is the
/// same; the kept `Arc`s cannot be mistaken for new ones at their address.
struct Urls(LruCache<MessageId, UrlsEntry>);

struct UrlsEntry {
    edited: Option<domain::MessageTs>,
    text: Arc<str>,
    ext: domain::ProviderExt,
    urls: Arc<[SharedString]>,
}

impl Default for Urls {
    fn default() -> Self {
        Self(LruCache::new(
            NonZeroUsize::new(MAX_URL_ENTRIES).expect("non-zero"),
        ))
    }
}

impl Urls {
    fn get(&mut self, m: &Message) -> Option<Arc<[SharedString]>> {
        let hit = self.0.get(&m.id)?;
        (Arc::ptr_eq(&hit.text, &m.text) && hit.ext.ptr_eq(&m.ext) && hit.edited == m.edited)
            .then(|| hit.urls.clone())
    }

    fn put(&mut self, m: &Message, urls: Arc<[SharedString]>) {
        self.0.put(
            m.id.clone(),
            UrlsEntry {
                edited: m.edited.clone(),
                text: m.text.clone(),
                ext: m.ext.clone(),
                urls,
            },
        );
    }
}

/// The links of a message that get a card: its first few, then the ones
/// asked for, at most [`MAX_CARDS`].
fn shown(urls: &[SharedString], asked: &[SharedString]) -> Vec<SharedString> {
    urls.iter()
        .enumerate()
        .filter(|(i, url)| *i < AUTO_CARDS || asked.contains(url))
        .map(|(_, url)| url.clone())
        .take(MAX_CARDS)
        .collect()
}

/// The links a previewer `handles` that have no card yet and still fit.
fn unshown<'a>(
    urls: &'a [SharedString],
    asked: &[SharedString],
    handles: impl Fn(&str) -> bool,
) -> Vec<&'a SharedString> {
    let drawn = shown(urls, asked);
    urls.iter()
        .filter(|url| !drawn.contains(url) && handles(url))
        .take(MAX_CARDS.saturating_sub(drawn.len()))
        .collect()
}

/// The renderer plugin that draws `url`: its id and manifest.
fn renderer_of<'a>(
    renderers: &'a [(String, Arc<client_plugin_host::manifest::Manifest>)],
    url: &str,
) -> Option<&'a (String, Arc<client_plugin_host::manifest::Manifest>)> {
    let parsed = url::Url::parse(url).ok()?;
    renderers.iter().find(|(_, manifest)| {
        client_plugin_host::renderer::renderer_for(manifest, &parsed).is_some()
    })
}

#[derive(Default)]
struct Inner {
    /// See [`Asked`].
    asked: Asked,
    /// See [`Urls`].
    urls: Urls,
    plugins: HashMap<String, PluginCache>,
    inflight: HashSet<(String, String)>,
    /// One timer per view, at most four per plugin, panels included.
    refresh_views: HashSet<ViewId>,
    refresh_counts: HashMap<String, usize>,
    /// Whether the installed set has been read once.
    refreshed: bool,
    /// See [`LinkPreviews::observe_events`].
    observer: Option<EventObserver>,
    /// See [`LinkPreviews::delivered`].
    delivered: u64,
    /// Renders asked for while a frame was drawn, started after it by
    /// [`LinkPreviews::start_queued`]. Their keys are in `inflight` already,
    /// so a row drawn again before then queues nothing; at most one per URL
    /// and plugin, the number of visible rows at most.
    queued: Vec<Queued>,
    /// Set by a draw that found no renderer and the installed set unread:
    /// the settings to read it with, taken by [`LinkPreviews::start_queued`].
    refresh_wanted: Option<(PluginManager, PluginsSettings)>,
}

/// A render asked for during a draw.
struct Queued {
    id: String,
    url: SharedString,
    view: ViewId,
    conversation: ConversationId,
    this: Notify,
}

type EventObserver = Arc<dyn Fn(&ViewId, &ViewEvent) + Send + Sync>;

/// A global cache. Cheap to clone; the mutable part is behind one short lock.
#[derive(Clone, Default)]
pub struct LinkPreviews(Arc<Mutex<Inner>>);

impl Global for LinkPreviews {}

impl LinkPreviews {
    /// Installs the cache once. No plugin is loaded or called here.
    pub fn install(cx: &mut App) {
        if cx.try_global::<LinkPreviews>().is_none() {
            cx.set_global(LinkPreviews::default());
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The links of `m`, in document order, at most [`LINK_SCAN`]. The
    /// timeline asks on every frame for each visible row, so the message is
    /// parsed once and its links kept until it is edited or replaced.
    pub fn urls(&self, m: &Message, parser: &dyn ContentParser) -> Arc<[SharedString]> {
        if let Some(hit) = self.lock().urls.get(m) {
            return hit;
        }
        // Parsed outside the lock: a parser is the provider's code.
        let urls: Arc<[SharedString]> = Arc::from(links(&parser.parse(m), LINK_SCAN));
        self.lock().urls.put(m, urls.clone());
        urls
    }

    /// Messages whose links are kept (for tests: it stays bounded).
    pub fn url_entries(&self) -> usize {
        self.lock().urls.0.len()
    }

    /// The previews of `m` to draw now, in link order, at most three, and
    /// the renders started for them. See [`Self::read`] and
    /// [`Self::start_queued`]; the timeline calls them apart, so a draw
    /// writes nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn collect(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
        m: &Message,
        parser: &dyn ContentParser,
        conversation: ConversationId,
        this: Notify,
        cx: &mut App,
    ) -> Vec<LinkPreview> {
        let out = self.read(manager, plugins, m, parser, conversation, this, cx);
        self.start_queued(cx);
        out
    }

    /// The previews of `m` to draw now, in link order, at most three. Pure
    /// for the app: it changes no entity and starts nothing. A render that
    /// is due is queued (once per URL) for [`Self::start_queued`] after the
    /// frame; its answer notifies the conversation, and the next draw asks
    /// again while the row is visible.
    #[allow(clippy::too_many_arguments)]
    pub fn read(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
        m: &Message,
        parser: &dyn ContentParser,
        conversation: ConversationId,
        this: Notify,
        _cx: &App,
    ) -> Vec<LinkPreview> {
        let urls = self.urls(m, parser);
        if urls.is_empty() {
            return Vec::new();
        }
        let renderers = manager.renderers(plugins);
        let mut out = Vec::new();
        let drawn = shown(&urls, self.lock().asked.of(&m.id));
        for url in &drawn {
            let Some((id, manifest)) = renderer_of(&renderers, url) else {
                continue;
            };
            let (id, plugin) = (id.clone(), plugin_label(id, manifest));
            let (state, view, links) = {
                let mut inner = self.lock();
                let cache = inner.plugins.entry(id.clone()).or_default();
                let links = cache.links(manifest);
                let (state, view, expired) = if let Some(entry) = cache.get(url) {
                    let expired = Instant::now() >= entry.expires;
                    (entry.state.clone(), entry.view.clone(), expired)
                } else {
                    let view = cache.view(&id);
                    let entry = Entry {
                        view: view.clone(),
                        state: State::Loading,
                        expires: Instant::now(),
                        session: Some(this.clone()),
                    };
                    cache.put(url, entry);
                    (State::Loading, view, true)
                };
                if expired && inner.inflight.insert((id.clone(), url.to_string())) {
                    inner.queued.push(Queued {
                        id: id.clone(),
                        url: url.clone(),
                        view: view.clone(),
                        conversation: conversation.clone(),
                        this: this.clone(),
                    });
                }
                (state, view, links)
            };
            out.push(LinkPreview {
                view,
                url: url.clone(),
                plugin: plugin.clone(),
                links,
                state: state.public(),
            });
        }
        if out.is_empty() {
            let mut inner = self.lock();
            if !inner.refreshed {
                // No installed renderer yet: the installed set is loaded
                // once, after the frame. The next frame sees the manifests
                // without polling.
                inner.refreshed = true;
                inner.refresh_wanted = Some((manager.clone(), plugins.clone()));
            }
        }
        out
    }

    /// Whether a draw queued work for [`Self::start_queued`].
    pub fn has_queued(&self) -> bool {
        let inner = self.lock();
        !inner.queued.is_empty() || inner.refresh_wanted.is_some()
    }

    /// Starts the renders and the installed-set read that draws queued, off
    /// the UI thread. Called after the frame, never while drawing.
    pub fn start_queued(&self, cx: &mut App) {
        let (queued, refresh, evicted) = {
            let mut inner = self.lock();
            let evicted: Vec<ViewId> = inner
                .plugins
                .values_mut()
                .flat_map(|cache| std::mem::take(&mut cache.evicted))
                .collect();
            (
                std::mem::take(&mut inner.queued),
                inner.refresh_wanted.take(),
                evicted,
            )
        };
        // The cards that left the cache take their pictures with them.
        for view in &evicted {
            components::plugin_images::forget(cx, view);
        }
        for q in queued {
            self.start(q.id, q.url, q.view, q.conversation, q.this, cx);
        }
        if let Some((manager, settings)) = refresh {
            let handle = app_core::runtime::handle(cx);
            cx.spawn(async move |_cx| {
                // A failed refresh is logged there; the next draw asks again.
                let _ = on_runtime(handle, async move { manager.refresh(&settings).await }).await;
            })
            .detach();
        }
    }

    /// The name of the previewer that would draw a link of `m` that shows no
    /// card yet (past the first few), for the message's menu.
    pub fn offer(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
        m: &Message,
        parser: &dyn ContentParser,
    ) -> Option<SharedString> {
        let urls = self.urls(m, parser);
        if urls.len() <= AUTO_CARDS {
            return None;
        }
        let renderers = manager.renderers(plugins);
        let inner = self.lock();
        let first = *unshown(&urls, inner.asked.of(&m.id), |url| {
            renderer_of(&renderers, url).is_some()
        })
        .first()?;
        renderer_of(&renderers, first).map(|(id, manifest)| plugin_label(id, manifest))
    }

    /// Draws cards for the links of `m` that show none yet (the menu's
    /// preview action). The next draw of the message renders them.
    pub fn request(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
        m: &Message,
        parser: &dyn ContentParser,
    ) {
        let urls = self.urls(m, parser);
        let renderers = manager.renderers(plugins);
        let mut inner = self.lock();
        let more: Vec<SharedString> = unshown(&urls, inner.asked.of(&m.id), |url| {
            renderer_of(&renderers, url).is_some()
        })
        .into_iter()
        .cloned()
        .collect();
        inner.asked.add(&m.id, more);
    }

    /// The name of the plugin that can create an issue from a message, for
    /// the message's menu: the GitHub plugin, installed and on, with the
    /// API grant its issue form posts through (an older package posts
    /// through the `gh issue create` write in its manifest, and needs a `gh`
    /// that can be run).
    pub fn issue_offer(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
    ) -> Option<SharedString> {
        let renderers = manager.renderers(plugins);
        let (id, manifest) = renderers.iter().find(|(id, _)| id == ISSUE_PLUGIN)?;
        let creates = manifest
            .capabilities
            .network
            .iter()
            .any(|host| host.as_str() == "api.github.com")
            // A package from before the API version posts through `gh`.
            || (manager.program_found(id, ISSUE_PROGRAM)
                && manifest.capabilities.exec.iter().any(|rule| {
                    rule.program == ISSUE_PROGRAM
                        && rule.write.iter().any(|shape| {
                            use client_plugin_host::manifest::ArgPattern::Literal;
                            matches!(
                                shape.0.as_slice(),
                                [Literal(a), Literal(b), ..] if a == "issue" && b == "create"
                            )
                        })
                }));
        creates.then(|| plugin_label(id, manifest))
    }

    /// Hands `m` to the issue plugin, which opens its issue form filled in
    /// from it. A view event like a press in one of its views: the plugin
    /// may open a panel, and nothing is created until the user presses
    /// Create issue in that form and confirms it there.
    #[allow(clippy::too_many_arguments)]
    pub fn create_issue(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
        m: &Message,
        parser: &dyn ContentParser,
        link: Option<String>,
        this: Notify,
        cx: &mut App,
    ) {
        let event = issue_draft(m, parser, link.as_deref());
        let view = super::ui::next_view_id(ISSUE_PLUGIN);
        self.event(manager, plugins, &view, event, this, cx);
    }

    /// Starts one queued render (its key is in `inflight`).
    fn start(
        &self,
        id: String,
        url: SharedString,
        view: ViewId,
        conversation: ConversationId,
        this: Notify,
        cx: &mut App,
    ) {
        // The key went into `inflight` when the render was queued.
        let key = (id.clone(), url.to_string());
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            self.lock().inflight.remove(&key);
            return;
        };
        let settings = cx
            .try_global::<settings::SettingsStore>()
            .map(|s| s.current().plugins.clone())
            .unwrap_or_else(plugins_fallback);
        let service = self.clone();
        let context = client_plugin_host::view::InvokeContext {
            conversation: Some(conversation.0.as_ref().to_owned()),
            ..Default::default()
        };
        // The plugin engine needs the app's Tokio runtime (its deadlines are
        // Tokio timers), and a render must not run on the UI thread.
        let handle = app_core::runtime::handle(cx);
        cx.spawn(async move |cx| {
            let (render_url, render_view) = (url.to_string(), view.clone());
            let out = on_runtime(handle, async move {
                manager
                    .render(&settings, &render_url, &render_view, context)
                    .await
            })
            .await
            // A render that panicked is a card that failed, like any other.
            .unwrap_or_else(|e| Err(e.to_string()))
            .map_err(|_| SharedString::default());
            cx.update(move |cx| {
                service.finish(&id, &url, &view, out, this, cx);
            });
        })
        .detach();
    }

    /// Stores one render under the same view id, so the card stays put.
    fn finish(
        &self,
        id: &str,
        url: &str,
        view: &ViewId,
        out: Result<client_plugin_host::renderer::Rendered, SharedString>,
        this: Notify,
        cx: &mut App,
    ) {
        let (state, ttl) = match out {
            Ok(rendered) => (
                State::Tree(Arc::new(rendered.tree)),
                rendered.cache_seconds.max(MIN_CACHE_SECONDS),
            ),
            Err(why) => (State::Failed(why), MIN_CACHE_SECONDS),
        };
        {
            let mut inner = self.lock();
            inner.inflight.remove(&(id.to_owned(), url.to_owned()));
            if let Some(cache) = inner.plugins.get_mut(id) {
                cache.put(
                    url,
                    Entry {
                        view: view.clone(),
                        state,
                        expires: Instant::now() + Duration::from_secs(u64::from(ttl)),
                        session: Some(this.clone()),
                    },
                );
            }
        }
        notify_session(&this, cx);
    }

    /// Drops a plugin's cached previews after its settings changed. The next
    /// draw renders again with the new instance; the old view ids are gone, so
    /// pending refreshes for them are dropped too.
    pub fn forget_plugin(&self, id: &str, cx: &mut App) {
        // The old view ids are gone: so are the pictures set for them.
        components::plugin_images::forget_plugin(cx, id);
        let sessions = {
            let mut inner = self.lock();
            inner.inflight.retain(|(plugin, _)| plugin != id);
            inner.queued.retain(|q| q.id != id);
            inner.refresh_counts.remove(id);
            let Some(cache) = inner.plugins.remove(id) else {
                return;
            };
            let mut sessions = Vec::new();
            for entry in cache.entries.values() {
                inner.refresh_views.remove(&entry.view);
                if let Some(session) = &entry.session {
                    sessions.push(session.clone());
                }
            }
            sessions
        };
        for session in sessions {
            notify_session(&session, cx);
        }
    }

    /// Whether a cached card is drawn from `view`.
    pub fn has_view(&self, view: &ViewId) -> bool {
        let Some(plugin) = view.split_once(':').map(|(p, _)| p) else {
            return false;
        };
        self.lock()
            .plugins
            .get(plugin)
            .is_some_and(|cache| cache.entries.values().any(|e| &e.view == view))
    }

    /// Draws the card of `view` again (a picture it shows was set).
    pub fn notify_view(&self, view: &ViewId, cx: &mut App) {
        let Some(plugin) = view.split_once(':').map(|(p, _)| p) else {
            return;
        };
        let session = self.lock().plugins.get(plugin).and_then(|cache| {
            cache
                .entries
                .values()
                .find(|e| &e.view == view)
                .and_then(|e| e.session.clone())
        });
        if let Some(session) = session {
            notify_session(&session, cx);
        }
    }

    /// A seam for the window's tests: `observer` sees every view event handed
    /// to [`Self::event`], before it is known whether a plugin takes it.
    #[doc(hidden)]
    pub fn observe_events(&self, observer: impl Fn(&ViewId, &ViewEvent) + Send + Sync + 'static) {
        self.lock().observer = Some(Arc::new(observer));
    }

    /// A seam for the window's tests: how many view events were handed on to
    /// the plugin manager.
    #[doc(hidden)]
    pub fn delivered(&self) -> u64 {
        self.lock().delivered
    }

    /// Delivers a click or input in a card to its plugin.
    pub fn event(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
        view: &ViewId,
        event: ViewEvent,
        this: Notify,
        cx: &mut App,
    ) {
        self.event_then(manager, plugins, view, event, this, None, cx);
    }

    /// [`Self::event`], then `done` runs with how the call ended (a panel
    /// frees its busy button there, or shows its error). It runs once, also
    /// when the event is not delivered at all.
    #[allow(clippy::too_many_arguments)]
    pub fn event_then(
        &self,
        manager: &PluginManager,
        plugins: &PluginsSettings,
        view: &ViewId,
        event: ViewEvent,
        this: Notify,
        done: Option<EventDone>,
        cx: &mut App,
    ) {
        let observer = self.lock().observer.clone();
        if let Some(observer) = observer {
            observer(view, &event);
        }
        // Host-assigned ids are `<plugin>:<n>`. Whether a card of that plugin
        // is cached says nothing about its panels, so that is not asked: the
        // manager drops an event for a plugin that is not installed.
        if !view.contains(':') {
            if let Some(done) = done {
                cx.defer(move |cx| done(Ok(()), cx));
            }
            return;
        }
        self.lock().delivered += 1;
        let manager = manager.clone();
        let settings = plugins.clone();
        let view = view.clone();
        let handle = app_core::runtime::handle(cx);
        cx.spawn(async move |cx| {
            let result = on_runtime(handle, async move {
                manager.view_event(&settings, &view, event).await
            })
            .await;
            cx.update(|cx| {
                notify_session(&this, cx);
                if let Some(done) = done {
                    // A runtime that went away is a failure too: nothing
                    // spins forever. No text: the panel says it in the
                    // user's language.
                    done(result.unwrap_or_else(|_| Err(String::new())), cx);
                }
            });
        })
        .detach();
    }

    /// Arms a one-shot refresh for a panel or a rendered link. At most one
    /// per view, four per plugin across both; `seconds` is already validated
    /// by the host (minimum five).
    pub fn refresh_after(&self, view: &ViewId, seconds: u32, cx: &mut App) {
        let Some(plugin) = view.split_once(':').map(|(p, _)| p.to_owned()) else {
            return;
        };
        {
            let mut inner = self.lock();
            if inner.refresh_views.contains(view) {
                return;
            }
            let used = *inner.refresh_counts.get(&plugin).unwrap_or(&0);
            if used >= 4 {
                return;
            }
            inner.refresh_views.insert(view.clone());
            inner.refresh_counts.insert(plugin.clone(), used + 1);
        }
        let service = self.clone();
        let view = view.clone();
        let plugin = plugin.clone();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_secs(u64::from(seconds)))
                .await;
            cx.update(|cx| service.arm_next(&plugin, &view, cx));
        })
        .detach();
    }

    fn arm_next(&self, plugin: &str, view: &ViewId, cx: &mut App) {
        let session = {
            let mut inner = self.lock();
            inner.refresh_views.remove(view);
            if let Some(used) = inner.refresh_counts.get_mut(plugin) {
                *used = used.saturating_sub(1);
            }
            inner
                .plugins
                .get_mut(plugin)
                .and_then(|cache| cache.entries.values_mut().find(|e| &e.view == view))
                .and_then(|entry| {
                    entry.expires = Instant::now();
                    entry.session.clone()
                })
        };
        if let Some(session) = session {
            notify_session(&session, cx);
        }
        // A panel needs a view event; a link preview re-renders on the next
        // frame of the conversation we just notified.
        let handle = cx.try_global::<super::ui::PluginUiHandle>().cloned();
        if let Some(handle) = handle {
            let is_panel = handle.0.read(cx).has_panel(view);
            if is_panel {
                handle.0.update(cx, |_, cx| {
                    cx.emit(super::ui::PluginUiEvent::Refresh(view.clone()))
                });
            }
        }
    }
}

/// The name on a card's plugin tag: the manifest's own, never the provider's.
fn plugin_label(id: &str, manifest: &client_plugin_host::manifest::Manifest) -> SharedString {
    match &manifest.name {
        client_plugin_host::manifest::LocalisedText::Literal(name) => name.clone().into(),
        client_plugin_host::manifest::LocalisedText::Key(_) => id.to_owned().into(),
    }
}

/// The `issue-draft` form for `m`: its text (the provider's plain text),
/// the link to it and its http(s) links, in order.
pub fn issue_draft(m: &Message, parser: &dyn ContentParser, link: Option<&str>) -> ViewEvent {
    let (text, urls) = message_parts(m, parser);
    let mut event = message_handoff(ISSUE_DRAFT_FORM, "", &text, link, &urls);
    if let ViewEvent::Submit { values, .. } = &mut event {
        // The issue form has no action field.
        values.remove(0);
    }
    event
}

/// The text a hand-off carries for `m` (the provider's plain text) and its
/// http(s) links, in order.
pub fn message_parts(m: &Message, parser: &dyn ContentParser) -> (String, Vec<SharedString>) {
    let text = if m.plain.trim().is_empty() {
        &m.text
    } else {
        &m.plain
    };
    (text.to_string(), links(&parser.parse(m), LINK_SCAN))
}

/// A message handed to a plugin as the submit of `form`: `action` (the
/// message action's id), `text`, `link` (the link to the message, empty
/// without one) and one `url` per link in it.
pub fn message_handoff(
    form: &str,
    action: &str,
    text: &str,
    link: Option<&str>,
    urls: &[SharedString],
) -> ViewEvent {
    use client_plugin_view::FieldValue::Text;
    let mut values = vec![
        (MESSAGE_ACTION_ID.to_owned(), Text(action.to_owned())),
        (ISSUE_DRAFT_TEXT.to_owned(), Text(text.to_owned())),
        (
            ISSUE_DRAFT_LINK.to_owned(),
            Text(link.unwrap_or_default().to_owned()),
        ),
    ];
    values.extend(
        urls.iter()
            .map(|url| (ISSUE_DRAFT_URL.to_owned(), Text(url.to_string()))),
    );
    ViewEvent::Submit {
        form: form.to_owned(),
        values,
    }
}

fn plugins_fallback() -> PluginsSettings {
    PluginsSettings::default()
}

/// Links in parsed rich text, in document order and deduplicated; the
/// blocks past the one that reaches `max` are not read.
fn links(rt: &domain::RichText, max: usize) -> Vec<SharedString> {
    fn walk(inlines: &[Inline], out: &mut Vec<SharedString>) {
        for i in inlines {
            if let Inline::Link { url, .. } = i {
                let url = url.as_ref();
                if (url.starts_with("https://") || url.starts_with("http://"))
                    && !out.iter().any(|u| u.as_ref() == url)
                {
                    out.push(SharedString::from(url.to_owned()));
                }
            }
        }
    }
    fn block(b: &Block, out: &mut Vec<SharedString>) {
        match b {
            Block::Paragraph(i) | Block::Heading(i) => walk(i, out),
            Block::Quote(items) => {
                for b in items {
                    block(b, out);
                }
            }
            Block::List { items, .. } => {
                for i in items {
                    walk(i, out);
                }
            }
            Block::Section { text, fields, .. } => {
                for b in text {
                    block(b, out);
                }
                for f in fields {
                    walk(f, out);
                }
            }
            Block::Table { rows, .. } => {
                for row in rows {
                    for cell in row {
                        walk(cell, out);
                    }
                }
            }
            Block::Columns(c) => {
                for b in c.rows.iter().flatten().flat_map(|c| &c.blocks) {
                    block(b, out);
                }
            }
            Block::Tiles(tiles) => {
                for t in tiles {
                    walk(&t.title, out);
                    walk(&t.subtitle, out);
                    for b in &t.body {
                        block(b, out);
                    }
                }
            }
            Block::Card(card) => {
                if let Some(title) = &card.title {
                    walk(std::slice::from_ref(title), out);
                }
                for b in &card.body {
                    block(b, out);
                }
                for (_, f) in &card.fields {
                    walk(f, out);
                }
                if let Some(f) = &card.footer {
                    walk(f, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for b in rt.blocks.iter() {
        block(b, &mut out);
        if out.len() >= max {
            break;
        }
    }
    out.truncate(max);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_links_are_deduplicated() {
        use domain::{RichText, Style};
        let inline = |url: &str| Inline::Link {
            url: url.into(),
            label: None,
            style: Style::default(),
        };
        let rt = RichText {
            blocks: Arc::from(vec![Block::Paragraph(vec![
                inline("https://github.com/o/r/pull/1"),
                inline("https://github.com/o/r/pull/1"),
                inline("ftp://github.com/o/r/pull/2"),
                inline("http://github.com/o/r/issues/3"),
            ])]),
        };
        let out = links(&rt, LINK_SCAN);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], "https://github.com/o/r/pull/1");
        assert_eq!(out[1], "http://github.com/o/r/issues/3");
    }

    #[test]
    fn an_issue_draft_carries_the_text_the_link_and_the_links() {
        use domain::{RichText, Style};
        struct Parser;
        impl ContentParser for Parser {
            fn parse(&self, _: &Message) -> RichText {
                let link = |url: &str| Inline::Link {
                    url: url.into(),
                    label: None,
                    style: Style::default(),
                };
                RichText {
                    blocks: Arc::from(vec![Block::Paragraph(vec![
                        link("https://github.com/o/r/pull/1"),
                        link("mailto:a@b.test"),
                        link("https://example.test/x"),
                    ])]),
                }
            }
        }
        let mut m = domain::test_support::msg("C1", "1.000001", "<https://github.com/o/r/pull/1>");
        m.plain = "Crash on start\nhttps://github.com/o/r/pull/1".into();
        let text = |s: &str| client_plugin_view::FieldValue::Text(s.to_owned());
        let ViewEvent::Submit { form, values } =
            issue_draft(&m, &Parser, Some("https://example.test/archives/C1/p1"))
        else {
            panic!("not a submit");
        };
        assert_eq!(form, ISSUE_DRAFT_FORM);
        assert_eq!(
            values,
            [
                (
                    "text".to_owned(),
                    text("Crash on start\nhttps://github.com/o/r/pull/1")
                ),
                (
                    "link".to_owned(),
                    text("https://example.test/archives/C1/p1")
                ),
                ("url".to_owned(), text("https://github.com/o/r/pull/1")),
                ("url".to_owned(), text("https://example.test/x")),
            ]
        );
        // No plain text: the message text; no link: an empty one.
        m.plain = "".into();
        let ViewEvent::Submit { values, .. } = issue_draft(&m, &Parser, None) else {
            panic!("not a submit");
        };
        assert_eq!(values[0].1, text("<https://github.com/o/r/pull/1>"));
        assert_eq!(values[1].1, text(""));
    }

    #[test]
    fn links_past_the_drawn_cards_are_offered_then_drawn_on_request() {
        let urls: Vec<SharedString> = (1..=8)
            .map(|i| SharedString::from(format!("https://github.com/o/r/pull/{i}")))
            .collect();
        let handled = |url: &str| !url.ends_with("/5");
        // Three cards by themselves; the rest is offered, the unhandled one not.
        assert_eq!(shown(&urls, &[]), urls[..3]);
        let offered = unshown(&urls, &[], handled);
        assert_eq!(offered, [&urls[3], &urls[5], &urls[6]]);
        // Asked for, they are drawn too, up to the cap; nothing is left over.
        let asked: Vec<SharedString> = offered.into_iter().cloned().collect();
        let drawn = shown(&urls, &asked);
        assert_eq!(drawn.len(), MAX_CARDS);
        assert_eq!(
            drawn[3..],
            [urls[3].clone(), urls[5].clone(), urls[6].clone()]
        );
        assert!(unshown(&urls, &asked, handled).is_empty());
    }

    #[test]
    fn asked_links_are_kept_per_message_and_bounded() {
        let mut asked = Asked::default();
        let id = |ts: &str| MessageId {
            conversation: ConversationId("C1".into()),
            ts: domain::MessageTs(ts.into()),
        };
        asked.add(&id("1"), vec!["https://github.com/o/r/pull/4".into()]);
        assert_eq!(asked.of(&id("1")), ["https://github.com/o/r/pull/4"]);
        assert!(asked.of(&id("2")).is_empty());
        for i in 0..MAX_ASKED + 1 {
            asked.add(
                &id(&format!("m{i}")),
                vec!["https://github.com/o/r/pull/9".into()],
            );
        }
        assert!(asked.of(&id("1")).is_empty(), "the oldest went first");
        assert_eq!(asked.by_message.len(), MAX_ASKED);
    }

    #[test]
    fn view_ids_are_host_assigned_and_bounded() {
        let mut cache = PluginCache::default();
        let first = cache.view("github");
        assert!(first.starts_with("github:"), "{first}");
        for i in 0..MAX_PER_PLUGIN + 5 {
            let url = format!("https://example.test/{i}");
            let view = cache.view("github");
            cache.put(
                &url,
                Entry {
                    view,
                    state: State::Loading,
                    expires: Instant::now(),
                    session: None,
                },
            );
        }
        assert_eq!(cache.entries.len(), MAX_PER_PLUGIN);
        assert!(cache.get("https://example.test/0").is_none());
        assert!(cache.get("https://example.test/9").is_some());
    }

    /// The session is woken through the notifier the app built (an entity
    /// update): a bare `cx.notify(id)` stamps nothing in gpui-fast and a held
    /// Timeline row would keep its "Loading" card.
    #[gpui::test]
    fn finishing_a_render_wakes_the_session_through_its_notifier(cx: &mut gpui::TestAppContext) {
        let service = LinkPreviews::default();
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = woken.clone();
        let this: Notify = Arc::new(move |_| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        cx.update(|cx| {
            service.finish(
                "github",
                "https://example.test/a",
                &"github:1".into(),
                Err("x".into()),
                this,
                cx,
            )
        });
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn forgetting_a_plugin_drops_its_queued_renders(cx: &mut gpui::TestAppContext) {
        let service = LinkPreviews::default();
        let queued = |id: &str| Queued {
            id: id.to_owned(),
            url: "https://example.test/a".into(),
            view: crate::ui::next_view_id(id),
            conversation: domain::test_support::cid("C1"),
            this: Arc::new(|_: &mut App| {}),
        };
        {
            let mut inner = service.lock();
            inner.queued.push(queued("gone"));
            inner.queued.push(queued("kept"));
        }
        cx.update(|cx| service.forget_plugin("gone", cx));
        let inner = service.lock();
        assert_eq!(inner.queued.len(), 1);
        assert_eq!(inner.queued[0].id, "kept");
    }

    /// GPUI's executor has no Tokio reactor and is the UI thread: every
    /// call into the plugin engine from this file goes through
    /// `on_runtime`. The behaviour is tested with the packaged plugin in
    /// `tests/plugins_github.rs`; this guard also covers `refresh`, which
    /// would only block the UI thread, and any call added later.
    #[test]
    fn every_engine_call_goes_through_the_tokio_runtime() {
        let source = include_str!("previews.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let wrapper = "on_runtime(handle,asyncmove{";
        let mut calls = 0;
        for call in ["manager.render(", "manager.view_event(", "manager.refresh("] {
            for (at, _) in code.match_indices(call) {
                calls += 1;
                assert!(
                    code[..at].ends_with(wrapper),
                    "`{call}` is awaited outside `on_runtime`"
                );
            }
        }
        assert_eq!(calls, 3, "render, view_event and refresh are each called");
    }

    fn seed(previews: &LinkPreviews, plugin: &str, url: &str) {
        let mut inner = previews.lock();
        let cache = inner.plugins.entry(plugin.to_owned()).or_default();
        let view = cache.view(plugin);
        cache.put(
            url,
            Entry {
                view,
                state: State::Tree(Arc::new(ViewTree {
                    nodes: Vec::new(),
                    header: None,
                })),
                // Still fresh for an hour: only a drop fetches it again.
                expires: Instant::now() + Duration::from_secs(3_600),
                session: None,
            },
        );
    }

    fn cached(previews: &LinkPreviews, plugin: &str, url: &str) -> bool {
        previews
            .lock()
            .plugins
            .get(plugin)
            .is_some_and(|cache| cache.get(url).is_some())
    }

    #[gpui::test]
    fn a_plugins_write_drops_its_cached_previews(cx: &mut gpui::TestAppContext) {
        use crate::ui::{UiBridge, UiSink as _};

        const PR: &str = "https://github.com/northwind/parla/pull/385";
        cx.update(|cx| {
            LinkPreviews::install(cx);
            crate::ui::install(cx);
        });
        let previews = cx.update(|cx| cx.global::<LinkPreviews>().clone());
        seed(&previews, "github", PR);
        seed(&previews, "other-plugin", "https://example.test/1");
        assert!(cached(&previews, "github", PR));

        // What the backend calls after one of the plugin's writes succeeds.
        let bridge = cx.update(|cx| cx.global::<UiBridge>().clone());
        bridge.wrote("github");
        cx.run_until_parked();

        // The next draw finds no entry and renders the card again.
        assert!(!cached(&previews, "github", PR));
        assert!(cached(&previews, "other-plugin", "https://example.test/1"));
    }
}
