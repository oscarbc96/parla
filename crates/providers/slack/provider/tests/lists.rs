//! Lists: `ChatProvider::list` maps the schema, the all-items view and the
//! records into a neutral `ListDoc` (docs/providers/slack/web-client/lists.md).

use std::sync::Arc;
use std::time::Duration;

use domain::{
    ChatProvider, ChoiceTone, ColumnKind, ColumnRole, ConversationId, FileId, FileKind, ListCell,
    ListDoc, MAX_LIST_ROWS, UserId,
};
use serde_json::{Value, json};
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions, map_file};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::FakeServer;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The response body of a captured exchange.
fn captured(name: &str) -> Value {
    let raw = std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/lists/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    v["response"]["body"]["json"].clone()
}

fn json_body(v: &Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(v.to_string(), "application/json")
}

fn creds(server: &MockServer) -> WorkspaceCredentials {
    WorkspaceCredentials {
        workspace: WorkspaceKey {
            provider: ProviderId("slack".into()),
            id: WorkspaceId("T0000001".into()),
        },
        user_id: "U0000001".into(),
        url: Url::parse(&server.uri()).unwrap(),
        token: XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        cookie: SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    }
}

async fn base_mocks(server: &MockServer) {
    for (p, body) in [
        (
            "client.shouldReload",
            r#"{"ok":true,"should_reload":false,"recommended_version":"1794525555.123"}"#,
        ),
        (
            "auth.test",
            r#"{"ok":true,"url":"https://example.slack.com/","team":"Example","user":"alice","team_id":"T0000001","user_id":"U0000001"}"#,
        ),
        (
            "client.userBoot",
            r#"{"ok":true,"self":{"id":"U0000001","name":"alice"},"team":{"id":"T0000001","name":"Example","domain":"example","url":"https://app.slack.com/"},"channels":[{"id":"C1","name":"general","is_channel":true,"is_member":true}],"ims":[]}"#,
        ),
        (
            "users.list",
            r#"{"ok":true,"members":[],"response_metadata":{"next_cursor":""}}"#,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/api/{p}")))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
            .mount(server)
            .await;
    }
}

/// Reads the list `F1` from a server answering `info` (`files.info`) and `records`.
async fn read_list(info: Value, records: Value) -> ListDoc {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    for (p, body) in [("files.info", &info), ("lists.records.list", &records)] {
        Mock::given(method("POST"))
            .and(path(format!("/api/{p}")))
            .respond_with(json_body(body))
            .mount(&server)
            .await;
    }
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    let ws_server = FakeServer::start(vec![]).await;
    let ws = WsOptions {
        base: Some(ws_server.url()),
        conn: None,
    };
    let p = SlackProvider::start_with(creds(&server), cfg, ws, &tokio::runtime::Handle::current());
    p.list(&FileId(Arc::from("F1"))).await.unwrap()
}

fn all_types() -> (Value, Value) {
    (
        captured("0009-files.info.json"),
        captured("0010-lists.records.list.json"),
    )
}

fn col(doc: &ListDoc, key_name: &str) -> usize {
    doc.columns
        .iter()
        .position(|c| &*c.name == key_name)
        .unwrap_or_else(|| panic!("no column {key_name}"))
}

fn kinds(doc: &ListDoc) -> Vec<ColumnKind> {
    doc.columns.iter().map(|c| c.kind).collect()
}

fn uid(s: &str) -> UserId {
    UserId(Arc::from(s))
}

#[test]
fn kind_of_maps_lists() {
    let by_mode: slack_api::File =
        serde_json::from_value(json!({"id": "F1", "mode": "list"})).unwrap();
    assert_eq!(map_file(&by_mode).kind, FileKind::List);
    let by_type: slack_api::File = serde_json::from_value(
        json!({"id": "F1", "filetype": "list", "mimetype": "application/vnd.slack-list"}),
    )
    .unwrap();
    assert_eq!(map_file(&by_type).kind, FileKind::List);
}

#[tokio::test]
async fn all_column_types_map_to_kinds_in_view_order() {
    let (info, records) = all_types();
    let doc = read_list(info, records).await;
    assert_eq!(&*doc.id.0, "F1");
    assert_eq!(&*doc.title, "lorem");
    assert_eq!(
        doc.web_url.as_deref(),
        Some("https://files.example.test/file/11")
    );
    assert!(!doc.truncated);
    use ColumnKind::*;
    assert_eq!(
        kinds(&doc),
        [
            Text, People, Date, Choice, Choice, Number, Checkbox, Link, Text, Text, Number, Other,
            Date, Date, People, Other, Other, Other, Other
        ]
    );
    assert_eq!(&*doc.columns[0].name, "Name 58");
    assert_eq!(&*doc.columns[0].id, "Col0CSEV5AH5H");
    assert_eq!(doc.rows.len(), 3);
}

#[tokio::test]
async fn cells_carry_resolved_values() {
    let (info, records) = all_types();
    let doc = read_list(info, records).await;
    let row = &doc.rows[1];
    assert_eq!(&*row.id, "Rec0CSFT5Q1M3");
    let cell = |name: &str| &row.cells[col(&doc, name)];
    assert_eq!(cell("Name 58"), &ListCell::Text("lorem ipsum".into()));
    assert_eq!(cell("Name 59"), &ListCell::People(vec![uid("U0000001")]));
    assert_eq!(cell("Name 60"), &ListCell::Date("2026-12-20".into()));
    assert_eq!(cell("Name 61"), &ListCell::Choices(vec!["lorem".into()]));
    assert_eq!(
        cell("Name 62"),
        &ListCell::Choices(vec!["lorem".into(), "lorem".into()])
    );
    assert_eq!(cell("Name 63"), &ListCell::Number(42.5));
    assert_eq!(cell("Name 64"), &ListCell::Check(true));
    assert_eq!(
        cell("Name 65"),
        &ListCell::Links(vec!["https://example.com/a".into()])
    );
    assert_eq!(cell("Name 66"), &ListCell::Text("a@example.com".into()));
    assert_eq!(cell("Name 67"), &ListCell::Text("Contact 1".into()));
    assert_eq!(cell("Name 68"), &ListCell::Number(4.0));
    // Channels have no neutral cell yet.
    assert_eq!(cell("Name 69"), &ListCell::Empty);
    // Epoch seconds become the UTC date.
    assert_eq!(cell("Name 70"), &ListCell::Date("2026-12-15".into()));
    assert_eq!(cell("Name 71"), &ListCell::Date("2026-12-15".into()));
    assert_eq!(cell("Name 72"), &ListCell::People(vec![uid("U0000001")]));
}

#[tokio::test]
async fn missing_fields_are_empty() {
    let (info, records) = all_types();
    let doc = read_list(info, records).await;
    // The first record has a checkbox, a number, a select and a rating only.
    let row = &doc.rows[0];
    let at = |name: &str| &row.cells[col(&doc, name)];
    assert_eq!(at("Name 59"), &ListCell::Empty);
    assert_eq!(at("Name 60"), &ListCell::Empty);
    assert_eq!(at("Name 62"), &ListCell::Empty);
    assert_eq!(at("Name 65"), &ListCell::Empty);
    assert_eq!(at("Name 64"), &ListCell::Check(false));
    // Types the provider cannot read are empty too.
    assert_eq!(at("Name 73"), &ListCell::Empty);
    assert!(row.cells.len() <= doc.columns.len());
}

#[tokio::test]
async fn an_unknown_choice_shows_its_raw_value() {
    let (info, mut records) = all_types();
    for f in records["records"][1]["fields"].as_array_mut().unwrap() {
        if f["key"] == "status" {
            f["select"] = json!(["gone"]);
        }
    }
    let doc = read_list(info, records).await;
    assert_eq!(
        doc.rows[1].cells[col(&doc, "Name 61")],
        ListCell::Choices(vec!["gone".into()])
    );
}

#[tokio::test]
async fn hidden_columns_are_dropped_and_positions_reorder() {
    let (mut info, records) = all_types();
    let view = info["file"]["list_metadata"]["views"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["is_all_items_view"] == true)
        .unwrap();
    for c in view["columns"].as_array_mut().unwrap() {
        match c["key"].as_str().unwrap() {
            "who" => c["visible"] = json!(false),
            "name" => c["position"] = json!("5000000099"),
            _ => {}
        }
    }
    let doc = read_list(info, records).await;
    assert_eq!(doc.columns.len(), 18);
    assert!(doc.columns.iter().all(|c| &*c.name != "Name 59"));
    // "name" moved last; the cells follow their columns.
    assert_eq!(&*doc.columns[17].name, "Name 58");
    assert_eq!(doc.rows[1].cells[17], ListCell::Text("lorem ipsum".into()));
}

#[tokio::test]
async fn the_default_view_is_used_without_an_all_items_view() {
    let (mut info, records) = all_types();
    let meta = &mut info["file"]["list_metadata"];
    meta["default_view"] = json!("View0CSP319UGZ");
    for v in meta["views"].as_array_mut().unwrap() {
        v["is_all_items_view"] = json!(false);
        if v["id"] == "View0CSP319UGZ" {
            for c in v["columns"].as_array_mut().unwrap() {
                c["visible"] = json!(c["key"] == "name" || c["key"] == "num");
            }
        }
    }
    let doc = read_list(info, records).await;
    assert_eq!(kinds(&doc), [ColumnKind::Text, ColumnKind::Number]);
}

#[tokio::test]
async fn schema_order_is_the_last_fallback() {
    let (mut info, records) = all_types();
    info["file"]["list_metadata"]["views"] = json!([]);
    let doc = read_list(info, records).await;
    assert_eq!(doc.columns.len(), 19);
    assert_eq!(&*doc.columns[0].name, "Name 58");
    assert_eq!(&*doc.columns[18].name, "Name 76");
}

#[tokio::test]
async fn a_task_list_maps_its_built_in_columns() {
    let info = captured("0004-files.info.json");
    let records = captured("0005-lists.records.list.json");
    let doc = read_list(info, records).await;
    use ColumnKind::*;
    assert_eq!(kinds(&doc), [Text, Checkbox, People, Date]);
    assert_eq!(doc.rows.len(), 4);
    // The first row has no name; every row has a checkbox.
    assert_eq!(doc.rows[0].cells[0], ListCell::Empty);
    assert_eq!(doc.rows[0].cells[1], ListCell::Check(false));
    assert_eq!(doc.rows[1].cells[0], ListCell::Text("lorem".into()));
}

#[tokio::test]
async fn rich_text_is_flattened_when_text_is_absent() {
    let (info, mut records) = all_types();
    for f in records["records"][0]["fields"].as_array_mut().unwrap() {
        if f["key"] == "name" {
            f.as_object_mut().unwrap().remove("text");
            f["rich_text"] = json!([{"type": "rich_text", "elements": [
                {"type": "rich_text_section", "elements": [
                    {"type": "text", "text": "buy "},
                    {"type": "text", "text": "milk"}]}]}]);
        }
    }
    let doc = read_list(info, records).await;
    assert_eq!(doc.rows[0].cells[0], ListCell::Text("buy milk".into()));
}

#[tokio::test]
async fn more_than_the_cap_sets_truncated() {
    let (info, _) = all_types();
    let recs: Vec<Value> = (0..MAX_LIST_ROWS + 1)
        .map(|i| json!({"id": format!("R{i}"), "fields": []}))
        .collect();
    let records = json!({"ok": true, "records": recs, "response_metadata": {"next_cursor": ""}});
    let doc = read_list(info, records).await;
    assert_eq!(doc.rows.len(), MAX_LIST_ROWS);
    assert!(doc.truncated);
}

#[tokio::test]
async fn a_missing_checkbox_field_is_unchecked() {
    let (info, mut records) = all_types();
    let fields = records["records"][1]["fields"].as_array_mut().unwrap();
    fields.retain(|f| f.get("checkbox").is_none());
    let doc = read_list(info, records).await;
    assert_eq!(
        doc.rows[1].cells[col(&doc, "Name 64")],
        ListCell::Check(false)
    );
    // Other kinds stay empty when the field is missing.
    assert_eq!(
        doc.rows[1].cells[col(&doc, "Name 63")],
        ListCell::Number(42.5)
    );
}

#[tokio::test]
async fn rich_text_sections_are_joined_with_a_newline() {
    let (info, mut records) = all_types();
    for f in records["records"][0]["fields"].as_array_mut().unwrap() {
        if f["key"] == "name" {
            f.as_object_mut().unwrap().remove("text");
            f["rich_text"] = json!([{"type": "rich_text", "elements": [
                {"type": "rich_text_section", "elements": [{"type": "text", "text": "one"}]},
                {"type": "rich_text_section", "elements": [{"type": "text", "text": "two"}]}]}]);
        }
    }
    let doc = read_list(info, records).await;
    assert_eq!(doc.rows[0].cells[0], ListCell::Text("one\ntwo".into()));
}

#[tokio::test]
async fn a_list_without_a_title_has_an_empty_title() {
    let (mut info, records) = all_types();
    info["file"]["title"] = json!("");
    let doc = read_list(info, records).await;
    assert_eq!(&*doc.title, "");
}

#[tokio::test]
async fn due_done_choice_colours_and_channel_come_through() {
    let info = json!({"ok": true, "file": {
        "title": "Tasks",
        "channels": ["C2"], "groups": ["G3"],
        "list_metadata": {"schema": [
            {"id": "a", "name": "Due", "type": "todo_due_date"},
            {"id": "b", "name": "Done", "type": "todo_completed"},
            {"id": "c", "name": "Day", "type": "date"},
            {"id": "d", "name": "Status", "type": "select", "options": {"choices": [
                {"value": "1", "label": "Late", "color": "red"},
                {"value": "2", "label": "Plain", "color": "indigo"}
            ]}}
        ]}
    }});
    let records = json!({"ok": true, "records": [], "response_metadata": {"next_cursor": ""}});
    let doc = read_list(info, records).await;
    let roles: Vec<_> = doc.columns.iter().map(|c| c.role).collect();
    assert_eq!(
        roles,
        [
            ColumnRole::Due,
            ColumnRole::Done,
            ColumnRole::Plain,
            ColumnRole::Plain
        ]
    );
    assert_eq!(
        doc.columns[3].tones,
        [(Arc::from("Late"), ChoiceTone::Danger)]
    );
    assert_eq!(
        doc.channels,
        [ConversationId("C2".into()), ConversationId("G3".into())]
    );
}
