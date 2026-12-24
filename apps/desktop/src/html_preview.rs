//! What the code viewer draws a rendered HTML file with: the locked-down web
//! view of `web_view::preview` on macOS, nothing elsewhere (the viewer then
//! shows the code and says so).

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(target_os = "macos")]
use std::sync::Arc;

use components::code_viewer::CodeText;
use components::plugin_web::WebSurface;
use futures::channel::oneshot;
use gpui::{App, Global, Window};
pub use web_view::preview::RemoteContent;

/// Tells the viewer that a preview it asked for did not work out. Cloning
/// shares it; only the first call counts.
#[derive(Clone)]
pub struct Failed(Rc<RefCell<Option<oneshot::Sender<()>>>>);

impl Failed {
    /// The reporter, and the end that hears it. Dropping every reporter
    /// without a call is not a failure.
    pub fn new() -> (Self, oneshot::Receiver<()>) {
        let (tx, rx) = oneshot::channel();
        (Self(Rc::new(RefCell::new(Some(tx)))), rx)
    }

    pub fn report(&self) {
        if let Some(tx) = self.0.borrow_mut().take() {
            let _ = tx.send(());
        }
    }
}

/// Makes the surface that shows `html` in the window, or reports through
/// [`Failed`] and returns `None`. What the page may load is fixed for the
/// life of the surface.
pub type Factory = Rc<
    dyn Fn(CodeText, RemoteContent, Failed, &mut Window, &mut App) -> Option<Box<dyn WebSurface>>,
>;

/// Replaces the platform's factory (tests and visual scenarios); `None` is a
/// platform without one.
pub struct Previews(pub Option<Factory>);

impl Global for Previews {}

/// The factory in use; `None` where HTML files cannot be shown rendered.
pub fn factory(cx: &App) -> Option<Factory> {
    match cx.try_global::<Previews>() {
        Some(p) => p.0.clone(),
        None => platform(),
    }
}

/// No web view here that can be locked down.
#[cfg(not(target_os = "macos"))]
fn platform() -> Option<Factory> {
    None
}

#[cfg(target_os = "macos")]
fn platform() -> Option<Factory> {
    use gpui::{Bounds, Pixels};
    use web_view::preview::HtmlPreview;

    if !HtmlPreview::supported() {
        return None;
    }

    struct Surface(HtmlPreview);

    impl WebSurface for Surface {
        fn set_bounds(&self, b: Bounds<Pixels>) {
            self.0.set_bounds(web_view::Bounds::new(
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ));
        }

        fn set_visible(&self, visible: bool) {
            self.0.set_visible(visible);
        }

        /// The preview shows its one document and never another page.
        fn load_url(&self, _url: &str) {}

        fn focus(&self) {
            self.0.focus();
        }
    }

    Some(Rc::new(
        |html: CodeText, remote, failed: Failed, window, _cx| {
            let html: Arc<dyn AsRef<str>> = Arc::new(html);
            let report = failed.clone();
            let made = HtmlPreview::build_as_child(
                &*window,
                html,
                remote,
                web_view::open_external,
                move || report.report(),
            );
            match made {
                Ok(view) => Some(Box::new(Surface(view)) as Box<dyn WebSurface>),
                Err(e) => {
                    crate::log::warn(&format!("html preview: {e}"));
                    failed.report();
                    None
                }
            }
        },
    ))
}

/// Opens the viewer on a synthetic slide (`PARLA_FIXTURE=html`): a native web
/// view shows only in a real window, never in a headless render.
#[cfg(feature = "fixture")]
pub fn open_fixture(cx: &mut App) {
    use std::sync::Arc;

    use components::media_viewer::{Gallery, ViewerItem};

    struct NoHost;
    impl crate::code_viewer::CodeHost for NoHost {
        fn download(&self, _: &domain::FileRef, _: &mut App) {}
    }

    let html: Arc<str> = Arc::from(include_str!(
        "../../../crates/desktop/web_view/fixtures/quarterly-review.html"
    ));
    let item = ViewerItem {
        file: domain::FileRef {
            id: domain::FileId(Arc::from("F-html")),
            name: Arc::from("quarterly-review.html"),
            title: None,
            mime: Arc::from("text/html"),
            size: html.len() as u64,
            kind: domain::FileKind::Other,
            thumbs: Arc::from([]),
            animated: Arc::from([]),
            download: None,
            lines: Some(html.lines().count() as u32),
            preview: Some(html),
            video: None,
            tombstone: false,
            ext: domain::ProviderExt::none(),
        },
        message: domain::MessageId {
            conversation: domain::ConversationId(Arc::from("C-html")),
            ts: domain::MessageTs(Arc::from("1786000000.000100")),
        },
        sender: "ada".into(),
        created: None,
    };
    let gallery = Gallery::new(vec![item], 0).with_place(Some("#eng-desktop".into()));
    crate::code_viewer::open(gallery, Rc::new(NoHost), cx);
}
