//! The set of registered provider factories every app keeps: lookup by
//! provider, the accounts of all of them, and which workspaces have a live
//! session. No UI toolkit and no provider names here; the app adds the
//! factories it wires.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use settings::WorkspaceKey;

use crate::{AccountInfo, ProviderFactory};

/// Every registered provider factory.
#[derive(Default, Clone)]
pub struct ProviderRegistry {
    factories: Vec<Arc<dyn ProviderFactory>>,
    /// Workspaces with a live session; shared by every clone of the registry.
    running: Arc<Mutex<HashSet<WorkspaceKey>>>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, f: impl ProviderFactory + 'static) {
        self.factories.push(Arc::new(f));
    }

    /// Adds a factory that is already shared.
    pub fn add_shared(&mut self, f: Arc<dyn ProviderFactory>) {
        self.factories.push(f);
    }

    /// Every registered provider's catalog, in registration order.
    pub fn catalogs(&self) -> Vec<&'static i18n::Catalog> {
        self.factories.iter().map(|f| f.catalog()).collect()
    }

    /// Every registered provider factory.
    pub fn factories(&self) -> &[Arc<dyn ProviderFactory>] {
        &self.factories
    }

    /// The factory that owns `ws`.
    pub fn factory_for(&self, ws: &WorkspaceKey) -> Option<Arc<dyn ProviderFactory>> {
        self.factories
            .iter()
            .find(|f| f.id() == &ws.provider)
            .cloned()
    }

    /// Records that `ws` has (or no longer has) a live session.
    pub fn set_running(&self, ws: &WorkspaceKey, running: bool) {
        let mut set = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if running {
            set.insert(ws.clone());
        } else {
            set.remove(ws);
        }
    }

    /// Whether `ws` has a live session.
    pub fn is_running(&self, ws: &WorkspaceKey) -> bool {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(ws)
    }

    /// Every account's display row (name, organisation, icon), in registration order.
    pub fn account_infos(&self) -> Vec<AccountInfo> {
        self.factories
            .iter()
            .flat_map(|f| f.account_info())
            .collect()
    }

    /// Every known account with the factory that owns it, in registration order.
    pub fn accounts(&self) -> Vec<(Arc<dyn ProviderFactory>, WorkspaceKey)> {
        self.factories
            .iter()
            .flat_map(|f| f.accounts().into_iter().map(|ws| (f.clone(), ws)))
            .collect()
    }

    /// The factory that owns `key` and the display row of that account.
    pub fn find_account(
        &self,
        key: &WorkspaceKey,
    ) -> Option<(Arc<dyn ProviderFactory>, AccountInfo)> {
        let factory = self.factory_for(key)?;
        let info = factory.account_info().into_iter().find(|a| a.key == *key)?;
        Some((factory, info))
    }
}
