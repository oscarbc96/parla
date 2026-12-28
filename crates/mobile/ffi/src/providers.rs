//! The provider registry of the mobile bridge: the only file in this crate that
//! names a provider (the core boundary test exempts it, like
//! `apps/desktop/src/providers.rs`). Wired providers come from their
//! `sign_in::SignIn` impls, the same source as the desktop provider picker;
//! planned ones are neutral data
//! (`sign_in::PLANNED_SERVICES`).

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use sign_in::SignIn;
use slack_auth::KeychainStore;

use crate::signin::{KeychainAdapter, PlatformKeychain, ProviderEntry};

/// One service on the "Choose where you chat" screen, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInOption {
    /// A stable id (`slack`, `native`, `teams`...), never shown.
    pub id: String,
    /// The brand name, shown as is.
    pub name: String,
    /// Two letters for the tile.
    pub initials: String,
    /// One line under the name, in the current language.
    pub description: String,
    /// Wired providers can be signed in to; planned ones are listed dimmed.
    pub available: bool,
    /// Capability chip labels in the current language; empty for planned ones.
    pub capabilities: Vec<String>,
}

/// The provider catalogs the descriptions and labels resolve through.
pub(crate) fn catalogs() -> Vec<&'static i18n::Catalog> {
    vec![slack::catalog(), native::catalog()]
}

/// What a wired provider's sign-in says about itself, before localising: read
/// once per core, then turned into view-ready text on every call so a language
/// change shows without rebuilding anything.
pub(crate) struct ProviderMeta {
    id: &'static str,
    name: String,
    initials: String,
    description: Option<sign_in::SignInText>,
    capabilities: &'static [sign_in::Capability],
}

fn meta_of(id: &'static str, sign_in: &dyn SignIn) -> ProviderMeta {
    let name = sign_in.provider_name();
    ProviderMeta {
        id,
        initials: sign_in::provider_initials(&name),
        description: sign_in.provider_description(),
        capabilities: sign_in.provider_capabilities(),
        name,
    }
}

/// The metadata of the wired providers. Only names, descriptions and
/// capabilities are read: no sign-in runs, so the runtime handle, paths and
/// stores are never used. The sign-ins are built on a thread of their own with
/// its own current-thread runtime, so this cannot panic inside the caller's
/// tokio context, and nothing of them outlives the call.
pub(crate) fn provider_meta() -> Vec<ProviderMeta> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("a current-thread runtime");
                let handle = rt.handle().clone();
                let slack_in = slack::SlackSignIn::new(
                    handle.clone(),
                    std::path::PathBuf::new(),
                    Arc::new(slack_auth::MemoryStore::default()),
                );
                let native_in = native::NativeSignIn::new(
                    handle,
                    std::path::PathBuf::new(),
                    Arc::new(native::MemorySecrets::default()),
                );
                vec![meta_of("slack", &slack_in), meta_of("native", &native_in)]
            })
            .join()
            .expect("the provider metadata thread")
    })
}

/// The sign-in screen's content: what can be picked, what is only planned, and
/// the service selected when the screen opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInSections {
    /// Wired providers, in order.
    pub available: Vec<SignInOption>,
    /// Roadmap services, shown dimmed and never selectable.
    pub planned: Vec<SignInOption>,
    /// The first available provider; `None` when nothing is wired.
    pub default_id: Option<String>,
}

/// The selection after the user picks `picked`: `Some(picked)` when it is the
/// id of an available service, otherwise `current` unchanged. A planned or
/// unknown id never becomes the selection; both apps call this instead of
/// repeating the rule.
#[uniffi::export]
pub fn sign_in_selection(
    sections: SignInSections,
    current: Option<String>,
    picked: String,
) -> Option<String> {
    if sections.available.iter().any(|o| o.id == picked) {
        Some(picked)
    } else {
        current
    }
}

/// The sections in the language of `l`.
pub(crate) fn sign_in_sections(meta: &[ProviderMeta], l: &i18n::Localizer) -> SignInSections {
    let (available, planned): (Vec<_>, Vec<_>) = sign_in_options(meta, l)
        .into_iter()
        .partition(|o| o.available);
    SignInSections {
        default_id: available.first().map(|o| o.id.clone()),
        available,
        planned,
    }
}

/// The options in the language of `l`: wired providers first, then the planned.
fn sign_in_options(meta: &[ProviderMeta], l: &i18n::Localizer) -> Vec<SignInOption> {
    let mut out: Vec<SignInOption> = meta
        .iter()
        .map(|m| SignInOption {
            id: m.id.into(),
            name: m.name.clone(),
            initials: m.initials.clone(),
            description: m
                .description
                .as_ref()
                .map(|d| d.resolve(l))
                .unwrap_or_default(),
            available: true,
            capabilities: m.capabilities.iter().map(|c| c.label(l)).collect(),
        })
        .collect();
    out.extend(sign_in::PLANNED_SERVICES.iter().map(|p| SignInOption {
        id: p.id.into(),
        name: p.name.into(),
        initials: sign_in::provider_initials(p.name),
        description: p.description(l),
        available: false,
        capabilities: Vec::new(),
    }));
    out
}

/// The wired providers' sign-ins over the app's keychain, with their account
/// files under `data_dir` (`accounts.json`, `native_accounts.json`, as the
/// desktop). Built on the bridge thread: the sign-ins are `!Send`.
pub(crate) fn wired(
    rt: tokio::runtime::Handle,
    data_dir: &Path,
    keychain: Arc<dyn PlatformKeychain>,
) -> Vec<ProviderEntry> {
    let adapter = KeychainAdapter::new(keychain);
    let slack_in = slack::SlackSignIn::new(
        rt.clone(),
        data_dir.join("accounts.json"),
        Arc::new(KeychainStore::new(adapter.clone())),
    );
    let native_in = native::NativeSignIn::new(
        rt,
        data_dir.join("native_accounts.json"),
        Arc::new(native::KeychainSecrets::new(adapter)),
    );
    let slack_in = Rc::new(slack_in);
    let slack_web = slack::sign_in::web_sign_in(slack_in.clone());
    vec![
        ProviderEntry::new("slack", slack_in as Rc<dyn SignIn>).with_web(slack_web),
        ProviderEntry::new("native", Rc::new(native_in)),
    ]
}

/// The wired providers' factories over the app's keychain, with their account
/// files under `data_dir`, for the workspace sessions. A workspace whose
/// credential is not in the keychain is listed as expired
/// (`ProviderFactory::has_credential`). Same providers and account files as the
/// desktop `registry_in`; unlike it, no Slack credential backend is given:
/// that is only what `remove` (sign out) deletes through, and the mobile
/// sessions never remove a workspace.
pub(crate) fn session_providers(
    rt: tokio::runtime::Handle,
    data_dir: &Path,
    keychain: Arc<dyn PlatformKeychain>,
) -> crate::session::SessionProviders {
    let adapter = KeychainAdapter::new(keychain);
    remove_legacy_items(data_dir, &adapter);
    let slack_creds = Arc::new(KeychainStore::new(adapter.clone()));
    let secrets: Arc<dyn native::SecretStore> = Arc::new(native::KeychainSecrets::new(adapter));
    let mut registry = domain::ProviderRegistry::new();
    registry.add(slack::SlackFactory::new(
        rt.clone(),
        data_dir.join("accounts.json"),
        slack_creds,
    ));
    registry.add(native::NativeFactory::stored(
        rt,
        data_dir.join("native_accounts.json"),
        secrets,
    ));
    crate::session::SessionProviders::from_registry(registry)
}

/// Deletes once the sign-ins older versions stored under another name, without
/// reading them; those accounts sign in again.
fn remove_legacy_items(data_dir: &Path, keychain: &KeychainAdapter) {
    use futures::FutureExt as _;
    use sign_in::Keychain as _;
    let done = slack_auth::remove_legacy_items(
        &data_dir.join("accounts.json"),
        &data_dir.join(slack_auth::LEGACY_MARKER),
        async |url| keychain.delete(&url).await.map_err(|e| e.to_string()),
    )
    .now_or_never();
    if let Some(Err(e)) = done {
        log::warn!("old sign-ins: {e}");
    }
}

/// The wired provider and option whose form is a manual entry with fields,
/// steps, a warning and a copy snippet, so tests outside this file need not
/// name a provider.
#[doc(hidden)]
pub const MANUAL_FORM: (&str, &str) = ("slack", "paste");

/// The native provider's secret store over `keychain`, for tests of its layout.
#[doc(hidden)]
pub fn wired_secret_store(keychain: Arc<dyn PlatformKeychain>) -> Arc<dyn native::SecretStore> {
    Arc::new(native::KeychainSecrets::new(KeychainAdapter::new(keychain)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signin::{KeychainEntry, KeychainFailure};
    use futures::channel::mpsc;
    use sign_in::{
        CookieSnapshot, EvalOutcome, SignInError, SignInResult, UrlOpener, WebHandle, WebPolicy,
        WebSignIn,
    };
    use std::any::Any;
    use std::cell::RefCell;

    /// Fails the test on any read; records deletes.
    #[derive(Default)]
    struct DeleteOnly(std::sync::Mutex<Vec<String>>);

    impl PlatformKeychain for DeleteOnly {
        fn read(&self, _: String) -> Result<Option<KeychainEntry>, KeychainFailure> {
            panic!("an old item is never read");
        }
        fn write(&self, _: String, _: String, _: Vec<u8>) -> Result<(), KeychainFailure> {
            panic!("nothing is migrated");
        }
        fn delete(&self, url: String) -> Result<(), KeychainFailure> {
            self.0.lock().unwrap().push(url);
            Ok(())
        }
    }

    #[test]
    fn starting_the_sessions_deletes_old_keychain_names_once() {
        let dir = tempfile::tempdir().unwrap();
        slack_auth::AccountIndex::update(&dir.path().join("accounts.json"), |idx| {
            idx.upsert(slack_auth::Account {
                workspace: settings::WorkspaceKey::new("slack", "T1"),
                name: "Example".into(),
                url: "https://example.slack.com/".parse().unwrap(),
                user_id: "U1".into(),
                enterprise_id: None,
                enterprise_name: None,
                icon_url: None,
            })
        })
        .unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let kc = Arc::new(DeleteOnly::default());
        for _ in 0..2 {
            session_providers(rt.handle().clone(), dir.path(), kc.clone());
        }
        assert_eq!(*kc.0.lock().unwrap(), ["parla://workspace/T1"]);
    }

    /// One stored entry whose read, and maybe delete, fails with `failure`.
    struct Unreadable {
        failure: KeychainFailure,
        delete_fails: bool,
        stored: std::sync::atomic::AtomicBool,
    }

    impl Unreadable {
        fn new(failure: KeychainFailure, delete_fails: bool) -> Arc<Self> {
            Arc::new(Self {
                failure,
                delete_fails,
                stored: true.into(),
            })
        }

        fn stored(&self) -> bool {
            self.stored.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl PlatformKeychain for Unreadable {
        fn read(&self, _: String) -> Result<Option<KeychainEntry>, KeychainFailure> {
            if self.stored() {
                return Err(self.failure.clone());
            }
            Ok(None)
        }
        fn write(&self, _: String, _: String, _: Vec<u8>) -> Result<(), KeychainFailure> {
            panic!("nothing is saved");
        }
        fn delete(&self, _: String) -> Result<(), KeychainFailure> {
            if self.delete_fails {
                return Err(self.failure.clone());
            }
            self.stored
                .store(false, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    /// Removes a workspace whose sign-in is in `keychain`, over the bridge's own
    /// store.
    fn remove_over(keychain: Arc<dyn PlatformKeychain>) -> Result<(), domain::ProviderError> {
        use domain::ProviderFactory as _;
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let store = Arc::new(KeychainStore::new(KeychainAdapter::new(keychain)));
        let factory = slack::SlackFactory::new(
            rt.handle().clone(),
            dir.path().join("accounts.json"),
            store.clone(),
        )
        .with_backend(store);
        rt.block_on(factory.remove(&settings::WorkspaceKey::new("slack", "T1")))
    }

    #[test]
    fn a_damaged_sign_in_is_deleted_without_reading_it() {
        let keychain = Unreadable::new(KeychainFailure::Damaged, false);
        remove_over(keychain.clone()).unwrap();
        assert!(!keychain.stored());
    }

    #[test]
    fn a_keychain_that_refuses_to_delete_keeps_the_sign_in() {
        for failure in [KeychainFailure::Locked, KeychainFailure::Denied] {
            let keychain = Unreadable::new(failure, true);
            assert!(remove_over(keychain.clone()).is_err());
            assert!(keychain.stored());
        }
    }

    #[test]
    fn the_sign_in_store_tells_damaged_from_locked() {
        use slack_auth::{AuthError, CredentialStore as _};
        let load = |failure| {
            let store = KeychainStore::new(KeychainAdapter::new(Unreadable::new(failure, false)));
            let ws = settings::WorkspaceKey::new("slack", "T1");
            futures::executor::block_on(store.load(&ws)).unwrap_err()
        };
        assert!(matches!(load(KeychainFailure::Damaged), AuthError::Damaged));
        for failure in [
            KeychainFailure::Locked,
            KeychainFailure::Denied,
            KeychainFailure::Failed {
                detail: "IOException".into(),
            },
        ] {
            assert!(matches!(load(failure), AuthError::Keychain(_)));
        }
    }

    /// Every log line of the process.
    struct LogLines(std::sync::Mutex<Vec<String>>);

    static LOG_LINES: LogLines = LogLines(std::sync::Mutex::new(Vec::new()));

    impl log::Log for LogLines {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            let line = format!("{}: {}", record.target(), record.args());
            self.0.lock().unwrap().push(line);
        }
        fn flush(&self) {}
    }

    /// Reads a payload that can never be used; refuses the delete while locked.
    struct DamagedPayload {
        locked: bool,
    }

    impl PlatformKeychain for DamagedPayload {
        fn read(&self, _: String) -> Result<Option<KeychainEntry>, KeychainFailure> {
            Ok(Some(KeychainEntry {
                account: "U1".into(),
                secret: br#"{"v":1,"token":"xoxc-old","cookie":"xoxd-old","url":"broken"}"#.into(),
            }))
        }
        fn write(&self, _: String, _: String, _: Vec<u8>) -> Result<(), KeychainFailure> {
            panic!("nothing is saved");
        }
        fn delete(&self, _: String) -> Result<(), KeychainFailure> {
            if self.locked {
                return Err(KeychainFailure::Locked);
            }
            Ok(())
        }
    }

    #[test]
    fn reading_and_removing_a_damaged_sign_in_logs_no_token() {
        use slack_auth::{AuthError, CredentialStore as _};
        log::set_logger(&LOG_LINES).unwrap();
        log::set_max_level(log::LevelFilter::Trace);

        let keychain = Arc::new(DamagedPayload { locked: false });
        let store = KeychainStore::new(KeychainAdapter::new(keychain.clone()));
        let ws = settings::WorkspaceKey::new("slack", "T1");
        let read = futures::executor::block_on(store.load(&ws)).unwrap_err();
        assert!(matches!(read, AuthError::Damaged));
        remove_over(keychain).unwrap();
        let refused = remove_over(Arc::new(DamagedPayload { locked: true })).unwrap_err();

        log::trace!("the capture works");
        let lines = LOG_LINES.0.lock().unwrap().join("\n");
        assert!(lines.contains("the capture works"));
        let text = format!("{lines}\n{read} {read:?}\n{refused} {refused:?}");
        assert!(!text.contains("xoxc") && !text.contains("xoxd"), "{text}");
    }

    fn english() -> i18n::Localizer {
        let mut catalogs = catalogs();
        catalogs.push(&crate::CATALOG);
        i18n::Localizer::new(vec!["en".parse().unwrap()], &catalogs).unwrap()
    }

    #[test]
    fn available_options_come_from_the_registered_sign_ins() {
        let options = sign_in_options(&provider_meta(), &english());
        let slack = options.iter().find(|o| o.id == "slack").expect("slack");
        assert_eq!(slack.name, "Slack");
        assert_eq!(slack.description, "Workspaces and Enterprise Grid");
        assert_eq!(
            slack.capabilities,
            ["Messages", "Threads", "Live calls", "Files"]
        );
        let native = options.iter().find(|o| o.id == "native").expect("native");
        assert_eq!(native.name, "Parla Server");
        assert_eq!(native.initials, "PS");
        assert_eq!(
            native.capabilities,
            ["Messages", "Threads", "Calls", "Files"]
        );
    }

    #[test]
    fn sections_list_wired_providers_then_planned_in_order() {
        let options = sign_in_options(&provider_meta(), &english());
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids[..2], ["slack", "native"]);
        assert_eq!(ids[2], "teams");
    }

    #[test]
    fn metadata_builds_inside_a_tokio_runtime() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let meta = rt.block_on(async { provider_meta() });
        assert!(meta.iter().any(|m| m.id == "slack"));
    }

    #[derive(Default)]
    struct FakeWeb {
        loads: RefCell<Vec<String>>,
    }

    impl WebHandle for FakeWeb {
        fn load(&self, url: &str) {
            self.loads.borrow_mut().push(url.into());
        }
        fn eval(
            &self,
            _script: &str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = EvalOutcome>>> {
            Box::pin(std::future::ready(Ok(None)))
        }
        fn cookies(&self) -> Rc<CookieSnapshot> {
            Rc::new(CookieSnapshot::new(Vec::new()))
        }
        fn set_visible(&self, _visible: bool) {}
        fn done(&self) {}
    }

    fn opener() -> UrlOpener {
        Arc::new(|_: &str| {})
    }

    fn slack_web(rt: &tokio::runtime::Runtime) -> Rc<dyn WebSignIn> {
        slack::sign_in::web_sign_in(Rc::new(slack::SlackSignIn::new(
            rt.handle().clone(),
            std::path::PathBuf::new(),
            Arc::new(slack_auth::MemoryStore::default()),
        )))
    }

    /// Runs `web.run` with `policy` over `urls` until the URL queue closes.
    fn run_to_end(
        rt: &tokio::runtime::Runtime,
        web: &Rc<dyn WebSignIn>,
        policy: Arc<dyn WebPolicy>,
        fake: Rc<FakeWeb>,
        urls: Vec<&str>,
    ) -> Result<SignInResult, SignInError> {
        let (tx, rx) = mpsc::unbounded();
        for u in urls {
            tx.unbounded_send(u.to_string()).unwrap();
        }
        drop(tx);
        let (progress, _progress_rx) = mpsc::unbounded();
        let host = crate::signin::test_host(Arc::new(english()));
        let task = web.run("window", policy, fake, rx, progress, &host);
        rt.block_on(task)
    }

    #[test]
    fn two_sessions_keep_their_own_policy_and_a_foreign_one_is_refused() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let web = slack_web(&rt);
        let (tx_a, mut rx_a) = mpsc::unbounded();
        let (tx_b, mut rx_b) = mpsc::unbounded();
        let a = web.policy(tx_a, opener());
        let b = web.policy(tx_b, opener());
        assert!(!Arc::ptr_eq(&a, &b));
        assert!(a.should_load("https://app.slack.com/signin"));
        assert!(rx_a.try_recv().is_ok());
        assert!(rx_b.try_recv().is_err());
        // A policy of another provider is not one this run can drive.
        struct Foreign;
        impl WebPolicy for Foreign {
            fn as_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
                self
            }
            fn should_load(&self, _: &str) -> bool {
                false
            }
            fn new_window(&self, _: &str) -> bool {
                false
            }
            fn page_loaded(&self, _: &str) {}
            fn script_message(&self, _: &str, _: &str) {}
        }
        let out = run_to_end(
            &rt,
            &web,
            Arc::new(Foreign),
            Rc::new(FakeWeb::default()),
            vec![],
        );
        assert!(matches!(out, Err(SignInError::Failed(_))));
    }

    #[test]
    fn the_forward_future_drops_unparsable_urls_and_the_run_goes_on_alone() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let web = slack_web(&rt);
        let fake = Rc::new(FakeWeb::default());
        let policy = web.policy(mpsc::unbounded().0, opener());
        // The queue holds an unparsable URL and a harmless page, then closes:
        // the forward future ends first and the run is still awaited to its
        // own end (the capture ends with its URL stream), never cut short.
        let out = run_to_end(
            &rt,
            &web,
            policy,
            fake.clone(),
            vec!["not a url", "https://app.slack.com/signin"],
        );
        assert!(matches!(out, Err(SignInError::Failed(_))), "the run ended");
        // Only the start page: nothing was loaded for the unparsable URL.
        assert_eq!(*fake.loads.borrow(), ["https://app.slack.com/signin"]);
    }

    #[test]
    fn the_setup_mirrors_the_desktop_webview() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let web = slack_web(&rt);
        let s = web.setup();
        assert_eq!(s.init_scripts.len(), 2);
        assert!(s.ephemeral);
        assert_eq!(s.message_handler, "ipc");
        assert_eq!(web.options()[0].id, "window");
    }
}
