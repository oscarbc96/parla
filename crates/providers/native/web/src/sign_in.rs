//! The browser sign-in: a full-page redirect to the server's own sign-in pages
//! and back (protocol section 5, design sections 5.1 and 7).
//!
//! Nothing typed on those pages reaches this code. The PKCE verifier and
//! `state` wait in `sessionStorage` while the page is away ([`PendingSignIn`]);
//! on return [`WebSignIn::complete`] checks them, redeems the code as a web
//! device and keeps the tokens in [`WebSecrets`].

use std::sync::Arc;

use domain::ProviderError;
use futures::channel::mpsc::UnboundedSender;
use native::auth::{self, Begin, Callback, OtherHost};
use native::{Runtime, SecretStore};
use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;
use sign_in::{
    Candidate, HostConfirm, HostTask, RefreshStep, SignIn, SignInError, SignInField,
    SignInFieldKind, SignInHost, SignInOption, SignInResult, SignInText,
};

use crate::storage::{KeyValue, WebAccount, WebAccounts, WebSecrets};

/// The OAuth client of the browser app (server section 5.1).
pub const CLIENT_ID: &str = "parla-web";
/// What the server's device list calls this app.
pub const DEVICE_NAME: &str = "Parla Web";
/// The device kind the server records for it.
pub const DEVICE_KIND: &str = "web";
/// The one option: sign in on the server's pages.
pub const OPTION_BROWSER: &str = "browser";
/// The field of that option.
pub const FIELD_ADDRESS: &str = "address";

const PENDING_KEY: &str = "parla.native.signin.pending";

/// A sign-in that has left the page. Holds the PKCE verifier: only ever in
/// `sessionStorage` of this tab, and removed when read.
#[derive(Clone, Serialize, Deserialize)]
pub struct PendingSignIn {
    begin: Begin,
    /// The address the person typed, to ask who signed in.
    pub address: String,
}

impl std::fmt::Debug for PendingSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingSignIn")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

/// What [`WebSignIn::begin`] did.
#[derive(Debug)]
pub enum Begun {
    /// The page is being left for the server's sign-in pages.
    Left,
    /// Those pages are on a host the person did not type. Nothing was kept or
    /// opened; [`WebSignIn::leave`] goes on once they agree.
    OtherHost {
        hosts: OtherHost,
        pending: Box<PendingSignIn>,
    },
}

/// Leaves the page for `url`.
pub trait Navigator: Send + Sync + 'static {
    fn go(&self, url: &str);
}

/// Why a sign-in did not finish. Never holds a token.
#[derive(Debug, PartialEq, Eq)]
pub enum FlowError {
    /// No address typed.
    Address,
    /// The server turned the sign-in down.
    Denied(String),
    /// The person is a member of no workspace here.
    NoWorkspace,
    /// The account could not be kept.
    Save,
    /// No sign-in was started in this tab, or the answer is not its own.
    NotStarted,
    /// Anything else (the server's own words, or a network error).
    Other(String),
}

impl From<ProviderError> for FlowError {
    fn from(e: ProviderError) -> Self {
        match e {
            ProviderError::NotAllowed(t) => FlowError::Denied(t),
            other => FlowError::Other(other.to_string()),
        }
    }
}

fn text(id: &str) -> SignInText {
    i18n::LocalizedText::new("native", id).into()
}

impl FlowError {
    pub fn text(&self) -> SignInText {
        match self {
            FlowError::Address => text("signin-error-address"),
            FlowError::NoWorkspace => text("signin-error-no-workspace"),
            FlowError::Save => text("signin-error-save"),
            FlowError::Denied(d) => i18n::LocalizedText::new("native", "signin-error-denied")
                .with("detail", d.clone())
                .into(),
            FlowError::NotStarted => i18n::LocalizedText::new("native", "signin-error-failed")
                .with("detail", "no sign-in was started in this tab")
                .into(),
            FlowError::Other(d) => i18n::LocalizedText::new("native", "signin-error-failed")
                .with("detail", d.clone())
                .into(),
        }
    }
}

/// The browser's sign-in screen and callback.
#[derive(Clone)]
pub struct WebSignIn {
    /// Where the server sends the browser back to: the app's callback address.
    redirect_uri: String,
    kv: Arc<dyn KeyValue>,
    nav: Arc<dyn Navigator>,
    rt: Arc<dyn Runtime>,
    secrets: WebSecrets,
    accounts: WebAccounts,
}

impl WebSignIn {
    pub fn new(
        redirect_uri: &str,
        kv: Arc<dyn KeyValue>,
        nav: Arc<dyn Navigator>,
        rt: Arc<dyn Runtime>,
    ) -> WebSignIn {
        WebSignIn {
            redirect_uri: redirect_uri.to_owned(),
            secrets: WebSecrets::new(kv.clone()),
            accounts: WebAccounts::new(kv.clone()),
            kv,
            nav,
            rt,
        }
    }

    /// Starts the sign-in at `address`: reads the server's metadata, keeps the
    /// PKCE state and leaves the page for the server's sign-in pages. When
    /// those are on another host it stops before that and says so.
    pub async fn begin(&self, address: &str) -> Result<Begun, FlowError> {
        let address = address.trim();
        if address.is_empty() {
            return Err(FlowError::Address);
        }
        let begin =
            auth::start_redirect_sign_in(address, &self.redirect_uri, CLIENT_ID, auth::WEB_SCOPE)
                .await?;
        let hosts = begin.other_host(address)?;
        let pending = PendingSignIn {
            begin,
            address: address.to_owned(),
        };
        match hosts {
            None => self.leave(&pending).map(|()| Begun::Left),
            Some(hosts) => Ok(Begun::OtherHost {
                hosts,
                pending: Box::new(pending),
            }),
        }
    }

    /// Keeps the PKCE state in the tab and leaves the page.
    pub fn leave(&self, pending: &PendingSignIn) -> Result<(), FlowError> {
        let kept = serde_json::to_string(pending).map_err(|e| FlowError::Other(e.to_string()))?;
        self.kv
            .set(PENDING_KEY, &kept)
            .map_err(|_| FlowError::Save)?;
        self.nav.go(&pending.begin.url);
        Ok(())
    }

    /// The sign-in at `address` for a sign-in screen. Once the page is being
    /// left it stays pending: the rest is [`WebSignIn::complete`] on the next
    /// page load.
    pub fn sign_in(&self, address: String) -> HostTask<Result<SignInResult, SignInError>> {
        let this = self.clone();
        Box::pin(async move {
            match this.begin(&address).await {
                Ok(Begun::Left) => std::future::pending().await,
                Ok(Begun::OtherHost { hosts, pending }) => {
                    Ok(SignInResult::ConfirmHost(HostConfirm {
                        typed: hosts.typed,
                        host: hosts.issuer,
                        proceed: Box::new(move || match this.leave(&pending) {
                            Ok(()) => Box::pin(std::future::pending()),
                            Err(e) => sign_in::host::ready(Err(SignInError::Failed(e.text()))),
                        }),
                    }))
                }
                Err(e) => Err(SignInError::Failed(e.text())),
            }
        })
    }

    /// The sign-in left in this tab, if any (left in place).
    pub fn pending(&self) -> Option<PendingSignIn> {
        serde_json::from_str(&self.kv.get(PENDING_KEY)?).ok()
    }

    /// Finishes the sign-in with the page's address after the redirect
    /// (`https://host/app/callback/?code=..&state=..&iss=..`). The pending
    /// state is used once, whatever the outcome.
    pub async fn complete(&self, callback_url: &str) -> Result<Candidate, FlowError> {
        let pending = self.pending().ok_or(FlowError::NotStarted)?;
        self.kv.remove(PENDING_KEY);
        let code = match auth::parse_callback(&pending.begin, callback_url)? {
            Callback::Code(c) => c,
            Callback::Ignored => return Err(FlowError::NotStarted),
        };
        let tokens = auth::complete_as(&pending.begin, &code, DEVICE_NAME, DEVICE_KIND).await?;
        let who = native::signed_in(&pending.address, tokens.clone(), self.rt.clone())
            .await?
            .ok_or(FlowError::NoWorkspace)?;
        self.secrets
            .save_signed_in(&who.workspace, &native::encode_tokens(&tokens))
            .await
            .map_err(|_| FlowError::Save)?;
        let row = WebAccount {
            workspace: who.workspace.id.0.to_string(),
            name: who.name.clone(),
            address: pending.address,
            user_id: who.user_id,
            revocation_endpoint: pending.begin.revocation_endpoint().map(str::to_owned),
            client_id: Some(pending.begin.client_id().to_owned()),
        };
        if self.accounts.upsert(row).is_err() {
            let _ = self.secrets.delete(&who.workspace).await;
            return Err(FlowError::Save);
        }
        Ok(Candidate {
            key: who.workspace,
            name: who.name,
            ready: true,
        })
    }

    /// Signs `ws` out: revokes its refresh token at the issuer, then clears the
    /// row and the tokens from the tab. A server that cannot be reached does
    /// not keep the person signed in; the failure is logged.
    pub async fn sign_out_account(&self, ws: &WorkspaceKey) -> Result<(), String> {
        let row = self
            .accounts
            .list()
            .into_iter()
            .find(|a| a.workspace == ws.id.0);
        if let Some((endpoint, client)) = row.and_then(|a| {
            let client = a.client_id.unwrap_or_else(|| CLIENT_ID.to_owned());
            a.revocation_endpoint.map(|e| (e, client))
        }) {
            let refresh = match self.secrets.load(ws).await {
                Ok(Some(bytes)) => native::decode_tokens(&bytes).ok().and_then(|(_, r)| r),
                _ => None,
            };
            if let Some(r) = refresh
                && let Err(e) =
                    auth::revoke(&native::http::Client::new(), &endpoint, &client, &r).await
            {
                log::warn!("native web: the sign-out was not revoked at the server: {e:?}");
            }
        }
        self.forget(ws).await
    }

    /// Drops `ws` from the tab without telling the server: the row, then the
    /// tokens. The tokens go even when the row cannot be rewritten, so a
    /// refresh token never outlives the sign-out; the first failure is returned.
    pub async fn forget(&self, ws: &WorkspaceKey) -> Result<(), String> {
        let row = self.accounts.remove(ws.id.0.as_ref());
        let secret = self.secrets.delete(ws).await;
        row.and(secret)
    }

    /// Discards the sign-in left in this tab (its PKCE verifier included).
    pub fn clear_pending(&self) {
        self.kv.remove(PENDING_KEY);
    }

    /// Starts the provider of a kept account (a reload, or the end of a sign-in):
    /// the tokens come from the tab, and a renewed pair is saved back to it.
    pub async fn start(
        &self,
        ws: &WorkspaceKey,
        transport: native::Transport,
    ) -> Result<Arc<native::NativeProvider>, ProviderError> {
        let row = self
            .accounts
            .list()
            .into_iter()
            .find(|a| a.workspace == ws.id.0)
            .ok_or_else(|| ProviderError::Other("unknown workspace".into()))?;
        let bytes = self
            .secrets
            .load(ws)
            .await
            .map_err(ProviderError::Other)?
            // Nothing kept: the person has to sign in again.
            .ok_or(ProviderError::SessionExpired)?;
        let (access, refresh) = native::decode_tokens(&bytes).map_err(ProviderError::Other)?;
        let mut account =
            native::NativeAccount::with_token(ws.clone(), row.address, access.as_str());
        account.refresh_token = refresh.map(|r| r.to_string());
        account.client_id = Some(row.client_id.unwrap_or_else(|| CLIENT_ID.to_owned()));
        // The call identity key is kept in the tab beside the tokens, so a
        // reload keeps it.
        account.call_keys = Some(Arc::new(self.secrets.call_keys()));
        let (secrets, key) = (self.secrets.clone(), ws.clone());
        account.on_tokens_async = Some(Arc::new(move |t: native::auth::Tokens| {
            let (secrets, key) = (secrets.clone(), key.clone());
            Box::pin(native::send::sendable(async move {
                secrets.save(&key, &native::encode_tokens(&t)).await
            }))
        }));
        native::NativeFactory::with_transport(transport, vec![account])
            .start_native(ws)
            .await
    }

    /// The accounts kept in this tab.
    pub fn accounts(&self) -> Vec<WebAccount> {
        self.accounts.list()
    }
}

impl SignIn for WebSignIn {
    fn provider_name(&self) -> String {
        "Parla Server".to_string()
    }

    fn provider_logo(&self) -> Option<sign_in::ProviderLogo> {
        Some(sign_in::ProviderLogo::Parla)
    }

    fn notice(&self) -> Vec<SignInText> {
        Vec::new()
    }

    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: OPTION_BROWSER.to_string(),
            label: text("signin-option-browser"),
            fields: vec![SignInField {
                id: FIELD_ADDRESS.to_string(),
                label: text("signin-field-address"),
                kind: SignInFieldKind::Url,
            }],
            help: Some(text("signin-help-browser")),
            copy: None,
        }]
    }

    /// See [`WebSignIn::sign_in`].
    fn run(
        &self,
        option: &str,
        values: Vec<(String, String)>,
        _progress: UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        if option != OPTION_BROWSER {
            return sign_in::host::ready(Err(SignInError::Failed(FlowError::Address.text())));
        }
        let address = values
            .into_iter()
            .find(|(k, _)| k == FIELD_ADDRESS)
            .map(|(_, v)| v)
            .unwrap_or_default();
        self.sign_in(address)
    }

    fn sign_out(&self, ws: &WorkspaceKey) -> HostTask<Result<(), String>> {
        let (this, ws) = (self.clone(), ws.clone());
        Box::pin(async move { this.sign_out_account(&ws).await })
    }
}
