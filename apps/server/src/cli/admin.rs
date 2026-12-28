//! `admin`: operate on the database directly, with the server stopped. The
//! process lock refuses when a server (or another admin command) holds the
//! data directory.

use std::io::Read;
use std::path::{Path, PathBuf};

use clap::Subcommand;
use protocol::{ConversationKind, CreateConversation};

use crate::Config;
use crate::auth::password::{self, ArgonParams};
use crate::auth::tokens::{random_token, sha256_hex};
use crate::store::{NewInvite, NewUser, OpenOptions, SqliteStorage, Storage, StoreError};

use super::lock::DataLock;

#[derive(Subcommand, Debug)]
pub enum AdminCmd {
    /// Create an owner (and, on an empty database, the first workspace).
    CreateOwner {
        #[arg(long)]
        handle: String,
        #[arg(long)]
        email: String,
        /// Display name (default: the handle).
        #[arg(long)]
        name: Option<String>,
        /// Name of the first workspace (only on an empty database).
        #[arg(long, default_value = "Main")]
        workspace: String,
        /// Read the password from this file (first line).
        #[arg(long)]
        password_file: Option<PathBuf>,
        /// Read the password from standard input (first line).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Set a new password and sign the user out everywhere.
    ResetPassword {
        /// Handle or email.
        login: String,
        #[arg(long)]
        password_file: Option<PathBuf>,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Remove the second factor of an account (authenticator, recovery codes,
    /// passkeys) and sign it out everywhere. The recovery path of an
    /// organisation owner who lost the factor.
    ResetSecondFactor {
        /// Handle or email.
        login: String,
    },
    /// Send one test message through the configured mail server.
    TestMail {
        /// Recipient address.
        to: String,
    },
    /// List users: id, handle, role, state, email.
    ListUsers,
    /// Deactivate a user (or reactivate with --undo) in every workspace.
    Deactivate {
        login: String,
        #[arg(long)]
        undo: bool,
    },
    /// Print a new invite link.
    CreateInvite {
        /// Workspace id (default: the first one).
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long, default_value = "member")]
        role: String,
        /// Restrict the invite to one email address.
        #[arg(long)]
        email: Option<String>,
        #[arg(long, default_value_t = 7)]
        days: u64,
        #[arg(long, default_value_t = 1)]
        max_uses: u32,
    },
    /// Delete a workspace: it is refused at once and purged after seven days
    /// (restore it before then with `restore-workspace`). Never the last one.
    DeleteWorkspace {
        /// Workspace id.
        workspace: String,
    },
    /// Bring back a deleted workspace within its grace period.
    RestoreWorkspace {
        /// Workspace id.
        workspace: String,
    },
    /// Encryption at rest: re-wrap the data keys under the current master
    /// key, seal secrets that are still plaintext and encrypt blobs written
    /// before encryption was on. Content is not rewritten for a master key
    /// rotation. To rotate: put the new key in `encryption.master_key`, the
    /// old one in `encryption.previous_master_keys`, run this, then remove
    /// the old key.
    RotateKey {
        /// Also start a new data key generation: new content is sealed with
        /// it, old content keeps its generation.
        #[arg(long)]
        new_data_key: bool,
    },
}

fn err(e: StoreError) -> String {
    e.to_string()
}

fn read_password(file: Option<&Path>, stdin: bool) -> Result<String, String> {
    let raw = if let Some(p) = file {
        std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?
    } else if stdin {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| e.to_string())?;
        s
    } else if let Ok(v) = std::env::var("PARLA_SERVER_ADMIN_PASSWORD") {
        v
    } else {
        return Err("give the password with --password-file, --password-stdin or PARLA_SERVER_ADMIN_PASSWORD (never as an argument)".into());
    };
    Ok(raw.lines().next().unwrap_or("").to_owned())
}

/// Opens the organisation database under the data-directory lock.
fn open(cfg: &Config) -> Result<(DataLock, SqliteStorage), String> {
    let lock = DataLock::acquire(&cfg.data_dir)?;
    let st = match (&cfg.storage.backend, &cfg.storage.postgres) {
        (crate::store::StorageBackend::Postgres, Some(pg)) => {
            SqliteStorage::open_pg(pg, OpenOptions::default()).map_err(err)?
        }
        (crate::store::StorageBackend::Postgres, None) => {
            return Err("storage.postgres_url is not set".into());
        }
        _ => {
            SqliteStorage::open(cfg.data_dir.join("org.db"), OpenOptions::default()).map_err(err)?
        }
    };
    if matches!(st.get_org(), Err(StoreError::NotFound(_))) {
        st.create_org(&cfg.org_name).map_err(err)?;
    }
    Ok((lock, st))
}

fn valid_handle(h: &str) -> Option<String> {
    let h = h.trim().to_lowercase();
    let ok = (1..=32).contains(&h.len())
        && h.starts_with(|c: char| c.is_ascii_alphanumeric())
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    ok.then_some(h)
}

fn find(st: &SqliteStorage, login: &str) -> Result<crate::store::User, String> {
    st.find_user_by_login(login)
        .map_err(err)?
        .ok_or_else(|| "no such user".to_owned())
}

pub fn run(cfg: &Config, cmd: AdminCmd) -> Result<(), String> {
    match cmd {
        AdminCmd::CreateOwner {
            handle,
            email,
            name,
            workspace,
            password_file,
            password_stdin,
        } => {
            let handle = valid_handle(&handle).ok_or(
                "the handle uses letters, digits, dots, dashes and underscores (32 at most)",
            )?;
            let email = email.trim().to_lowercase();
            if !email.contains('@') || email.len() > 254 {
                return Err("that email address is not valid".into());
            }
            let pw = read_password(password_file.as_deref(), password_stdin)?;
            password::check_policy(&pw, &[&handle, &email]).map_err(str::to_owned)?;
            let phc = password::hash(&ArgonParams::default(), &pw)?;
            let (_lock, st) = open(cfg)?;
            let new = NewUser {
                handle: handle.clone(),
                email: Some(email),
                display_name: name.unwrap_or_else(|| handle.clone()),
                org_role: "owner".into(),
                ..NewUser::default()
            };
            if st.user_count().map_err(err)? == 0 {
                let c = st
                    .operator_setup_owner(&workspace, new, &phc)
                    .map_err(err)?;
                let (owner, ws) = c.value;
                let ch = st
                    .create_conversation(
                        &ws,
                        &owner.id,
                        CreateConversation {
                            kind: Some(ConversationKind::Channel),
                            name: Some("general".into()),
                            ..Default::default()
                        },
                    )
                    .map_err(err)?;
                st.set_general_channel(&ws, &ch.value.id).map_err(err)?;
                println!("created owner {handle} and workspace {ws}");
            } else {
                if st.find_user_by_login(&handle).map_err(err)?.is_some() {
                    return Err("that handle is taken".into());
                }
                let ws = st
                    .list_workspaces()
                    .map_err(err)?
                    .into_iter()
                    .next()
                    .ok_or("the database has users but no workspace")?;
                st.operator_create_owner(&ws.id, new, &phc).map_err(err)?;
                println!("created owner {handle} in workspace {}", ws.id);
            }
        }
        AdminCmd::ResetPassword {
            login,
            password_file,
            password_stdin,
        } => {
            let pw = read_password(password_file.as_deref(), password_stdin)?;
            let (_lock, st) = open(cfg)?;
            let u = find(&st, &login)?;
            password::check_policy(&pw, &[&u.handle, u.email.as_deref().unwrap_or("")])
                .map_err(str::to_owned)?;
            let phc = password::hash(&ArgonParams::default(), &pw)?;
            let n = st.operator_set_password(&u.id, &phc).map_err(err)?;
            println!(
                "password of {} reset; {n} device(s) and token(s) signed out, browser sessions ended",
                u.handle
            );
        }
        AdminCmd::ResetSecondFactor { login } => {
            let (_lock, st) = open(cfg)?;
            let u = find(&st, &login)?;
            st.operator_reset_second_factor(&u.id).map_err(err)?;
            println!(
                "second factor of {} removed; every session and token ended",
                u.handle
            );
        }
        AdminCmd::TestMail { .. } => {
            return Err("test-mail runs without the data directory".into());
        }
        AdminCmd::ListUsers => {
            let (_lock, st) = open(cfg)?;
            for u in st.list_users().map_err(err)? {
                let state = if st.is_deactivated(&u.id).map_err(err)? {
                    "deactivated"
                } else {
                    "active"
                };
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    u.id,
                    u.handle,
                    u.org_role,
                    state,
                    u.email.as_deref().unwrap_or("-")
                );
            }
        }
        AdminCmd::Deactivate { login, undo } => {
            let (_lock, st) = open(cfg)?;
            let u = find(&st, &login)?;
            st.operator_set_deactivated(&u.id, !undo).map_err(err)?;
            println!(
                "{} {}",
                u.handle,
                if undo { "reactivated" } else { "deactivated" }
            );
        }
        AdminCmd::DeleteWorkspace { workspace } => {
            let (_lock, st) = open(cfg)?;
            let d = st.delete_workspace(&workspace, None).map_err(err)?.value;
            println!(
                "{workspace} deleted; it is purged at {} (microseconds since the epoch); restore it before then",
                d.purge_at
            );
        }
        AdminCmd::RestoreWorkspace { workspace } => {
            let (_lock, st) = open(cfg)?;
            st.restore_workspace(&workspace, None).map_err(err)?;
            println!("{workspace} restored");
        }
        AdminCmd::CreateInvite {
            workspace,
            role,
            email,
            days,
            max_uses,
        } => {
            if !matches!(role.as_str(), "member" | "guest" | "admin") {
                return Err("role must be member, guest or admin".into());
            }
            let (_lock, st) = open(cfg)?;
            let ws = match workspace {
                Some(w) => w,
                None => {
                    st.list_workspaces()
                        .map_err(err)?
                        .into_iter()
                        .next()
                        .ok_or("there is no workspace yet; create an owner first")?
                        .id
                }
            };
            let owner = st
                .list_members(&ws)
                .map_err(err)?
                .into_iter()
                .find(|m| m.role == "owner")
                .ok_or("the workspace has no owner")?;
            let token = random_token(32);
            let hash = sha256_hex(&token);
            let expires = st.now_us() + days.clamp(1, 90) * 86_400 * 1_000_000;
            st.operator_create_invite(&NewInvite {
                workspace: &ws,
                email: email.as_deref(),
                role: &role,
                token_hash: &hash,
                expires,
                max_uses: max_uses.clamp(1, 10_000),
                created_by: &owner.id,
                ..Default::default()
            })
            .map_err(err)?;
            println!("{}/invite/{token}", cfg.public_url);
        }
        AdminCmd::RotateKey { new_data_key } => rotate_key(cfg, new_data_key)?,
    }
    Ok(())
}

/// `admin rotate-key`: see [`AdminCmd::RotateKey`].
fn rotate_key(cfg: &Config, new_data_key: bool) -> Result<(), String> {
    use std::sync::Arc;

    use crate::blob::{BlobCrypto, DiskBlobStore};
    use crate::crypt::{MasterKeyProvider, Sealer};

    let master = cfg
        .encryption
        .master_key
        .clone()
        .ok_or("encryption.master_key is not set")?;
    let (_lock, st) = open(cfg)?;
    let org = st.get_org().map_err(err)?;
    let provider = MasterKeyProvider::open_configured(
        &cfg.storage,
        &cfg.data_dir,
        master,
        cfg.encryption.previous_master_keys.clone(),
    )?;
    let (rewrapped, generation) = st
        .operator_rotate_keys(&provider, new_data_key)
        .map_err(err)?;
    let provider = Arc::new(provider);
    st.configure_sealer(Arc::new(Sealer::new(provider.clone(), org.id.clone())));
    let sealed = st.seal_existing().map_err(err)?;
    // A failure here is reported at the end: the rest does not depend on it.
    let scrubbed = if sealed > 0 {
        // Old plaintext lingers in free pages and the log until rewritten.
        st.scrub()
    } else {
        // An earlier run may have sealed them and then failed to empty it.
        st.empty_log()
    }
    .map_err(err);
    let encrypted = DiskBlobStore::open_encrypted(
        cfg.data_dir.join("files"),
        BlobCrypto::new(provider, org.id),
    )
    .and_then(|blobs| blobs.encrypt_plain())
    .map_err(|e| match &scrubbed {
        Ok(()) => e.to_string(),
        Err(s) => format!("{e}; {s}"),
    })?;
    println!("data keys re-wrapped under the current master key: {rewrapped}");
    if let Some(g) = generation {
        println!("new data key generation: {g}");
    }
    println!("secrets sealed: {sealed}");
    println!("blobs encrypted: {encrypted}");
    if rewrapped > 0 {
        println!("you can now remove the previous master keys from the configuration");
    }
    scrubbed
}
