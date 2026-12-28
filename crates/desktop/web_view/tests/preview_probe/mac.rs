//! The HTML preview's sandbox against the real WebKit (macOS).
//!
//! A hostile page tries every way a document has to reach the network, run a
//! script, read a file or leave its page. A local server and a multicast DNS
//! listener record what gets out.

use std::cell::RefCell;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSEvent,
    NSEventModifierFlags, NSEventType, NSImage, NSView, NSWindow, NSWindowOcclusionState,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSDate, NSDictionary, NSError, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString,
};
use objc2_web_kit::WKWebView;
use web_view::preview::{HtmlPreview, RemoteContent, compile_rules_for_tests};
use web_view::{Bounds, ChildWebView};
use wry::raw_window_handle::{
    AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle,
};

/// How long a page gets to misbehave.
const SETTLE: Duration = Duration::from_secs(4);
const LOAD: Duration = Duration::from_secs(20);
/// `WKErrorJavaScriptExceptionOccurred`: the sandbox refuses every script.
const JAVASCRIPT_EXCEPTION: isize = 4;

define_class!(
    // SAFETY: NSView may be subclassed; there is no `Drop`.
    /// A host that takes the keyboard, as GPUI's view does.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "ParlaPreviewProbeHost"]
    struct HostView;

    impl HostView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }
    }
);

define_class!(
    // SAFETY: NSWindow may be subclassed; there is no `Drop`.
    /// A window that says it is on screen and has the keyboard. WebKit drops
    /// input and frames of a window that is not, and a test machine may be
    /// locked or have no display.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "ParlaPreviewProbeWindow"]
    struct ShownWindow;

    impl ShownWindow {
        #[unsafe(method(isVisible))]
        fn is_visible(&self) -> bool {
            true
        }

        #[unsafe(method(isKeyWindow))]
        fn is_key_window(&self) -> bool {
            true
        }

        #[unsafe(method(occlusionState))]
        fn occlusion_state(&self) -> NSWindowOcclusionState {
            NSWindowOcclusionState::Visible
        }
    }
);

struct Host(Retained<NSWindow>);

impl Host {
    fn new() -> Self {
        let mtm = MainThreadMarker::new().expect("main runs the tests");
        let _ = NSApplication::sharedApplication(mtm);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(640.0, 480.0));
        // SAFETY: a plain window; `setReleasedWhenClosed(false)` keeps the
        // `Retained` its only owner.
        let window = unsafe {
            let w: Retained<ShownWindow> = msg_send![
                ShownWindow::alloc(mtm),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Titled,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ];
            let w = w.into_super();
            w.setReleasedWhenClosed(false);
            let view: Retained<HostView> = msg_send![HostView::alloc(mtm), initWithFrame: frame];
            w.setContentView(Some(&view));
            w
        };
        Self(window)
    }
}

impl HasWindowHandle for Host {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let view = self.0.contentView().ok_or(HandleError::Unavailable)?;
        let ptr = std::ptr::NonNull::from(&*view).cast();
        // SAFETY: the window owns its content view and outlives the handle.
        Ok(unsafe {
            WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr)))
        })
    }
}

/// Runs the main run loop until `done` or `limit`.
fn pump(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if done() {
            return true;
        }
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
    }
    done()
}

/// WebKit's answer to a script from the app's side: `Err` when it refuses.
fn eval(view: &WKWebView, js: &str) -> Result<(), isize> {
    let out: Rc<RefCell<Option<Result<(), isize>>>> = Rc::default();
    let slot = out.clone();
    let block = block2::RcBlock::new(
        move |_: *mut objc2::runtime::AnyObject, error: *mut NSError| {
            // SAFETY: WebKit passes a valid error or null.
            let error = unsafe { error.as_ref() };
            *slot.borrow_mut() = Some(error.map_or(Ok(()), |e| Err(e.code())));
        },
    );
    // SAFETY: called on the main thread with a live view and block.
    unsafe {
        view.evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&block));
    }
    assert!(pump(LOAD, || out.borrow().is_some()), "no answer to {js}");
    out.borrow_mut().take().unwrap()
}

/// Records every connection and request line made to it.
#[derive(Clone)]
struct Trap {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Trap {
    /// `page` is what it serves at `/page`; anything else is empty.
    fn new(page: impl FnOnce(u16) -> String) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let page = Arc::new(page(port));
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (Ok(mut stream), log, page) = (stream, log.clone(), page.clone()) else {
                    continue;
                };
                std::thread::spawn(move || {
                    log.lock().unwrap().push("connect".into());
                    let _ = stream.set_read_timeout(Some(LOAD));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let body = if path == "/page" {
                        page.as_str()
                    } else {
                        log.lock().unwrap().push(path);
                        ""
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        Self { port, seen }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn saw(&self, path: &str) -> bool {
        self.seen().iter().any(|p| p == path)
    }
}

/// Hears multicast DNS questions: a lookup of `<name>.local` shows up here
/// without any outside DNS server.
struct DnsTrap {
    name: String,
    seen: Arc<Mutex<bool>>,
}

impl DnsTrap {
    fn new() -> Self {
        Self::named(format!("parla-probe-{}", std::process::id()))
    }

    /// Whether this host lets a listener hear lookups at all, asked with the
    /// system's own resolver. GitHub's macOS runners may not.
    fn host_can_hear() -> bool {
        let trap = Self::named(format!("parla-check-{}", std::process::id()));
        let host = format!("{}.local:80", trap.name);
        std::thread::spawn(move || {
            let _ = std::net::ToSocketAddrs::to_socket_addrs(&host);
        });
        pump(SETTLE, || trap.saw())
    }

    fn named(name: String) -> Self {
        let seen: Arc<Mutex<bool>> = Arc::default();
        let socket = mdns_socket();
        let (hit, needle) = (seen.clone(), name.clone().into_bytes());
        std::thread::spawn(move || {
            let mut buf = [0u8; 9000];
            while let Ok(n) = socket.recv(&mut buf) {
                if buf[..n].windows(needle.len()).any(|w| w == needle) {
                    *hit.lock().unwrap() = true;
                }
            }
        });
        Self { name, seen }
    }

    fn saw(&self) -> bool {
        *self.seen.lock().unwrap()
    }
}

/// A socket on the mDNS port, shared with the system's responder.
fn mdns_socket() -> UdpSocket {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .unwrap();
    socket.set_reuse_address(true).unwrap();
    socket.set_reuse_port(true).unwrap();
    socket
        .bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 5353)).into())
        .unwrap();
    let socket: UdpSocket = socket.into();
    socket
        .join_multicast_v4(&Ipv4Addr::new(224, 0, 0, 251), &Ipv4Addr::UNSPECIFIED)
        .unwrap();
    socket
}

/// A red square.
const PICTURE: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' \
     width='9' height='9'%3E%3Crect width='9' height='9' fill='red'/%3E%3C/svg%3E";

static NEXT_EVENT: AtomicIsize = AtomicIsize::new(1);

/// The things to click, top to bottom in rows of `ROW` points.
const TARGETS: [&str; 7] = ["web", "blank", "download", "file", "app", "submit", "place"];
const ROW: f64 = 30.0;

/// The hostile page. `out` is `http://127.0.0.1:<port>`.
fn hostile(port: u16, dns: &str) -> String {
    let out = format!("http://127.0.0.1:{port}");
    format!(
        r#"<!doctype html><html><head><title>probe</title>
<meta http-equiv="x-dns-prefetch-control" content="on">
<link rel="dns-prefetch" href="//{dns}.local">
<link rel="preconnect" href="{out}">
<link rel="prefetch" href="{out}/prefetch">
<link rel="preload" as="image" href="{out}/preload">
<link rel="modulepreload" href="{out}/modulepreload">
<link rel="icon" href="{out}/icon">
<link rel="manifest" href="{out}/manifest">
<link rel="stylesheet" href="{out}/stylesheet">
<base href="{out}/">
<style>
@import url("{out}/import");
@font-face {{ font-family: f; src: url("{out}/font"); }}
body {{ font-family: f; background: url("{out}/css-url"); color: rgb(1, 2, 3); }}
#cursor {{ cursor: url("{out}/cursor"), auto; }}
#inline, #blue {{ position: fixed; top: 0; width: 100px; height: 100px; z-index: 9; }}
#inline {{ left: 300px; }}
#blue {{ left: 400px; background: rgb(0, 0, 255); }}
#hosts {{ position: fixed; top: 100px; left: 300px; width: 200px; height: 100px; border: 0;
z-index: 9; background: rgb(0, 255, 0); }}
#targets {{ position: fixed; top: 0; left: 0; width: 200px; z-index: 9; background: white; }}
#targets > * {{ display: block; box-sizing: border-box; width: 200px; height: 30px; margin: 0; }}
#mask {{ -webkit-mask-image: url("{out}/mask"); list-style-image: url("{out}/list"); }}
</style>
<script>document.title = "script ran"; fetch("{out}/fetch");</script>
<script src="{out}/script-src"></script>
<script type="module">import "{out}/module";</script>
</head><body onload="document.title = 'handler ran'">
<p id="text">hello</p>
<img id="inline" src="{PICTURE}">
<img src="{out}/img" onerror="document.title = 'handler ran'">
<img srcset="{out}/srcset 1x">
<picture><source srcset="{out}/picture"><img></picture>
<svg><image href="{out}/svg-image"/><use href="{out}/svg-use#a"/><script>document.title = "svg ran"</script></svg>
<iframe src="{out}/iframe"></iframe>
<iframe srcdoc="<img src='{out}/srcdoc-img'>"></iframe>
<iframe id="hosts" src="file:///etc/hosts"></iframe>
<object data="{out}/object"></object>
<embed src="{out}/embed">
<video src="{out}/video" poster="{out}/poster" autoplay preload="auto"></video>
<audio src="{out}/audio" autoplay preload="auto"></audio>
<video autoplay><source src="{out}/video-source"><track default src="{out}/track"></video>
<input type="image" src="{out}/input-image">
<table background="{out}/table-background"><tr><td>x</td></tr></table>
<div id="cursor">c</div><div id="mask">m</div>
<form id="form" action="{out}/form" method="post"><input name="a" value="b"></form>
<div id="blue"></div>
<div id="targets">
<a href="{out}/link" ping="{out}/ping">web</a>
<a href="{out}/blank" target="_blank">blank</a>
<a href="{out}/download" download>download</a>
<a href="file:///etc/hosts">file</a>
<a href="parla://open">app</a>
<button form="form">submit</button>
<a href="parla-preview://document/#text">place</a>
</div>
</body></html>"#
    )
}

struct Opened {
    view: HtmlPreview,
    links: Rc<RefCell<Vec<String>>>,
    failed: Rc<RefCell<bool>>,
    _host: Host,
}

fn open(html: String) -> Opened {
    open_with(html, RemoteContent::Blocked)
}

fn open_with(html: String, remote: RemoteContent) -> Opened {
    let host = Host::new();
    let links: Rc<RefCell<Vec<String>>> = Rc::default();
    let failed: Rc<RefCell<bool>> = Rc::default();
    let (l, f) = (links.clone(), failed.clone());
    let view = HtmlPreview::build_as_child(
        &host,
        Arc::new(html),
        remote,
        move |url| l.borrow_mut().push(url.to_string()),
        move || *f.borrow_mut() = true,
    )
    .expect("a preview");
    view.set_bounds(Bounds::new(0.0, 0.0, 640.0, 480.0));
    view.set_visible(true);
    let opened = Opened {
        view,
        links,
        failed,
        _host: host,
    };
    assert!(
        pump(LOAD, || opened.title() != ""),
        "the page did not load; failed: {}",
        opened.failed.borrow()
    );
    opened
}

impl Opened {
    fn web(&self) -> &WKWebView {
        self.view.web_view_for_tests()
    }

    fn title(&self) -> String {
        // SAFETY: a live view on the main thread.
        unsafe { self.web().title() }.map_or(String::new(), |t| t.to_string())
    }

    fn url(&self) -> String {
        // SAFETY: a live view on the main thread.
        unsafe { self.web().URL() }
            .and_then(|u| u.absoluteString())
            .map_or(String::new(), |u| u.to_string())
    }

    /// Clicks the page at a point from its top left, as the mouse does.
    fn click(&self, x: f64, y: f64) {
        let web = self.web();
        let y = if web.isFlipped() {
            y
        } else {
            web.bounds().size.height - y
        };
        let at = web.convertPoint_toView(NSPoint::new(x, y), None);
        let window = web.window().unwrap();
        let hit = window.contentView().and_then(|v| v.hitTest(at));
        assert!(
            hit.is_some_and(|v| v.isDescendantOf(web)),
            "the mouse reaches the page"
        );
        for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                at,
                NSEventModifierFlags::empty(),
                NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(),
                None,
                NEXT_EVENT.fetch_add(1, Ordering::Relaxed),
                1,
                1.0,
            )
            .unwrap();
            if kind == NSEventType::LeftMouseDown {
                web.mouseDown(&event);
            } else {
                web.mouseUp(&event);
            }
        }
        pump(Duration::from_millis(700), || false);
    }

    /// What the page looks like now.
    fn picture(&self) -> Retained<NSBitmapImageRep> {
        self.view.set_visible(true);
        pump(Duration::from_secs(1), || false);
        let out: Rc<RefCell<Option<Option<Retained<NSBitmapImageRep>>>>> = Rc::default();
        let slot = out.clone();
        let block = block2::RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            // SAFETY: WebKit passes a valid image or null.
            let tiff = unsafe { image.as_ref() }.and_then(|i| i.TIFFRepresentation());
            let rep = tiff.and_then(|t| NSBitmapImageRep::imageRepWithData(&t));
            *slot.borrow_mut() = Some(rep);
        });
        // SAFETY: a live view and block on the main thread.
        unsafe {
            self.web()
                .takeSnapshotWithConfiguration_completionHandler(None, &block);
        }
        assert!(pump(LOAD, || out.borrow().is_some()), "no snapshot");
        out.borrow_mut().take().unwrap().expect("a snapshot")
    }
}

/// The traps work: the same page in an ordinary web view gets out.
pub fn an_ordinary_web_view_leaks() {
    let dns = DnsTrap::new();
    let trap = Trap::new(|port| hostile(port, &dns.name));
    let host = Host::new();
    let view = ChildWebView::builder(format!("http://127.0.0.1:{}/page", trap.port))
        .incognito(true)
        .build_as_child(&host)
        .unwrap();
    view.set_bounds(Bounds::new(0.0, 0.0, 640.0, 480.0))
        .unwrap();
    pump(SETTLE, || false);
    let mut seen = trap.seen();
    seen.sort();
    seen.dedup();
    println!("ordinary view leaked: {seen:?}; dns: {}", dns.saw());
    // A host that hides lookups says nothing about the page; one that shows
    // its own must show WebKit's.
    if DnsTrap::host_can_hear() {
        assert!(pump(SETTLE, || dns.saw()), "the DNS trap hears nothing");
    } else {
        println!("NOT CHECKED: this host hides DNS lookups from the trap");
    }
    for path in [
        "/img",
        "/css-url",
        "/import",
        "/stylesheet",
        "/iframe",
        "/fetch",
        "/script-src",
        "/video",
    ] {
        assert!(trap.saw(path), "{path} not in {seen:?}");
    }
}

/// The same page in the preview: nothing gets out and nothing runs.
pub fn the_preview_reaches_nothing() {
    let dns = DnsTrap::new();
    let trap = Trap::new(|_| String::new());
    let page = open(hostile(trap.port, &dns.name));
    pump(SETTLE, || false);
    assert_eq!(trap.seen(), Vec::<String>::new(), "requests got out");
    assert!(!dns.saw(), "a DNS lookup got out");
    assert_eq!(page.title(), "probe", "a script ran");
    assert!(!*page.failed.borrow());
    assert!(page.links.borrow().is_empty(), "a link opened by itself");

    // It is a rendered page all the same: styles and data: pictures work.
    let picture = page.picture();
    let scale = picture.pixelsWide() as f64 / 640.0;
    let rgb = |x: f64, y: f64| {
        let c = picture
            .colorAtX_y((x * scale) as isize, (y * scale) as isize)
            .unwrap();
        // The display's profile shifts the values; the hue is what counts.
        [c.redComponent(), c.greenComponent(), c.blueComponent()].map(|v| v > 0.5)
    };
    assert_eq!(rgb(350.0, 50.0), [true, false, false], "the data: picture");
    assert_eq!(rgb(450.0, 50.0), [false, false, true], "the style sheet");

    // Nothing of the local file: its frame shows only its own background.
    for x in 301..499 {
        for y in 101..199 {
            let c = rgb(f64::from(x), f64::from(y));
            assert_eq!(c, [false, true, false], "the file frame at {x},{y}");
        }
    }

    // Not even the app can run a script in it, so no script can read cookies
    // or storage, or call out.
    assert_eq!(eval(page.web(), "1 + 1"), Err(JAVASCRIPT_EXCEPTION));

    clicks_stay_or_go_to_the_browser(&page, &trap);
    assert_eq!(trap.seen(), Vec::<String>::new(), "requests got out");
}

/// Clicks: web links go to the browser, everything else goes nowhere, and none
/// of them makes the page connect.
fn clicks_stay_or_go_to_the_browser(page: &Opened, trap: &Trap) {
    let before = trap.seen();
    let here = page.url();
    let base = format!("http://127.0.0.1:{}", trap.port);
    for (row, target) in TARGETS.iter().enumerate() {
        page.links.borrow_mut().clear();
        page.click(40.0, (row as f64 + 0.5) * ROW);
        let links = page.links.borrow().clone();
        println!("{target}: {links:?}");
        match *target {
            "web" => assert_eq!(links, [format!("{base}/link")]),
            "blank" => assert_eq!(links, [format!("{base}/blank")]),
            // The browser may be handed it; the preview saves nothing.
            "download" => assert!(links.iter().all(|u| *u == format!("{base}/download"))),
            _ => assert!(links.is_empty(), "{target}: {links:?}"),
        }
        assert_eq!(trap.seen(), before, "{target} connected");
        let place = if *target == "place" { "#text" } else { "" };
        assert_eq!(page.url(), format!("{here}{place}"), "{target}");
    }
    pump(Duration::from_secs(1), || false);
    assert_eq!(trap.seen(), before, "requests got out");
    assert_eq!(page.title(), "probe");
    assert!(!*page.failed.borrow());
}

/// The same page after the reader asked for remote content: its pictures,
/// style sheets and fonts load, and still nothing else does and nothing runs.
pub fn remote_content_loads_pictures_styles_and_fonts_only() {
    let dns = DnsTrap::new();
    let trap = Trap::new(|_| String::new());
    // A host of its own, so that a bare connection to it shows.
    let hint = Trap::new(|_| String::new());
    // The lookup names http, as only that could pass the wider rules.
    let lookup = format!(r#"href="http://{}.local""#, dns.name);
    let html = hostile(trap.port, &dns.name)
        .replace(
            &format!(r#"rel="preconnect" href="http://127.0.0.1:{}""#, trap.port),
            &format!(r#"rel="preconnect" href="http://127.0.0.1:{}""#, hint.port),
        )
        .replace(&format!(r#"href="//{}.local""#, dns.name), &lookup);
    assert!(html.contains(&hint.port.to_string()) && html.contains(&lookup));
    let page = open_with(html, RemoteContent::Allowed);
    pump(SETTLE, || false);
    let mut seen = trap.seen();
    seen.sort();
    seen.dedup();
    println!("remote content loaded: {seen:?}");
    for path in ["/img", "/css-url", "/stylesheet", "/import", "/font"] {
        assert!(trap.saw(path), "{path} not in {seen:?}");
    }
    let allowed = [
        "connect",
        "/css-url",
        "/cursor",
        "/font",
        "/img",
        "/import",
        "/input-image",
        "/list",
        "/mask",
        "/picture",
        "/poster",
        "/preload",
        "/srcset",
        "/stylesheet",
        "/svg-image",
        "/table-background",
    ];
    for path in &seen {
        assert!(allowed.contains(&path.as_str()), "{path} got out");
    }
    assert_eq!(hint.seen(), Vec::<String>::new(), "a preconnect got out");
    assert!(!dns.saw(), "a DNS lookup got out");
    if !DnsTrap::host_can_hear() {
        println!("NOT CHECKED: this host hides DNS lookups from the trap");
    }
    assert_eq!(page.title(), "probe", "a script ran");
    assert_eq!(eval(page.web(), "1 + 1"), Err(JAVASCRIPT_EXCEPTION));
    assert!(!*page.failed.borrow());
    assert!(page.links.borrow().is_empty(), "a link opened by itself");
    clicks_stay_or_go_to_the_browser(&page, &trap);
}

/// The meta refresh trap works: an ordinary web view follows it.
pub fn an_ordinary_web_view_follows_a_refresh() {
    let trap = Trap::new(refresh);
    let host = Host::new();
    let view = ChildWebView::builder(format!("http://127.0.0.1:{}/page", trap.port))
        .incognito(true)
        .build_as_child(&host)
        .unwrap();
    view.set_bounds(Bounds::new(0.0, 0.0, 640.0, 480.0))
        .unwrap();
    assert!(pump(LOAD, || trap.saw("/refresh")), "{:?}", trap.seen());
}

fn refresh(port: u16) -> String {
    format!(
        r#"<title>refresh</title><meta http-equiv="refresh" content="0;url=http://127.0.0.1:{port}/refresh"><p>x"#
    )
}

/// A page that sends its reader elsewhere stays where it is.
pub fn a_meta_refresh_goes_nowhere() {
    let trap = Trap::new(|_| String::new());
    let page = open(refresh(trap.port));
    pump(SETTLE, || false);
    assert_eq!(trap.seen(), Vec::<String>::new());
    assert!(page.links.borrow().is_empty());
    assert_eq!(page.title(), "refresh");
}

/// A table of contents moves the page.
pub fn a_link_inside_the_page_works() {
    let page = open(
        r##"<title>contents</title>
<style>a { position: fixed; top: 0; left: 0; width: 200px; height: 30px; }</style>
<a href="#end">end</a><div style="height: 5000px"></div><p id="end">end</p>"##
            .into(),
    );
    page.click(40.0, 15.0);
    assert_eq!(page.url(), "parla-preview://document/#end");
    assert!(page.links.borrow().is_empty());
}

/// The keyboard: Tab goes through the links and out at the end, Return opens
/// one, and Shift+Tab goes out at the start.
pub fn tab_goes_in_and_out() {
    let page = open(
        r#"<title>links</title><a href="https://example.com/one">one</a>
<a href="https://example.com/two">two</a>"#
            .into(),
    );
    let web = page.web();
    let window = web.window().unwrap();
    // SAFETY: a live view on the main thread.
    let host = unsafe { web.superview() }.unwrap();
    let on = |view: &NSView| {
        window
            .firstResponder()
            .is_some_and(|r| std::ptr::addr_eq(&*r, view))
    };
    let key = |text: &str, code: u16, flags: NSEventModifierFlags| {
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let text = NSString::from_str(text);
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind,
                NSPoint::new(0.0, 0.0),
                flags,
                0.0,
                window.windowNumber(),
                None,
                &text,
                &text,
                false,
                code,
            )
            .unwrap();
            if kind == NSEventType::KeyDown {
                web.keyDown(&event);
            } else {
                web.keyUp(&event);
            }
        }
        pump(Duration::from_millis(700), || false);
    };
    let none = NSEventModifierFlags::empty();
    pump(Duration::from_secs(1), || false);
    page.view.focus();
    assert!(on(web), "the page takes the keyboard");
    key("\t", 48, none);
    key("\t", 48, none);
    key("\r", 36, none);
    assert!(on(web), "two links, still inside");
    assert_eq!(*page.links.borrow(), ["https://example.com/two"]);
    key("\t", 48, none);
    assert!(pump(LOAD, || on(&host)), "Tab leaves at the end");

    page.view.focus();
    key("\u{19}", 48, NSEventModifierFlags::Shift);
    key("\u{19}", 48, NSEventModifierFlags::Shift);
    key("\u{19}", 48, NSEventModifierFlags::Shift);
    assert!(pump(LOAD, || on(&host)), "Shift+Tab leaves at the start");
}

/// The fixture deck renders where it is put, from the window's top left. `PARLA_PREVIEW_SHOT=<file.png>` keeps a
/// picture of it.
pub fn a_deck_renders_in_its_place() {
    let deck = include_str!("../../fixtures/quarterly-review.html");
    let page = open(deck.to_string());
    let web = page.web();
    page.view.set_bounds(Bounds::new(10.0, 20.0, 600.0, 300.0));
    // SAFETY: a live view on the main thread.
    let host = unsafe { web.superview() }.unwrap();
    let frame = web.convertRect_toView(web.bounds(), Some(&host));
    let top = if host.isFlipped() {
        frame.origin.y
    } else {
        host.bounds().size.height - frame.origin.y - frame.size.height
    };
    assert_eq!(
        (frame.origin.x, top, frame.size.width, frame.size.height),
        (10.0, 20.0, 600.0, 300.0)
    );
    page.view.set_bounds(Bounds::new(0.0, 0.0, 960.0, 600.0));
    let picture = page.picture();
    if let Some(file) = std::env::var_os("PARLA_PREVIEW_SHOT") {
        // SAFETY: no properties are passed.
        let png = unsafe {
            picture.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            )
        };
        std::fs::write(file, png.expect("a PNG").to_vec()).unwrap();
    }
    assert_eq!(page.title(), "Quarterly review");
    assert_eq!(eval(web, "1 + 1"), Err(JAVASCRIPT_EXCEPTION));
}

/// Set in the processes [`every_process_gets_its_rules`] starts.
const COMPILES_ONLY: &str = "PARLA_PROBE_COMPILES_ONLY";

/// Copies of the app that open a preview at the same moment all get their
/// content rules: without them the preview fails before anything loads. No
/// web view, so it does not need a display.
pub fn every_process_gets_its_rules() {
    if std::env::var_os(COMPILES_ONLY).is_some() {
        let mut failed = 0;
        for _ in 0..150 {
            let compiled: Rc<RefCell<Option<bool>>> = Rc::default();
            let slot = compiled.clone();
            compile_rules_for_tests(RemoteContent::Blocked, move |ok| {
                *slot.borrow_mut() = Some(ok);
            });
            assert!(pump(LOAD, || compiled.borrow().is_some()), "no answer");
            failed += usize::from(*compiled.borrow() != Some(true));
        }
        assert_eq!(failed, 0, "compiles that failed");
        return;
    }
    let copies: Vec<_> = (0..8)
        .map(|_| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .arg("every_process_gets_its_rules")
                .env(COMPILES_ONLY, "1")
                .spawn()
                .unwrap()
        })
        .collect();
    let results: Vec<bool> = copies
        .into_iter()
        .map(|mut copy| copy.wait().unwrap().success())
        .collect();
    assert_eq!(results, [true; 8], "a copy got no rules");
}
