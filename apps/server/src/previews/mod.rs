//! Link previews. After a message with links is committed, a
//! bounded queue and a fixed set of workers fetch the first few links through
//! the guarded fetcher, build cards and attach them with the normal write path
//! (a `message_updated` event). Preview images are fetched by the server too
//! and served from its own origin, so clients never contact third parties.

pub mod addr;
pub mod fetch;
pub mod html;

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use parla_server_ext::OrgContext;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::blob::{BlobStore, DiskBlobStore, body_of};
use crate::state::AppState;
use crate::store::{self, EventRow, PreviewImage, Storage, StoredCard, sql};
use fetch::{FetchConfig, Fetcher, Kind};

/// Settings of the link-preview feature (`[previews]` in the config file).
#[derive(Clone, Debug)]
pub struct PreviewConfig {
    /// The server-wide switch. Off removes the `link_previews` capability and
    /// nothing is ever fetched.
    pub enabled: bool,
    /// Links of one message that get a card.
    pub max_links: usize,
    /// Fetch workers (fixed; there is no per-message task).
    pub workers: usize,
    /// Messages waiting for a worker; beyond it new ones are skipped.
    pub queue: usize,
    /// Cached results (per URL).
    pub cache_entries: usize,
    pub cache_ttl_s: u64,
    /// Cached images kept in the blob store.
    pub image_keep: usize,
    /// Hosts that skip the address rules (names or address literals).
    pub allow_hosts: Vec<String>,
    /// Ports besides 80 and 443.
    pub allow_ports: Vec<u16>,
    pub connect_timeout_ms: u64,
    pub total_timeout_ms: u64,
    pub max_html_bytes: usize,
    pub max_image_bytes: usize,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_links: 3,
            workers: 2,
            queue: 256,
            cache_entries: 512,
            cache_ttl_s: 3600,
            image_keep: 2000,
            allow_hosts: vec![],
            allow_ports: vec![],
            connect_timeout_ms: 5_000,
            total_timeout_ms: 10_000,
            max_html_bytes: 512 * 1024,
            max_image_bytes: 2 * 1024 * 1024,
        }
    }
}

/// A result kept per URL.
#[derive(Clone)]
struct CachedMeta {
    title: Option<String>,
    description: Option<String>,
    site: Option<String>,
    image_sha: Option<String>,
}

struct Cache {
    map: HashMap<String, (u64, Option<CachedMeta>)>,
    order: VecDeque<String>,
    max: usize,
}

impl Cache {
    fn get(&mut self, url: &str, now: u64) -> Option<Option<CachedMeta>> {
        match self.map.get(url) {
            Some((exp, v)) if *exp > now => Some(v.clone()),
            Some(_) => {
                self.map.remove(url);
                self.order.retain(|k| k != url);
                None
            }
            None => None,
        }
    }

    fn put(&mut self, url: String, expires: u64, v: Option<CachedMeta>) {
        if self.map.insert(url.clone(), (expires, v)).is_none() {
            self.order.push_back(url);
        }
        while self.map.len() > self.max {
            match self.order.pop_front() {
                Some(k) => {
                    self.map.remove(&k);
                }
                None => break,
            }
        }
    }
}

/// Images fetched for the image proxy, kept briefly by address: a few entries
/// and a few bytes, so that a page full of the same picture asks the remote
/// host once.
const PROXY_ENTRIES: usize = 32;
const PROXY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct ProxyCache {
    map: HashMap<String, (u64, Arc<Vec<u8>>, &'static str)>,
    order: VecDeque<String>,
    bytes: usize,
}

impl ProxyCache {
    fn get(&mut self, url: &str, now: u64) -> Option<(Arc<Vec<u8>>, &'static str)> {
        match self.map.get(url) {
            Some((exp, b, m)) if *exp > now => Some((b.clone(), m)),
            Some(_) => {
                self.drop_url(url);
                None
            }
            None => None,
        }
    }

    fn drop_url(&mut self, url: &str) {
        if let Some((_, b, _)) = self.map.remove(url) {
            self.bytes -= b.len();
        }
        self.order.retain(|k| k != url);
    }

    fn put(&mut self, url: &str, expires: u64, body: Arc<Vec<u8>>, mime: &'static str) {
        self.drop_url(url);
        self.bytes += body.len();
        self.map.insert(url.to_owned(), (expires, body, mime));
        self.order.push_back(url.to_owned());
        while self.map.len() > PROXY_ENTRIES || self.bytes > PROXY_BYTES {
            let Some(k) = self.order.pop_front() else {
                break;
            };
            if let Some((_, b, _)) = self.map.remove(&k) {
                self.bytes -= b.len();
            }
        }
    }
}

struct Job {
    org: OrgContext<dyn Storage>,
    ws: String,
    conv: String,
    ts: u64,
}

pub struct Previews {
    cfg: PreviewConfig,
    public_url: String,
    pub fetcher: Fetcher,
    tx: mpsc::Sender<Job>,
    rx: Mutex<Option<mpsc::Receiver<Job>>>,
    /// Messages being worked on, with "changed meanwhile" flags.
    inflight: Mutex<HashMap<(String, u64), bool>>,
    cache: Mutex<Cache>,
    proxy_cache: Mutex<ProxyCache>,
    images: Option<Arc<DiskBlobStore>>,
    /// Jobs waiting or running per conversation, so one chatty conversation
    /// cannot fill the queue for the rest.
    queued: Mutex<HashMap<String, usize>>,
    /// Messages skipped because the queue was full.
    pub dropped: AtomicU64,
    /// Cards attached since start.
    pub attached: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Previews {
    pub fn new(cfg: &crate::Config, own: fetch::OwnHosts) -> Arc<Self> {
        let p = &cfg.previews;
        let fetch_cfg = FetchConfig {
            allow_hosts: p.allow_hosts.clone(),
            allow_ports: p.allow_ports.clone(),
            own_hosts: vec![],
            own_hosts_live: Some(own),
            own_addrs: cfg.listen_ips.clone(),
            connect_timeout: Duration::from_millis(p.connect_timeout_ms),
            total_timeout: Duration::from_millis(p.total_timeout_ms),
            max_html_bytes: p.max_html_bytes,
            max_image_bytes: p.max_image_bytes,
            ..FetchConfig::default()
        };
        let (tx, rx) = mpsc::channel(p.queue.max(1));
        let images = if p.enabled {
            DiskBlobStore::open(cfg.data_dir.join("preview-images"))
                .ok()
                .map(Arc::new)
        } else {
            None
        };
        Arc::new(Self {
            cfg: p.clone(),
            public_url: cfg.public_url.clone(),
            fetcher: Fetcher::new(fetch_cfg),
            tx,
            rx: Mutex::new(Some(rx)),
            inflight: Mutex::new(HashMap::new()),
            cache: Mutex::new(Cache {
                map: HashMap::new(),
                order: VecDeque::new(),
                max: p.cache_entries.max(1),
            }),
            proxy_cache: Mutex::new(ProxyCache::default()),
            images,
            queued: Mutex::new(HashMap::new()),
            dropped: AtomicU64::new(0),
            attached: AtomicU64::new(0),
        })
    }

    pub fn enabled(&self) -> bool {
        self.cfg.enabled
    }

    pub fn images(&self) -> Option<Arc<DiskBlobStore>> {
        self.images.clone()
    }

    /// Called after a commit with its events: queues messages that were
    /// posted or edited. Never blocks; a full queue skips (counted).
    pub fn notify(&self, org: &OrgContext<dyn Storage>, rows: &[EventRow]) {
        if !self.cfg.enabled {
            return;
        }
        for r in rows {
            if r.kind != "message_posted" && r.kind != "message_updated" {
                continue;
            }
            let (Some(conv), Some(ts)) = (
                r.payload.get("conversation").and_then(Value::as_str),
                r.payload.get("ts").and_then(Value::as_u64),
            ) else {
                continue;
            };
            let job = Job {
                org: org.clone(),
                ws: r.workspace.clone(),
                conv: conv.to_owned(),
                ts,
            };
            let cap = (self.cfg.queue / 8).max(2);
            let mut q = lock(&self.queued);
            let cur = q.get(conv).copied().unwrap_or(0);
            if cur >= cap || self.tx.try_send(job).is_err() {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            } else {
                *q.entry(conv.to_owned()).or_insert(0) += 1;
            }
        }
    }

    /// Starts the fixed workers (once).
    pub fn start(self: &Arc<Self>, st: &Arc<AppState>) {
        let Some(rx) = lock(&self.rx).take() else {
            return;
        };
        let rx = Arc::new(tokio::sync::Mutex::new(rx));
        for _ in 0..self.cfg.workers.max(1) {
            let (me, st, rx) = (self.clone(), st.clone(), rx.clone());
            tokio::spawn(async move {
                loop {
                    let job = rx.lock().await.recv().await;
                    let Some(job) = job else { break };
                    let conv = job.conv.clone();
                    me.process(&st, job).await;
                    let mut q = lock(&me.queued);
                    if let Some(n) = q.get_mut(&conv) {
                        *n = n.saturating_sub(1);
                        if *n == 0 {
                            q.remove(&conv);
                        }
                    }
                }
            });
        }
    }

    async fn process(&self, st: &Arc<AppState>, job: Job) {
        let key = (job.conv.clone(), job.ts);
        {
            let mut m = lock(&self.inflight);
            if let Some(dirty) = m.get_mut(&key) {
                *dirty = true;
                return;
            }
            m.insert(key.clone(), false);
        }
        for _ in 0..3 {
            self.round(st, &job).await;
            let mut m = lock(&self.inflight);
            match m.get_mut(&key) {
                Some(d) if *d => *d = false,
                _ => {
                    m.remove(&key);
                    return;
                }
            }
        }
        lock(&self.inflight).remove(&key);
    }

    async fn round(&self, st: &Arc<AppState>, job: &Job) {
        let (ws, conv, ts, max) = (job.ws.clone(), job.conv.clone(), job.ts, self.cfg.max_links);
        let plan = store::blocking(&job.org.storage, move |s| {
            sql(s).preview_plan(&ws, &conv, ts, max)
        })
        .await;
        let Ok(Some(plan)) = plan else { return };
        let mut results: Vec<(String, Option<StoredCard>)> = vec![];
        for url in &plan.todo {
            let card = self.card_for(st, job, url).await;
            results.push((url.clone(), card));
        }
        let (ws, conv, urls) = (job.ws.clone(), job.conv.clone(), plan.urls.clone());
        let n = results.iter().filter(|r| r.1.is_some()).count() as u64;
        let c = st
            .commit(&job.org, move |s| {
                sql(s).preview_attach(&ws, &conv, ts, &urls, &results)
            })
            .await;
        if c.is_ok() {
            self.attached.fetch_add(n, Ordering::Relaxed);
        }
    }

    /// The permalink prefix of this organisation's messages (`/m/`),
    /// documents (`/d/`) and lists (`/l/`).
    fn permalink_uuid<'a>(&self, url: &'a str) -> Option<&'a str> {
        let rest = url.strip_prefix(self.public_url.as_str())?;
        let rest = ["/m/", "/d/", "/l/"]
            .iter()
            .find_map(|p| rest.strip_prefix(p))?;
        let rest = rest.split(['?', '#']).next()?;
        (!rest.is_empty()
            && rest.len() <= 64
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        .then_some(rest)
    }

    async fn card_for(&self, st: &Arc<AppState>, job: &Job, url: &str) -> Option<StoredCard> {
        if let Some(uuid) = self.permalink_uuid(url) {
            let u = uuid.to_owned();
            let found = store::blocking(&job.org.storage, move |s| sql(s).link_target_exists(&u))
                .await
                .unwrap_or(false);
            return found.then(|| StoredCard {
                internal: Some(uuid.to_owned()),
                ..StoredCard::default()
            });
        }
        let now = st.clock.now_us();
        let hit = lock(&self.cache).get(url, now);
        let meta = match hit {
            Some(m) => m,
            None => {
                let m = self.build(st, job, url).await;
                let exp = now.saturating_add(self.cfg.cache_ttl_s.saturating_mul(1_000_000));
                lock(&self.cache).put(url.to_owned(), exp, m.clone());
                m
            }
        }?;
        Some(StoredCard {
            title: meta.title,
            description: meta.description,
            site: meta.site,
            image_url: meta.image_sha.map(|sha| self.image_url(&job.ws, &sha)),
            internal: None,
        })
    }

    pub fn image_url(&self, ws: &str, sha: &str) -> String {
        format!("{}/v1/workspaces/{ws}/previews/{sha}", self.public_url)
    }

    async fn build(&self, st: &Arc<AppState>, job: &Job, url: &str) -> Option<CachedMeta> {
        let page = self.fetcher.fetch(url, Kind::Html).await.ok()?;
        let meta = html::parse(&page.body);
        if meta.title.is_none() && meta.description.is_none() {
            return None;
        }
        let image_sha = match meta.image.as_deref().and_then(|i| page.url.join(i).ok()) {
            Some(img) => self.image(st, job, img.as_str()).await,
            None => None,
        };
        let site = meta.site.or_else(|| {
            page.url
                .host_str()
                .and_then(|h| html::clean_text(h, html::SITE_MAX))
        });
        Some(CachedMeta {
            title: meta.title,
            description: meta.description,
            site,
            image_sha,
        })
    }

    /// Fetches, sniffs and stores an image; the blob key (its SHA-256).
    async fn image(&self, _st: &Arc<AppState>, job: &Job, url: &str) -> Option<String> {
        self.fetch_image(&job.org, url).await
    }

    /// Fetches an image through the guarded fetcher and stores it; the blob
    /// key. For an app that names an image by address.
    pub async fn fetch_image(&self, org: &OrgContext<dyn Storage>, url: &str) -> Option<String> {
        self.images.as_ref()?;
        let img = self.fetcher.fetch(url, Kind::Image).await.ok()?;
        self.ingest_image(org, img.body).await
    }

    /// The largest image kept, bytes.
    pub fn max_image_bytes(&self) -> usize {
        self.cfg.max_image_bytes
    }

    /// The type of image bytes the proxy serves: PNG, JPEG, GIF or WebP of a
    /// sane size and dimensions.
    fn sniff(&self, body: &[u8]) -> Option<&'static str> {
        if body.len() > self.cfg.max_image_bytes {
            return None;
        }
        let mime = infer::get(body)?.mime_type();
        let mime = match mime {
            "image/png" => "image/png",
            "image/jpeg" => "image/jpeg",
            "image/gif" => "image/gif",
            "image/webp" => "image/webp",
            _ => return None,
        };
        let (w, h) = image::ImageReader::new(Cursor::new(body))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 40_000_000 {
            return None;
        }
        Some(mime)
    }

    /// Fetches an image by address through the guarded fetcher with the size
    /// and type limits of previews and returns it without storing it: the
    /// bytes and their type. For images an app names by address in a message.
    pub async fn fetch_for_proxy(
        &self,
        url: &str,
        now: u64,
    ) -> Option<(Arc<Vec<u8>>, &'static str)> {
        self.images.as_ref()?;
        if let Some(hit) = lock(&self.proxy_cache).get(url, now) {
            return Some(hit);
        }
        let img = self.fetcher.fetch(url, Kind::Image).await.ok()?;
        let mime = self.sniff(&img.body)?;
        let body = Arc::new(img.body);
        let exp = now.saturating_add(self.cfg.cache_ttl_s.saturating_mul(1_000_000));
        lock(&self.proxy_cache).put(url, exp, body.clone(), mime);
        Some((body, mime))
    }

    /// Sniffs and stores image bytes; the blob key. Only PNG, JPEG, GIF and
    /// WebP of a sane size are kept.
    pub async fn ingest_image(
        &self,
        org: &OrgContext<dyn Storage>,
        body: Vec<u8>,
    ) -> Option<String> {
        let blobs = self.images.clone()?;
        let mime = self.sniff(&body)?;
        let len = body.len() as u64;
        let put = blobs.put(body_of(body), len, Some(len)).await.ok()?;
        let rec = PreviewImage {
            sha256: put.key.clone(),
            mime: mime.to_owned(),
            size: put.size,
        };
        let keep = self.cfg.image_keep;
        let old = store::blocking(&org.storage, move |s| {
            sql(s).preview_image_record(&rec, keep)
        })
        .await
        .ok()?;
        for k in old {
            let _ = blobs.delete(&k);
        }
        Some(put.key)
    }
}
