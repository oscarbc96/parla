//! The provider's own drafts: the capability gates both calls, the fake
//! keeps and records them, and a live change is an event the reducer leaves
//! to the host.

use std::sync::Arc;

use domain::test_support::{Call, FakeProvider, Op, cid, uid};
use domain::{
    Capabilities, ChatProvider, DraftKey, MessageTs, ProviderError, ProviderEvent, RemoteDraft,
    WorkspaceState, reduce,
};
use futures::StreamExt;
use futures::executor::block_on;
use settings::WorkspaceKey;

fn with_drafts() -> FakeProvider {
    FakeProvider::new("w1", uid("me")).with_capabilities(Capabilities {
        drafts_sync: true,
        ..Default::default()
    })
}

fn key(c: &str, thread: Option<&str>) -> DraftKey {
    DraftKey {
        conversation: cid(c),
        thread: thread.map(|t| MessageTs(t.into())),
    }
}

#[test]
fn without_the_capability_both_calls_are_unsupported() {
    let f = FakeProvider::new("w1", uid("me"));
    assert_eq!(
        block_on(f.drafts()).unwrap_err(),
        ProviderError::Unsupported
    );
    assert_eq!(
        block_on(f.put_draft(&key("c1", None), Some("hi"), 5)).unwrap_err(),
        ProviderError::Unsupported
    );
    assert!(f.calls().is_empty());
}

#[test]
fn the_fake_answers_scripted_drafts_and_records_writes() {
    let f = with_drafts();
    let remote = RemoteDraft {
        key: key("c1", None),
        text: Arc::from("hello"),
        updated: 10,
    };
    f.set_remote_drafts(vec![remote.clone()]);
    assert_eq!(block_on(f.drafts()).unwrap(), vec![remote]);

    block_on(f.put_draft(&key("c2", Some("1.0")), Some("x"), 20)).unwrap();
    block_on(f.put_draft(&key("c1", None), None, 30)).unwrap();
    assert_eq!(
        f.calls(),
        vec![
            Call::ListDrafts,
            Call::PutDraft {
                key: key("c2", Some("1.0")),
                text: Some("x".into()),
                edited: 20
            },
            Call::PutDraft {
                key: key("c1", None),
                text: None,
                edited: 30
            },
        ]
    );
}

#[test]
fn an_injected_error_fails_the_write_and_records_nothing() {
    let f = with_drafts();
    f.fail_next(Op::PutDraft, ProviderError::Network("down".into()));
    assert!(block_on(f.put_draft(&key("c1", None), Some("x"), 1)).is_err());
    assert!(f.calls().is_empty());
}

#[test]
fn a_draft_event_flows_through_and_the_reducer_ignores_it() {
    let f = with_drafts();
    let mut events = f.events();
    let ev = ProviderEvent::DraftChanged {
        key: key("c1", None),
        text: Some(Arc::from("hi")),
        updated: 7,
    };
    f.push_event(ev.clone());
    assert!(matches!(
        block_on(events.next()),
        Some(ProviderEvent::DraftChanged { updated: 7, .. })
    ));
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    let fx = reduce(&mut st, domain::Input::Provider(ev));
    assert!(fx.is_empty());
}
