//! Removal of sign-ins stored under the name older versions used. They are not
//! migrated and never read: the user signs in again.

use std::path::Path;

use crate::{AccountIndex, AuthError};

/// The marker file inside the data dir once the keychain has been cleaned.
/// Holds no data.
pub const LEGACY_MARKER: &str = "legacy_credentials_removed";

/// Deletes the `parla://workspace/{id}` item of every account in the index at
/// `accounts`, once: `marker` is written when all are gone and later calls
/// return without touching the store. Returns how many were handled. `delete`
/// must succeed for an item that does not exist. After a failure the marker is
/// left out, so the next start tries again; the error names no workspace.
pub async fn remove_legacy_items(
    accounts: &Path,
    marker: &Path,
    mut delete: impl AsyncFnMut(String) -> Result<(), String>,
) -> Result<usize, AuthError> {
    if marker.exists() {
        return Ok(0);
    }
    let index = AccountIndex::load(accounts).map_err(|e| AuthError::Keychain(e.to_string()))?;
    let total = index.accounts().len();
    if total == 0 {
        return Ok(0);
    }
    let mut failed = 0;
    let mut last = String::new();
    for account in index.accounts() {
        let url = format!("parla://workspace/{}", account.workspace.id.0);
        if let Err(e) = delete(url).await {
            failed += 1;
            last = e;
        }
    }
    if failed > 0 {
        return Err(AuthError::Keychain(format!(
            "{failed} of {total} old sign-ins could not be deleted: {last}"
        )));
    }
    std::fs::write(marker, b"").map_err(|e| AuthError::Keychain(e.to_string()))?;
    Ok(total)
}
