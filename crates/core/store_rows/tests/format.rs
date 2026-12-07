//! Characterization of the stored bytes: a change here is a format change.

use std::sync::Arc;

use domain::{
    Broadcast, EmojiRef, ExtCodec, ExtKind, FileId, FileKind, FileRef, Mention, OutboxState,
    ProviderExt, Reaction, RemoteUrl, Rendition, UserId, VideoInfo,
};
use store_rows::*;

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

#[test]
fn stored_row_format_is_pinned() {
    let mentions = [
        Mention::User(UserId("U1".into())),
        Mention::Group("G1".into()),
        Mention::Broadcast(Broadcast::Here),
    ];
    assert_eq!(
        text(encode_mentions(&mentions).unwrap()),
        r#"[{"User":"U1"},{"Group":"G1"},{"Broadcast":"Here"}]"#
    );
    assert_eq!(
        text(encode_users(&[UserId("U1".into()), UserId("U2".into())]).unwrap()),
        r#"["U1","U2"]"#
    );
    let reactions = [Reaction {
        emoji: EmojiRef {
            shortcode: "wave".into(),
            unicode: Some("x".into()),
            skin_tone: Some(3),
        },
        count: 2,
        users: Arc::from([UserId("U1".into())]),
        me: true,
    }];
    assert_eq!(
        text(encode_reactions(&reactions).unwrap()),
        r#"[{"emoji":{"shortcode":"wave","unicode":"x","skin_tone":3},"count":2,"users":["U1"],"me":true}]"#
    );
    let rendition = Rendition {
        url: RemoteUrl("https://x.test/t.png".into()),
        width: 10,
        height: 20,
    };
    let files = [FileRef {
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
    }];
    let codec: Arc<dyn ExtCodec> = Arc::new(FixedCodec);
    assert_eq!(
        text(encode_files(&files, &codec).unwrap()),
        r#"[{"id":"F1","name":"a.png","title":"A","mime":"image/png","size":99,"kind":"Image","thumbs":[{"url":"https://x.test/t.png","width":10,"height":20}],"animated":[],"download":"https://x.test/d","preview":null,"video":{"mp4_low":null,"mp4":"https://x.test/v.mp4","poster":{"url":"https://x.test/t.png","width":10,"height":20},"duration_ms":1500,"vtt":null,"uploaded":true,"height":720},"tombstone":false,"lines":4,"ext":[1,2]}]"#
    );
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
