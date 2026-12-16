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
    var verdict = true
    func shouldLoad(url: String?, isMainFrame: Bool) -> Bool {
        loadAsked.append(url)
        return verdict
    }
    func newWindow(url: String?) {}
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
            allowedMessageOrigins: [])
    }

    func testOnlyAMainFrameTargetAsksTheCore() {
        XCTAssertEqual(WKWebPage.policy(targetFrameIsMain: true, url: "https://a.test/", events: events), .allow)
        XCTAssertEqual(events.loadAsked, ["https://a.test/"])
        events.verdict = false
        XCTAssertEqual(WKWebPage.policy(targetFrameIsMain: true, url: "https://b.test/", events: events), .cancel)
    }

    func testSubframesAndNilTargetsAreAllowedWithoutACall() {
        events.verdict = false
        events.loadAsked = []
        XCTAssertEqual(WKWebPage.policy(targetFrameIsMain: false, url: "https://a.test/", events: events), .allow)
        XCTAssertEqual(WKWebPage.policy(targetFrameIsMain: nil, url: "https://a.test/", events: events), .allow)
        XCTAssertTrue(events.loadAsked.isEmpty)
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
