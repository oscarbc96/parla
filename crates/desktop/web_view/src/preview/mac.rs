//! The preview's WKWebView. Built directly, not through wry: the page gets no
//! script handler, no UI delegate (so no windows, file panels, dialogs or
//! capture prompts) and no drag and drop, and the navigation delegate sees
//! whether the reader clicked.

use std::cell::Cell;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use block2::{DynBlock, RcBlock};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{Bool, NSObject, ProtocolObject};
use objc2::{
    AnyThread as _, ClassType as _, DefinedClass as _, MainThreadMarker, MainThreadOnly,
    Message as _, define_class, msg_send, sel,
};
use objc2_app_kit::{NSDragOperation, NSDraggingInfo, NSEvent, NSMenu, NSView};
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSDictionary, NSError, NSHTTPURLResponse, NSObjectProtocol, NSPoint,
    NSRect, NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy, WKNavigationType,
    WKPreferences, WKURLSchemeHandler, WKURLSchemeTask, WKWebView, WKWebViewConfiguration,
    WKWebsiteDataStore,
};
use url::Url;
use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::{
    DOCUMENT_URL, Navigation, RemoteContent, SCHEME, Verdict, content_rules, decide,
    rules_cover_lookups, serves,
};
use crate::Bounds;

/// The macOS virtual key code of Escape.
const KEY_ESCAPE: u16 = 53;

/// Turns off WebKit's link preconnect: at a click on a link it connects to the
/// link's host without asking the content rules or the navigation delegate.
/// There is no public switch. Without this one the preview is still shown:
/// with scripts off only the reader's own click does it, and the browser then
/// opens that host.
fn stop_link_preconnect(preferences: &WKPreferences) {
    let (features, set) = (sel!(_features), sel!(_setEnabled:forFeature:));
    let class = WKPreferences::class();
    if !class.metaclass().responds_to(features) || !class.responds_to(set) {
        return;
    }
    // SAFETY: both methods exist. The first returns an array of objects with a
    // string `key`, the second takes one of them.
    unsafe {
        let all: Retained<NSArray<NSObject>> = msg_send![class, _features];
        for feature in all {
            let key: Retained<NSString> = msg_send![&*feature, key];
            if key.to_string() == "LinkPreconnect" {
                let _: () = msg_send![preferences, _setEnabled: false, forFeature: &*feature];
            }
        }
    }
}

/// Why there is no preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewError {
    /// Not on the main thread, or the window has no AppKit view.
    NoWindow,
    /// This WebKit is too old to be locked down.
    OldWebKit,
    /// WebKit has no place to compile the content rules.
    NoContentRules,
}

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoWindow => "no window to attach to",
            Self::OldWebKit => "this WebKit is too old",
            Self::NoContentRules => "no content rule store",
        })
    }
}

impl std::error::Error for PreviewError {}

define_class!(
    // SAFETY: WKWebView may be subclassed; no method here breaks its rules
    // and there is no `Drop`.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ParlaHtmlPreviewView"]
    struct View;

    impl View {
        /// No context menu: its "Download" items fetch a URL without asking
        /// the navigation delegate.
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &NSMenu, _event: &NSEvent) {
            menu.removeAllItems();
        }

        /// Shortcuts belong to the window.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, _event: &NSEvent) -> Bool {
            Bool::NO
        }

        /// Escape closes the window, also after a click in the page.
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == KEY_ESCAPE
                // SAFETY: the superview is read on the main thread.
                && let Some(host) = unsafe { self.superview() }
            {
                host.keyDown(event);
                return;
            }
            // SAFETY: the superclass takes the same event.
            unsafe { msg_send![super(self), keyDown: event] }
        }

        /// Nothing dropped on the page is opened by it.
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::None
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::None
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> Bool {
            Bool::NO
        }
    }
);

struct GuardIvars {
    on_link: Box<dyn Fn(&Url)>,
    on_failed: Box<dyn Fn()>,
    failed: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing rules and there is no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ParlaHtmlPreviewGuard"]
    #[ivars = GuardIvars]
    struct Guard;

    unsafe impl NSObjectProtocol for Guard {}

    unsafe impl WKNavigationDelegate for Guard {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(
            &self,
            _view: &WKWebView,
            action: &WKNavigationAction,
            answer: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: plain reads of a live action on the main thread.
            let (url, main_frame, clicked) = unsafe {
                (
                    action.request().URL().and_then(|u| u.absoluteString()),
                    action.targetFrame().is_some_and(|f| f.isMainFrame()),
                    action.navigationType() == WKNavigationType::LinkActivated,
                )
            };
            let url = url.map(|u| u.to_string()).unwrap_or_default();
            let verdict = decide(&Navigation {
                url: &url,
                main_frame,
                clicked,
            });
            answer.call((if verdict == Verdict::Load {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
            if let Verdict::OpenInBrowser(url) = verdict {
                (self.ivars().on_link)(&url);
            }
        }

        /// Shown or dropped, never turned into a download.
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _view: &WKWebView,
            response: &WKNavigationResponse,
            answer: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            // SAFETY: plain reads of a live response on the main thread.
            let show = unsafe { response.isForMainFrame() && response.canShowMIMEType() };
            answer.call((if show {
                WKNavigationResponsePolicy::Allow
            } else {
                WKNavigationResponsePolicy::Cancel
            },));
        }

        /// The page took its process down (memory, a crash): not tried again.
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn process_gone(&self, _view: &WKWebView) {
            self.fail();
        }
    }
);

impl Guard {
    fn new(
        mtm: MainThreadMarker,
        on_link: Box<dyn Fn(&Url)>,
        on_failed: Box<dyn Fn()>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(GuardIvars {
            on_link,
            on_failed,
            failed: Cell::new(false),
        });
        // SAFETY: NSObject's plain initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// Reports the first failure.
    fn fail(&self) {
        if !self.ivars().failed.replace(true) {
            (self.ivars().on_failed)();
        }
    }
}

struct DocumentIvars {
    html: Arc<dyn AsRef<str>>,
    remote: RemoteContent,
}

define_class!(
    // SAFETY: NSObject has no subclassing rules and there is no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ParlaHtmlPreviewDocument"]
    #[ivars = DocumentIvars]
    struct Document;

    unsafe impl NSObjectProtocol for Document {}

    unsafe impl WKURLSchemeHandler for Document {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _view: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            // SAFETY: the task is live until it is finished or failed here,
            // before this method returns.
            unsafe {
                let request = task.request();
                let url = request.URL();
                let text = url
                    .as_ref()
                    .and_then(|u| u.absoluteString())
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                let method = request
                    .HTTPMethod()
                    .map(|m| m.to_string())
                    .unwrap_or_default();
                let response = url
                    .filter(|_| serves(&method, &text))
                    .and_then(|u| ok_response(&u, self.ivars().remote));
                let Some(response) = response else {
                    task.didFailWithError(&NSError::new(0, &NSString::from_str(SCHEME)));
                    return;
                };
                let html: &str = (*self.ivars().html).as_ref();
                task.didReceiveResponse(&response);
                task.didReceiveData(&NSData::with_bytes(html.as_bytes()));
                task.didFinish();
            }
        }

        /// Every task ends inside `start`.
        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _view: &WKWebView, _task: &ProtocolObject<dyn WKURLSchemeTask>) {}
    }
);

impl Document {
    fn new(
        mtm: MainThreadMarker,
        html: Arc<dyn AsRef<str>>,
        remote: RemoteContent,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DocumentIvars { html, remote });
        // SAFETY: NSObject's plain initializer.
        unsafe { msg_send![super(this), init] }
    }
}

fn ok_response(url: &NSURL, remote: RemoteContent) -> Option<Retained<NSHTTPURLResponse>> {
    let (names, values): (Vec<_>, Vec<_>) = super::response_headers(remote)
        .iter()
        .map(|(n, v)| (NSString::from_str(n), NSString::from_str(v)))
        .unzip();
    let names: Vec<&NSString> = names.iter().map(|n| &**n).collect();
    let headers = NSDictionary::from_retained_objects(&names, &values);
    NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
        NSHTTPURLResponse::alloc(),
        url,
        200,
        Some(&NSString::from_str("HTTP/1.1")),
        Some(&headers),
    )
}

/// Compiles the rules a page is shown under and hands them to `done` on the
/// main thread, or `None` when they do not compile.
///
/// WebKit compiles through a file with the list's name, in a folder that all
/// running copies of the app share. When two copies compile one name at the
/// same moment, one of them can fail. So each compile has a name of its own,
/// and its file goes away once the list is in memory.
fn compile_rules(
    store: &WKContentRuleListStore,
    remote: RemoteContent,
    done: impl Fn(Option<&WKContentRuleList>) + 'static,
) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (name, rules) = content_rules(remote);
    let name = NSString::from_str(&format!(
        "{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let (files, file) = (store.retain(), name.clone());
    let compiled = RcBlock::new(move |rules: *mut WKContentRuleList, _: *mut NSError| {
        // SAFETY: WebKit passes a live list, or null when the rules did not
        // compile.
        done(unsafe { rules.as_ref() });
        // A file that is not there is fine: the compile failed.
        let removed = RcBlock::new(|_: *mut NSError| {});
        // SAFETY: the block takes what the handler is documented to pass.
        unsafe {
            files.removeContentRuleListForIdentifier_completionHandler(Some(&file), Some(&removed));
        }
    });
    // SAFETY: the block takes what the handler is documented to pass.
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&name),
            Some(&NSString::from_str(rules)),
            Some(&compiled),
        );
    }
}

/// Compiles the rules as a preview does, without a page, and tells `done`
/// whether they compiled.
#[doc(hidden)]
pub fn compile_rules_for_tests(remote: RemoteContent, done: impl Fn(bool) + 'static) {
    let mtm = MainThreadMarker::new().expect("the main thread");
    // SAFETY: main thread, checked above.
    let store = unsafe { WKContentRuleListStore::defaultStore(mtm) }.expect("a rule store");
    compile_rules(&store, remote, move |rules| done(rules.is_some()));
}

/// The preview of one document, a child of a host window. Not `Send`;
/// dropping it closes the page and gives its memory back.
pub struct HtmlPreview {
    view: Retained<View>,
    // The view holds its delegate weakly.
    _guard: Retained<Guard>,
}

impl HtmlPreview {
    /// Whether this system's WebKit can be locked down.
    pub fn supported() -> bool {
        // SAFETY: a class of a loaded framework.
        unsafe { NSBundle::bundleForClass(WKWebView::class()) }
            .objectForInfoDictionaryKey(&NSString::from_str("CFBundleVersion"))
            .and_then(|v| v.downcast::<NSString>().ok())
            .is_some_and(|v| rules_cover_lookups(&v.to_string()))
    }

    /// Attaches a preview of `html` to `window`, hidden until it has bounds.
    /// The page loads once the content rules are in place. `remote` holds for
    /// the life of the view: to change it, build another. `on_link` gets
    /// each web link the reader clicks. `on_failed` is called at most once,
    /// later, when the rules do not compile (nothing was loaded then) or the
    /// page's process ends.
    pub fn build_as_child<W: HasWindowHandle>(
        window: &W,
        html: Arc<dyn AsRef<str>>,
        remote: RemoteContent,
        on_link: impl Fn(&Url) + 'static,
        on_failed: impl Fn() + 'static,
    ) -> Result<Self, PreviewError> {
        let mtm = MainThreadMarker::new().ok_or(PreviewError::NoWindow)?;
        if !Self::supported() {
            return Err(PreviewError::OldWebKit);
        }
        let handle = window.window_handle().map_err(|_| PreviewError::NoWindow)?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return Err(PreviewError::NoWindow);
        };
        // SAFETY: the handle's view is live while `window` is borrowed.
        let host: &NSView = unsafe { handle.ns_view.cast().as_ref() };
        // SAFETY: main thread, checked above.
        let store = unsafe { WKContentRuleListStore::defaultStore(mtm) }
            .ok_or(PreviewError::NoContentRules)?;

        let document = Document::new(mtm, html, remote);
        let guard = Guard::new(mtm, Box::new(on_link), Box::new(on_failed));
        // SAFETY: WebKit objects made and used on the main thread; the
        // configuration is complete before the view copies it.
        let view: Retained<View> = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            config
                .defaultWebpagePreferences()
                .setAllowsContentJavaScript(false);
            config
                .preferences()
                .setJavaScriptCanOpenWindowsAutomatically(false);
            // Tab goes from link to link, whatever Safari is set to.
            config.preferences().setTabFocusesLinks(true);
            stop_link_preconnect(&config.preferences());
            config.setAllowsAirPlayForMediaPlayback(false);
            config.setURLSchemeHandler_forURLScheme(
                Some(ProtocolObject::from_ref(&*document)),
                &NSString::from_str(SCHEME),
            );
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
            let view: Retained<View> = msg_send![
                View::alloc(mtm),
                initWithFrame: frame,
                configuration: &*config,
            ];
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*guard)));
            view.setAllowsLinkPreview(false);
            view.setAllowsBackForwardNavigationGestures(false);
            view.unregisterDraggedTypes();
            view
        };
        view.setHidden(true);
        host.addSubview(&view);
        // Tab past either end of the page gives the keyboard back.
        // SAFETY: both views are live; `drop` takes them apart again.
        unsafe {
            view.setNextKeyView(Some(host));
            host.setNextKeyView(Some(&view));
        }

        // The page waits for its rules. A view dropped meanwhile is gone.
        let (weak_view, weak_guard) = (Weak::from_retained(&view), Weak::from_retained(&guard));
        compile_rules(&store, remote, move |rules| {
            let (Some(view), Some(guard)) = (weak_view.load(), weak_guard.load()) else {
                return;
            };
            let Some(rules) = rules else {
                guard.fail();
                return;
            };
            let url = NSURL::URLWithString(&NSString::from_str(DOCUMENT_URL));
            let Some(url) = url else {
                guard.fail();
                return;
            };
            // SAFETY: WebKit answers on the main thread; the view is live.
            unsafe {
                view.configuration()
                    .userContentController()
                    .addContentRuleList(rules);
                view.loadRequest(&NSURLRequest::requestWithURL(&url));
            }
        });
        Ok(Self {
            view,
            _guard: guard,
        })
    }

    /// Moves and sizes the view; `b` counts from the window's top left.
    pub fn set_bounds(&self, b: Bounds) {
        let ((x, y), (w, h)) = b.to_logical();
        // SAFETY: the superview is read on the main thread.
        let Some(host) = (unsafe { self.view.superview() }) else {
            return;
        };
        let y = if host.isFlipped() {
            y
        } else {
            host.bounds().size.height - y - h
        };
        self.view
            .setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
    }

    /// Gives the page the keyboard. Tab past its last link, or Shift+Tab past
    /// its first, gives it back to the host.
    pub fn focus(&self) {
        if let Some(window) = self.view.window() {
            window.makeFirstResponder(Some(&self.view));
        }
    }

    /// Hides or shows the view (it sits above what the host draws).
    pub fn set_visible(&self, visible: bool) {
        self.view.setHidden(!visible);
    }

    #[doc(hidden)]
    pub fn web_view_for_tests(&self) -> &WKWebView {
        &self.view
    }
}

impl Drop for HtmlPreview {
    fn drop(&mut self) {
        // SAFETY: main thread (the type is not `Send`), a live view.
        unsafe {
            self.view.stopLoading();
            self.view.setNavigationDelegate(None);
        }
        // The page had the keyboard: it goes back to the host.
        if let (Some(window), Some(host)) =
            // SAFETY: as above.
            (self.view.window(), unsafe { self.view.superview() })
        {
            let here = window
                .firstResponder()
                .and_then(|r| r.downcast::<NSView>().ok())
                .is_some_and(|v| v.isDescendantOf(&self.view));
            if here {
                window.makeFirstResponder(Some(&host));
            }
        }
        // SAFETY: as above; the host's next view is this one or none.
        unsafe {
            self.view.setNextKeyView(None);
            if let Some(host) = self.view.superview() {
                host.setNextKeyView(None);
            }
        }
        self.view.removeFromSuperview();
    }
}
