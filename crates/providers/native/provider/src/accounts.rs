//! The account index of the native provider: which servers and workspaces the
//! app is signed in to. No secret in it (the tokens live in a
//! [`crate::SecretStore`]); mode 0600 anyway. Written atomically.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;

/// One signed-in workspace of one server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub workspace: WorkspaceKey,
    pub name: String,
    /// The address the person typed.
    pub address: String,
    pub user_id: String,
}

#[derive(Serialize, Deserialize)]
struct WireAccount {
    workspace: String,
    name: String,
    address: String,
    user_id: String,
}

#[derive(Serialize, Deserialize)]
struct WireIndex {
    v: u32,
    accounts: Vec<WireAccount>,
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// A missing file is an empty index; a corrupt one is an error.
pub fn load(path: &Path) -> io::Result<Vec<Account>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let wire: WireIndex =
        serde_json::from_str(&text).map_err(|_| invalid("account index is not valid"))?;
    if wire.v != 1 {
        return Err(invalid("unsupported account index version"));
    }
    wire.accounts
        .into_iter()
        .map(|a| {
            Ok(Account {
                workspace: a.workspace.parse().map_err(invalid)?,
                name: a.name,
                address: a.address,
                user_id: a.user_id,
            })
        })
        .collect()
}

/// Loads, applies `f` and saves, behind one process-wide lock so concurrent
/// writers never lose each other's changes.
pub fn update(path: &Path, f: impl FnOnce(&mut Vec<Account>)) -> io::Result<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut accounts = load(path)?;
    f(&mut accounts);
    save(path, &accounts)
}

/// Replaces the account with the same workspace in place, else appends.
pub fn upsert(accounts: &mut Vec<Account>, account: Account) {
    match accounts
        .iter_mut()
        .find(|a| a.workspace == account.workspace)
    {
        Some(slot) => *slot = account,
        None => accounts.push(account),
    }
}

fn save(path: &Path, accounts: &[Account]) -> io::Result<()> {
    let wire = WireIndex {
        v: 1,
        accounts: accounts
            .iter()
            .map(|a| WireAccount {
                workspace: a.workspace.to_string(),
                name: a.name.clone(),
                address: a.address.clone(),
                user_id: a.user_id.clone(),
            })
            .collect(),
    };
    let text = serde_json::to_string_pretty(&wire).map_err(|e| invalid(e.to_string()))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.to_path_buf().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acct(id: &str, name: &str) -> Account {
        Account {
            workspace: WorkspaceKey::new("native", id),
            name: name.into(),
            address: "127.0.0.1:8085".into(),
            user_id: "u1".into(),
        }
    }

    #[test]
    fn missing_file_is_empty_and_upsert_replaces_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("native_accounts.json");
        assert!(load(&path).unwrap().is_empty());
        update(&path, |a| upsert(a, acct("w1", "One"))).unwrap();
        update(&path, |a| upsert(a, acct("w2", "Two"))).unwrap();
        update(&path, |a| upsert(a, acct("w1", "Uno"))).unwrap();
        let got = load(&path).unwrap();
        assert_eq!(got, vec![acct("w1", "Uno"), acct("w2", "Two")]);
    }

    #[cfg(unix)]
    #[test]
    fn index_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        update(&path, |a| upsert(a, acct("w", "W"))).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn corrupt_index_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        std::fs::write(&path, "nope").unwrap();
        assert!(load(&path).is_err());
    }
}
