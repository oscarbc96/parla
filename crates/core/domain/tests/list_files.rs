//! `ChatProvider::list_files` on the fake: filter, order and paging.

use std::sync::Arc;

use domain::test_support::{FakeProvider, uid};
use domain::{
    Capabilities, ChatProvider, FileHit, FileId, FileKind, FileListQuery, FileRef, ProviderError,
};
use futures::executor::block_on;

fn hit(id: &str, kind: FileKind, author: &str, created: i64) -> FileHit {
    FileHit {
        file: FileRef {
            id: FileId(Arc::from(id)),
            name: Arc::from(id),
            title: None,
            mime: Arc::from("application/octet-stream"),
            size: 1,
            kind,
            thumbs: Arc::from([]),
            animated: [].into(),
            download: None,
            preview: None,
            lines: None,
            video: None,
            tombstone: false,
            ext: Default::default(),
        },
        conversation: None,
        author: Some(uid(author)),
        ts: None,
        created: jiff::Timestamp::from_second(created).ok(),
    }
}

fn fake() -> FakeProvider {
    let f = FakeProvider::new("w1", uid("me")).with_capabilities(Capabilities {
        list_files: true,
        ..Default::default()
    });
    f.add_workspace_file(hit("old", FileKind::Image, "u1", 100));
    f.add_workspace_file(hit("new", FileKind::Pdf, "u2", 300));
    f.add_workspace_file(hit("mid", FileKind::Image, "u2", 200));
    f
}

fn ids(p: &domain::Page<FileHit>) -> Vec<&str> {
    p.items.iter().map(|h| &*h.file.id.0).collect()
}

#[test]
fn lists_newest_first() {
    let p = block_on(fake().list_files(&FileListQuery::default(), None, 10)).unwrap();
    assert_eq!(ids(&p), ["new", "mid", "old"]);
    assert!(p.next.is_none());
}

#[test]
fn filters_by_kind_and_author() {
    let f = fake();
    let q = FileListQuery {
        kind: Some(FileKind::Image),
        author: None,
    };
    assert_eq!(
        ids(&block_on(f.list_files(&q, None, 10)).unwrap()),
        ["mid", "old"]
    );
    let q = FileListQuery {
        kind: Some(FileKind::Image),
        author: Some(uid("u2")),
    };
    assert_eq!(ids(&block_on(f.list_files(&q, None, 10)).unwrap()), ["mid"]);
}

#[test]
fn pages_with_a_cursor_and_respects_the_limit() {
    let f = fake();
    let q = FileListQuery::default();
    let p1 = block_on(f.list_files(&q, None, 2)).unwrap();
    assert_eq!(ids(&p1), ["new", "mid"]);
    let p2 = block_on(f.list_files(&q, p1.next, 2)).unwrap();
    assert_eq!(ids(&p2), ["old"]);
    assert!(p2.next.is_none());
}

#[test]
fn unsupported_without_the_capability() {
    let f = FakeProvider::new("w1", uid("me"));
    let r = block_on(f.list_files(&FileListQuery::default(), None, 10));
    assert!(matches!(r, Err(ProviderError::Unsupported)));
}
