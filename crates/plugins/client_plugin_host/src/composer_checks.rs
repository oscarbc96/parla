//! Pre-send checks: `[[composer_transforms]]` entries of `kind = "check"`.
//! Before a message is sent the app hands the draft to each check through
//! the guest's `composer-transforms` export and shows the issues that come
//! back. A check never blocks sending: the app skips one that misses its
//! deadline or fails.

use std::ops::Range;
use std::time::Duration;

use wasmtime::component::{ComponentType, Lift};

use crate::engine::{PluginEngine, PluginInstance};
use crate::guest::{self, GuestError};
use crate::linker::Handling;
use crate::manifest::{ComposerTransform, Manifest, TransformKind};

/// Deadline of one `composer-transform` call (WIT: 100 ms).
pub const CHECK_DEADLINE: Duration = Duration::from_millis(100);

/// Largest draft handed to a check, and largest fix (WIT: 40 KB).
pub const MAX_DRAFT_BYTES: usize = 40 * 1024;

/// Most issues one check may return (WIT: 50).
pub const MAX_ISSUES: usize = 50;

const INTERFACE: (&str, &str) = (
    "parla:client-plugin/composer-transforms@0.2.0",
    "composer-transforms",
);

/// One issue a check found in the draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckIssue {
    /// Byte range in the draft, on character boundaries.
    pub range: Range<usize>,
    /// What is wrong, as the plugin wrote it (plain text).
    pub message: String,
    /// The text that replaces `range` when the user picks Fix.
    pub fix: Option<String>,
}

/// The WIT `issue` record.
#[derive(ComponentType, Lift, Debug)]
#[component(record)]
struct WitIssue {
    start: u32,
    end: u32,
    message: String,
    fix: Option<String>,
}

/// The WIT `transform-result` variant.
#[derive(ComponentType, Lift, Debug)]
#[component(variant)]
enum WitResult {
    /// An `expand` transform's answer; a check that sends it is refused
    /// and the text dropped unread.
    #[component(name = "replace")]
    Replace(#[allow(dead_code)] String),
    #[component(name = "issues")]
    Issues(Vec<WitIssue>),
}

/// The checks `manifest` declares (`kind = "check"`), in manifest order.
pub fn checks(manifest: &Manifest) -> impl Iterator<Item = &ComposerTransform> {
    manifest
        .contributions
        .composer_transforms
        .iter()
        .filter(|t| t.kind == TransformKind::Check)
}

/// `composer-transforms.composer-transform` for the check `id` on `draft`.
/// The guest runs in the background (no user action: `ui.copy` and
/// `ui.open-url` are refused). Deadline: [`CHECK_DEADLINE`].
pub async fn check_draft(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    id: &str,
    draft: &str,
) -> Result<Vec<CheckIssue>, GuestError> {
    check_draft_within(engine, instance, id, draft, CHECK_DEADLINE).await
}

/// [`check_draft`] with another deadline (tests use a short one).
#[doc(hidden)]
pub async fn check_draft_within(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    id: &str,
    draft: &str,
    deadline: Duration,
) -> Result<Vec<CheckIssue>, GuestError> {
    if draft.len() > MAX_DRAFT_BYTES {
        return Err(GuestError::Limit("draft".to_owned()));
    }
    let result: WitResult = guest::call(
        engine,
        instance,
        INTERFACE,
        "composer-transform",
        (id.to_owned(), draft.to_owned()),
        deadline,
        Handling::Background,
    )
    .await?;
    checked(draft, result)
}

/// The issues of `result` for `draft`, or why they break the WIT rules: a
/// check answers with issues, never a replacement; each range lies on
/// character boundaries of the draft; at most [`MAX_ISSUES`]; a fix at most
/// [`MAX_DRAFT_BYTES`].
fn checked(draft: &str, result: WitResult) -> Result<Vec<CheckIssue>, GuestError> {
    let issues = match result {
        WitResult::Issues(issues) => issues,
        WitResult::Replace(_) => return Err(GuestError::Invalid("replace".to_owned())),
    };
    if issues.len() > MAX_ISSUES {
        return Err(GuestError::Limit("issues".to_owned()));
    }
    issues
        .into_iter()
        .map(|i| {
            let range = i.start as usize..i.end as usize;
            if range.start > range.end
                || !draft.is_char_boundary(range.start)
                || !draft.is_char_boundary(range.end)
            {
                return Err(GuestError::Invalid("range".to_owned()));
            }
            if i.fix.as_ref().is_some_and(|f| f.len() > MAX_DRAFT_BYTES) {
                return Err(GuestError::Limit("fix".to_owned()));
            }
            Ok(CheckIssue {
                range,
                message: i.message,
                fix: i.fix,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(start: u32, end: u32) -> WitIssue {
        WitIssue {
            start,
            end,
            message: "m".to_owned(),
            fix: None,
        }
    }

    #[test]
    fn ranges_must_lie_on_character_boundaries_of_the_draft() {
        let draft = "née";
        assert!(checked(draft, WitResult::Issues(vec![issue(0, 4)])).is_ok());
        for (s, e) in [(0, 2), (3, 1), (0, 5)] {
            assert_eq!(
                checked(draft, WitResult::Issues(vec![issue(s, e)])),
                Err(GuestError::Invalid("range".to_owned())),
                "{s}..{e}"
            );
        }
    }

    #[test]
    fn a_check_that_replaces_the_draft_is_refused() {
        assert_eq!(
            checked("x", WitResult::Replace("y".to_owned())),
            Err(GuestError::Invalid("replace".to_owned()))
        );
    }

    #[test]
    fn too_many_issues_or_a_huge_fix_is_a_limit() {
        let many = (0..=MAX_ISSUES).map(|_| issue(0, 0)).collect();
        assert_eq!(
            checked("x", WitResult::Issues(many)),
            Err(GuestError::Limit("issues".to_owned()))
        );
        let mut big = issue(0, 1);
        big.fix = Some("a".repeat(MAX_DRAFT_BYTES + 1));
        assert_eq!(
            checked("x", WitResult::Issues(vec![big])),
            Err(GuestError::Limit("fix".to_owned()))
        );
    }
}
