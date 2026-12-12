//! The provider's own sidebar sections: the capability gates every call, the
//! fake keeps and records them, and a live change is an event the reducer
//! leaves to the host.

use domain::test_support::{Call, FakeProvider, Op, cid, uid};
use domain::{
    Capabilities, ChatProvider, ProviderError, ProviderEvent, RemoteSection, RemoteSectionId,
    SectionChange, WorkspaceState, reduce,
};
use futures::StreamExt;
use futures::executor::block_on;
use settings::WorkspaceKey;

fn rid(s: &str) -> RemoteSectionId {
    RemoteSectionId(s.into())
}

fn with_sections() -> FakeProvider {
    FakeProvider::new("w1", uid("me")).with_capabilities(Capabilities {
        sidebar_sections: true,
        ..Default::default()
    })
}

fn section(id: &str, name: &str, conversations: &[&str]) -> RemoteSection {
    RemoteSection {
        id: rid(id),
        name: name.into(),
        conversations: conversations.iter().map(|c| cid(c)).collect(),
    }
}

#[test]
fn without_the_capability_every_call_is_unsupported() {
    let f = FakeProvider::new("w1", uid("me"));
    assert_eq!(
        block_on(f.sidebar_sections()).unwrap_err(),
        ProviderError::Unsupported
    );
    assert_eq!(
        block_on(f.create_section("Focus", None)).unwrap_err(),
        ProviderError::Unsupported
    );
    assert_eq!(
        block_on(f.delete_section(&rid("S1"))).unwrap_err(),
        ProviderError::Unsupported
    );
    assert!(f.calls().is_empty());
}

#[test]
fn the_fake_reads_creates_moves_and_records_sections() {
    let f = with_sections();
    f.set_sections(vec![
        section("A", "Alpha", &["c1"]),
        section("B", "Beta", &[]),
    ]);
    assert_eq!(block_on(f.sidebar_sections()).unwrap().len(), 2);

    let id = block_on(f.create_section("Gamma", Some(&rid("B")))).unwrap();
    let names = |f: &FakeProvider| {
        f.sections()
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&f), ["Alpha", "Gamma", "Beta"]);

    block_on(f.rename_section(&id, "Gamma 2")).unwrap();
    block_on(f.move_section(&id, None)).unwrap();
    assert_eq!(names(&f), ["Alpha", "Beta", "Gamma 2"]);

    block_on(f.move_section_conversation(&cid("c1"), Some(&rid("A")), Some(&rid("B")))).unwrap();
    assert!(f.sections()[0].conversations.is_empty());
    assert_eq!(f.sections()[1].conversations, vec![cid("c1")]);

    block_on(f.delete_section(&rid("A"))).unwrap();
    assert_eq!(names(&f), ["Beta", "Gamma 2"]);

    assert_eq!(
        f.calls(),
        vec![
            Call::CreateSection {
                name: "Gamma".into(),
                before: Some(rid("B"))
            },
            Call::RenameSection {
                id: id.clone(),
                name: "Gamma 2".into()
            },
            Call::MoveSection { id, before: None },
            Call::MoveSectionConversation {
                conversation: cid("c1"),
                from: Some(rid("A")),
                to: Some(rid("B"))
            },
            Call::DeleteSection(rid("A")),
        ]
    );
}

#[test]
fn an_injected_error_fails_the_call_and_records_nothing() {
    let f = with_sections();
    f.fail_next(Op::Sections, ProviderError::Network("down".into()));
    assert!(block_on(f.create_section("Focus", None)).is_err());
    assert!(f.sections().is_empty());
    assert!(f.calls().is_empty());
}

#[test]
fn a_section_change_reaches_the_event_stream_and_the_reducer_ignores_it() {
    let f = with_sections();
    let mut events = f.events();
    let change = SectionChange::Deleted { id: rid("A") };
    f.push_event(ProviderEvent::SectionChanged(change.clone()));
    assert!(matches!(
        block_on(events.next()),
        Some(ProviderEvent::SectionChanged(c)) if c == change
    ));
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    let fx = reduce(
        &mut st,
        domain::Input::Provider(ProviderEvent::SectionChanged(change)),
    );
    assert!(fx.is_empty());
}

#[test]
fn moving_a_conversation_to_or_from_an_unknown_section_is_refused() {
    let f = with_sections();
    f.set_sections(vec![section("A", "Alpha", &["c1"])]);
    assert!(block_on(f.move_section_conversation(&cid("c2"), None, Some(&rid("Z")))).is_err());
    assert!(block_on(f.move_section_conversation(&cid("c1"), Some(&rid("Z")), None)).is_err());
    assert_eq!(f.sections()[0].conversations, vec![cid("c1")]);
    assert!(f.calls().is_empty());
    block_on(f.move_section_conversation(&cid("c1"), Some(&rid("A")), None)).unwrap();
    assert!(f.sections()[0].conversations.is_empty());
}
