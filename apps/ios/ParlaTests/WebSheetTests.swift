import ParlaKit
import WebKit
import XCTest

@testable import Parla

@MainActor
private final class FakeHost: SheetHosting {
    var shows: [(Bool) -> Void] = []
    var hides: [() -> Void] = []
    func show(completion: @escaping (Bool) -> Void) { shows.append(completion) }
    func hide(completion: @escaping () -> Void) { hides.append(completion) }
}

@MainActor
final class SheetCoordinatorTests: XCTestCase {
    private let host = FakeHost()
    private lazy var sheet = SheetCoordinator(host: host)

    func testShowPresentsOnceEvenWhenAskedTwice() {
        sheet.setVisible(true)
        sheet.setVisible(true)
        XCTAssertEqual(host.shows.count, 1)
        host.shows[0](true)
        sheet.setVisible(true)
        XCTAssertEqual(host.shows.count, 1)
    }

    func testHideThenShowWaitsForTheDismissalToFinish() {
        sheet.setVisible(true)
        host.shows[0](true)
        sheet.setVisible(false)
        sheet.setVisible(true)
        XCTAssertEqual(host.hides.count, 1)
        XCTAssertEqual(host.shows.count, 1, "present must wait for the dismiss completion")
        host.hides[0]()
        XCTAssertEqual(host.shows.count, 2)
    }

    func testHideWhilePresentingWaitsForThePresentation() {
        sheet.setVisible(true)
        sheet.setVisible(false)
        XCTAssertTrue(host.hides.isEmpty)
        host.shows[0](true)
        XCTAssertEqual(host.hides.count, 1)
    }

    func testHidingWhenNothingIsShownDoesNothing() {
        sheet.setVisible(false)
        XCTAssertTrue(host.hides.isEmpty)
    }

    func testAFailedPresentationCanBeRetried() {
        sheet.setVisible(true)
        host.shows[0](false)
        XCTAssertEqual(host.shows.count, 1)
        sheet.setVisible(true)
        XCTAssertEqual(host.shows.count, 2)
    }

    func testTeardownWhileShownHides() {
        sheet.setVisible(true)
        host.shows[0](true)
        sheet.close()
        XCTAssertEqual(host.hides.count, 1)
        sheet.setVisible(true)
        host.hides[0]()
        XCTAssertEqual(host.shows.count, 1, "a closed sheet never comes back")
    }

    func testAUserDismissalMeansTheSheetIsGone() {
        sheet.setVisible(true)
        host.shows[0](true)
        sheet.dismissedByUser()
        sheet.setVisible(true)
        XCTAssertEqual(host.shows.count, 2)
        XCTAssertTrue(host.hides.isEmpty)
    }
}

private final class PageEvents: WebPageEvents {
    var loadAsked: [String?] = []
    var frames: [Bool] = []
    var verdict = true
    func shouldLoad(url: String?, isMainFrame: Bool) -> Bool {
        loadAsked.append(url)
        frames.append(isMainFrame)
        return verdict
    }
    func newWindow(url: String?, userGesture: Bool) {}
    func pageLoaded(url: String?) {}
    func message(frameUrl: String, body: String) {}
    func userClosed() {}
}

@MainActor
final class WKWebPageTests: XCTestCase {
    private let events = PageEvents()

    private func setup(ephemeral: Bool) -> WebViewSetup {
        WebViewSetup(
            userAgent: "UA", initScripts: ["a();"], messageHandler: "ipc", ephemeral: ephemeral,
            allowedMessageOrigins: [], webkitBridgeScript: "bridge();")
    }

    func testEveryNavigationGoesToTheCoreAndItsAnswerIsObeyed() {
        XCTAssertEqual(
            WKWebPage.decision(isMainFrame: true, url: "https://a.test/", events: events), .allow)
        events.verdict = false
        XCTAssertEqual(
            WKWebPage.decision(isMainFrame: true, url: "https://b.test/", events: events), .cancel)
        XCTAssertEqual(
            WKWebPage.decision(isMainFrame: false, url: "https://c.test/", events: events), .cancel)
        XCTAssertEqual(
            WKWebPage.decision(isMainFrame: false, url: nil, events: events), .cancel)
        XCTAssertEqual(events.loadAsked, ["https://a.test/", "https://b.test/", "https://c.test/", nil])
        XCTAssertEqual(events.frames, [true, true, false, false])
    }

    func testTheBridgeScriptComesFirstThenTheInitScriptsInEveryFrame() {
        let page = WKWebPage(setup: setup(ephemeral: true), events: events, clear: { _ in })
        let scripts = page.userScripts
        XCTAssertEqual(scripts.map(\.source), ["bridge();", "a();"])
        XCTAssertTrue(scripts.allSatisfy { $0.injectionTime == .atDocumentStart && !$0.isForMainFrameOnly })
        page.tearDown()
    }

    func testPagesCannotOpenWindowsOnTheirOwn() {
        let page = WKWebPage(setup: setup(ephemeral: true), events: events, clear: { _ in })
        XCTAssertFalse(page.javaScriptCanOpenWindowsAutomatically)
        page.tearDown()
    }

    func testCloseIsIdempotentAndClearsEphemeralDataOnce() {
        var cleared = 0
        let page = WKWebPage(setup: setup(ephemeral: true), events: events, clear: { _ in cleared += 1 })
        page.tearDown()
        page.tearDown()
        XCTAssertEqual(cleared, 1)
    }

    func testCloseNeverClearsAPersistentStore() {
        var cleared = 0
        let page = WKWebPage(setup: setup(ephemeral: false), events: events, clear: { _ in cleared += 1 })
        page.tearDown()
        XCTAssertEqual(cleared, 0)
    }

    func testTheFrameURLComesFromTheSecurityOrigin() {
        XCTAssertEqual(WebSignInBridge.originURL(scheme: "https", host: "a.test", port: 443), "https://a.test:443")
    }
}
