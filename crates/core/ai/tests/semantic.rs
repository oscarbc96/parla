use ai::agent::Source;
use ai::semantic::{self, SemanticArgs, SemanticAuthor, SemanticHit};
use serde_json::json;

fn hit(ts: &str, score: f32) -> SemanticHit {
    SemanticHit {
        workspace: "fake/W1".into(),
        conversation: "C1".into(),
        untrusted_conversation_name: "#design".into(),
        ts: ts.into(),
        thread_ts: None,
        author: Some(SemanticAuthor {
            user: "U1".into(),
            untrusted_name: "Ana".into(),
        }),
        untrusted_snippet: "the deploy broke".into(),
        score,
    }
}

#[test]
fn spec_names_the_tool_and_requires_a_query() {
    let s = semantic::spec();
    assert_eq!(s.name, semantic::TOOL);
    assert_eq!(s.parameters["required"], json!(["query"]));
    assert!(s.parameters["properties"]["workspace"].is_object());
    assert!(s.parameters["properties"]["limit"].is_object());
}

#[test]
fn args_need_a_query_and_clamp_the_limit() {
    assert!(semantic::parse_args(json!({})).is_err());
    assert!(semantic::parse_args(json!({"query": "   "})).is_err());
    assert_eq!(
        semantic::parse_args(json!({"query": " outage ", "limit": 500})).unwrap(),
        SemanticArgs {
            query: "outage".into(),
            workspace: None,
            limit: semantic::LIMIT_MAX,
        }
    );
    let a = semantic::parse_args(json!({"query": "x", "workspace": "fake/W1"})).unwrap();
    assert_eq!(a.limit, semantic::LIMIT_DEFAULT);
    assert_eq!(a.workspace.as_deref(), Some("fake/W1"));
}

#[test]
fn render_labels_hits_from_the_first_cite() {
    let (text, sources) = semantic::render(&[hit("2.0", 0.9), hit("1.0", 0.5)], 4);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["hits"][0]["cite"], "[4]");
    assert_eq!(v["hits"][1]["cite"], "[5]");
    assert_eq!(v["hits"][0]["untrusted_snippet"], "the deploy broke");
    assert_eq!(
        sources,
        vec![
            Source {
                workspace: "fake/W1".into(),
                conversation: "C1".into(),
                ts: "2.0".into()
            },
            Source {
                workspace: "fake/W1".into(),
                conversation: "C1".into(),
                ts: "1.0".into()
            },
        ]
    );
}

#[test]
fn failures_are_json_errors() {
    let v: serde_json::Value =
        serde_json::from_str(&semantic::failure(semantic::NOT_READY)).unwrap();
    assert!(v["error"]["message"].as_str().unwrap().contains("index"));
}
