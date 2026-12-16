import ParlaKit
import UIKit
import WebKit

/// The real `WebPage`: a `WKWebView` built from the core's `WebViewSetup`,
/// shown in a sheet. It decides nothing; every event goes to the bridge.
/// Main thread only.
final class WKWebPage: NSObject, WebPage, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
    private let webView: WKWebView
    private let handlerName: String
    private let ephemeral: Bool
    private weak var events: WebPageEvents?
    private var sheet: SheetCoordinator?
    private let clear: @MainActor (WKWebsiteDataStore) -> Void
    private var closed = false

    @MainActor
    init(
        setup: WebViewSetup, events: WebPageEvents,
        clear: @escaping @MainActor (WKWebsiteDataStore) -> Void = WKWebPage.clearAll
    ) {
        self.clear = clear
        let config = WKWebViewConfiguration()
        config.websiteDataStore = setup.ephemeral ? .nonPersistent() : .default()
        webView = WKWebView(frame: .zero, configuration: config)
        handlerName = setup.messageHandler
        ephemeral = setup.ephemeral
        self.events = events
        super.init()
        if let agent = setup.userAgent { webView.customUserAgent = agent }
        let content = webView.configuration.userContentController
        content.add(WeakScriptHandler(self), name: handlerName)
        // The shim first, then the core's scripts, at document start in every
        // frame.
        for source in [Self.shim(handler: handlerName)] + setup.initScripts {
            content.addUserScript(
                WKUserScript(source: source, injectionTime: .atDocumentStart, forMainFrameOnly: false))
        }
        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.isOpaque = false
        webView.backgroundColor = UIColor(ParlaTokens.bgApp)
        sheet = SheetCoordinator(
            host: SheetHost(
                content: webView, onClose: { [weak self] in self?.userDismissed() },
                onSwipeDismiss: { [weak self] in self?.swipedAway() }))
    }

    @MainActor
    static func clearAll(_ store: WKWebsiteDataStore) {
        store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast) {}
    }

    /// `window.<name>.postMessage(b)` reaches `webkit.messageHandlers.<name>`.
    static func shim(handler: String) -> String {
        let name = (try? String(data: JSONEncoder().encode(handler), encoding: .utf8)) ?? "\"ipc\""
        return "window[\(name)]={postMessage:function(b){window.webkit.messageHandlers[\(name)].postMessage(b);}};"
    }

    // MARK: WebPage

    // The bridge calls these on the main thread; the class is main-actor
    // isolated through the WebKit delegates, so each hops in explicitly.
    nonisolated func load(_ url: String) {
        MainActor.assumeIsolated {
            guard let url = URL(string: url) else { return }
            webView.load(URLRequest(url: url))
        }
    }

    nonisolated func evaluate(
        _ script: String, completion: @escaping (Result<String?, Error>) -> Void
    ) {
        nonisolated(unsafe) let completion = completion
        MainActor.assumeIsolated {
            webView.evaluateJavaScript(script) { value, error in
                if let error {
                    completion(.failure(error))
                } else {
                    completion(.success(value as? String))
                }
            }
        }
    }

    nonisolated func readCookies(completion: @escaping ([WebCookie]) -> Void) {
        nonisolated(unsafe) let completion = completion
        MainActor.assumeIsolated {
            webView.configuration.websiteDataStore.httpCookieStore.getAllCookies { cookies in
                completion(cookies.map { WebCookie(name: $0.name, domain: $0.domain, value: $0.value) })
            }
        }
    }

    nonisolated func setVisible(_ visible: Bool) {
        MainActor.assumeIsolated {
            guard !closed else { return }
            sheet?.setVisible(visible)
        }
    }

    nonisolated func tearDown() {
        MainActor.assumeIsolated { close() }
    }

    private func close() {
        guard !closed else { return }
        closed = true
        sheet?.close()
        webView.stopLoading()
        webView.navigationDelegate = nil
        webView.uiDelegate = nil
        let content = webView.configuration.userContentController
        content.removeScriptMessageHandler(forName: handlerName)
        content.removeAllUserScripts()
        // Only the store this page created: a non-persistent store vanishes with
        // the view, and the default store is never wiped.
        if ephemeral {
            clear(webView.configuration.websiteDataStore)
        }
    }

    // MARK: Sheet

    private func userDismissed() {
        sheet?.setVisible(false)
        events?.userClosed()
    }

    private func swipedAway() {
        sheet?.dismissedByUser()
        events?.userClosed()
    }

    // MARK: WKNavigationDelegate

    /// Only a main-frame navigation asks the core. A subframe is allowed; a
    /// navigation with no target frame is a new window, which
    /// `createWebViewWith` and the core's `new_window` decide.
    static func policy(
        targetFrameIsMain: Bool?, url: String?, events: WebPageEvents?
    ) -> WKNavigationActionPolicy {
        guard let targetFrameIsMain else { return .allow }
        guard targetFrameIsMain else { return .allow }
        return events?.shouldLoad(url: url, isMainFrame: true) == true ? .allow : .cancel
    }

    func webView(
        _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        let allow =
            Self.policy(
                targetFrameIsMain: action.targetFrame?.isMainFrame, url: action.request.url?.absoluteString,
                events: events) == .allow
        decisionHandler(allow ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        events?.pageLoaded(url: webView.url?.absoluteString)
    }

    // MARK: WKUIDelegate

    func webView(
        _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
        for action: WKNavigationAction, windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        events?.newWindow(url: action.request.url?.absoluteString)
        return nil
    }

    // MARK: WKScriptMessageHandler

    func userContentController(
        _ userContentController: WKUserContentController, didReceive message: WKScriptMessage
    ) {
        guard let body = message.body as? String else { return }
        let origin = message.frameInfo.securityOrigin
        events?.message(
            frameUrl: WebSignInBridge.originURL(
                scheme: origin.protocol, host: origin.host, port: origin.port),
            body: body)
    }
}

/// Keeps the content controller from retaining the page.
private final class WeakScriptHandler: NSObject, WKScriptMessageHandler {
    private weak var target: WKScriptMessageHandler?

    init(_ target: WKScriptMessageHandler) { self.target = target }

    func userContentController(
        _ userContentController: WKUserContentController, didReceive message: WKScriptMessage
    ) {
        target?.userContentController(userContentController, didReceive: message)
    }
}
