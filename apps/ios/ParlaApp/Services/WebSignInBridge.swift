import Foundation
import ParlaKit

/// What the bridge sends to the core session: its navigation and page events.
/// The core owns every verdict; the bridge only forwards.
protocol WebSignInEvents: AnyObject {
    func shouldLoad(url: String, isMainFrame: Bool) -> Bool
    func newWindow(url: String, userGesture: Bool) -> Bool
    func pageLoaded(url: String)
    func scriptMessage(frameUrl: String, body: String)
    func webClosed()
}

/// A core session that can run a web sign-in.
protocol WebSignInSessioning: SignInSessioning, WebSignInEvents {
    func webSetup() -> WebViewSetup?
    /// False once a run was taken or the session was torn down.
    func canRun() -> Bool
}

extension SignInSession: WebSignInSessioning {}

/// What the native web view reports back to the bridge. Called on the main
/// thread.
protocol WebPageEvents: AnyObject {
    /// A navigation the page or the user started, with its target frame's
    /// flag (false for a subframe or no target). The core decides.
    func shouldLoad(url: String?, isMainFrame: Bool) -> Bool
    /// `window.open` or a target blank link. The view never opens a second
    /// window: the bridge loads the URL in place when the core says so.
    func newWindow(url: String?, userGesture: Bool)
    func pageLoaded(url: String?)
    func message(frameUrl: String, body: String)
    /// The user dismissed the sheet.
    func userClosed()
}

/// The native view the bridge drives (a `WKWebView` in the app, a fake in
/// tests). Every call is on the main thread.
protocol WebPage: AnyObject {
    func load(_ url: String)
    /// Runs `script` in the top frame; the result is the string it returned,
    /// or nil for no value.
    func evaluate(_ script: String, completion: @escaping (Result<String?, Error>) -> Void)
    func readCookies(completion: @escaping ([WebCookie]) -> Void)
    func setVisible(_ visible: Bool)
    /// Closes the view, stops loading and clears its data. Safe to call twice.
    func tearDown()
}

/// What the sign-in model needs of the bridge.
protocol WebSignInBridging: AnyObject {
    /// The object handed to the core's `start_web`.
    var view: SignInWebView { get }
    /// Builds the native view from the core's setup and wires its events to
    /// the session. Main thread, before `run`.
    @MainActor
    func configure(setup: WebViewSetup, events: WebSignInEvents)
}

/// The app's `SignInWebView`: a thin host that forwards everything to the core
/// and holds no policy. Core calls arrive on any thread and never block: each
/// hops to the main thread for WebKit. Cookie values, script results and URLs
/// are never logged.
final class WebSignInBridge: NSObject, SignInWebView, WebSignInBridging, WebPageEvents,
    @unchecked Sendable
{
    typealias MainHop = @Sendable (@escaping @Sendable () -> Void) -> Void

    private let makePage: @Sendable (WebViewSetup, WebPageEvents) -> WebPage
    private let hop: MainHop
    private let lock = NSLock()
    private var torn = false
    // Main thread only.
    private var page: WebPage?
    private weak var events: WebSignInEvents?

    init(
        makePage: @escaping @Sendable (WebViewSetup, WebPageEvents) -> WebPage,
        mainHop: @escaping MainHop = { work in DispatchQueue.main.async(execute: work) }
    ) {
        self.makePage = makePage
        hop = mainHop
    }

    var view: SignInWebView { self }

    @MainActor
    func configure(setup: WebViewSetup, events: WebSignInEvents) {
        guard !isTorn else { return }
        self.events = events
        page = makePage(setup, self)
    }

    private var isTorn: Bool {
        lock.lock()
        defer { lock.unlock() }
        return torn
    }

    // MARK: SignInWebView (any thread)

    func load(url: String) {
        hop { [self] in page?.load(url) }
    }

    func eval(script: String, done: EvalResult) {
        runEval(script, resolve: { done.resolveJson(raw: $0) }, fail: { done.fail(reason: $0) })
    }

    func cookies(done: CookiesResult) {
        readCookies(resolve: { done.resolve(cookies: $0) }, fail: { done.fail(reason: $0) })
    }

    func setVisible(visible: Bool) {
        hop { [self] in page?.setVisible(visible) }
    }

    func done() {
        lock.lock()
        let first = !torn
        torn = true
        lock.unlock()
        guard first else { return }
        hop { [self] in
            page?.tearDown()
            page = nil
            events = nil
        }
    }

    // MARK: Seams the tests call

    /// Wraps the core's script in `JSON.stringify`, runs it and passes the
    /// string it returns (nil for no value) on.
    func runEval(
        _ script: String, resolve: @escaping @Sendable (String?) -> Void,
        fail: @escaping @Sendable (WebFailure) -> Void
    ) {
        hop { [self] in
            guard let page else { return fail(.closed) }
            page.evaluate(Self.wrap(script)) { result in
                switch result {
                case .success(let raw): resolve(raw)
                // The error text can carry page content: send only the code.
                case .failure: fail(.script)
                }
            }
        }
    }

    func readCookies(
        resolve: @escaping @Sendable ([WebCookie]) -> Void,
        fail: @escaping @Sendable (WebFailure) -> Void
    ) {
        hop { [self] in
            guard let page else { return fail(.closed) }
            page.readCookies { resolve($0) }
        }
    }

    /// The newline keeps a trailing line comment in the script from eating
    /// the closing parenthesis.
    static func wrap(_ script: String) -> String {
        "JSON.stringify(\(script)\n)"
    }

    /// The frame URL for `script_message` from a security origin (scheme, host
    /// and port of the frame that posted; the page cannot change it).
    static func originURL(scheme: String, host: String, port: Int) -> String {
        port > 0 ? "\(scheme)://\(host):\(port)" : "\(scheme)://\(host)"
    }

    // MARK: WebPageEvents (main thread)

    func shouldLoad(url: String?, isMainFrame: Bool) -> Bool {
        guard !isTorn, let events else { return false }
        return events.shouldLoad(url: url ?? "", isMainFrame: isMainFrame)
    }

    func newWindow(url: String?, userGesture: Bool) {
        guard !isTorn, let events,
            events.newWindow(url: url ?? "", userGesture: userGesture), let url
        else { return }
        page?.load(url)
    }

    func pageLoaded(url: String?) {
        guard !isTorn, let url else { return }
        events?.pageLoaded(url: url)
    }

    func message(frameUrl: String, body: String) {
        guard !isTorn else { return }
        events?.scriptMessage(frameUrl: frameUrl, body: body)
    }

    func userClosed() {
        guard !isTorn else { return }
        events?.webClosed()
    }
}
