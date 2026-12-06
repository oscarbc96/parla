//! Built-in `OrgResolver` and `TokenValidator`.

use std::collections::HashMap;
use std::sync::Arc;

use parla_server_ext::{
    AuthDescription, AuthError, BoxFuture, OrgContext, OrgResolver, Principal, TokenValidator,
};

use crate::store::Storage;

/// The one organisation of the data directory.
pub struct SingleOrg {
    ctx: OrgContext<dyn Storage>,
}

impl SingleOrg {
    pub fn new(org_id: String, storage: Arc<dyn Storage>) -> Self {
        Self {
            ctx: OrgContext { org_id, storage },
        }
    }
}

impl OrgResolver<dyn Storage> for SingleOrg {
    fn resolve(&self, _host: Option<&str>, _path: &str) -> Option<OrgContext<dyn Storage>> {
        Some(self.ctx.clone())
    }
}

/// Static bearer tokens from the configuration (protocol 5.5).
pub struct DevTokens {
    map: HashMap<String, Principal>,
    /// The organisation the tokens belong to; any when `None`.
    org: Option<String>,
}

impl DevTokens {
    /// `tokens` are `(token, handle)` pairs; handles are looked up in `storage`.
    pub fn new(
        tokens: &[(String, String)],
        scope: &str,
        storage: &dyn Storage,
    ) -> Result<Self, String> {
        let users = storage.list_users().map_err(|e| e.to_string())?;
        let mut map = HashMap::new();
        for (token, handle) in tokens {
            let user = users
                .iter()
                .find(|u| &u.handle == handle)
                .ok_or_else(|| format!("dev token for unknown user handle `{handle}`"))?;
            map.insert(
                token.clone(),
                Principal {
                    user_id: user.id.clone(),
                    device_id: format!("dev_{}", user.id),
                    scope: scope.to_owned(),
                    expires_us: None,
                },
            );
        }
        Ok(Self { map, org: None })
    }

    /// The tokens are valid only for organisation `org_id`.
    pub fn for_org(mut self, org_id: impl Into<String>) -> Self {
        self.org = Some(org_id.into());
        self
    }
}

impl TokenValidator for DevTokens {
    fn validate<'a>(
        &'a self,
        org: &'a str,
        bearer: &'a str,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        Box::pin(async move {
            if self.org.as_deref().is_some_and(|o| o != org) {
                return Err(AuthError::Invalid);
            }
            self.map.get(bearer).cloned().ok_or(AuthError::Invalid)
        })
    }

    fn describe(&self) -> AuthDescription {
        AuthDescription {
            methods: vec!["token".into()],
            dev_tokens: true,
        }
    }
}
