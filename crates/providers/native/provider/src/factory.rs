#[cfg(feature = "desktop")]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use domain::{
    ChatProvider, ContentEncoder, ContentParser, ExtCodec, ProviderError, ProviderFactory,
};
use futures::future::BoxFuture;
use protocol as p;
use settings::{ProviderId, WorkspaceKey};

#[cfg(feature = "desktop")]
use crate::accounts;
use crate::api::{self, Api};
use crate::auth::{self, AsyncTokenSink, Credentials, Refresher, TokenSink, Tokens};
use crate::ext;
use crate::map;
use crate::provider::{Connection, NativeProvider};
use crate::realtime::Rediscover;
use crate::runtime::Transport;
#[cfg(feature = "desktop")]
use crate::secrets;
use crate::secrets::SecretStore;

/// One configured account. No keychain yet: the caller supplies the tokens.
#[derive(Clone)]
pub struct NativeAccount {
    pub key: WorkspaceKey,
    /// The address a user types: `chat.example.org`, `127.0.0.1:8085`,
    /// `https://intranet.example.org/parla`.
    pub address: String,
    /// The access token (a sign-in's, or a development or personal one).
    pub token: String,
    /// The refresh token of a sign-in; without it an expired access token
    /// ends the session.
    pub refresh_token: Option<String>,
    /// Told the new tokens after each refresh (the refresh token rotates).
    pub on_tokens: Option<TokenSink>,
    /// Like `on_tokens`, for a store that is asynchronous (awaited).
    pub on_tokens_async: Option<AsyncTokenSink>,
    /// Keeps this device's call identity key (the app's secret store);
    /// without it a new key is made for each run.
    pub call_keys: Option<Arc<dyn SecretStore>>,
    /// The OAuth client the tokens were issued to, when it is not the
    /// server's desktop client (the browser's `parla-web`): a refresh must
    /// name the same one.
    pub client_id: Option<String>,
}

impl NativeAccount {
    /// An account with a bare access token that cannot be renewed.
    pub fn with_token(
        key: WorkspaceKey,
        address: impl Into<String>,
        token: impl Into<String>,
    ) -> Self {
        NativeAccount {
            key,
            address: address.into(),
            token: token.into(),
            refresh_token: None,
            on_tokens: None,
            on_tokens_async: None,
            call_keys: None,
            client_id: None,
        }
    }
}

impl std::fmt::Debug for NativeAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeAccount")
            .field("key", &self.key)
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

/// Where the accounts come from.
enum Source {
    /// Given by the caller, with their tokens (tests, development).
    Fixed(Vec<NativeAccount>),
    /// The app: an account index file and a secret store holding the tokens.
    #[cfg(feature = "desktop")]
    Stored {
        index: PathBuf,
        secrets: Arc<dyn SecretStore>,
    },
}

pub struct NativeFactory {
    id: ProviderId,
    transport: Transport,
    source: Source,
}

impl NativeFactory {
    #[cfg(feature = "desktop")]
    pub fn new(rt: tokio::runtime::Handle, accounts: Vec<NativeAccount>) -> NativeFactory {
        NativeFactory::with_transport(Transport::desktop(rt), accounts)
    }

    /// Like [`NativeFactory::new`] on any transport (the browser's).
    pub fn with_transport(transport: Transport, accounts: Vec<NativeAccount>) -> NativeFactory {
        NativeFactory {
            id: ProviderId("native".into()),
            transport,
            source: Source::Fixed(accounts),
        }
    }

    /// The app's factory: accounts from the index file `index` written by
    /// [`crate::NativeSignIn`], tokens from `secrets`. Renewed tokens are
    /// saved back to `secrets`; a failure turns `tokens_unsaved()` on.
    #[cfg(feature = "desktop")]
    pub fn stored(
        rt: tokio::runtime::Handle,
        index: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> NativeFactory {
        NativeFactory {
            id: ProviderId("native".into()),
            transport: Transport::desktop(rt),
            source: Source::Stored { index, secrets },
        }
    }
}

/// The account `ws` names in a stored factory, with its tokens.
#[cfg(feature = "desktop")]
async fn stored_account(
    index: &std::path::Path,
    secrets: &Arc<dyn SecretStore>,
    ws: &WorkspaceKey,
) -> Result<NativeAccount, ProviderError> {
    let row = accounts::load(index)
        .map_err(|e| ProviderError::Other(e.to_string()))?
        .into_iter()
        .find(|a| &a.workspace == ws)
        .ok_or_else(|| ProviderError::Other("unknown workspace".into()))?;
    let bytes = secrets
        .load(ws)
        .await
        .map_err(ProviderError::Other)?
        // No stored tokens: the person has to sign in again.
        .ok_or(ProviderError::SessionExpired)?;
    let (access, refresh) = secrets::decode(&bytes).map_err(ProviderError::Other)?;
    let (store, key) = (secrets.clone(), ws.clone());
    let mut account = NativeAccount::with_token(ws.clone(), row.address, access.as_str());
    account.refresh_token = refresh.map(|r| r.to_string());
    account.call_keys = Some(secrets.clone());
    account.on_tokens_async = Some(Arc::new(move |t: Tokens| {
        let (store, key) = (store.clone(), key.clone());
        Box::pin(crate::send::sendable(async move {
            store.save(&key, &secrets::encode(&t)).await
        }))
    }));
    Ok(account)
}

pub(crate) fn http_client() -> Result<crate::http::Client, ProviderError> {
    // In the browser every call goes through the installed `Fetch`
    // (`redirect: "error"`, section 15). Without one nothing is sent: it never
    // falls back to reqwest.
    #[cfg(target_arch = "wasm32")]
    {
        Ok(crate::http::Client::installed().unwrap_or_else(crate::http::Client::closed))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            // The bearer token never follows a redirect (section 15).
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map(crate::http::Client::from)
            .map_err(|e| ProviderError::Other(e.to_string()))
    }
}

/// Who just signed in and where: the first workspace of the new tokens'
/// session on the server at `address`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedIn {
    pub workspace: WorkspaceKey,
    pub name: String,
    pub user_id: String,
}

/// Asks the server at `address` who holds `tokens` (a sign-in's last step; the
/// desktop one does the same inside its own flow). `None`: a member of no
/// workspace here.
pub async fn signed_in(
    address: &str,
    tokens: Tokens,
    rt: Arc<dyn crate::runtime::Runtime>,
) -> Result<Option<SignedIn>, ProviderError> {
    let http = http_client()?;
    let d = api::discover(&http, address).await?;
    let creds = Arc::new(Credentials::new(tokens, None, None));
    let session: p::Session = Api::with_runtime(http, &d.api_url, creds, String::new(), rt)
        .get(p::paths::SESSION)
        .await?;
    Ok(session.workspaces.first().map(|ws| SignedIn {
        workspace: WorkspaceKey::new("native", &ws.id),
        name: ws.name.clone(),
        user_id: session.user.id.clone(),
    }))
}

/// The server workspace for an account: the one whose id is the key's id, or
/// the only one the user has.
pub fn pick_workspace<'a>(
    key: &WorkspaceKey,
    s: &'a p::Session,
) -> Result<&'a p::SessionWorkspace, ProviderError> {
    s.workspaces
        .iter()
        .find(|w| w.id == key.id.0)
        .or(match s.workspaces.as_slice() {
            [only] => Some(only),
            _ => None,
        })
        .ok_or_else(|| ProviderError::Other("workspace not found on this server".into()))
}

/// The web origin: discovery's `web_url`, else the origin of its permalink
/// template (a server with message links has a web side).
pub fn web_origin(d: &p::Discovery) -> Option<String> {
    if let Some(u) = d.web_url.as_deref().filter(|u| !u.is_empty()) {
        return Some(u.trim_end_matches('/').to_owned());
    }
    let u = url::Url::parse(d.permalink.as_deref()?).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.origin().ascii_serialization())
}

async fn connect(
    account: NativeAccount,
    transport: Transport,
) -> Result<Arc<NativeProvider>, ProviderError> {
    let http = http_client()?;
    let d = api::discover(&http, &account.address).await?;
    let refresher = match &account.refresh_token {
        Some(_) => {
            let issuer = auth::issuer(&http, &d).await?;
            Some(Refresher {
                http: http.clone(),
                token_endpoint: issuer.token_endpoint,
                client_id: account.client_id.clone().unwrap_or(issuer.client_id),
            })
        }
        None => None,
    };
    let creds = Arc::new(
        Credentials::new(
            Tokens {
                access: account.token.clone(),
                refresh: account.refresh_token.clone(),
                expires_in: None,
                device_id: None,
                user_id: None,
            },
            refresher,
            account.on_tokens.clone(),
        )
        .with_async_sink(account.on_tokens_async.clone()),
    );
    let probe = Api::with_runtime(
        http.clone(),
        &d.api_url,
        creds.clone(),
        String::new(),
        transport.rt.clone(),
    );
    let session: p::Session = probe.get(p::paths::SESSION).await?;
    let workspace = pick_workspace(&account.key, &session)?.id.clone();
    let api = Api::with_runtime(
        http.clone(),
        &d.api_url,
        creds.clone(),
        workspace,
        transport.rt.clone(),
    );
    // The bootstrap names what this user may do here (a held account fails
    // with a clear error now, not at the first call).
    let boot: p::Bootstrap = api.get(&p::paths::bootstrap(&api.workspace)).await?;
    let capabilities = map::effective(&boot);
    let events_base = api::checked_first_events_base(&d.events_url)?;
    let key_entry = crate::e2ee::key_entry(&account.key);
    Ok(Arc::new(NativeProvider::with_transport(
        account.key,
        Connection {
            api,
            events_base: events_base.clone(),
            keepalive: Duration::from_secs(d.limits.keepalive_s.max(1)),
            creds,
            rediscover: Rediscover {
                http,
                address: account.address,
                known_host: api::socket_host(&events_base),
            },
            capabilities,
            permalink: d.permalink.clone(),
            web_origin: web_origin(&d),
            bootstrap: Some(boot),
            calls: crate::provider::CallIdentity {
                user_id: session.user.id.clone(),
                device_id: session.device_id.clone(),
                org_id: d.organisation.id.clone(),
                server_url: d.api_url.clone(),
                keys: crate::e2ee::IdentityStore {
                    secrets: account.call_keys.clone().map(|s| (s, key_entry)),
                },
            },
        },
        transport,
    )))
}

impl NativeFactory {
    /// Like [`ProviderFactory::start`], with the concrete type, for callers
    /// that need what the `ChatProvider` trait cannot express yet (typing).
    pub fn start_native(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Arc<NativeProvider>, ProviderError>> {
        let ws = ws.clone();
        let transport = self.transport.clone();
        Box::pin(crate::send::sendable(async move {
            let a = match &self.source {
                Source::Fixed(list) => list
                    .iter()
                    .find(|a| a.key == ws)
                    .cloned()
                    .ok_or_else(|| ProviderError::Other("unknown workspace".into()))?,
                #[cfg(feature = "desktop")]
                Source::Stored { index, secrets } => stored_account(index, secrets, &ws).await?,
            };
            connect(a, transport).await
        }))
    }
}

impl ProviderFactory for NativeFactory {
    fn id(&self) -> &ProviderId {
        &self.id
    }

    fn display_name(&self) -> &str {
        "Parla Server"
    }

    fn accounts(&self) -> Vec<WorkspaceKey> {
        match &self.source {
            Source::Fixed(list) => list.iter().map(|a| a.key.clone()).collect(),
            #[cfg(feature = "desktop")]
            Source::Stored { index, .. } => accounts::load(index)
                .map(|l| l.into_iter().map(|a| a.workspace).collect())
                .unwrap_or_default(),
        }
    }

    fn has_credential(&self, ws: &WorkspaceKey) -> bool {
        #[cfg(feature = "desktop")]
        if let Source::Stored { secrets, .. } = &self.source {
            use futures::FutureExt;
            // The store answers on the calling thread; a locked or unreadable
            // one does not make the workspace expired.
            return !matches!(secrets.load(ws).now_or_never(), Some(Ok(None)));
        }
        let _ = ws;
        true
    }

    fn account_info(&self) -> Vec<domain::AccountInfo> {
        #[cfg(feature = "desktop")]
        if let Source::Stored { index, .. } = &self.source {
            return accounts::load(index)
                .unwrap_or_default()
                .into_iter()
                .map(|a| domain::AccountInfo {
                    key: a.workspace,
                    name: Arc::from(a.name.as_str()),
                    org: None,
                    icon: None,
                })
                .collect();
        }
        self.accounts()
            .into_iter()
            .map(|key| domain::AccountInfo {
                name: Arc::from(key.id.0.as_str()),
                key,
                org: None,
                icon: None,
            })
            .collect()
    }

    #[cfg(feature = "desktop")]
    fn delete_sign_in(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), ProviderError>> {
        let ws = ws.clone();
        Box::pin(crate::send::sendable(async move {
            let Source::Stored { secrets, .. } = &self.source else {
                return Err(ProviderError::Unsupported);
            };
            let Err(e) = secrets.delete_for_removal(&ws).await else {
                return Ok(());
            };
            // Some stores fail to delete a missing item, which is already done.
            match secrets.load(&ws).await {
                Ok(None) => Ok(()),
                _ => Err(ProviderError::Other(e)),
            }
        }))
    }

    fn remove(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), ProviderError>> {
        #[cfg(not(feature = "desktop"))]
        {
            let _ = ws;
            Box::pin(crate::send::sendable(async {
                Err(ProviderError::Unsupported)
            }))
        }
        #[cfg(feature = "desktop")]
        {
            let ws = ws.clone();
            Box::pin(crate::send::sendable(async move {
                let Source::Stored { index, .. } = &self.source else {
                    return Err(ProviderError::Unsupported);
                };
                // Tokens first, row last: while the tokens are stored the
                // workspace stays listed, so it can be removed again.
                self.delete_sign_in(&ws).await?;
                accounts::update(index, |l| l.retain(|a| a.workspace != ws))
                    .map_err(|e| ProviderError::Other(e.to_string()))
            }))
        }
    }

    fn start(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Arc<dyn ChatProvider>, ProviderError>> {
        let started = self.start_native(ws);
        Box::pin(crate::send::sendable(async move {
            Ok(started.await? as Arc<dyn ChatProvider>)
        }))
    }

    fn ext_codec(&self) -> Arc<dyn ExtCodec> {
        ext::codec()
    }

    fn content_parser(&self) -> Arc<dyn ContentParser> {
        ext::parser()
    }

    fn encoder(&self) -> Arc<dyn ContentEncoder> {
        ext::encoder()
    }

    fn catalog(&self) -> &'static i18n::Catalog {
        crate::catalog()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(ids: &[&str]) -> p::Session {
        serde_json::from_value(serde_json::json!({
            "user": {"id": "u", "handle": "h"}, "device_id": "d",
            "workspaces": ids.iter().map(|i| serde_json::json!({"id": i, "name": i})).collect::<Vec<_>>()
        }))
        .unwrap()
    }

    fn discovery(web: Option<&str>, permalink: Option<&str>) -> p::Discovery {
        let mut d: p::Discovery = serde_json::from_value(serde_json::json!({
            "protocol": {"versions": [1], "preferred": 1},
            "server": {"name": "s", "version": "0"},
            "organisation": {"id": "o", "name": "O"},
            "api_url": "http://h", "events_url": "ws://h",
            "auth": {"issuer": "http://h", "client_id": "c"}
        }))
        .unwrap();
        d.web_url = web.map(Into::into);
        d.permalink = permalink.map(Into::into);
        d
    }

    #[test]
    fn web_origin_prefers_web_url_then_the_permalink_origin() {
        let o = |w, p| web_origin(&discovery(w, p));
        assert_eq!(
            o(Some("https://chat.example.org/"), None).as_deref(),
            Some("https://chat.example.org")
        );
        assert_eq!(
            o(None, Some("https://chat.example.org/m/{uuid}")).as_deref(),
            Some("https://chat.example.org")
        );
        assert_eq!(
            o(Some(""), Some("http://127.0.0.1:9/m/{uuid}")).as_deref(),
            Some("http://127.0.0.1:9")
        );
        assert_eq!(o(None, Some("parla://m/{uuid}")), None);
        assert_eq!(o(None, None), None);
    }

    #[tokio::test]
    async fn stored_account_loads_tokens_and_saves_renewals() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("native_accounts.json");
        let key = WorkspaceKey::new("native", "w1");
        accounts::update(&index, |l| {
            l.push(accounts::Account {
                workspace: key.clone(),
                name: "Acme".into(),
                address: "127.0.0.1:1".into(),
                user_id: "u1".into(),
            })
        })
        .unwrap();
        let store = Arc::new(crate::MemorySecrets::default());
        let secrets: Arc<dyn SecretStore> = store.clone();

        // No tokens kept: sign in again.
        let e = stored_account(&index, &secrets, &key).await.err().unwrap();
        assert!(matches!(e, ProviderError::SessionExpired), "{e:?}");

        let first = Tokens {
            access: "a".repeat(32),
            refresh: Some("r".repeat(32)),
            expires_in: None,
            device_id: None,
            user_id: None,
        };
        secrets.save(&key, &secrets::encode(&first)).await.unwrap();
        let a = stored_account(&index, &secrets, &key).await.unwrap();
        assert_eq!(a.address, "127.0.0.1:1");
        assert_eq!(a.token, first.access);
        assert_eq!(a.refresh_token, first.refresh);

        // A renewal is written back (the refresh token rotated).
        let next = Tokens {
            access: "b".repeat(32),
            refresh: Some("s".repeat(32)),
            ..first
        };
        (a.on_tokens_async.unwrap())(next.clone()).await.unwrap();
        let (access, refresh) =
            secrets::decode(&secrets.load(&key).await.unwrap().unwrap()).unwrap();
        assert_eq!(access.as_str(), next.access);
        assert_eq!(refresh.unwrap().as_str(), next.refresh.clone().unwrap());

        // An account that is not in the index is unknown.
        let other = WorkspaceKey::new("native", "w9");
        assert!(stored_account(&index, &secrets, &other).await.is_err());
    }

    #[test]
    fn workspace_choice() {
        let key = WorkspaceKey::new("native", "w2");
        assert_eq!(
            pick_workspace(&key, &session(&["w1", "w2"])).unwrap().id,
            "w2"
        );
        assert_eq!(
            pick_workspace(&key, &session(&["only"])).unwrap().id,
            "only"
        );
        assert!(pick_workspace(&key, &session(&["w1", "w3"])).is_err());
        assert!(pick_workspace(&key, &session(&[])).is_err());
    }
}
