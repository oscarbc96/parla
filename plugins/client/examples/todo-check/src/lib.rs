//! Example plugin: a pre-send check. Before a message is sent, the host
//! hands the draft to `composer_transform("todo", draft)`; this plugin
//! answers with one issue per `TODO` word left in it, each with a fix that
//! removes the word (with a `:` and the spaces after it). The host shows
//! the first issue above the composer with Fix, Send anyway and Edit.

use parla_client_plugin_sdk::transforms::{Issue, TransformResult};
use parla_client_plugin_sdk::{Error, Plugin, export};

pub struct TodoCheck;

/// The word the check looks for.
const WORD: &str = "TODO";

/// The host shows at most 50 issues per check.
const MAX_ISSUES: usize = 50;

/// The issues of `draft`: every `TODO` that is a word of its own, its byte
/// range taking a `:` and the spaces after it.
pub fn issues(draft: &str) -> Vec<Issue> {
    let bytes = draft.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = draft[from..].find(WORD) {
        let start = from + at;
        let mut end = start + WORD.len();
        from = end;
        let before = start.checked_sub(1).map(|i| bytes[i]);
        if before.is_some_and(word) || bytes.get(end).copied().is_some_and(word) {
            continue;
        }
        if bytes.get(end) == Some(&b':') {
            end += 1;
        }
        while bytes.get(end) == Some(&b' ') {
            end += 1;
        }
        out.push(Issue {
            start: start as u32,
            end: end as u32,
            message: "\"TODO\" is still in the message".to_owned(),
            fix: Some(String::new()),
        });
        if out.len() == MAX_ISSUES {
            break;
        }
    }
    out
}

impl Plugin for TodoCheck {
    fn composer_transform(id: String, draft: String) -> Result<TransformResult, Error> {
        match id.as_str() {
            "todo" => Ok(TransformResult::Issues(issues(&draft))),
            _ => Err(Error::NotFound),
        }
    }
}

export!(TodoCheck with [composer_transforms]);

#[cfg(test)]
mod tests {
    use super::*;
    use parla_client_plugin_sdk::testing::FakeHost;

    fn check(draft: &str) -> Vec<(u32, u32, Option<String>)> {
        let _fake = FakeHost::from_manifest(include_str!("../plugin.toml"));
        match TodoCheck::composer_transform("todo".into(), draft.into()).unwrap() {
            TransformResult::Issues(issues) => issues
                .into_iter()
                .map(|i| (i.start, i.end, i.fix))
                .collect(),
            TransformResult::Replace(_) => panic!("a check never replaces"),
        }
    }

    #[test]
    fn a_clean_draft_has_no_issues() {
        assert!(check("Ship it tomorrow").is_empty());
    }

    #[test]
    fn a_todo_with_its_colon_and_space_is_one_issue_with_a_fix() {
        assert_eq!(check("TODO: ship it"), vec![(0, 6, Some(String::new()))]);
        assert_eq!(check("ship TODO"), vec![(5, 9, Some(String::new()))]);
    }

    #[test]
    fn todo_inside_a_word_is_not_flagged() {
        assert!(check("TODOS and MYTODO and TODO_LIST").is_empty());
    }

    #[test]
    fn ranges_are_bytes_after_multibyte_text() {
        // "née " is five bytes.
        assert_eq!(check("née TODO"), vec![(5, 9, Some(String::new()))]);
    }

    #[test]
    fn an_unknown_transform_is_not_found() {
        let _fake = FakeHost::from_manifest(include_str!("../plugin.toml"));
        assert!(matches!(
            TodoCheck::composer_transform("other".into(), String::new()),
            Err(Error::NotFound)
        ));
    }
}
