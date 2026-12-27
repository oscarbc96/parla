//! What `parla-server admin` leaves in the action records, read after opening
//! the database again.

use crate::support::run_cli;
use parla_server_ext::{ActionRecord, Actor, Outcome};
use server_http::store::{OpenOptions, SqliteStorage, Storage};

fn open(data: &std::path::Path) -> SqliteStorage {
    SqliteStorage::open(data.join("org.db"), OpenOptions::default()).unwrap()
}

#[test]
fn each_admin_command_that_changes_something_leaves_one_record_by_the_operator() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let pw = d.path().join("pw");
    std::fs::write(&pw, "correct horse battery staple\n").unwrap();
    let admin = |args: &[&str]| {
        let args: Vec<&str> = std::iter::once("admin")
            .chain(args.iter().copied())
            .collect();
        let (code, err) = run_cli(&data, &args);
        assert_eq!(code, 0, "{args:?}: {err}");
    };
    for who in ["owner", "second"] {
        admin(&[
            "create-owner",
            "--handle",
            who,
            "--email",
            &format!("{who}@example.org"),
            "--password-file",
            pw.to_str().unwrap(),
        ]);
    }
    let (owner, second, main, labs, before) = {
        let s = open(&data);
        let id = |who: &str| s.find_user_by_login(who).unwrap().unwrap().id;
        let main = s.list_workspaces().unwrap()[0].id.clone();
        let labs = s.create_workspace_as(&id("owner"), true, "Labs").unwrap();
        let before = s.read_actions(None, 1000).unwrap().records.len();
        (id("owner"), id("second"), main, labs.value.0.id, before)
    };
    let since = || -> Vec<ActionRecord> {
        let mut all = open(&data).read_actions(None, 1000).unwrap().records;
        all.drain(..before);
        all
    };

    admin(&["list-users"]);
    assert!(since().is_empty());
    admin(&["deactivate", "second"]);
    // What is so already gives none.
    admin(&["deactivate", "second"]);
    admin(&["deactivate", "second", "--undo"]);
    admin(&["delete-workspace", &labs]);
    admin(&["restore-workspace", &labs]);
    admin(&[
        "create-invite",
        "--workspace",
        &main,
        "--role",
        "guest",
        "--email",
        "guest@example.org",
    ]);

    let records = since();
    let name = |id: &str| match id {
        _ if id == owner => "owner".to_owned(),
        _ if id == second => "second".to_owned(),
        _ if id == main => "main".to_owned(),
        _ if id == labs => "labs".to_owned(),
        _ => id.split('_').next().unwrap().to_owned(),
    };
    let lines: Vec<String> = records
        .iter()
        .map(|r| {
            let a = &r.action;
            assert_eq!((&a.actor, a.outcome), (&Actor::Operator, Outcome::Ok));
            assert!(a.source_ip.is_none() && a.device.is_none());
            let ids: Vec<_> = a.ids.iter().map(|(k, v)| format!(" {k}={v}")).collect();
            let ws = a.workspace.as_deref().map(name).unwrap_or_default();
            format!(
                "{} {}:{} @{ws}{}",
                a.action,
                a.target.kind,
                name(&a.target.id),
                ids.concat()
            )
        })
        .collect();
    assert_eq!(
        lines,
        [
            "member.deactivated member:second @",
            "member.reactivated member:second @",
            "workspace.deleted workspace:labs @labs",
            "workspace.restored workspace:labs @labs",
            "invite.created invite:inv @main role=guest",
        ]
    );
    let all = format!("{records:?}");
    for text in ["example.org", "http", "Labs", "token"] {
        assert!(!all.contains(text), "{all}");
    }
}
