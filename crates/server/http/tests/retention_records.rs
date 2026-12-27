//! The records of the retention purge: how much a run removed, from where, and
//! nothing of what it was.

use std::sync::Arc;

use parla_server_ext::ActionRecord;
use serde_json::json;
use server_http::store::{ManualClock, sql};
use test_support as common;

use common::DAY;
use common::auth::{clock, start_clocked};
use common::convs_people::poll;
use common::http::{Client, TestServer};

use crate::admin_records::Log;

async fn server() -> (Arc<ManualClock>, TestServer, Client) {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    (clk, srv, a)
}

/// A number the database gives.
fn count(srv: &TestServer, from: &str) -> i64 {
    let q = format!("SELECT COUNT(*) FROM {from}");
    let storage = srv.storage();
    let read = sql(&*storage).read(|c| Ok(c.query_row(&q, [], |r| r.get(0))?));
    read.unwrap()
}

/// The messages of a conversation that say something.
fn messages(srv: &TestServer, conv: &str) -> i64 {
    count(
        srv,
        &format!("messages WHERE conversation = '{conv}' AND deleted = 0"),
    )
}

/// The records of retention written since the last call, once there are any.
/// Those of one run come together.
async fn runs(log: &mut Log<'_>) -> (Vec<String>, Vec<ActionRecord>) {
    let records = poll("a retention record", || {
        let mut r = log.records();
        r.retain(|r| r.action.action.starts_with("retention."));
        async move { (!r.is_empty()).then_some(r) }
    })
    .await;
    let mut lines: Vec<_> = records.iter().map(|r| log.line(r)).collect();
    lines.sort();
    (lines, records)
}

#[tokio::test]
async fn a_run_counts_messages_per_conversation_and_files_per_workspace() {
    let (clk, srv, a) = server().await;
    let plans = a.create_channel("plans", "channel", &[]).await;
    let team = a.create_channel("team", "private", &[]).await;
    let later = a.create_channel("later", "channel", &[]).await;
    let mut log = Log::open(&srv, &a);
    for (c, name) in [(&plans, "plans"), (&team, "team"), (&later, "later")] {
        log.name(&c.id, name);
    }
    // The same file in two conversations goes once.
    let f = a
        .upload(
            "salaries.png",
            "image/png",
            common::files_search::png(20, 20),
        )
        .await;
    for c in [&plans, &team] {
        a.post_with_files(&c.id, "secret budget", &[&f.id])
            .await
            .expect(201);
    }
    a.post(&plans.id, "secret plan").await;
    // Its text went when its author deleted it: retention removes no message.
    let gone = a.post(&later.id, "deleted by its author").await;
    a.delete_message(&later.id, gone.ts).await.expect(204);
    sql(&*srv.storage())
        .set_conversation_retention(&later.id, Some(365))
        .unwrap();
    let expected = [
        format!(
            "retention.applied ok system -> conversation:plans @ws messages={}",
            messages(&srv, &plans.id)
        ),
        format!(
            "retention.applied ok system -> conversation:team @ws messages={}",
            messages(&srv, &team.id)
        ),
        "retention.applied ok system -> workspace:ws @ws files=1".to_owned(),
    ];
    for c in [&plans, &team] {
        sql(&*srv.storage())
            .set_conversation_retention(&c.id, Some(30))
            .unwrap();
    }
    srv.advance(&clk, 35 * DAY);
    let (lines, records) = runs(&mut log).await;
    assert_eq!(lines, expected);
    for r in &records {
        assert!(r.action.ids.is_empty() && r.action.device.is_none());
        assert_eq!(r.action.source_ip, None);
    }
    let all = format!("{records:?}");
    for text in ["budget", "plan\"", "salaries", "plans", "team"] {
        assert!(!all.contains(text), "{all}");
    }

    // The next hourly runs find nothing and say nothing: what comes next is
    // the run that removes from the third channel.
    for _ in 0..3 {
        srv.advance(&clk, 2 * 3600);
        poll("the next run", || {
            let due = sql(&*srv.storage())
                .job_due_of("hk_retention")
                .unwrap()
                .unwrap_or(0);
            let now = sql(&*srv.storage()).now_us();
            async move { (due > now).then_some(()) }
        })
        .await;
    }
    a.post(&later.id, "one more").await;
    let more = messages(&srv, &later.id);
    srv.advance(&clk, 366 * DAY);
    let (lines, _) = runs(&mut log).await;
    assert_eq!(
        lines,
        [format!(
            "retention.applied ok system -> conversation:later @ws messages={more}"
        )]
    );
}

#[tokio::test]
async fn a_run_of_many_batches_gives_one_record() {
    let (clk, srv, a) = server().await;
    let plans = a.create_channel("plans", "channel", &[]).await;
    let mut log = Log::open(&srv, &a);
    log.name(&plans.id, "plans");
    sql(&*srv.storage())
        .write(|t| {
            for n in 0..1100 {
                t.conn.execute(
                    &format!(
                        "INSERT INTO messages (conversation, ts, uuid, kind, text)
                         VALUES ('{}', {}, 'm_{n}', 'system', 'x')",
                        plans.id,
                        1000 + n
                    ),
                    [],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let all = messages(&srv, &plans.id);
    sql(&*srv.storage())
        .set_conversation_retention(&plans.id, Some(30))
        .unwrap();
    srv.advance(&clk, 35 * DAY);
    let (lines, _) = runs(&mut log).await;
    assert_eq!(
        lines,
        [format!(
            "retention.applied ok system -> conversation:plans @ws messages={all}"
        )]
    );
}

#[tokio::test]
async fn old_revisions_of_a_document_are_counted_for_its_conversation() {
    let (clk, srv, a) = server().await;
    let plans = a.create_channel("plans", "channel", &[]).await;
    let mut log = Log::open(&srv, &a);
    log.name(&plans.id, "plans");
    let doc = a
        .wpost(
            "/documents",
            &json!({ "title": "Runbook", "conversation": plans.id }),
        )
        .await;
    doc.expect(201);
    let doc = doc.json()["id"].as_str().unwrap().to_owned();
    let of_doc = format!("document_revisions WHERE document = '{doc}'");
    sql(&*srv.storage())
        .write(|t| {
            t.conn.execute(&format!("DELETE FROM {of_doc}"), [])?;
            for n in 1..=4 {
                t.conn.execute(
                    &format!(
                        "INSERT INTO document_revisions
                           (document, revision, author, created, content_json, size)
                         VALUES ('{doc}', {n}, '{}', 1000, '{{}}', 2)",
                        a.user_id
                    ),
                    [],
                )?;
            }
            t.conn.execute(
                &format!("UPDATE documents SET revision = 4 WHERE id = '{doc}'"),
                [],
            )?;
            Ok(())
        })
        .unwrap();
    // The channel keeps its messages; the period of the workspace is the one
    // for revisions.
    let st = srv.storage();
    sql(&*st)
        .set_conversation_retention(&plans.id, Some(365))
        .unwrap();
    sql(&*st).set_workspace_retention(&a.ws, Some(30)).unwrap();
    srv.advance(&clk, 35 * DAY);
    let (lines, records) = runs(&mut log).await;
    let revisions = "retention.applied ok system -> conversation:plans @ws revisions=3";
    assert!(lines.contains(&revisions.to_owned()), "{lines:?}");
    assert!(!format!("{records:?}").contains("Runbook"));
    assert_eq!(count(&srv, &of_doc), 1);
}
