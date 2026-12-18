import ParlaKit
import SwiftUI
import XCTest

@testable import Parla

private func sidebarRow(
    _ id: String, unread: Bool = false, mentions: Int32 = 0, muted: Bool = false,
    presence: SidebarPresence? = nil, liveCall: Int32? = nil, external: Bool = false
) -> SidebarRowView {
    SidebarRowView(
        key: id, id: id, label: "Row \(id)", kind: .channel, unread: unread, mentions: mentions, muted: muted,
        level: .default, presence: presence, members: 0, liveCall: liveCall, external: external,
        peer: nil)
}

private func section(
    _ key: SidebarSectionKey, collapsible: Bool = true, rows: [SidebarRowView] = [],
    more: SidebarShowMore? = nil
) -> SidebarSectionView {
    SidebarSectionView(
        key: key, title: "T", collapsed: false, collapsible: collapsible, rows: rows, more: more)
}

final class FakeWorkspaceSession: SessionProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [SidebarRequest] = []
    /// Where `sidebar` ran, for the off-main check.
    private(set) var ranOnMain: [Bool] = []
    var requests: [SidebarRequest] { lock.withLock { recorded } }
    var ends = 0
    var retries = 0
    func key() -> String { "fake/a" }
    func firstSync() -> FirstSyncView {
        FirstSyncView(
            title: "Setting up", body: "", percent: 10, percentText: "10%", steps: [], done: false,
            failedText: nil)
    }
    func sidebar(request: SidebarRequest) -> SidebarView {
        lock.withLock {
            recorded.append(request)
            ranOnMain.append(Thread.isMainThread)
        }
        return SidebarView(sections: [])
    }
    func retry() { retries += 1 }
    func pause() {}
    func resume() {}
    func end() { ends += 1 }
}

@MainActor
final class SessionModelTests: XCTestCase {
    private let session = FakeWorkspaceSession()
    private var listener: SessionListener?

    private func model() -> SessionModel {
        SessionModel(
            title: "Northwind",
            open: { self.listener = $0; return self.session },
            failureText: { _ in "failed" })
    }

    private func drain() async {
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
    }

    private func readyModel() async -> SessionModel {
        let model = model()
        listener?.onReady()
        await drain()
        await model.idle()
        return model
    }

    func testOpensInFirstSyncSeededFromTheSession() {
        let model = model()
        guard case .firstSync(let view) = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(view.title, "Setting up")
        XCTAssertNil(model.sidebar)
    }

    func testRelayDeliversOnMainFromABackgroundThread() async {
        let model = model()
        let seen = expectation(description: "main")
        let relay = listener!
        DispatchQueue.global().async {
            relay.onReady()
            DispatchQueue.main.async { seen.fulfill() }
        }
        await fulfillment(of: [seen], timeout: 2)
        await model.idle()
        guard case .ready = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(session.requests.count, 1)
    }

    func testReadyPullsTheSidebarOnce() async {
        let model = await readyModel()
        XCTAssertEqual(session.requests.count, 1)
        XCTAssertNotNil(model.sidebar)
    }

    func testOnlySidebarPresenceConversationsAndMembersPull() async {
        let model = await readyModel()
        withExtendedLifetime(model) {}
        for kind in [ChangeKind.connection, .session] {
            listener?.onChanged(kinds: [kind])
        }
        await drain()
        XCTAssertEqual(session.requests.count, 1)
        for kind in [ChangeKind.sidebar, .presence, .conversations, .members] {
            listener?.onChanged(kinds: [.connection, kind])
            await drain()
            await model.idle()
        }
        XCTAssertEqual(session.requests.count, 5)
        withExtendedLifetime(model) {}
    }

    func testChangesBeforeReadyDoNotPull() async {
        _ = model()
        listener?.onChanged(kinds: [.sidebar])
        await drain()
        XCTAssertTrue(session.requests.isEmpty)
    }

    func testCollapseTogglesOnlyCollapsibleSections() async {
        let model = await readyModel()
        model.toggle(section(.channels))
        await model.idle()
        XCTAssertEqual(session.requests.last?.collapsed, [.channels])
        model.toggle(section(.unreads, collapsible: false))
        await model.idle()
        XCTAssertEqual(session.requests.count, 2)
        model.toggle(section(.channels))
        await model.idle()
        XCTAssertEqual(session.requests.last?.collapsed, [])
    }

    func testShowMoreTogglesDirectMessagesExpansion() async {
        let model = await readyModel()
        let more = SidebarShowMore(hidden: 2, expanded: false, label: "Show more (2)")
        model.showMore(section(.directMessages, more: more))
        await model.idle()
        XCTAssertEqual(session.requests.last?.dmsExpanded, true)
        model.showMore(section(.directMessages, more: more))
        await model.idle()
        XCTAssertEqual(session.requests.last?.dmsExpanded, false)
    }

    func testSelectSetsSelectedAndPinsAnUnreadRow() async {
        let model = await readyModel()
        model.select(sidebarRow("a", unread: true))
        await model.idle()
        XCTAssertEqual(session.requests.last?.selected, "a")
        XCTAssertEqual(session.requests.last?.pinned, "a")
        model.select(sidebarRow("b"))
        await model.idle()
        XCTAssertEqual(session.requests.last?.selected, "b")
        XCTAssertNil(session.requests.last?.pinned)
    }

    func testLeaveEndsOnceAndDropsLaterCallbacks() async {
        let model = await readyModel()
        model.leave()
        model.leave()
        XCTAssertEqual(session.ends, 1)
        listener?.onChanged(kinds: [.sidebar])
        await drain()
        await model.idle()
        XCTAssertEqual(session.requests.count, 1)
    }

    func testSidebarIsPulledOffTheMainThread() async {
        _ = await readyModel()
        XCTAssertEqual(session.ranOnMain, [false])
    }

    func testPullsPublishInOrder() async {
        let model = await readyModel()
        model.select(sidebarRow("a"))
        model.select(sidebarRow("b"))
        await model.idle()
        XCTAssertEqual(session.requests.map(\.selected), [nil, "a", "b"])
    }

    func testFailureFromTheSessionShowsAndRetryForwards() async {
        let model = model()
        listener?.onFailed(failure: SessionFailure(text: "No network", expired: false, canRetry: true))
        await drain()
        guard case .failed(let failure) = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(failure.text, "No network")
        model.retry()
        XCTAssertEqual(session.retries, 1)
    }

    func testOpenFailureShowsTheCoreText() {
        struct Boom: Error {}
        let model = SessionModel(title: "x", open: { _ in throw Boom() }, failureText: { _ in "core text" })
        guard case .failed(let failure) = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(failure.text, "core text")
    }

    func testAccessibilityTextComesFromTheCatalog() {
        let strings = Strings { id, args in "\(id)\(args["count"].map { ":\($0)" } ?? "")" }
        let text = SidebarRowText.accessibility(
            sidebarRow("a", unread: true, mentions: 2, muted: true, presence: .away, liveCall: 3, external: true),
            strings: strings)
        XCTAssertEqual(
            text,
            "Row a, mobile-sidebar-unread, mobile-sidebar-mentions:2, mobile-sidebar-muted, "
                + "mobile-sidebar-presence-away, mobile-sidebar-live-call:3, mobile-sidebar-external")
    }

    func testFixtureHasOneConversationInTwoSectionsWithUniqueKeys() async throws {
        let model = SidebarFixture.model(strings: Strings { id, _ in id })
        await model.idle()
        let rows = try XCTUnwrap(model.sidebar).sections.flatMap(\.rows)
        let twice = Dictionary(grouping: rows, by: \.id).filter { $0.value.count > 1 }
        XCTAssertEqual(twice.keys.sorted(), ["general"])
        XCTAssertEqual(Set(rows.map(\.key)).count, rows.count)
    }

    func testFixtureRendersEveryRowVariant() async throws {
        let strings = Strings { id, _ in id }
        let model = SidebarFixture.model(strings: strings)
        await model.idle()
        let view = try XCTUnwrap(model.sidebar)
        let rows = view.sections.flatMap(\.rows)
        XCTAssertTrue(rows.contains { $0.unread } && rows.contains { $0.mentions > 0 })
        XCTAssertTrue(rows.contains { $0.muted } && rows.contains { $0.liveCall != nil })
        XCTAssertTrue(rows.contains { $0.external })
        XCTAssertTrue(rows.contains { $0.presence == .active } && rows.contains { $0.presence == .away })
        let host = UIHostingController(rootView: NavigationStack { SidebarScreen(strings: strings, model: model) })
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = host
        window.makeKeyAndVisible()
        host.view.layoutIfNeeded()
        let size = host.sizeThatFits(in: CGSize(width: 390, height: 844))
        XCTAssertGreaterThan(size.height, 0)
        let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        XCTAssertGreaterThan(image.size.width, 0)
    }

    func testStartRouteParsesSidebar() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "sidebar"]), .sidebar)
    }
}
