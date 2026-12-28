//! Application state: configuration, the extension seams and the realtime
//! machinery. Built once, shared by every request.

use std::sync::Arc;

use parla_server_ext::{OrgContext, OrgResolver, TokenValidator};

use crate::config::Config;
use crate::orgs::{DevTokens, SingleOrg};
use crate::realtime::{Bus, BusMessage, Fanout, LocalBus, WsKey};
use crate::seams::Part;
use crate::services::people::{People, run_status_expiry};
use crate::store::{
    self, Clock, Committed, OpenOptions, SqliteStorage, Storage, StoreLimits, SystemClock,
};

pub struct AppState {
    pub config: Config,
    pub resolver: Arc<dyn OrgResolver<dyn Storage>>,
    pub tokens: Arc<dyn TokenValidator>,
    pub bus: Arc<dyn Bus>,
    pub fanout: Arc<Fanout>,
    /// The time source of timers and limits; the store reads the same one.
    pub clock: Arc<dyn Clock>,
    /// Presence, typing limits and the status timer.
    pub people: People,
    /// The job scheduler's wake-up (scheduled messages, reminders, housekeeping).
    pub jobs: Arc<crate::services::jobs::Jobs>,
    /// Sign-in: throttling, mail, setup, security log.
    pub auth: Arc<crate::auth::Auth>,
    /// Token-bucket rate limits.
    pub limiter: crate::ratelimit::RateLimiter,
    /// Tokens of outside OIDC issuers, and the issuers' keys.
    pub oidc: crate::auth::oidc::Verifier,
    /// Link previews.
    pub previews: Arc<crate::previews::Previews>,
    /// Logs, metrics, health.
    pub ops: Arc<crate::ops::Ops>,
    /// Records of data leaving the server, written outside the request.
    pub reads: Arc<crate::read_records::ReadLog>,
    /// The extension seams in use (E2): hooks, policy, keys, extensions.
    pub seams: crate::seams::Seams,
    /// Calls, email notifications.
    pub features: crate::features::Features,
    /// Call guest sockets and the code-guess lockout (C-3b).
    pub guests: Arc<crate::guests::GuestHub>,
    /// Call key distribution: the MLS groups in memory (E-2).
    pub e2ee: Arc<crate::e2ee::Groups>,
    /// The throttled frames of webinars (P 9.5.5).
    pub webinars: Arc<crate::webinars::Webinars>,
    /// The calls with a commit their sync has not read yet.
    pub(crate) call_sync: Arc<crate::call_sync::CallSync>,
    /// Guests whose screen policy is read again after a failed read.
    pub screen_retries: Arc<crate::media::ScreenRetries>,
    /// The records of refused administrative requests being written.
    pub refused: crate::http::refused::Writes,
    /// The checks of open sockets that fall due together.
    pub(crate) rechecks: Arc<crate::http::recheck::Together>,
    started: std::sync::Once,
}

impl AppState {
    /// Opens the data directory's organisation (seeding the demo one when
    /// `config.seed_demo` and the directory is empty) with the built-in
    /// resolver and development tokens.
    pub fn open(config: Config) -> Result<Arc<Self>, String> {
        Self::open_with_clock(config, Arc::new(SystemClock))
    }

    /// [`open`](Self::open) with a given time source (tests move it by hand).
    pub fn open_with_clock(config: Config, clock: Arc<dyn Clock>) -> Result<Arc<Self>, String> {
        Self::open_seams(config, clock, crate::seams::CoreParts::default())
    }

    /// Opens the data directory's organisation, replacing whatever `core`
    /// names (storage, blob store, resolver, token validation, bus, and the
    /// seams of [`crate::seams::SeamParts`]) with the caller's.
    pub fn open_seams(
        mut config: Config,
        clock: Arc<dyn Clock>,
        core: crate::seams::CoreParts,
    ) -> Result<Arc<Self>, String> {
        let crate::seams::CoreParts {
            storage: custom_storage,
            blobs: custom_blobs,
            resolver: custom_resolver,
            tokens: custom_tokens,
            bus: custom_bus,
            seams: mut parts,
        } = core;
        let bus: Arc<dyn Bus> = custom_bus.unwrap_or_else(|| Arc::new(LocalBus::default()));
        if let Some(resolver) = custom_resolver {
            // The resolver owns storage and blobs.
            let tokens = custom_tokens.ok_or("an organisation resolver needs a token validator")?;
            return Self::with_parts_seams(config, resolver, tokens, bus, clock, parts);
        }
        std::fs::create_dir_all(&config.data_dir)
            .map_err(|e| format!("data dir {}: {e}", config.data_dir.display()))?;
        let storage: Arc<dyn Storage> = match custom_storage {
            Some(s) => s,
            None => {
                let opts = OpenOptions {
                    limits: StoreLimits {
                        max_text_bytes: config.limits.message_bytes as usize,
                        history_default: 50,
                        history_max: config.limits.history_page,
                        reactions_per_message: config.limits.reactions_per_message,
                        record_source_address: config.actions.source_address,
                        record_exports: config.actions.exports,
                    },
                    clock: clock.clone(),
                    migrate: config.migrate,
                    ..OpenOptions::default()
                };
                match (&config.storage.backend, &config.storage.postgres) {
                    (store::StorageBackend::Postgres, Some(pg)) => {
                        Arc::new(SqliteStorage::open_pg(pg, opts).map_err(|e| e.to_string())?)
                    }
                    (store::StorageBackend::Postgres, None) => {
                        return Err("storage.postgres_url is not set".into());
                    }
                    _ => Arc::new(
                        SqliteStorage::open(config.data_dir.join("org.db"), opts)
                            .map_err(|e| e.to_string())?,
                    ),
                }
            }
        };
        let org = match storage.get_org() {
            Ok(o) => o,
            Err(store::StoreError::NotFound(_)) if config.seed_demo => {
                store::seed_demo(&*storage).map_err(|e| e.to_string())?.org
            }
            Err(store::StoreError::NotFound(_)) => storage
                .create_org(&config.org_name)
                .map_err(|e| e.to_string())?,
            Err(e) => return Err(e.to_string()),
        };
        // Encryption at rest: the built-in provider when a master key is
        // configured and the caller brought none of their own.
        if parts.keys.is_none()
            && let Some(master) = config.encryption.master_key.clone()
        {
            let previous = config.encryption.previous_master_keys.clone();
            let provider = crate::crypt::MasterKeyProvider::open_configured(
                &config.storage,
                &config.data_dir,
                master,
                previous,
            )?;
            parts.keys = Some(Arc::new(provider));
        }
        let crypto = parts
            .keys
            .clone()
            .and_then(|k| crate::blob::BlobCrypto::new(k, org.id.clone()));
        let blobs: Arc<dyn crate::blob::BlobStore> = match custom_blobs {
            Some(b) => b,
            None => match &config.blobs {
                crate::blob::BlobsConfig::Disk => Arc::new(
                    crate::blob::DiskBlobStore::open_encrypted(
                        config.data_dir.join("files"),
                        crypto,
                    )
                    .map_err(|e| format!("blob store: {e}"))?,
                ),
                crate::blob::BlobsConfig::S3(s3) => Arc::new(
                    crate::blob::S3BlobStore::new(s3.clone(), crypto)
                        .map_err(|e| format!("blob store: {e}"))?,
                ),
            },
        };
        let sqlite = storage.as_any().downcast_ref::<SqliteStorage>();
        if let Some(sq) = sqlite {
            sq.configure_files(
                &store::FileConfig {
                    public_url: config.public_url.clone(),
                    files_per_message: config.limits.files_per_message,
                    file_bytes: config.limits.file_bytes,
                    quota_bytes: config.file_quota_bytes,
                    upload_ttl_s: config.upload_ttl_s,
                },
                blobs,
            )
            .map_err(|e| e.to_string())?;
        }
        let dev = if config.dev_tokens.is_empty() {
            None
        } else {
            Some(
                DevTokens::new(&config.dev_tokens, &config.dev_token_scope, &*storage)?
                    .for_org(org.id.clone()),
            )
        };
        let setup_needed = sqlite.is_some_and(|s| s.user_count().is_ok_and(|n| n == 0));
        config.encryption.master_key = None;
        config.encryption.previous_master_keys.clear();
        let tokens: Arc<dyn TokenValidator> = match custom_tokens {
            Some(t) => t,
            None => Arc::new(crate::auth::Validator::new(
                org.id.clone(),
                storage.clone(),
                clock.clone(),
                dev,
                config.auth.password_login,
            )),
        };
        let for_seal = storage.clone();
        let state = Self::with_parts_seams(
            config,
            Arc::new(SingleOrg::new(org.id, storage)),
            tokens,
            bus,
            clock,
            parts,
        )?;
        if let (Some(sealer), Some(sq)) = (
            &state.seams.sealer,
            for_seal.as_any().downcast_ref::<SqliteStorage>(),
        ) {
            sq.configure_sealer(sealer.clone());
        }
        if setup_needed {
            state.auth.open_setup();
        }
        Ok(state)
    }

    /// Assembles a state from custom seams.
    pub fn with_parts(
        config: Config,
        resolver: Arc<dyn OrgResolver<dyn Storage>>,
        tokens: Arc<dyn TokenValidator>,
        bus: Arc<dyn Bus>,
    ) -> Arc<Self> {
        Self::with_parts_clock(config, resolver, tokens, bus, Arc::new(SystemClock))
    }

    /// [`with_parts`](Self::with_parts) with a given time source.
    pub fn with_parts_clock(
        config: Config,
        resolver: Arc<dyn OrgResolver<dyn Storage>>,
        tokens: Arc<dyn TokenValidator>,
        bus: Arc<dyn Bus>,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        Self::with_parts_seams(
            config,
            resolver,
            tokens,
            bus,
            clock,
            crate::seams::SeamParts::default(),
        )
        .expect("the built-in seams are valid")
    }

    /// [`with_parts_clock`](Self::with_parts_clock) with replacements for
    /// the other seams. Fails on an invalid extension.
    pub fn with_parts_seams(
        config: Config,
        resolver: Arc<dyn OrgResolver<dyn Storage>>,
        tokens: Arc<dyn TokenValidator>,
        bus: Arc<dyn Bus>,
        clock: Arc<dyn Clock>,
        parts: crate::seams::SeamParts,
    ) -> Result<Arc<Self>, String> {
        check_resolver(&*resolver)?;
        let fanout = Fanout::new(config.socket_queue);
        let observers = Arc::new(parts.observers.clone());
        let bus = crate::seams::ObservingBus::wrap(bus, &observers);
        crate::actions::attach(&parts, &resolver, &observers, config.actions.source_address);
        bus.attach(fanout.clone());
        let presence: Arc<dyn parla_server_ext::PresenceSource> = parts
            .presence
            .clone()
            .unwrap_or_else(|| crate::services::people::PresenceHub::new(clock.clone()));
        presence.attach(fanout.clone());
        fanout.set_observer(crate::services::people::PresenceObserver::new(
            presence.clone(),
        ));
        let people = People::new(presence);
        let auth = Arc::new(crate::auth::Auth::new(config.auth.clone(), clock.clone()));
        auth.set_resolver(resolver.clone());
        auth.set_observers(observers.clone());
        let smtp = config.mail.clone().map(|m| {
            let mailer = Arc::new(crate::auth::smtp::SmtpMailer::new(m, clock.clone()));
            auth.set_mailer(mailer.clone());
            mailer
        });
        let limiter =
            crate::ratelimit::RateLimiter::new(config.rate_limits.clone(), &config.prefix());
        // One rule for the server's own hosts (link previews, pushes and event
        // deliveries): every organisation's public host.
        let own_hosts = {
            let (r, url) = (resolver.clone(), config.public_url.clone());
            crate::previews::fetch::OwnHosts::cached(url, r)
        };
        let previews = crate::previews::Previews::new(&config, own_hosts.clone());
        let ops = Arc::new(crate::ops::Ops::new(&config.ops));
        crate::ops::attach_security_log_observed(&ops, &auth, observers.clone());
        let org_id = resolver.resolve(None, "/").map(|o| o.org_id);
        let schedule: Arc<dyn parla_server_ext::JobSchedule> =
            parts.job_schedule.clone().unwrap_or_else(|| {
                Arc::new(crate::services::jobs::LocalSchedule::new(
                    resolver.clone(),
                    clock.clone(),
                ))
            });
        let jobs = Arc::new(crate::services::jobs::Jobs::new(
            schedule,
            org_id.clone().unwrap_or_default(),
            clock.clone(),
        ));
        let seams = crate::seams::Seams::resolve(parts, &auth, org_id)?;
        let features = crate::features::Features::new(
            &config,
            clock.clone(),
            own_hosts,
            seams.parts.contains(Part::Media),
        );
        let e2ee = crate::e2ee::Groups::new(clock.clone());
        let reads = Arc::new(crate::read_records::ReadLog::new(
            config.actions,
            clock.clone(),
            ops.clone(),
            resolver.clone(),
            &observers,
        ));
        let st = Arc::new(Self {
            config,
            resolver,
            tokens,
            bus,
            fanout,
            clock,
            people,
            jobs,
            auth,
            limiter,
            oidc: Default::default(),
            previews,
            ops,
            reads,
            seams,
            features,
            guests: Arc::new(crate::guests::GuestHub::default()),
            e2ee,
            webinars: Arc::new(crate::webinars::Webinars::default()),
            call_sync: Default::default(),
            screen_retries: Default::default(),
            refused: Default::default(),
            rechecks: Default::default(),
            started: std::sync::Once::new(),
        });
        st.webinars.attach(Arc::downgrade(&st), st.clock.clone());
        st.call_sync.attach(Arc::downgrade(&st));
        for m in &st.seams.redirect_sign_ins {
            let handle = crate::http::redirect_sign_in::Handle::new(Arc::downgrade(&st), m.name());
            m.attach(Arc::new(handle));
        }
        if let Some(m) = smtp {
            m.attach(Arc::downgrade(&st));
        }
        if let Some(r) = st.features.relay() {
            r.set_e2ee(st.e2ee.clone());
            parla_server_ext::MediaServer::attach(
                &*r,
                Arc::new(crate::media::Reports(Arc::downgrade(&st))),
            );
        }
        st.fanout.set_rosters(st.e2ee.clone());
        st.fanout
            .set_access_cut(Arc::new(MediaCut(Arc::downgrade(&st))));
        // The default organisation of any resolver gets its setup opened
        // here, not only the one of the data directory.
        if let Some(d) = st.resolver.resolve(None, "/")
            && crate::store::sql(&*d.storage)
                .user_count()
                .is_ok_and(|n| n == 0)
        {
            st.auth.in_org(&d).open_setup();
        }
        Ok(st)
    }

    /// Starts the timers: presence debounce and status expiry. Each sleeps
    /// until its next deadline; there is no tick. Needs a Tokio runtime.
    pub fn start_background(self: &Arc<Self>) {
        self.started.call_once(|| {
            let on = |p| self.seams.parts.contains(p);
            if on(Part::Events) {
                tokio::spawn(self.people.presence.clone().run());
            }
            if on(Part::StatusExpiry) {
                tokio::spawn(run_status_expiry(self.clone()));
            }
            if on(Part::Jobs) {
                tokio::spawn(crate::services::jobs::run_jobs(self.clone()));
            } else if self.orgs().iter().any(|org| {
                crate::store::sql(&*org.storage)
                    .retention_configured()
                    .unwrap_or(false)
            }) {
                // Retention only runs on the job scheduler: say so, once.
                eprintln!(
                    "parla-server: warning: retention is configured but the Jobs part is off in this process; nothing here deletes expired messages (run the Jobs part somewhere)"
                );
            }
            if on(Part::Previews) {
                self.previews.start(self);
            }
            if on(Part::Media)
                && let Some(r) = self.features.relay()
            {
                r.start();
                if let Some(wt) = r.config().webtransport.clone()
                    && let Err(e) = crate::media::wt::start(&r, &wt)
                {
                    eprintln!("parla-server: warning: WebTransport for calls is off: {e}");
                }
            }
            crate::seams::start_job_sources(self);
            self.auth.announce_setup();
            // Organisations other than the default one that have no owner yet
            // get their setup token too.
            let st = self.clone();
            tokio::spawn(async move {
                for org in st.orgs() {
                    st.ensure_setup(&org).await;
                }
            });
        });
    }

    /// The public URL of an organisation, without a trailing slash: what the
    /// resolver says for it, or the configured one.
    pub fn public_url(&self, org_id: &str) -> String {
        self.resolver.public_url(org_id).map_or_else(
            || self.config.public_url.clone(),
            |u| u.trim_end_matches('/').to_owned(),
        )
    }

    /// The organisation of a job or timer, by id (`None` when the resolver
    /// no longer knows it).
    pub fn org_by_id(&self, org_id: &str) -> Option<OrgContext<dyn Storage>> {
        self.resolver.resolve_id(org_id)
    }

    /// Every organisation the resolver serves now.
    pub fn orgs(&self) -> Vec<OrgContext<dyn Storage>> {
        self.resolver
            .org_ids()
            .iter()
            .filter_map(|id| self.resolver.resolve_id(id))
            .collect()
    }

    /// Opens first-run setup for an organisation that has no owner and no
    /// open setup (the default one included, whatever resolver serves it, and
    /// one that appeared later). Used by the setup page and at start.
    pub async fn ensure_setup(&self, org: &OrgContext<dyn Storage>) {
        self.auth.in_org(org).ensure_setup().await;
    }

    /// Wakes the timers after the clock moved or a deadline changed.
    pub fn wake_timers(&self) {
        self.features.media().wake();
        self.people.presence.wake();
        self.people.expiry.notify_one();
        let ids = self.resolver.org_ids();
        if ids.is_empty() {
            self.jobs.wake();
        }
        for id in &ids {
            self.jobs.wake_org(id);
        }
        self.auth.clock_moved();
    }

    /// The storage that holds this conversation's messages (spec 8.11): the
    /// organisation's own unless the `ConversationHome` seam answers another
    /// handle for it. Membership and permission checks keep the organisation's
    /// own storage.
    pub fn storage_for(
        &self,
        org: &OrgContext<dyn Storage>,
        conversation_id: &str,
    ) -> Arc<dyn Storage> {
        self.seams
            .conversation_home
            .home(&org.org_id, conversation_id)
            .unwrap_or_else(|| org.storage.clone())
    }

    /// Runs a mutation on the blocking pool and, once committed, publishes its
    /// events on the same thread so they enter the bus right after commit.
    pub async fn commit<T, F>(
        &self,
        org: &OrgContext<dyn Storage>,
        f: F,
    ) -> store::Result<Committed<T>>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<Committed<T>> + Send + 'static,
    {
        self.commit_from(org, None, f).await
    }

    /// [`commit`](Self::commit) of an administrative change by `auth`: its
    /// records say where the request came from.
    pub async fn commit_by<T, F>(
        &self,
        auth: &crate::http::extract::Authed,
        f: F,
    ) -> store::Result<Committed<T>>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<Committed<T>> + Send + 'static,
    {
        self.commit_as(&auth.org, auth.source(), f).await
    }

    /// [`commit_by`](Self::commit_by) for a request with no bearer token.
    pub async fn commit_as<T, F>(
        &self,
        org: &OrgContext<dyn Storage>,
        source: store::RecordSource,
        f: F,
    ) -> store::Result<Committed<T>>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<Committed<T>> + Send + 'static,
    {
        self.commit(org, move |s| store::with_source(source, || f(s)))
            .await
    }

    /// [`commit`](Self::commit) against a storage handle other than the
    /// organisation's (the home of a shared conversation, spec 8.11).
    pub async fn commit_on<T, F>(
        &self,
        org: &OrgContext<dyn Storage>,
        storage: Arc<dyn Storage>,
        f: F,
    ) -> store::Result<Committed<T>>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<Committed<T>> + Send + 'static,
    {
        self.commit_from_on(org, storage, None, f).await
    }

    /// [`commit`](Self::commit) for a request that names the connection it
    /// came from (`X-Parla-Connection`): that connection is not sent the
    /// `draft_changed` events the request caused.
    pub async fn commit_from<T, F>(
        &self,
        org: &OrgContext<dyn Storage>,
        origin: Option<String>,
        f: F,
    ) -> store::Result<Committed<T>>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<Committed<T>> + Send + 'static,
    {
        self.commit_from_on(org, org.storage.clone(), origin, f)
            .await
    }

    async fn commit_from_on<T, F>(
        &self,
        org: &OrgContext<dyn Storage>,
        storage: Arc<dyn Storage>,
        origin: Option<String>,
        f: F,
    ) -> store::Result<Committed<T>>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<Committed<T>> + Send + 'static,
    {
        let bus = self.bus.clone();
        let previews = self.previews.clone();
        let ops = self.ops.clone();
        let org_ctx = org.clone();
        let org_id = org.org_id.clone();
        let jobs = self.jobs.clone();
        let fanout = self.fanout.clone();
        let relay = self.features.relay();
        let guests = self.guests.clone();
        let e2ee = self.e2ee.clone();
        let webinars = self.webinars.clone();
        let gate = self.post_gate(&org_id);
        let observers = self.seams.observers.clone();
        let media = self.features.media();
        let call_sync = self.call_sync.clone();
        let source = storage.clone();
        store::blocking(&storage, move |s| {
            let c = f(s)?;
            // From here on nothing depends on the request, which may be
            // dropped. The limit for the reads begins, first, so that a media
            // server that blocks or panics cannot lose it. Then the people a
            // call lost by name lose the media, before anything is read.
            let touched = crate::call_sync::touched(&c.events, &c.audience);
            let watch = call_sync.watch(&org_id, &source, touched);
            crate::media::take_off(&*media, &org_id, &c.events);
            let mut rows = std::borrow::Cow::Borrowed(&c.events[..]);
            if let Some(o) = &origin {
                let mut owned = c.events.clone();
                for r in owned.iter_mut().filter(|r| r.kind == "draft_changed") {
                    if let Some(p) = r.payload.as_object_mut() {
                        p.insert("_origin".into(), o.clone().into());
                    }
                }
                rows = std::borrow::Cow::Owned(owned);
            }
            // Call groups follow the call's roster before the frames go out,
            // so a call_updated carries the roster it announced.
            let mut unread = e2ee.sync(&org_id, s, &rows);
            unread = unread.and(e2ee.sync_audience(&org_id, s, &c.audience));
            publish_rows(&*bus, &org_id, &rows);
            crate::actions::deliver(&observers, &c.actions);
            // Automatic replies and subscription queues follow a commit.
            let (extra, later_armed) = store::sql(s).after_commit(&rows, &gate);
            if !extra.is_empty() {
                publish_rows(&*bus, &org_id, &extra);
            }
            // People the write left in no workspace lost their sessions and
            // tokens in it: their sockets go, after the events of this write
            // are queued for them (a socket flushes its queue before it closes).
            for (user, ids) in &c.ended_access {
                for d in ids {
                    fanout.close_device(&org_id, d, protocol::CLOSE_TOKEN_REVOKED);
                }
                fanout.close_user(&org_id, user, protocol::CLOSE_TOKEN_REVOKED);
            }
            drop(rows);
            // A write path queued a job it cannot wake the scheduler for: wake
            // the organisation that committed it, whatever other commits run.
            if c.job_armed || later_armed {
                jobs.wake_org(&org_id);
            }
            previews.notify(&org_ctx, &c.events);
            if let Some(r) = &relay {
                unread = unread.and(crate::media::sync_calls(r, &guests, &org_id, s, &c.events));
            }
            webinars.after_commit(&org_id, &c.audience, &c.events);
            ops.metrics
                .events_appended
                .fetch_add(c.events.len() as u64, std::sync::atomic::Ordering::Relaxed);
            // The write stands; what the call could not follow is read again.
            watch.read(&unread);
            Ok(c)
        })
        .await
    }

    /// Runs a read on the blocking pool.
    pub async fn read<T, F>(&self, org: &OrgContext<dyn Storage>, f: F) -> store::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<T> + Send + 'static,
    {
        store::blocking(&org.storage, move |s| f(s)).await
    }

    /// [`read`](Self::read) against a storage handle other than the
    /// organisation's (the home of a shared conversation, spec 8.11).
    pub async fn read_on<T, F>(&self, storage: &Arc<dyn Storage>, f: F) -> store::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Storage) -> store::Result<T> + Send + 'static,
    {
        store::blocking(storage, move |s| f(s)).await
    }
}

/// Ends the media sessions of people whose event sockets close.
struct MediaCut(std::sync::Weak<AppState>);

impl crate::realtime::AccessCut for MediaCut {
    fn user(&self, org: &str, user: &str) {
        if let Some(st) = self.0.upgrade() {
            st.features.media().remove_user(org, user);
        }
    }
    fn device(&self, org: &str, device: &str) {
        if let Some(st) = self.0.upgrade() {
            st.features.media().remove_device(org, device);
            // A revoked or signed-out device leaves every call group of the
            // organisation even when its person stays in the call, and each
            // call is announced again so members commit its removal (D 6.2).
            let calls = st.e2ee.remove_device(org, device);
            if calls.is_empty() {
                return;
            }
            let (Some(ctx), Ok(rt)) = (st.org_by_id(org), tokio::runtime::Handle::try_current())
            else {
                return;
            };
            rt.spawn(async move {
                for call in calls {
                    let _ = st
                        .commit(&ctx, move |s| crate::store::sql(s).touch_call(&call))
                        .await;
                }
            });
        }
    }
    fn all(&self) {
        if let Some(st) = self.0.upgrade() {
            st.guests.end_all();
            if let Some(r) = st.features.relay() {
                r.cut_all();
            }
        }
    }
}

pub(crate) fn publish_rows(bus: &dyn Bus, org: &str, rows: &[store::EventRow]) {
    let mut i = 0;
    while i < rows.len() {
        let ws = &rows[i].workspace;
        let j = rows[i..]
            .iter()
            .position(|r| &r.workspace != ws)
            .map_or(rows.len(), |p| i + p);
        bus.publish(BusMessage::Durable {
            key: WsKey {
                org: org.to_owned(),
                ws: ws.clone(),
            },
            rows: rows[i..j].to_vec(),
        });
        i = j;
    }
}

impl AppState {
    /// The capabilities this server offers: the built-in list, less the ones
    /// the operator switched off.
    pub fn capabilities(&self) -> Vec<String> {
        let mut caps = crate::services::policy::capabilities();
        caps.push(protocol::caps::EVENTS_AUTH_FRAME.to_owned());
        if self.previews.enabled() {
            caps.push(protocol::caps::LINK_PREVIEWS.to_owned());
        }
        if self.features.media().enabled() {
            caps.push(protocol::caps::CALLS.to_owned());
            if self.features.relay().is_some() {
                caps.push(protocol::caps::CALLS_RELAY.to_owned());
                // Guest links need the join page as well (S 8.6.10).
                if crate::guest_page::available(self).is_some() {
                    caps.push(protocol::caps::CALL_GUESTS.to_owned());
                }
                caps.push(protocol::caps::CALL_E2EE.to_owned());
                // Pointers and remote control ride the relay sealed (P 9.5.4).
                caps.push(protocol::caps::CALL_CONTROL.to_owned());
                // Webinars need the relay's roles and the calls' groups (P 9.5.5).
                caps.push(protocol::caps::CALL_WEBINARS.to_owned());
            }
        }
        if self.auth.mailer().enabled() {
            caps.push(protocol::caps::EMAIL_NOTIFICATIONS.to_owned());
        }
        if self.features.push().enabled() {
            caps.push("push".to_owned());
        }
        if self.config.inbound_mail.is_some() {
            caps.push("email_posting".to_owned());
        }
        for c in [
            protocol::caps::CLIPS,
            protocol::caps::SNIPPETS,
            protocol::caps::POLLS,
            protocol::caps::LISTS,
            protocol::caps::TEMPLATES,
            protocol::caps::BOOKMARK_FOLDERS,
            protocol::caps::ANALYTICS,
            protocol::caps::FILE_CONTENT_SEARCH,
        ] {
            caps.push(c.to_owned());
        }
        caps
    }
}

/// Fails at start when the resolver's answers disagree: every id `org_ids`
/// lists must resolve by id to an organisation of that id, the default
/// organisation (when there is one) must be listed, and a resolver serving
/// more than one organisation must give each its own public URL. The trait
/// defaults only suit a resolver of one organisation.
pub(crate) fn check_resolver(r: &dyn OrgResolver<dyn Storage>) -> Result<(), String> {
    let ids = r.org_ids();
    for id in &ids {
        match r.resolve_id(id) {
            Some(o) if o.org_id == *id => {}
            Some(o) => {
                return Err(format!(
                    "the organisation resolver lists `{id}` but resolve_id answers organisation `{}` for it",
                    o.org_id
                ));
            }
            None => {
                return Err(format!(
                    "the organisation resolver lists `{id}` in org_ids but resolve_id does not know it; a resolver serving more than one organisation must implement resolve, resolve_id, org_ids and public_url"
                ));
            }
        }
    }
    if let Some(d) = r.resolve(None, "/")
        && !ids.is_empty()
        && !ids.contains(&d.org_id)
    {
        return Err(format!(
            "the default organisation `{}` is not in the resolver's org_ids",
            d.org_id
        ));
    }
    if ids.len() > 1 {
        let mut seen = std::collections::HashSet::new();
        for id in &ids {
            match r.public_url(id) {
                None => {
                    return Err(format!(
                        "the organisation resolver serves several organisations but gives `{id}` no public_url; implement public_url for every organisation"
                    ));
                }
                Some(u) if !seen.insert(u.trim_end_matches('/').to_owned()) => {
                    return Err(format!(
                        "two organisations of the resolver share the public URL `{u}`"
                    ));
                }
                Some(_) => {}
            }
        }
        refuse_nested_paths(r, &ids)?;
    }
    Ok(())
}

/// The host name (lower case, without user info or port) of a URL: cookies
/// are kept per host name, whatever the port.
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = if let Some(v6) = auth.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        auth.split(':').next().unwrap_or("")
    };
    host.to_ascii_lowercase()
}

/// Two organisations on one host whose paths nest (`/` and `/acme`, or `/a`
/// and `/a/b`) would share cookies: the cookie of the outer one is also sent
/// to the inner one, and both carry the same name. Refused at start.
fn refuse_nested_paths(r: &dyn OrgResolver<dyn Storage>, ids: &[String]) -> Result<(), String> {
    let urls: Vec<(String, String, String)> = ids
        .iter()
        .filter_map(|id| r.public_url(id))
        .map(|u| (host_of(&u), crate::http::cookie_path_of(&u), u))
        .collect();
    for (i, (h1, p1, u1)) in urls.iter().enumerate() {
        for (h2, p2, u2) in &urls[i + 1..] {
            let inside = |outer: &str, inner: &str| {
                outer == "/" || inner == outer || inner.starts_with(&format!("{outer}/"))
            };
            if h1 == h2 && (inside(p1, p2) || inside(p2, p1)) {
                return Err(format!(
                    "the public URLs `{u1}` and `{u2}` are on one host and their paths nest, so their cookies would meet; give each organisation its own host or paths that do not contain each other"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod host_tests {
    use super::host_of;

    #[test]
    fn the_host_has_no_port() {
        assert_eq!(
            host_of("https://Chat.Example.org:8443/a?x#y"),
            "chat.example.org"
        );
        assert_eq!(host_of("http://u:p@h.example:81"), "h.example");
        assert_eq!(host_of("https://[::1]:9/x"), "::1");
        assert_eq!(host_of("https://h.example"), "h.example");
    }
}
