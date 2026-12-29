use std::path::Path;

use futures::channel::mpsc::UnboundedSender;
use settings::WorkspaceKey;
use sign_in::{Candidate, SignInError};
use slack_api::SessionCookie;
use slack_auth::{
    Account, AccountIndex, AuthError, CredentialStore, DiscoveredWorkspace, SessionStatus,
    WorkspaceCredentials, persist_verified, verify_discovered,
};

use crate::factory::CredentialBackend;

/// `CredentialStore` over the object-safe backend.
struct Backend<'a>(&'a dyn CredentialBackend);

impl CredentialStore for Backend<'_> {
    async fn save(&self, c: &WorkspaceCredentials) -> Result<(), AuthError> {
        self.0.save(c).await
    }
    async fn load(&self, ws: &WorkspaceKey) -> Result<Option<WorkspaceCredentials>, AuthError> {
        self.0.load(ws).await
    }
    async fn delete(&self, ws: &WorkspaceKey) -> Result<(), AuthError> {
        self.0.delete(ws).await
    }
}

fn io(_: std::io::Error) -> SignInError {
    SignInError::Failed(super::text("signin-error-accounts-update"))
}

/// Held from reading what is stored until a save counts or is undone, so that
/// sign-ins are saved one after the other. A cancelled one that ends late can
/// then neither undo a newer one nor be taken for the old sign-in by it.
/// Signing out and removing a workspace hold it too: they wait for the undo,
/// so it cannot bring back what they delete. Always taken first, before the
/// credential store and the account index, and only by awaiting it.
pub(crate) static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Verifies every workspace a sign-in found with `auth.test`, saves the valid
/// ones to the credential store and the account index, and reports each saved
/// one with `step`. It runs on its own, so that a cancelled run cannot stop it
/// half way, and follows the rule of
/// [`WorkspaceAdder`](sign_in::WorkspaceAdder): a sign-in stays stored only
/// when `progress` took its step. Once the host stopped listening, a verified
/// workspace is not stored, and one just stored is put back as it was. When
/// the store would not open what is stored now, it could not be put back, so
/// nothing is saved and the run fails. A damaged one is replaced. Only one run
/// saves at a time (see [`SAVING`]).
/// Returns one candidate per workspace (`ready` when it stays saved), or none
/// when the run was cancelled before anything was stored.
pub(super) async fn save_reported<S>(
    backend: &dyn CredentialBackend,
    accounts_path: &Path,
    cookie: SessionCookie,
    found: Vec<DiscoveredWorkspace>,
    progress: UnboundedSender<S>,
    step: impl Fn(WorkspaceKey) -> S,
) -> Result<Vec<Candidate>, SignInError> {
    let verified = verify_discovered(&cookie, found).await;
    let _saving = SAVING.lock().await;
    // Also when it was cancelled while it waited for its turn.
    if progress.is_closed() {
        return Ok(Vec::new());
    }
    let mut before = Vec::new();
    for (workspace, status) in &verified {
        if matches!(status, SessionStatus::Valid { .. }) {
            let key = workspace.workspace.clone();
            before.push((Before::read(backend, accounts_path, &key).await?, key));
        }
    }
    let mut saved = match store_verified(backend, accounts_path, &cookie, verified).await {
        Ok(saved) => saved,
        Err(e) => {
            // They may be half stored.
            for (before, key) in before {
                before.put_back(backend, accounts_path, &key).await;
            }
            return Err(e);
        }
    };
    for (before, key) in before {
        if progress.unbounded_send(step(key.clone())).is_err() {
            before.put_back(backend, accounts_path, &key).await;
            for candidate in saved.iter_mut().filter(|c| c.key == key) {
                candidate.ready = false;
            }
        }
    }
    Ok(saved)
}

/// The stored sign-in that a new one is about to replace. `None` when there is
/// none, or when it is damaged: it can never be used again, so nothing is lost.
/// One that the store would not open (locked, denied or any other failure) may
/// still be good, so it is an error and must not be replaced or deleted.
async fn replaceable(
    backend: &dyn CredentialBackend,
    key: &WorkspaceKey,
) -> Result<Option<WorkspaceCredentials>, SignInError> {
    match backend.load(key).await {
        Ok(stored) => Ok(stored),
        Err(AuthError::Damaged) => Ok(None),
        Err(e) => Err(SignInError::Failed(super::auth_error_text(&e))),
    }
}

/// What was stored for a workspace before a save. `None` means that nothing
/// usable was stored (see [`replaceable`]), because undoing `None` deletes.
struct Before {
    credentials: Option<WorkspaceCredentials>,
    account: Option<Account>,
}

impl Before {
    async fn read(
        backend: &dyn CredentialBackend,
        accounts_path: &Path,
        key: &WorkspaceKey,
    ) -> Result<Self, SignInError> {
        let credentials = replaceable(backend, key).await?;
        let index = AccountIndex::load(accounts_path).map_err(io)?;
        let mut accounts = index.accounts().iter();
        Ok(Self {
            credentials,
            account: accounts.find(|a| &a.workspace == key).cloned(),
        })
    }

    async fn put_back(
        self,
        backend: &dyn CredentialBackend,
        accounts_path: &Path,
        key: &WorkspaceKey,
    ) {
        let stored = match &self.credentials {
            Some(credentials) => backend.save(credentials).await,
            None => backend.delete(key).await,
        };
        let listed = AccountIndex::update(accounts_path, |index| match self.account {
            Some(account) => index.upsert(account),
            None => index.remove(key),
        });
        if stored.is_err() || listed.is_err() {
            log::warn!("sign-in: a save that did not count could not be undone");
        }
    }
}

/// Saves the valid ones of `verified`; one candidate per workspace.
async fn store_verified(
    backend: &dyn CredentialBackend,
    accounts_path: &Path,
    cookie: &SessionCookie,
    verified: Vec<(DiscoveredWorkspace, SessionStatus)>,
) -> Result<Vec<Candidate>, SignInError> {
    let rows: Vec<(Account, String, bool)> = verified
        .iter()
        .map(|(w, s)| {
            let (user_id, ok) = match s {
                SessionStatus::Valid { user_id, .. } => (user_id.clone(), true),
                _ => (String::new(), false),
            };
            (
                Account {
                    workspace: w.workspace.clone(),
                    name: w.name.clone(),
                    url: w.url.clone(),
                    user_id,
                    enterprise_id: w.enterprise_id.clone(),
                    enterprise_name: None,
                    icon_url: None,
                },
                w.name.clone(),
                ok,
            )
        })
        .collect();
    let saved = persist_verified(&Backend(backend), cookie, verified)
        .await
        .map_err(|e| SignInError::Failed(super::auth_error_text(&e)))?;
    let mut out = Vec::new();
    let mut ready_accounts = Vec::new();
    for (account, name, _) in rows {
        let ready = saved.contains(&account.workspace);
        out.push(Candidate {
            key: account.workspace.clone(),
            name,
            ready,
        });
        if ready {
            ready_accounts.push(account);
        }
    }
    AccountIndex::update(accounts_path, |index| {
        for a in ready_accounts {
            index.upsert(a);
        }
    })
    .map_err(io)?;
    Ok(out)
}

/// Deletes the keychain entry and the account row, after a save that has begun
/// (see [`SAVING`]).
pub async fn sign_out(
    backend: &dyn CredentialBackend,
    accounts_path: &Path,
    ws: &WorkspaceKey,
) -> Result<(), String> {
    let _saving = SAVING.lock().await;
    backend.delete(ws).await.map_err(|e| e.to_string())?;
    AccountIndex::update(accounts_path, |index| index.remove(ws))
        .map_err(|_| "The account list could not be updated.".to_string())
}
