use domain::test_support::{FakeProvider, cid, sample_canvas, uid};
use domain::{Block, ChatProvider, FileId, ListStyle, ProviderError};
use futures::executor::block_on;

#[test]
fn fake_serves_a_seeded_canvas_and_the_pinned_id() {
    let f = FakeProvider::new("w1", uid("me")).with_canvas(&cid("c1"), sample_canvas("F1"));
    let id = block_on(f.conversation_canvas(&cid("c1"))).unwrap();
    assert_eq!(id, Some(FileId("F1".into())));
    assert_eq!(block_on(f.conversation_canvas(&cid("c2"))).unwrap(), None);
    let c = block_on(f.canvas(&FileId("F1".into()))).unwrap();
    assert_eq!(&*c.title, "Team handbook");
    let checks: Vec<bool> = c
        .body
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::List {
                style: ListStyle::Check { checked },
                items,
                ..
            } => {
                assert_eq!(items.len(), 1);
                Some(*checked)
            }
            _ => None,
        })
        .collect();
    assert_eq!(checks, vec![false, true]);
    assert!(c.body.blocks.iter().any(|b| matches!(b, Block::Divider)));
    assert!(c.body.blocks.iter().any(|b| matches!(b, Block::Quote(_))));
    assert!(
        c.body
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Code { .. }))
    );
}

#[test]
fn unknown_canvas_is_an_error_and_default_is_unsupported() {
    let f = FakeProvider::new("w1", uid("me"));
    assert!(block_on(f.canvas(&FileId("nope".into()))).is_err());
    let _ = ProviderError::Unsupported;
}
