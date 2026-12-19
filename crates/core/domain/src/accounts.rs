//! What the shell knows about each signed-in account.

use std::sync::Arc;

use settings::WorkspaceKey;

use crate::rich::ImageRef;

/// The organisation an account belongs to (Enterprise Grid style nesting).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrgInfo {
    pub id: Arc<str>,
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountInfo {
    pub key: WorkspaceKey,
    pub name: Arc<str>,
    pub org: Option<OrgInfo>,
    pub icon: Option<ImageRef>,
}

/// The workspace to open at launch: `last` (the one opened last) while it is
/// still saved, else the first saved one. Desktop and the mobile bridge share
/// this rule.
pub fn launch_key<K: Clone + PartialEq>(saved: &[K], last: Option<&K>) -> Option<K> {
    last.filter(|k| saved.contains(k))
        .or_else(|| saved.first())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::launch_key;

    #[test]
    fn launch_key_empty_is_none() {
        assert_eq!(launch_key::<&str>(&[], None), None);
        assert_eq!(launch_key(&[], Some(&"a")), None);
    }

    #[test]
    fn launch_key_prefers_the_last_while_saved() {
        assert_eq!(launch_key(&["a", "b", "c"], Some(&"b")), Some("b"));
    }

    #[test]
    fn launch_key_falls_back_to_the_first_when_last_was_removed() {
        assert_eq!(launch_key(&["a", "b"], Some(&"z")), Some("a"));
    }

    #[test]
    fn launch_key_without_a_record_is_the_first() {
        assert_eq!(launch_key(&["a", "b"], None), Some("a"));
    }
}
