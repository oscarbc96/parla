//! The record log the server hands to observers, route extensions and job
//! sources, and the delivery of committed records to observers.

use std::net::IpAddr;
use std::sync::{Arc, Weak};

use parla_server_ext::{
    ActionCursor, ActionError, ActionLog, ActionPage, ActionRecord, BoxFuture, EventObserver,
    NewAction, OrgContext, OrgResolver,
};

use crate::seams::SeamParts;
use crate::store::{self, Storage};

pub(crate) type Observers = Vec<Arc<dyn EventObserver>>;

/// Shows committed records to every observer. The hint may be missed (a
/// crash); the log holds the record.
pub(crate) fn deliver(observers: &Observers, records: &[ActionRecord]) {
    for r in records {
        for o in observers {
            o.action(r);
        }
    }
}

/// Lower-case letters, digits and the bytes of `extra`.
fn is_name(s: &str, extra: &[u8]) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || extra.contains(&b))
}

struct ServerLog {
    resolver: Arc<dyn OrgResolver<dyn Storage>>,
    /// Weak: the observers keep the log.
    observers: Weak<Observers>,
    source_address: bool,
    /// Record names must start with this.
    prefix: String,
}

impl ServerLog {
    fn org(&self, org: &str) -> Result<OrgContext<dyn Storage>, ActionError> {
        self.resolver
            .resolve_id(org)
            .ok_or_else(|| ActionError::Unavailable("unknown organisation".into()))
    }
}

impl ActionLog for ServerLog {
    fn record<'a>(
        &'a self,
        org: &'a str,
        mut action: NewAction,
    ) -> BoxFuture<'a, Result<ActionRecord, ActionError>> {
        Box::pin(async move {
            let Some(rest) = action.action.strip_prefix(&self.prefix) else {
                return Err(ActionError::Invalid(format!(
                    "the action name must start with {}",
                    self.prefix
                )));
            };
            // Observers share `ext.`: the first part may name an extension,
            // and so hold `-`.
            let rest = match rest.split_once('.') {
                Some((name, rest)) if self.prefix == "ext." && is_name(name, b"_-") => rest,
                _ => rest,
            };
            if !is_name(rest, b"_.") || rest.parse::<IpAddr>().is_ok() {
                return Err(ActionError::Invalid("action".into()));
            }
            if !self.source_address {
                action.source_ip = None;
            }
            let storage = self.org(org)?.storage;
            let c = store::blocking(&storage, move |s| s.record_action(action))
                .await
                .map_err(store::action_error)?;
            if let Some(observers) = self.observers.upgrade() {
                deliver(&observers, &c.actions);
            }
            Ok(c.value)
        })
    }

    fn read<'a>(
        &'a self,
        org: &'a str,
        after: Option<&'a ActionCursor>,
        limit: u32,
    ) -> BoxFuture<'a, Result<ActionPage, ActionError>> {
        Box::pin(async move {
            let storage = self.org(org)?.storage;
            let after = after.cloned();
            store::blocking(&storage, move |s| s.read_actions(after.as_ref(), limit))
                .await
                .map_err(store::action_error)
        })
    }
}

/// Hands each seam its log: route extensions and job sources may record under
/// `ext.{name}.`, observers under `ext.`.
pub(crate) fn attach(
    parts: &SeamParts,
    resolver: &Arc<dyn OrgResolver<dyn Storage>>,
    observers: &Arc<Observers>,
    source_address: bool,
) {
    let log = |prefix: String| -> Arc<dyn ActionLog> {
        Arc::new(ServerLog {
            resolver: resolver.clone(),
            observers: Arc::downgrade(observers),
            source_address,
            prefix,
        })
    };
    for o in observers.iter() {
        o.attach_actions(log("ext.".into()));
    }
    for e in &parts.extensions {
        e.attach_actions(log(format!("ext.{}.", e.name())));
    }
    for j in &parts.job_sources {
        j.attach_actions(log(format!("ext.{}.", j.name())));
    }
}
