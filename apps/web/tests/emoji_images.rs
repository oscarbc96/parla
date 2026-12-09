//! Custom emoji as pictures in the browser app: the image behind a custom
//! emoji is fetched through the provider and held by the shared bounded image
//! cache, in messages, reactions and the picker, whether or not the provider
//! offers files. A failed fetch leaves the `:name:` text and is not retried.

use std::sync::Arc;

use base64::Engine as _;
use components::{EmojiPicker, PickerTab, Timeline};
use domain::test_support::{Call, FakeProvider, cid, conv, member, mid, uid};
use domain::{
    Capabilities, ChatProvider, CustomEmoji, EmojiRef, ImageRef, Message, ProviderEvent, RemoteUrl,
};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, WebSession};

/// A 1x1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap()
}

fn url() -> RemoteUrl {
    RemoteUrl(Arc::from("https://emoji.example.com/party.png"))
}

struct Rig {
    shell: Entity<Shell>,
    fake: Arc<FakeProvider>,
}

fn rig(
    cx: &mut TestAppContext,
    files: bool,
    image: ImageRef,
    fail: bool,
) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let caps = Capabilities {
        custom_emoji: true,
        threads: true,
        files,
        ..Capabilities::default()
    };
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(caps);
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Bruno"));
    p.add_conversation(conv("c1", "general"));
    let mut m = Message::new(
        mid("c1", "1.000001"),
        Some(uid("u2")),
        Arc::from("hi :party:"),
    );
    m.reactions = Arc::from(vec![domain::Reaction {
        emoji: EmojiRef {
            shortcode: Arc::from("party"),
            unicode: None,
            skin_tone: None,
        },
        count: 1,
        users: Arc::from(vec![uid("u2")]),
        me: false,
    }]);
    p.add_messages(&cid("c1"), vec![m]);
    p.add_custom_emoji(CustomEmoji {
        shortcode: Arc::from("party"),
        image,
    });
    // A picture the provider does not have makes the fetch fail.
    if !fail {
        p.add_file(url(), png());
    }
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(session, "w1".into(), window, cx));
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    cx.run_until_parked();
    (Rig { shell, fake }, cx)
}

fn fetches(r: &Rig) -> usize {
    r.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::Fetch(u) if *u == url()))
        .count()
}

fn held(cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| {
        components::media::image_cache(None, cx)
            .map(|c| c.used_bytes())
            .unwrap_or(0)
    })
}

fn open_picker(r: &Rig, cx: &mut VisualTestContext) -> Entity<EmojiPicker> {
    let t: Entity<Timeline<WebSession>> =
        r.shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
    t.update_in(cx, |t, w, cx| t.open_picker(mid("c1", "1.000001"), w, cx));
    cx.run_until_parked();
    let p = t
        .read_with(cx, |t, _| t.picker().cloned())
        .expect("the picker opened");
    p.update(cx, |p, cx| p.select_tab(PickerTab::Custom, cx));
    cx.run_until_parked();
    p
}

#[gpui::test]
fn a_custom_emoji_in_a_message_is_fetched_and_held_when_the_provider_has_no_files(
    cx: &mut TestAppContext,
) {
    let (r, cx) = rig(cx, false, ImageRef::Provider(url()), false);
    assert_eq!(
        fetches(&r),
        1,
        "fetched once, for the text and the reaction"
    );
    assert!(held(cx) > 0, "the decoded emoji is held by the cache");
}

#[gpui::test]
fn a_custom_emoji_is_fetched_once_when_the_provider_has_files(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true, ImageRef::Provider(url()), false);
    assert_eq!(fetches(&r), 1);
    assert!(held(cx) > 0);
}

#[gpui::test]
fn the_custom_tab_shows_the_picture_without_a_second_fetch(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, false, ImageRef::Provider(url()), false);
    let _p = open_picker(&r, cx);
    assert_eq!(fetches(&r), 1, "the picker reuses the cached picture");
    assert!(held(cx) > 0);
}

#[gpui::test]
fn a_failed_emoji_fetch_is_not_retried_by_drawing_again(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, false, ImageRef::Provider(url()), true);
    // The picture becomes available, but a failed one is not asked for again
    // while the cache remembers the failure: the text stays.
    r.fake.add_file(url(), png());
    let _p = open_picker(&r, cx);
    cx.run_until_parked();
    assert_eq!(fetches(&r), 0, "no retry on a later draw");
}

#[gpui::test]
fn a_web_url_emoji_is_not_fetched_through_the_provider(cx: &mut TestAppContext) {
    let (r, _cx) = rig(
        cx,
        false,
        ImageRef::Web(Arc::from("https://emoji.example.com/party.png")),
        false,
    );
    assert_eq!(fetches(&r), 0);
}
