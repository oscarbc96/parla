import ParlaKit
import XCTest

@testable import Parla

private final class FakePage: WebPage, @unchecked Sendable {
    var loads: [String] = []
    var evaluated: [String] = []
    var evalResult: Result<String?, Error> = .success(nil)
    var cookieList: [WebCookie] = []
    var visible: [Bool] = []
    var tearDowns = 0

    func load(_ url: String) { loads.append(url) }
    func evaluate(_ script: String, completion: @escaping (Result<String?, Error>) -> Void) {
        evaluated.append(script)
        completion(evalResult)
    }
    func readCookies(completion: @escaping ([WebCookie]) -> Void) { completion(cookieList) }
    func setVisible(_ visible: Bool) { self.visible.append(visible) }
    func tearDown() { tearDowns += 1 }
}

private final class FakeEvents: WebSignInEvents {
    var loadVerdict = true
    var windowVerdict = false
    var shouldLoads: [(String, Bool)] = []
    var windows: [(String, Bool)] = []
    var loaded: [String] = []
    var messages: [(String, String)] = []
    var closes = 0

    func shouldLoad(url: String, isMainFrame: Bool) -> Bool {
        shouldLoads.append((url, isMainFrame))
        return loadVerdict
    }
    func newWindow(url: String, userGesture: Bool) -> Bool {
        windows.append((url, userGesture))
        return windowVerdict
    }
    func pageLoaded(url: String) { loaded.append(url) }
    func scriptMessage(frameUrl: String, body: String) { messages.append((frameUrl, body)) }
    func webClosed() { closes += 1 }
}

private struct Boom: Error {}

/// A value the `@Sendable` completions append to; the tests run them inline.
private final class Box<T>: @unchecked Sendable {
    var value: T
    init(_ value: T) { self.value = value }
}

@MainActor
final class WebSignInBridgeTests: XCTestCase {
    private let page = FakePage()
    private let events = FakeEvents()
    private let setup = WebViewSetup(
        userAgent: nil, initScripts: [], messageHandler: "ipc", ephemeral: true,
        allowedMessageOrigins: [], webkitBridgeScript: "bridge();")

    /// A bridge whose main hop runs at once, configured with the fake page.
    private func bridge() -> WebSignInBridge {
        let page = page
        let bridge = WebSignInBridge(makePage: { _, _ in page }, mainHop: { $0() })
        bridge.configure(setup: setup, events: events)
        return bridge
    }

    func testNavigationsAskTheCoreWithTheFrameFlagAndObeyIt() {
        let bridge = bridge()
        events.loadVerdict = true
        XCTAssertTrue(bridge.shouldLoad(url: "https://a.test/x", isMainFrame: true))
        events.loadVerdict = false
        XCTAssertFalse(bridge.shouldLoad(url: "https://b.test/y", isMainFrame: true))
        XCTAssertFalse(bridge.shouldLoad(url: "https://ads.test/f", isMainFrame: false))
        XCTAssertEqual(events.shouldLoads.map(\.0), ["https://a.test/x", "https://b.test/y", "https://ads.test/f"])
        XCTAssertEqual(events.shouldLoads.map(\.1), [true, true, false])
    }

    func testANavigationWithoutAURLStillGoesToTheCore() {
        events.loadVerdict = false
        XCTAssertFalse(bridge().shouldLoad(url: nil, isMainFrame: false))
        XCTAssertEqual(events.shouldLoads.count, 1)
        XCTAssertEqual(events.shouldLoads.first?.0, "")
    }

    func testNewWindowLoadsInPlaceWhenTheCoreSaysSo() {
        let bridge = bridge()
        events.windowVerdict = true
        bridge.newWindow(url: "https://a.test/popup", userGesture: true)
        XCTAssertEqual(page.loads, ["https://a.test/popup"])
        events.windowVerdict = false
        bridge.newWindow(url: "https://b.test/other", userGesture: false)
        XCTAssertEqual(page.loads, ["https://a.test/popup"])
        XCTAssertEqual(events.windows.map(\.0), ["https://a.test/popup", "https://b.test/other"])
        XCTAssertEqual(events.windows.map(\.1), [true, false])
    }

    func testPageLoadedAndMessagesAreForwarded() {
        let bridge = bridge()
        bridge.pageLoaded(url: "https://a.test/")
        bridge.message(frameUrl: "https://a.test", body: "hi")
        XCTAssertEqual(events.loaded, ["https://a.test/"])
        XCTAssertEqual(events.messages.first?.0, "https://a.test")
        XCTAssertEqual(events.messages.first?.1, "hi")
    }

    func testTheOriginURLCarriesAPortOnlyWhenThereIsOne() {
        XCTAssertEqual(WebSignInBridge.originURL(scheme: "https", host: "a.test", port: 0), "https://a.test")
        XCTAssertEqual(
            WebSignInBridge.originURL(scheme: "https", host: "a.test", port: 8443), "https://a.test:8443")
    }

    func testEvalWrapsInJSONStringifyAndPassesTheResultThrough() {
        let bridge = bridge()
        page.evalResult = .success("\"abc\"")
        let got = Box<[String?]>([])
        bridge.runEval("document.title // x", resolve: { got.value.append($0) }, fail: { _ in XCTFail("failed") })
        XCTAssertEqual(page.evaluated, ["JSON.stringify(document.title // x\n)"])
        XCTAssertEqual(got.value, ["\"abc\""])
        page.evalResult = .success(nil)
        bridge.runEval("undefined", resolve: { got.value.append($0) }, fail: { _ in XCTFail("failed") })
        XCTAssertEqual(got.value.count, 2)
        XCTAssertNil(got.value[1])
    }

    func testEvalFailureIsTheScriptCode() {
        let bridge = bridge()
        page.evalResult = .failure(Boom())
        let failed = Box<[WebFailure]>([])
        bridge.runEval("1", resolve: { _ in XCTFail("resolved") }, fail: { failed.value.append($0) })
        XCTAssertEqual(failed.value, [.script])
    }

    func testCookiesAreMappedAndResolved() {
        let bridge = bridge()
        page.cookieList = [WebCookie(name: "n", domain: ".a.test", value: "v")]
        let got = Box<[WebCookie]>([])
        bridge.readCookies(resolve: { got.value = $0 }, fail: { _ in XCTFail("failed") })
        XCTAssertEqual(got.value.map(\.name), ["n"])
        XCTAssertEqual(got.value.map(\.domain), [".a.test"])
    }

    func testLoadAndVisibilityReachThePage() {
        let bridge = bridge()
        bridge.load(url: "https://a.test/")
        bridge.setVisible(visible: true)
        bridge.setVisible(visible: false)
        XCTAssertEqual(page.loads, ["https://a.test/"])
        XCTAssertEqual(page.visible, [true, false])
    }

    func testDoneTwiceTearsDownOnce() {
        let bridge = bridge()
        bridge.done()
        bridge.done()
        XCTAssertEqual(page.tearDowns, 1)
    }

    func testAfterDoneEventsAreIgnoredAndNavigationIsRefused() {
        let bridge = bridge()
        bridge.done()
        XCTAssertFalse(bridge.shouldLoad(url: "https://a.test/", isMainFrame: true))
        bridge.pageLoaded(url: "https://a.test/")
        bridge.message(frameUrl: "https://a.test", body: "x")
        bridge.userClosed()
        XCTAssertTrue(events.loaded.isEmpty)
        XCTAssertTrue(events.messages.isEmpty)
        XCTAssertEqual(events.closes, 0)
    }

    func testDismissingTheSheetTellsTheCore() {
        bridge().userClosed()
        XCTAssertEqual(events.closes, 1)
    }

    func testEvalAfterDoneFailsInsteadOfHanging() {
        let bridge = bridge()
        bridge.done()
        let failed = Box<[WebFailure]>([])
        bridge.runEval("1", resolve: { _ in XCTFail("resolved") }, fail: { failed.value.append($0) })
        XCTAssertEqual(failed.value, [.closed])
        bridge.readCookies(resolve: { _ in XCTFail("resolved") }, fail: { failed.value.append($0) })
        XCTAssertEqual(failed.value, [.closed, .closed])
    }

    func testDoneFromABackgroundThreadHopsToMain() {
        let hopped = expectation(description: "teardown posted")
        let page = page
        let bridge = WebSignInBridge(
            makePage: { _, _ in page },
            mainHop: { work in
                DispatchQueue.main.async {
                    work()
                    hopped.fulfill()
                }
            })
        bridge.configure(setup: setup, events: events)
        DispatchQueue.global().async { bridge.done() }
        wait(for: [hopped], timeout: 30)
        XCTAssertEqual(page.tearDowns, 1)
    }
}
