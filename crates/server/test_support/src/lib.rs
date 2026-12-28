//! Helpers shared by the integration tests of the server crates: a store
//! fixture, and with the `http` feature the black-box test client and the
//! helpers of the router tests. Development only, never shipped.
#![allow(dead_code)]
#[cfg(feature = "http")]
pub mod accounts;
#[cfg(feature = "http")]
pub mod apps;
#[cfg(feature = "http")]
pub mod blocks;
#[cfg(feature = "http")]
pub mod convs_people;
#[cfg(feature = "http")]
pub mod db;
#[cfg(feature = "http")]
pub mod docs;
#[cfg(feature = "http")]
pub mod files_search;
#[cfg(feature = "http")]
pub mod http;
pub mod pg;
#[cfg(feature = "http")]
pub mod s3;
#[cfg(feature = "http")]
pub mod site;
#[cfg(feature = "http")]
pub mod smtp;
#[cfg(feature = "http")]
pub mod waits;
pub mod wal;
#[cfg(feature = "http")]
pub mod wf;
use protocol::{
    Conversation, ConversationKind, CreateConversation, ErrorBody, Message, PostMessage,
};
use serde_json::Value;
use server_store::{ManualClock, NewUser, OpenOptions, SqliteStorage, Storage};
use std::sync::Arc;

pub struct Fx {
    pub dir: tempfile::TempDir,
    pub s: Arc<SqliteStorage>,
    pub clock: Arc<ManualClock>,
    pub ws: String,
    pub alice: String,
    pub bob: String,
    pub carol: String,
}

pub fn new_user(handle: &str) -> NewUser {
    NewUser {
        handle: handle.into(),
        email: Some(format!("{handle}@example.org")),
        display_name: handle.into(),
        ..NewUser::default()
    }
}

pub fn open_opts(clock: &Arc<ManualClock>) -> OpenOptions {
    OpenOptions::default().with_clock(clock.clone())
}

pub fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let s = Arc::new(SqliteStorage::open(dir.path().join("org.db"), open_opts(&clock)).unwrap());
    s.create_org("Acme").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let mut ids = vec![];
    for h in ["alice", "bob", "carol"] {
        let u = s.create_user(new_user(h)).unwrap();
        s.add_workspace_member(&ws, &u.id, "member").unwrap();
        ids.push(u.id);
    }
    Fx {
        dir,
        s,
        clock,
        ws,
        alice: ids[0].clone(),
        bob: ids[1].clone(),
        carol: ids[2].clone(),
    }
}

impl Fx {
    pub fn channel(&self, name: &str, members: &[&str]) -> Conversation {
        let c = self
            .s
            .create_conversation(
                &self.ws,
                &self.alice,
                CreateConversation {
                    kind: Some(ConversationKind::Channel),
                    name: Some(name.into()),
                    member_ids: members.iter().map(|m| m.to_string()).collect(),
                    ..Default::default()
                },
            )
            .unwrap();
        c.value
    }

    pub fn private(&self, name: &str, members: &[&str]) -> Conversation {
        self.s
            .create_conversation(
                &self.ws,
                &self.alice,
                CreateConversation {
                    kind: Some(ConversationKind::Private),
                    name: Some(name.into()),
                    member_ids: members.iter().map(|m| m.to_string()).collect(),
                    ..Default::default()
                },
            )
            .unwrap()
            .value
    }

    pub fn post(&self, user: &str, conv: &str, text: &str) -> Message {
        self.s
            .post_message(&self.ws, user, conv, PostMessage::text(text))
            .unwrap()
            .value
    }
}
#[cfg(feature = "http")]
pub mod adm;
#[cfg(feature = "http")]
pub mod auth;
#[cfg(feature = "http")]
pub mod auto;
#[cfg(feature = "http")]
pub mod client_ext;
#[cfg(feature = "http")]
pub mod feat;
#[cfg(feature = "http")]
pub mod kept;
#[cfg(feature = "http")]
pub mod oidc;

/// Named scope sets the tests grant (each a plain list of named scopes).
pub mod sc {
    /// Every `*_read` scope except the one that shows email addresses.
    pub const READS: &[&str] = &protocol::scopes::READ_SET;
    /// The writes that change no files and no user groups.
    pub const WRITES: &[&str] = &[
        "channels_manage",
        "chat_write",
        "reactions_write",
        "pins_write",
        "reminders_write",
        "views_write",
        "workflow_steps",
        "lists_write",
        "documents_write",
        "emoji_write",
        "profile_write",
    ];
    /// Reading and uploading files.
    pub const FILES: &[&str] = &["files_read", "files_write"];

    /// The union of `sets`, each scope once, in first-seen order.
    pub fn of(sets: &[&[&'static str]]) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = vec![];
        for s in sets.iter().flat_map(|s| s.iter()) {
            if !out.contains(s) {
                out.push(s);
            }
        }
        out
    }

    /// [`READS`] as one OAuth `scope` string.
    pub const READ_SCOPE: &str = "history_read channels_read reactions_read pins_read users_read \
usergroups_read files_read emoji_read dnd_read lists_read";
    /// [`READS`] and [`WRITES`] as one OAuth `scope` string.
    pub const READ_WRITE_SCOPE: &str = "history_read channels_read reactions_read pins_read \
users_read usergroups_read files_read emoji_read dnd_read lists_read channels_manage chat_write \
reactions_write pins_write reminders_write views_write workflow_steps lists_write documents_write \
emoji_write profile_write";

    /// [`of`] as owned strings, in the order the server stores them.
    pub fn owned(sets: &[&[&'static str]]) -> Vec<String> {
        protocol::scopes::expand(&of(sets).iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
            .expect("named scopes")
    }

    /// [`of`] as one space separated string (an OAuth `scope`).
    pub fn joined(sets: &[&[&'static str]]) -> String {
        of(sets).join(" ")
    }
}

pub const DAY: u64 = 86_400;

pub fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let v: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |k| v.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

pub fn ids(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap().to_owned())
        .collect()
}

pub fn role_path(conv: &str, user: &str) -> String {
    format!("/conversations/{conv}/members/{user}")
}

pub fn policy_of(e: &ErrorBody) -> &str {
    e.error.detail["policy"].as_str().unwrap_or_default()
}

/// A stub browser bundle with a call module (the guest join page, S 8.6.10),
/// for tests that need guest links on: the page is a placeholder.
#[cfg(feature = "http")]
pub fn call_client() -> Arc<server_http::web_client::WebClient> {
    Arc::new(
        server_http::web_client::WebClient::from_files([
            ("index.html".to_owned(), b"<!doctype html>app".to_vec()),
            ("call/index.html".to_owned(), b"<!doctype html>".to_vec()),
        ])
        .expect("a bundle with a call module"),
    )
}
