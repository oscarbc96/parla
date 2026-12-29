//! The link rules shared by every client: the scheme allowlist, `parla://`
//! links and permalinks resolved over the signed-in workspaces.

use std::sync::Arc;

use domain::links::{
    CopyTarget, LinkAction, LinkWorkspaces, ParlaLink, ResolvedLink, copy_target, open_link,
    parse_parla_url, resolve_url, should_queue_while_starting,
};
use domain::test_support::{FakeFactory, mid};
use domain::{ConversationId, MessageTs, ParsedPermalink, ProviderFactory};
use settings::{ProviderId, WorkspaceKey};

struct World {
    factories: Vec<Arc<dyn ProviderFactory>>,
    signed_in: Vec<WorkspaceKey>,
}

impl LinkWorkspaces for World {
    fn factories(&self) -> &[Arc<dyn ProviderFactory>] {
        &self.factories
    }
    fn match_workspace(&self, provider: &ProviderId, hint: &str) -> Option<WorkspaceKey> {
        self.signed_in
            .iter()
            .find(|k| k.provider == *provider && k.id.0 == hint)
            .cloned()
    }
    fn is_signed_in(&self, ws: &WorkspaceKey) -> bool {
        self.signed_in.contains(ws)
    }
}

fn world(signed_in: &[&str]) -> World {
    let factory = FakeFactory::default().with_permalink_parser(|url| {
        if url.host_str() != Some("chat.example.test") {
            return None;
        }
        let q = |key: &str| {
            url.query_pairs()
                .find_map(|(k, v)| (k == key).then(|| v.into_owned()))
        };
        Some(ParsedPermalink {
            workspace_hint: Arc::from(q("team")?),
            conversation: ConversationId(Arc::from(q("c")?)),
            ts: q("ts").map(|t| MessageTs(Arc::from(t))),
            thread: q("thread").map(|t| MessageTs(Arc::from(t))),
        })
    });
    World {
        factories: vec![Arc::new(factory)],
        signed_in: signed_in
            .iter()
            .map(|id| WorkspaceKey::new("fake", *id))
            .collect(),
    }
}

#[test]
fn only_http_https_and_mailto_reach_the_os() {
    for ok in [
        "https://example.test/a",
        "HTTP://example.test",
        " mailto:a@example.test ",
    ] {
        assert!(matches!(open_link(ok), LinkAction::OpenExternal(_)), "{ok}");
    }
    for bad in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https:example.test",
        "https://",
        "mailto:",
        "example.test",
        "parla://open?url=https://x.test",
    ] {
        assert_eq!(open_link(bad), LinkAction::Refuse, "{bad}");
    }
}

#[test]
fn a_copy_uses_the_real_link_or_only_the_decoded_email_address() {
    assert_eq!(
        copy_target(" https://example.test/a?x=1 "),
        CopyTarget::Link("https://example.test/a?x=1".into())
    );
    for url in [
        "mailto:release%40example.test?subject=Notes",
        "MAILTO:release%40example.test?subject=Notes#team",
    ] {
        assert_eq!(
            copy_target(url),
            CopyTarget::EmailAddress("release@example.test".into()),
            "{url}"
        );
    }
    assert_eq!(
        copy_target("mailto:release%2Bnotes%40example.test"),
        CopyTarget::EmailAddress("release+notes@example.test".into())
    );
}

#[test]
fn a_parla_open_link_carries_only_https() {
    assert!(matches!(
        parse_parla_url("parla://open?url=https%3A%2F%2Fexample.test%2Fa"),
        Some(ParlaLink::Open { .. })
    ));
    assert!(parse_parla_url("parla://open?url=javascript:alert(1)").is_none());
    assert!(parse_parla_url("parla://open?url=http://example.test").is_none());
}

#[test]
fn a_permalink_of_a_signed_in_workspace_opens_in_app() {
    let w = world(&["w1"]);
    assert_eq!(
        resolve_url(
            "https://chat.example.test/x?team=w1&c=C1&ts=1.000001",
            Some(&w)
        ),
        ResolvedLink::Jump {
            ws: WorkspaceKey::new("fake", "w1"),
            conversation: ConversationId(Arc::from("C1")),
            message: Some(mid("C1", "1.000001")),
        }
    );
}

#[test]
fn a_thread_permalink_opens_the_thread_and_its_reply() {
    let w = world(&["w1"]);
    assert_eq!(
        resolve_url(
            "https://chat.example.test/x?team=w1&c=C1&ts=2.000000&thread=1.000000",
            Some(&w)
        ),
        ResolvedLink::OpenThread {
            ws: WorkspaceKey::new("fake", "w1"),
            root: mid("C1", "1.000000"),
            reply: Some(mid("C1", "2.000000")),
        }
    );
    // The reply is the root itself: no reply to reveal.
    let ResolvedLink::OpenThread { reply, .. } = resolve_url(
        "https://chat.example.test/x?team=w1&c=C1&ts=1.000000&thread=1.000000",
        Some(&w),
    ) else {
        panic!("a thread");
    };
    assert_eq!(reply, None);
}

#[test]
fn other_links_open_outside_or_not_at_all() {
    let w = world(&["w1"]);
    assert_eq!(
        resolve_url("https://example.test/page", Some(&w)),
        ResolvedLink::OpenBrowser("https://example.test/page".into())
    );
    // A permalink of a workspace that is not signed in is a web page.
    assert!(matches!(
        resolve_url("https://chat.example.test/x?team=w9&c=C1", Some(&w)),
        ResolvedLink::OpenBrowser(_)
    ));
    assert_eq!(
        resolve_url("mailto:a@example.test", Some(&w)),
        ResolvedLink::OpenBrowser("mailto:a@example.test".into())
    );
    for refused in ["javascript:alert(1)", "file:///etc/passwd", "not a url"] {
        assert_eq!(
            resolve_url(refused, Some(&w)),
            ResolvedLink::Ignored,
            "{refused}"
        );
    }
    assert_eq!(
        resolve_url("https://example.test/a", None),
        ResolvedLink::OpenBrowser("https://example.test/a".into())
    );
}

#[test]
fn a_parla_workspace_link_needs_its_workspace() {
    let w = world(&["w1"]);
    assert_eq!(
        resolve_url("parla://fake/w1/conversation/C1?ts=1.000001", Some(&w)),
        ResolvedLink::Jump {
            ws: WorkspaceKey::new("fake", "w1"),
            conversation: ConversationId(Arc::from("C1")),
            message: Some(mid("C1", "1.000001")),
        }
    );
    assert_eq!(
        resolve_url("parla://fake/w9/conversation/C1", Some(&w)),
        ResolvedLink::Ignored
    );
}

#[test]
fn an_unmatched_permalink_waits_for_workspace_starts() {
    let w = world(&[]);
    assert!(should_queue_while_starting(
        "https://chat.example.test/x?team=w1&c=C1",
        Some(&w)
    ));
    assert!(!should_queue_while_starting(
        "https://example.test/a",
        Some(&w)
    ));
}
