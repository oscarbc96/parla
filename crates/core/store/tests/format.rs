//! Characterization of the stored bytes: a change here is a format change.

use std::sync::Arc;

use domain::ImageRef;
use domain::{
    Broadcast, EmojiRef, ExtCodec, ExtKind, FileId, FileKind, FileRef, Mention, OutboxState,
    ProviderExt, Reaction, RemoteUrl, Rendition, UserId, VideoInfo,
};
use store::rows::*;

struct FixedCodec;
impl ExtCodec for FixedCodec {
    fn encode(&self, _: ExtKind, _: &ProviderExt) -> Option<Vec<u8>> {
        Some(vec![1, 2])
    }
    fn decode(&self, _: ExtKind, _: &[u8]) -> ProviderExt {
        ProviderExt::none()
    }
}

fn text(b: Option<Vec<u8>>) -> String {
    String::from_utf8(b.expect("bytes")).expect("utf8")
}

const MENTIONS: &str = r#"[{"User":"U1"},{"Group":"G1"},{"Broadcast":"Here"}]"#;
const USERS: &str = r#"["U1","U2"]"#;
const REACTIONS: &str = r#"[{"emoji":{"shortcode":"wave","unicode":"x","skin_tone":3},"count":2,"users":["U1"],"me":true}]"#;
const FILES: &str = r#"[{"id":"F1","name":"a.png","title":"A","mime":"image/png","size":99,"kind":"Image","thumbs":[{"url":"https://x.test/t.png","width":10,"height":20}],"animated":[],"download":"https://x.test/d","preview":null,"video":{"mp4_low":null,"mp4":"https://x.test/v.mp4","poster":{"url":"https://x.test/t.png","width":10,"height":20},"duration_ms":1500,"vtt":null,"uploaded":true,"height":720},"tombstone":false,"lines":4,"ext":[1,2]}]"#;

fn mentions() -> [Mention; 3] {
    [
        Mention::User(UserId("U1".into())),
        Mention::Group("G1".into()),
        Mention::Broadcast(Broadcast::Here),
    ]
}

fn users() -> [UserId; 2] {
    [UserId("U1".into()), UserId("U2".into())]
}

fn reactions() -> [Reaction; 1] {
    [Reaction {
        emoji: EmojiRef {
            shortcode: "wave".into(),
            unicode: Some("x".into()),
            skin_tone: Some(3),
        },
        count: 2,
        users: Arc::from([UserId("U1".into())]),
        me: true,
    }]
}

fn rendition(url: &str, width: u32, height: u32) -> Rendition {
    Rendition {
        url: RemoteUrl(url.into()),
        width,
        height,
    }
}

fn files() -> [FileRef; 1] {
    let rendition = rendition("https://x.test/t.png", 10, 20);
    [FileRef {
        id: FileId("F1".into()),
        name: "a.png".into(),
        title: Some("A".into()),
        mime: "image/png".into(),
        size: 99,
        kind: FileKind::Image,
        thumbs: Arc::from([rendition.clone()]),
        animated: Arc::from([]),
        download: Some(RemoteUrl("https://x.test/d".into())),
        preview: None,
        lines: Some(4),
        video: Some(VideoInfo {
            mp4_low: None,
            mp4: Some(RemoteUrl("https://x.test/v.mp4".into())),
            poster: Some(rendition),
            duration_ms: Some(1500),
            vtt: None,
            uploaded: true,
            height: Some(720),
        }),
        tombstone: false,
        ext: ProviderExt::none(),
    }]
}

/// A file with every optional field unset.
fn bare_file(kind: FileKind) -> FileRef {
    FileRef {
        id: FileId("F".into()),
        name: "n".into(),
        title: None,
        mime: "m".into(),
        size: 0,
        kind,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

fn bare_literal(kind: &str) -> String {
    format!(
        r#"[{{"id":"F","name":"n","title":null,"mime":"m","size":0,"kind":"{kind}","thumbs":[],"animated":[],"download":null,"preview":null,"video":null,"tombstone":false,"lines":null,"ext":null}}]"#
    )
}

/// `FileRef` has no `PartialEq`; its `Debug` shows every field but the ext value.
fn dbg_files(f: &[FileRef]) -> String {
    format!("{f:#?}")
}

fn bytes(s: &str) -> Option<Vec<u8>> {
    Some(s.as_bytes().to_vec())
}

/// Encodes a `u8` ext as one byte, none as NULL; decodes one byte back.
struct ByteCodec;
impl ExtCodec for ByteCodec {
    fn encode(&self, _: ExtKind, ext: &ProviderExt) -> Option<Vec<u8>> {
        ext.get::<u8>().map(|b| vec![*b])
    }
    fn decode(&self, _: ExtKind, b: &[u8]) -> ProviderExt {
        ProviderExt::new(b[0])
    }
}

fn fixed() -> Arc<dyn ExtCodec> {
    Arc::new(FixedCodec)
}

#[test]
fn stored_row_format_is_pinned() {
    assert_eq!(text(encode_mentions(&mentions()).unwrap()), MENTIONS);
    assert_eq!(text(encode_users(&users()).unwrap()), USERS);
    assert_eq!(text(encode_reactions(&reactions()).unwrap()), REACTIONS);
    assert_eq!(text(encode_files(&files(), &fixed()).unwrap()), FILES);
    assert_eq!(
        text(Some(encode_outbox_state(&OutboxState::Queued).unwrap())),
        r#""Queued""#
    );
    assert_eq!(
        text(Some(
            encode_outbox_state(&OutboxState::Failed("no".into())).unwrap()
        )),
        r#"{"Failed":"no"}"#
    );
    assert_eq!(
        encode_avatar(&domain::ImageRef::Provider(RemoteUrl("u".into()))),
        "p:u"
    );
}

#[test]
fn pinned_literals_decode_to_the_domain_values() {
    assert_eq!(&*decode_mentions(bytes(MENTIONS)).unwrap(), &mentions());
    assert_eq!(&*decode_users(bytes(USERS)).unwrap(), &users());
    assert_eq!(&*decode_reactions(bytes(REACTIONS)).unwrap(), &reactions());
    assert_eq!(
        dbg_files(&decode_files(bytes(FILES), &fixed()).unwrap()),
        dbg_files(&files())
    );
    assert_eq!(
        decode_outbox_state(bytes(r#""Queued""#)).unwrap(),
        OutboxState::Queued
    );
    assert_eq!(
        decode_outbox_state(bytes(r#"{"Failed":"no"}"#)).unwrap(),
        OutboxState::Failed("no".into())
    );
    assert_eq!(
        decode_avatar("p:u"),
        Some(ImageRef::Provider(RemoteUrl("u".into())))
    );
}

#[test]
fn a_file_row_from_before_animated_and_lines_still_decodes() {
    let old = r#"[{"id":"F","name":"n","title":null,"mime":"m","size":0,"kind":"Other","thumbs":[],"download":null,"preview":null,"video":null,"tombstone":false,"ext":null}]"#;
    let got = decode_files(bytes(old), &fixed()).unwrap();
    assert_eq!(dbg_files(&got), dbg_files(&[bare_file(FileKind::Other)]));
    assert!(got[0].animated.is_empty());
    assert_eq!(got[0].lines, None);
}

#[test]
fn a_canvas_is_stored_as_kind_other_with_a_flag_so_older_builds_decode_it() {
    let codec: Arc<dyn ExtCodec> = Arc::new(ByteCodec);
    let one = [bare_file(FileKind::Canvas)];
    let lit = bare_literal("Other").replace(r#""ext":null}"#, r#""ext":null,"canvas":true}"#);
    assert_eq!(text(encode_files(&one, &codec).unwrap()), lit);
    let got = decode_files(bytes(&lit), &codec).unwrap();
    assert_eq!(got[0].kind, FileKind::Canvas);
    // An older build reads the same bytes as an ordinary file of kind Other.
    let old = lit.replace(r#","canvas":true"#, "");
    let got = decode_files(bytes(&old), &codec).unwrap();
    assert_eq!(got[0].kind, FileKind::Other);
}

#[test]
fn an_unknown_file_kind_decodes_as_other() {
    let lit = bare_literal("Hologram");
    let got = decode_files(bytes(&lit), &fixed()).unwrap();
    assert_eq!(got[0].kind, FileKind::Other);
}

#[test]
fn missing_or_empty_blobs_decode_to_defaults() {
    assert_eq!(decode_outbox_state(None).unwrap(), OutboxState::Queued);
    for b in [None, Some(vec![])] {
        assert!(decode_mentions(b.clone()).unwrap().is_empty());
        assert!(decode_users(b.clone()).unwrap().is_empty());
        assert!(decode_reactions(b.clone()).unwrap().is_empty());
        assert!(decode_files(b, &fixed()).unwrap().is_empty());
    }
}

#[test]
fn empty_input_encodes_to_sql_null() {
    assert_eq!(encode_mentions(&[]).unwrap(), None);
    assert_eq!(encode_users(&[]).unwrap(), None);
    assert_eq!(encode_reactions(&[]).unwrap(), None);
    assert_eq!(encode_files(&[], &fixed()).unwrap(), None);
}

#[test]
fn broadcast_variants_are_pinned() {
    let all = [
        Mention::Broadcast(Broadcast::Here),
        Mention::Broadcast(Broadcast::Channel),
        Mention::Broadcast(Broadcast::Everyone),
    ];
    let lit = r#"[{"Broadcast":"Here"},{"Broadcast":"Channel"},{"Broadcast":"Everyone"}]"#;
    assert_eq!(text(encode_mentions(&all).unwrap()), lit);
    assert_eq!(&*decode_mentions(bytes(lit)).unwrap(), &all);
}

#[test]
fn file_kinds_are_pinned() {
    let codec: Arc<dyn ExtCodec> = Arc::new(ByteCodec);
    for (kind, name) in [
        (FileKind::Image, "Image"),
        (FileKind::Video, "Video"),
        (FileKind::Audio, "Audio"),
        (FileKind::Pdf, "Pdf"),
        (FileKind::Snippet, "Snippet"),
        (FileKind::List, "List"),
        (FileKind::Other, "Other"),
    ] {
        let one = [bare_file(kind)];
        let lit = bare_literal(name);
        // ext is None when the codec returns None: `"ext":null`.
        assert_eq!(text(encode_files(&one, &codec).unwrap()), lit, "{name}");
        let got = decode_files(bytes(&lit), &codec).unwrap();
        assert_eq!(got[0].kind, kind, "{name}");
        assert_eq!(dbg_files(&got), dbg_files(&one), "{name}");
    }
}

#[test]
fn optional_and_flag_fields_are_pinned() {
    let codec: Arc<dyn ExtCodec> = Arc::new(ByteCodec);
    let mut f = bare_file(FileKind::Video);
    f.name = "v.mp4".into();
    f.mime = "video/mp4".into();
    f.size = 5;
    f.animated = Arc::from([rendition("https://x.test/a.gif", 1, 2)]);
    f.preview = Some("data".into());
    f.tombstone = true;
    f.video = Some(VideoInfo {
        mp4_low: Some(RemoteUrl("https://x.test/l.mp4".into())),
        mp4: None,
        poster: None,
        duration_ms: None,
        vtt: Some(RemoteUrl("https://x.test/s.vtt".into())),
        uploaded: false,
        height: None,
    });
    let lit = r#"[{"id":"F","name":"v.mp4","title":null,"mime":"video/mp4","size":5,"kind":"Video","thumbs":[],"animated":[{"url":"https://x.test/a.gif","width":1,"height":2}],"download":null,"preview":"data","video":{"mp4_low":"https://x.test/l.mp4","mp4":null,"poster":null,"duration_ms":null,"vtt":"https://x.test/s.vtt","uploaded":false,"height":null},"tombstone":true,"lines":null,"ext":null}]"#;
    let one = [f];
    assert_eq!(text(encode_files(&one, &codec).unwrap()), lit);
    let got = decode_files(bytes(lit), &codec).unwrap();
    assert_eq!(dbg_files(&got), dbg_files(&one));
    assert!(got[0].tombstone);
    assert_eq!(got[0].animated.len(), 1);
}

#[test]
fn reaction_without_unicode_or_skin_tone_is_pinned() {
    let r = [Reaction {
        emoji: EmojiRef {
            shortcode: "wave".into(),
            unicode: None,
            skin_tone: None,
        },
        count: 0,
        users: Arc::from([]),
        me: false,
    }];
    let lit = r#"[{"emoji":{"shortcode":"wave","unicode":null,"skin_tone":null},"count":0,"users":[],"me":false}]"#;
    assert_eq!(text(encode_reactions(&r).unwrap()), lit);
    assert_eq!(&*decode_reactions(bytes(lit)).unwrap(), &r);
}

#[test]
fn outbox_sending_is_pinned() {
    let b = encode_outbox_state(&OutboxState::Sending).unwrap();
    assert_eq!(text(Some(b.clone())), r#""Sending""#);
    assert_eq!(decode_outbox_state(Some(b)).unwrap(), OutboxState::Sending);
}

#[test]
fn avatar_prefixes_are_pinned() {
    let w = ImageRef::Web("https://y.test/b.png".into());
    assert_eq!(encode_avatar(&w), "w:https://y.test/b.png");
    assert_eq!(decode_avatar("w:https://y.test/b.png"), Some(w));
    let l = ImageRef::Local("/tmp/a.png".into());
    assert_eq!(encode_avatar(&l), "l:/tmp/a.png");
    // As on main: `decode_avatar` has no `l:` branch, so a local avatar does not round-trip.
    assert_eq!(decode_avatar("l:/tmp/a.png"), None);
}

#[test]
fn ext_column_round_trips_through_the_codec() {
    let codec: Arc<dyn ExtCodec> = Arc::new(ByteCodec);
    let b = encode_ext(&codec, ExtKind::File, &ProviderExt::new(7u8));
    assert_eq!(b, Some(vec![7]));
    let back = decode_ext(&codec, ExtKind::File, b);
    assert_eq!(back.get::<u8>(), Some(&7));
    assert_eq!(
        encode_ext(&codec, ExtKind::File, &ProviderExt::none()),
        None
    );
    assert!(
        decode_ext(&codec, ExtKind::File, None)
            .get::<u8>()
            .is_none()
    );
}

#[test]
fn file_ext_bytes_are_stored_in_the_row_and_decoded_back() {
    let codec: Arc<dyn ExtCodec> = Arc::new(ByteCodec);
    let mut f = bare_file(FileKind::Other);
    f.ext = ProviderExt::new(9u8);
    let b = encode_files(&[f], &codec).unwrap();
    assert!(text(b.clone()).ends_with(r#""ext":[9]}]"#));
    let got = decode_files(b, &codec).unwrap();
    assert_eq!(got[0].ext.get::<u8>(), Some(&9));
}
