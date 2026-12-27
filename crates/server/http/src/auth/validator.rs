//! The built-in `TokenValidator`: opaque access tokens checked against the
//! database on every request, plus the optional development tokens.

use std::cell::Cell;
use std::sync::Arc;

use parla_server_ext::{
    AuthDescription, AuthError, BoxFuture, OrgResolver, Principal, TokenValidator,
};

use super::tokens::sha256_hex;
use crate::orgs::DevTokens;
use crate::store::{Clock, Storage, StoreError, blocking, sql};

tokio::task_local! {
    /// Set while the server looks after an open socket: whether the store
    /// failed since.
    static NOT_A_USE: Cell<bool>;
    /// Set while one check runs: whether the store failed it.
    static LOOKUP: Cell<bool>;
}

/// Runs `f` with the built-in validator recording no use of the tokens it
/// checks: the server looking after an open socket is not the person using
/// their session, and must not write to the store for it.
pub(crate) async fn without_recording<F: Future>(f: F) -> F::Output {
    NOT_A_USE.scope(Cell::new(false), f).await
}

fn recording() -> bool {
    NOT_A_USE.try_with(|_| ()).is_err()
}

/// Whether, within [`without_recording`], the store failed to answer the
/// built-in validator: its refusal then says nothing about the token.
pub(crate) fn store_failed() -> bool {
    NOT_A_USE.try_with(Cell::get).unwrap_or(false)
}

/// Runs one check and says whether the store failed to answer the built-in
/// validator: a refusal is then a server error, not a verdict on the token.
pub(crate) async fn noting_failure<F: Future>(f: F) -> (F::Output, bool) {
    LOOKUP
        .scope(Cell::new(false), async {
            let out = f.await;
            (out, LOOKUP.with(Cell::get))
        })
        .await
}

/// A request is refused when the store cannot say whose token it carries.
fn unknown(_: StoreError) -> AuthError {
    let _ = NOT_A_USE.try_with(|failed| failed.set(true));
    let _ = LOOKUP.try_with(|failed| failed.set(true));
    AuthError::Invalid
}

/// Where a token is looked up: the one storage the validator was built with,
/// or the storage of the organisation the request resolved to.
enum Source {
    One(Arc<dyn Storage>, String),
    Orgs(Arc<dyn OrgResolver<dyn Storage>>),
}

impl Source {
    fn of(&self, org: &str) -> Option<Arc<dyn Storage>> {
        match self {
            Self::One(s, id) => (id == org).then(|| s.clone()),
            Self::Orgs(r) => r.resolve_id(org).map(|o| o.storage),
        }
    }
}

pub struct Validator {
    storage: Source,
    clock: Arc<dyn Clock>,
    dev: Option<DevTokens>,
    password: bool,
}

impl Validator {
    /// `dev` is consulted only when given (the operator configured it). The
    /// validator answers for organisation `org_id` and no other.
    pub fn new(
        org_id: impl Into<String>,
        storage: Arc<dyn Storage>,
        clock: Arc<dyn Clock>,
        dev: Option<DevTokens>,
        password: bool,
    ) -> Self {
        Self {
            storage: Source::One(storage, org_id.into()),
            clock,
            dev,
            password,
        }
    }

    /// A validator that checks a token against the storage of the
    /// organisation the request resolved to (looked up through `resolver` by
    /// organisation id on every call, so nothing is held per organisation).
    pub fn per_org(
        resolver: Arc<dyn OrgResolver<dyn Storage>>,
        clock: Arc<dyn Clock>,
        password: bool,
    ) -> Self {
        Self {
            storage: Source::Orgs(resolver),
            clock,
            dev: None,
            password,
        }
    }
}

impl Validator {
    /// A personal access token: hashed lookup, expiry, revocation, and the
    /// last use recorded at most once an hour.
    async fn validate_pat(&self, org: &str, bearer: &str) -> Result<Principal, AuthError> {
        let storage = self.storage.of(org).ok_or(AuthError::Invalid)?;
        let hash = sha256_hex(bearer);
        let info = blocking(&storage, move |s| sql(s).pat_info(&hash))
            .await
            .map_err(unknown)?
            .ok_or(AuthError::Invalid)?;
        if info.revoked || info.user_deactivated {
            return Err(AuthError::Revoked);
        }
        let now = self.clock.now_us();
        if info.expires.is_some_and(|e| e <= now) {
            return Err(AuthError::Expired);
        }
        if recording()
            && info
                .last_used
                .is_none_or(|l| l + crate::store::PAT_LAST_USED_GRAIN <= now)
        {
            let id = info.id.clone();
            let _ = blocking(&storage, move |s| sql(s).touch_pat(&id)).await;
        }
        Ok(Principal {
            user_id: info.user,
            device_id: info.id,
            scope: super::pat::principal_scope(&info.scopes),
            expires_us: info.expires,
        })
    }
}

impl Validator {
    /// An app's user token (protocol 9.13a): hashed lookup; refused once it
    /// is revoked, its member is deactivated or no longer in the workspace.
    async fn validate_user_token(&self, org: &str, bearer: &str) -> Result<Principal, AuthError> {
        let storage = self.storage.of(org).ok_or(AuthError::Invalid)?;
        let hash = sha256_hex(bearer);
        let info = blocking(&storage, move |s| sql(s).grant_token_lookup(&hash))
            .await
            .map_err(unknown)?
            .ok_or(AuthError::Invalid)?;
        if info.revoked || info.user_deactivated || !info.member || !info.allowed {
            return Err(AuthError::Revoked);
        }
        let now = self.clock.now_us();
        if recording()
            && info
                .last_used
                .is_none_or(|l| l + crate::store::PAT_LAST_USED_GRAIN <= now)
        {
            let id = info.id.clone();
            let _ = blocking(&storage, move |s| sql(s).touch_grant(&id)).await;
        }
        Ok(Principal {
            user_id: info.user,
            device_id: info.id,
            scope: format!("chat ws:{} {}", info.workspace, info.scopes.join(" ")),
            expires_us: None,
        })
    }
}

impl TokenValidator for Validator {
    fn validate<'a>(
        &'a self,
        org: &'a str,
        bearer: &'a str,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        Box::pin(async move {
            if let Some(dev) = &self.dev
                && let Ok(p) = dev.validate(org, bearer).await
            {
                return Ok(p);
            }
            if bearer.starts_with(super::pat::TOKEN_PREFIX) {
                return self.validate_pat(org, bearer).await;
            }
            if bearer.starts_with(crate::store::app_grants::TOKEN_PREFIX) {
                return self.validate_user_token(org, bearer).await;
            }
            let storage = self.storage.of(org).ok_or(AuthError::Invalid)?;
            let hash = sha256_hex(bearer);
            let h = hash.clone();
            let info = blocking(&storage, move |s| sql(s).token_info(&h))
                .await
                .map_err(unknown)?
                .ok_or(AuthError::Invalid)?;
            if info.kind != "access" {
                return Err(AuthError::Invalid);
            }
            if info.device_revoked || info.user_deactivated {
                return Err(AuthError::Revoked);
            }
            let now = self.clock.now_us();
            let expires = info.expires.unwrap_or(u64::MAX);
            if expires <= now {
                return Err(AuthError::Expired);
            }
            if recording()
                && info
                    .last_seen
                    .is_none_or(|l| l + crate::store::LAST_SEEN_GRAIN <= now)
            {
                let d = info.device.clone();
                let _ = blocking(&storage, move |s| sql(s).touch_device(&d)).await;
            }
            Ok(Principal {
                user_id: info.user,
                device_id: info.device,
                scope: info.scope,
                expires_us: info.expires,
            })
        })
    }

    fn trusts_store_sessions(&self) -> bool {
        true
    }

    fn describe(&self) -> AuthDescription {
        let mut methods = vec![];
        if self.password {
            methods.push("password".to_owned());
        }
        if self.dev.is_some() {
            methods.push("token".to_owned());
        }
        AuthDescription {
            methods,
            dev_tokens: self.dev.is_some(),
        }
    }
}
