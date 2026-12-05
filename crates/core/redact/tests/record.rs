//! The `PARLA_RECORD` recorder: an owner-only directory and an index that only
//! names files that were actually written.

use std::sync::Arc;

use redact::FakeRules;
use redact::record::{Direction, Recorder};
use serde_json::Value;

#[test]
fn recorder_dir_is_owner_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("record");
    if !redact::record::enabled() {
        return;
    }
    assert!(Recorder::new(&dir, Arc::new(FakeRules::default())).is_some());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{dir:?}");
    }
}

#[test]
fn index_lists_only_files_that_exist() {
    if !redact::record::enabled() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let rec = Recorder::new(dir.path(), Arc::new(FakeRules::default())).unwrap();
    rec.record_http(
        "POST",
        "https://app.chat.example.test/rpc/items.list",
        &[("content-type".into(), "application/json".into())],
        &[],
        200,
        r#"{"ok":true}"#,
    );
    rec.record_ws(Direction::Receive, r#"{"type":"item_added"}"#);

    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("index.json")).unwrap())
            .unwrap();
    let listed: Vec<&str> = index
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["file"].as_str().unwrap())
        .collect();
    assert_eq!(listed.len(), 2, "{listed:?}");
    for name in &listed {
        assert!(
            dir.path().join(name).exists(),
            "{name} is listed but missing"
        );
    }
    let on_disk = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".json") && n != "index.json")
        .count();
    assert_eq!(listed.len(), on_disk);
}

/// The index stays the pretty-printed JSON array `recon redact` writes, whatever
/// the number of events and whichever kinds they are.
#[test]
fn index_keeps_the_pretty_array_format() {
    if !redact::record::enabled() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let rec = Recorder::new(dir.path(), Arc::new(FakeRules::default())).unwrap();
    let path = dir.path().join("index.json");
    let mut expected = Vec::new();
    for n in 1..=25usize {
        rec.record_ws(Direction::Receive, r#"{"type":"item_added"}"#);
        expected.push(redact::doc::ws_index(
            &redact::doc::ws_file(n, "item_added"),
            "item_added",
        ));
        if n % 5 == 0 {
            let m = n / 5;
            rec.record_http(
                "POST",
                "https://app.chat.example.test/rpc/items.list",
                &[],
                &[],
                200,
                r#"{"ok":true}"#,
            );
            let entry: Value =
                serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap())
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .last()
                    .unwrap()
                    .clone();
            assert_eq!(entry["kind"], "http");
            assert!(
                entry["file"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("{m:04}-"))
            );
            expected.push(entry);
        }
        // Valid and complete after every event, not only at the end.
        let text = std::fs::read_to_string(&path).unwrap();
        let want = serde_json::to_string_pretty(&Value::Array(expected.clone())).unwrap() + "\n";
        assert_eq!(text, want, "after event {n}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

/// A second recorder on the same directory starts a fresh index.
#[test]
fn index_starts_fresh_over_an_old_one() {
    if !redact::record::enabled() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let rec = Recorder::new(dir.path(), Arc::new(FakeRules::default())).unwrap();
        rec.record_ws(Direction::Send, "plain text frame");
    }
    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("index.json")).unwrap())
            .unwrap();
    assert_eq!(index.as_array().unwrap().len(), 1);
}
