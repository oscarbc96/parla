import ParlaKit
import SwiftUI
import XCTest

@testable import Parla

private func sidebarRow(
    _ id: String, unread: Bool = false, mentions: Int32 = 0, muted: Bool = false,
    presence: SidebarPresence? = nil, liveCall: Int32? = nil, external: Bool = false,
    status: SidebarStatus? = nil
) -> SidebarRowView {
    SidebarRowView(
        key: id, id: id, label: "Row \(id)", kind: .channel, unread: unread, mentions: mentions, muted: muted,
        level: .default, presence: presence, members: 0, liveCall: liveCall, external: external,
        peer: nil, status: status, accessibilityLabel: "Row \(id), channel")
}

private func section(
    _ key: SidebarSectionKey, collapsible: Bool = true, rows: [SidebarRowView] = [],
    more: SidebarShowMore? = nil
) -> SidebarSectionView {
    SidebarSectionView(
        key: key, title: "T", collapsed: false, collapsible: collapsible, rows: rows, more: more)
}

/// What the listener of a fake open ended up as; read from the test's thread.
final class ListenerBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: SessionListener?
    private var main: Bool?
    var listener: SessionListener? { lock.withLock { stored } }
    /// Whether `open` ran on the main thread.
    var openedOnMain: Bool? { lock.withLock { main } }
    func record(_ listener: SessionListener) {
        lock.withLock {
            stored = listener
            main = Thread.isMainThread
        }
    }
}

final class FakeWorkspaceSession: SessionProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [SidebarRequest] = []
    private var inFlight = 0
    private(set) var maxInFlight = 0
    private(set) var ranOnMain: [Bool] = []
    private(set) var selects: [String] = []
    /// The rows that are unread: the core's pin rule needs to know.
    var unreadIds: Set<String> = ["a"]
    /// When set, a `sidebar` call signals `entered` and waits for `gate`.
    var blocking = false
    let entered = DispatchSemaphore(value: 0)
    let gate = DispatchSemaphore(value: 0)
    var requests: [SidebarRequest] { lock.withLock { recorded } }
    private(set) var ends = 0
    private(set) var retries = 0
    private(set) var pauses = 0
    private(set) var resumes = 0
    private var calls = 0

    func key() -> String { "fake/a" }
    func firstSync() -> FirstSyncView {
        FirstSyncView(
            title: "Setting up", body: "", percent: 10, percentText: "10%", steps: [], done: false,
            failedText: nil)
    }

    /// A view that depends on the request: the title says what it was asked.
    func sidebar(request: SidebarRequest) -> SidebarView {
        let (block, n): (Bool, Int) = lock.withLock {
            recorded.append(request)
            ranOnMain.append(Thread.isMainThread)
            inFlight += 1
            maxInFlight = max(maxInFlight, inFlight)
            calls += 1
            return (blocking, calls)
        }
        if block {
            entered.signal()
            gate.wait()
        }
        lock.withLock { inFlight -= 1 }
        let title =
            "\(request.selected ?? "-")|\(request.pinned ?? "-")|\(request.collapsed.count)|\(request.dmsExpanded)|\(n)"
        return SidebarView(sections: [section(.channels, rows: [], more: nil).with(title: title)])
    }

    /// The core's rule: what is shown changes nothing; an unread row is pinned.
    func select(request: SidebarRequest, id: String) -> SidebarRequest {
        lock.withLock { selects.append(id) }
        guard request.selected != id else { return request }
        var next = request
        next.selected = id
        next.pinned = unreadIds.contains(id) ? id : nil
        return next
    }

    /// Resolves once a blocked `sidebar` call is running.
    func waitUntilEntered() async {
        await withCheckedContinuation { c in
            DispatchQueue.global().async {
                self.entered.wait()
                c.resume()
            }
        }
    }

    func retry() { lock.withLock { retries += 1 } }
    func pause() { lock.withLock { pauses += 1 } }
    func resume() { lock.withLock { resumes += 1 } }
    func end() { lock.withLock { ends += 1 } }
}

extension SidebarSectionView {
    fileprivate func with(title: String) -> SidebarSectionView {
        SidebarSectionView(
            key: key, title: title, collapsed: collapsed, collapsible: collapsible, rows: rows, more: more)
    }
}

@MainActor
final class SessionModelTests: XCTestCase {
    private let session = FakeWorkspaceSession()
    private let box = ListenerBox()

    private func model(open: (@Sendable (SessionListener) throws -> SessionProtocol)? = nil) -> SessionModel {
        let session = session
        let box = box
        return SessionModel(
            title: "Northwind",
            open: open ?? { box.record($0); return session },
            failureText: { _ in "failed" })
    }

    private func drain() async {
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
    }

    private func openedModel() async -> SessionModel {
        let model = model()
        await model.opened()
        return model
    }

    private func readyModel() async -> SessionModel {
        let model = await openedModel()
        box.listener?.onReady()
        await drain()
        await model.idle()
        return model
    }

    private var title: (SessionModel) -> String? { { $0.sidebar?.sections.first?.title } }

    // MARK: Opening

    func testOpensOffTheMainThreadSeededFromTheSession() async {
        let model = model()
        guard case .opening = model.phase else { return XCTFail("phase") }
        await model.opened()
        XCTAssertEqual(box.openedOnMain, false)
        guard case .firstSync(let view) = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(view.title, "Setting up")
        XCTAssertNil(model.sidebar)
    }

    func testOpenFailureShowsTheCoreText() async {
        struct Boom: Error {}
        let model = SessionModel(title: "x", open: { _ in throw Boom() }, failureText: { _ in "core text" })
        await model.opened()
        guard case .failed(let failure) = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(failure.text, "core text")
    }

    func testReadyBeforeTheSessionIsBoundStillPulls() async {
        let session = session
        let model = SessionModel(
            title: "x", open: { $0.onReady(); return session }, failureText: { _ in "" })
        await model.opened()
        await drain()
        await model.idle()
        XCTAssertNotNil(model.sidebar)
    }

    func testRelayDeliversOnMainFromABackgroundThread() async {
        let model = await openedModel()
        let seen = expectation(description: "main")
        let relay = box.listener!
        DispatchQueue.global().async {
            relay.onReady()
            DispatchQueue.main.async { seen.fulfill() }
        }
        await fulfillment(of: [seen], timeout: 2)
        await model.idle()
        guard case .ready = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(session.requests.count, 1)
    }

    // MARK: Pulling

    func testReadyPullsTheSidebarOnceOffTheMainThread() async {
        let model = await readyModel()
        XCTAssertEqual(session.requests.count, 1)
        XCTAssertNotNil(model.sidebar)
        XCTAssertEqual(session.ranOnMain, [false])
    }

    func testOnlyAffectingChangesPull() async {
        let model = await readyModel()
        for kind in [ChangeKind.connection, .session] {
            box.listener?.onChanged(kinds: [kind])
        }
        await drain()
        await model.idle()
        XCTAssertEqual(session.requests.count, 1)
        for kind in [ChangeKind.sidebar, .presence, .conversations, .members] {
            box.listener?.onChanged(kinds: [.connection, kind])
            await drain()
            await model.idle()
        }
        XCTAssertEqual(session.requests.count, 5)
    }

    func testChangesBeforeReadyDoNotPull() async {
        let model = await openedModel()
        box.listener?.onChanged(kinds: [.sidebar])
        await drain()
        await model.idle()
        XCTAssertTrue(session.requests.isEmpty)
    }

    func testSidebarMatchesTheLatestRequestAndPullsCoalesce() async throws {
        session.blocking = true
        let model = model()
        await model.opened()
        box.listener?.onReady()
        await drain()
        await session.waitUntilEntered()
        // The first pull is in flight; four more asks arrive meanwhile.
        model.select(sidebarRow("a", unread: true))
        model.toggle(section(.channels))
        model.showMore(section(.directMessages, more: SidebarShowMore(hidden: 1, expanded: false, label: "")))
        model.toggle(section(.starred))
        session.blocking = false
        session.gate.signal()
        await model.idle()
        XCTAssertEqual(session.maxInFlight, 1)
        // One pull for ready, one for everything asked meanwhile (plus the select).
        XCTAssertEqual(session.requests.count, 2)
        let last = try XCTUnwrap(session.requests.last)
        XCTAssertEqual(last.selected, "a")
        XCTAssertEqual(last.pinned, "a")
        XCTAssertEqual(last.collapsed, [.channels, .starred])
        XCTAssertTrue(last.dmsExpanded)
        XCTAssertEqual(title(model), "a|a|2|true|2")
        XCTAssertEqual(model.request.selected, "a")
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

    func testAnySectionsShowMoreTogglesDirectMessagesExpansion() async {
        let model = await readyModel()
        let more = SidebarShowMore(hidden: 2, expanded: false, label: "Show more (2)")
        model.showMore(section(.channels, more: more))
        await model.idle()
        XCTAssertEqual(session.requests.last?.dmsExpanded, true)
        model.showMore(section(.directMessages, more: more))
        await model.idle()
        XCTAssertEqual(session.requests.last?.dmsExpanded, false)
        model.showMore(section(.starred))
        await model.idle()
        XCTAssertEqual(session.requests.count, 3)
    }

    // MARK: Selecting (the core's rule)

    func testSelectAsksTheCoreForTheRequest() async {
        let model = await readyModel()
        model.select(sidebarRow("a", unread: true))
        await model.idle()
        XCTAssertEqual(session.selects, ["a"])
        XCTAssertEqual(model.request.selected, "a")
        XCTAssertEqual(model.request.pinned, "a")
        model.select(sidebarRow("b"))
        await model.idle()
        XCTAssertEqual(session.requests.last?.selected, "b")
        XCTAssertNil(session.requests.last?.pinned)
    }

    func testReSelectingThePinnedRowKeepsItPinned() async {
        let model = await readyModel()
        model.select(sidebarRow("a", unread: true))
        await model.idle()
        // The row now reads as read, as it does once open; tapping it again is the core's no-op.
        model.select(sidebarRow("a", unread: false))
        await model.idle()
        XCTAssertEqual(model.request.selected, "a")
        XCTAssertEqual(model.request.pinned, "a")
        XCTAssertEqual(session.requests.last?.pinned, "a")
    }

    // MARK: Failures

    func testFailureBeforeReadyShowsTheFailureScreenAndRetryForwards() async {
        let model = await openedModel()
        box.listener?.onFailed(failure: SessionFailure(text: "No network", expired: false, canRetry: true))
        await drain()
        guard case .failed(let failure) = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(failure.text, "No network")
        XCTAssertNil(model.banner)
        model.retry()
        XCTAssertEqual(session.retries, 1)
    }

    func testFailureAfterReadyIsABannerAndTheSidebarStays() async {
        let model = await readyModel()
        let before = title(model)
        box.listener?.onFailed(failure: SessionFailure(text: "Offline", expired: false, canRetry: true))
        await drain()
        guard case .ready = model.phase else { return XCTFail("a failure must not replace the sidebar") }
        XCTAssertEqual(model.banner?.text, "Offline")
        XCTAssertEqual(title(model), before)
        // It keeps pulling: a change still updates the sidebar.
        box.listener?.onChanged(kinds: [.sidebar])
        await drain()
        await model.idle()
        XCTAssertEqual(session.requests.count, 2)
        XCTAssertNotEqual(title(model), before)
        XCTAssertEqual(model.banner?.text, "Offline")
        model.retry()
        XCTAssertNil(model.banner)
    }

    func testAFirstSyncCallbackAfterReadyDoesNotReplaceTheSidebar() async {
        let model = await readyModel()
        box.listener?.onFirstSync(view: session.firstSync())
        await drain()
        guard case .ready = model.phase else { return XCTFail("phase") }
        XCTAssertNotNil(model.sidebar)
    }

    func testExpiredBeforeReadyIsAFailureThatNeedsSigningInAgain() async {
        let model = await openedModel()
        box.listener?.onFailed(failure: SessionFailure(text: "Expired", expired: true, canRetry: false))
        await drain()
        guard case .failed(let failure) = model.phase else { return XCTFail("phase") }
        XCTAssertTrue(failure.expired)
    }

    func testExpiredAfterReadyIsABannerThatNeedsSigningInAgain() async {
        let model = await readyModel()
        box.listener?.onFailed(failure: SessionFailure(text: "Expired", expired: true, canRetry: false))
        await drain()
        guard case .ready = model.phase else { return XCTFail("phase") }
        XCTAssertEqual(model.banner?.expired, true)
        XCTAssertNotNil(model.sidebar)
    }

    // MARK: Leaving, pausing

    func testLeaveEndsOnceAndDropsLaterCallbacks() async {
        let model = await readyModel()
        model.leave()
        model.leave()
        XCTAssertEqual(session.ends, 1)
        box.listener?.onChanged(kinds: [.sidebar])
        await drain()
        await model.idle()
        XCTAssertEqual(session.requests.count, 1)
    }

    func testLeaveWhileAPullIsInFlightPublishesNothing() async {
        session.blocking = true
        let model = model()
        await model.opened()
        box.listener?.onReady()
        await drain()
        await session.waitUntilEntered()
        model.leave()
        session.blocking = false
        session.gate.signal()
        await model.idle()
        XCTAssertNil(model.sidebar)
        XCTAssertEqual(session.ends, 1)
        XCTAssertEqual(session.requests.count, 1)
    }

    func testLeaveBeforeTheSessionIsBoundEndsItWhenItArrives() async {
        let model = model()
        model.leave()
        await model.opened()
        XCTAssertEqual(session.ends, 1)
    }

    func testPauseAndResumeForwardAndOnePendingBeforeBindingIsKept() async {
        let early = model()
        early.pause()
        await early.opened()
        XCTAssertEqual(session.pauses, 1)
        early.resume()
        XCTAssertEqual(session.resumes, 1)
        early.leave()
        early.pause()
        early.resume()
        XCTAssertEqual(session.pauses, 1)
        XCTAssertEqual(session.resumes, 1)
    }

    // MARK: Routing

    private func entry(_ key: String, _ status: WorkspaceStatus) -> WorkspaceEntry {
        WorkspaceEntry(key: key, provider: "p", name: key, org: nil, initials: "X", status: status)
    }

    func testTheAddedWorkspaceOpensNotTheFirstReadyOne() {
        let entries = [entry("p/1", .ready), entry("p/2", .ready), entry("p/3", .expired)]
        XCTAssertEqual(SessionEnvironment.pick(entries, keys: ["p/2"])?.key, "p/2")
        XCTAssertEqual(SessionEnvironment.pick(entries, keys: ["p/3", "p/2"])?.key, "p/2")
        XCTAssertNil(SessionEnvironment.pick(entries, keys: ["p/3"]))
        XCTAssertNil(SessionEnvironment.pick(entries, keys: ["p/9"]))
        XCTAssertNil(SessionEnvironment.pick(entries, keys: []))
    }

    func testSessionsThatLeaveTheRouteStackEnd() {
        let a = model(), b = model()
        let path: [Route] = [.service, .session(b)]
        XCTAssertEqual(RootView.sessions(in: path), [b])
        XCTAssertEqual(RootView.removed([a, b], from: path), [a])
        XCTAssertEqual(RootView.removed([a, b], from: []), [a, b])
        XCTAssertTrue(RootView.removed([b], from: path).isEmpty)
    }

    func testSidebarAffectedKindsComeFromTheCore() {
        XCTAssertFalse(sidebarAffected(kinds: [.connection, .session]))
        for kind in [ChangeKind.sidebar, .presence, .conversations, .members] {
            XCTAssertTrue(sidebarAffected(kinds: [.connection, kind]))
        }
    }

    func testStartRouteParsesSidebar() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "sidebar"]), .sidebar)
    }

    // MARK: Rows

    func testStatusReadsAsEmojiThenText() {
        XCTAssertEqual(
            SidebarRowText.status(SidebarStatus(glyph: "X", text: "Out", label: "Out", expires: nil)), "X Out")
        XCTAssertEqual(
            SidebarRowText.status(SidebarStatus(glyph: "X", text: nil, label: "X", expires: nil)), "X")
    }

    // MARK: The fixture, through the model

    private func fixtureModel() async -> SessionModel {
        let model = SidebarFixture.model(strings: Strings { id, _ in id })
        await model.opened()
        await drain()
        await model.idle()
        return model
    }

    func testFixtureFoldsAndShowsMoreThroughTheModel() async throws {
        let model = await fixtureModel()
        func rows(_ key: SidebarSectionKey) throws -> [SidebarRowView] {
            try XCTUnwrap(model.sidebar?.sections.first { $0.key == key }).rows
        }
        let starred = try XCTUnwrap(model.sidebar?.sections.first { $0.key == .starred })
        XCTAssertEqual(try rows(.starred).count, 1)
        model.toggle(starred)
        await model.idle()
        XCTAssertEqual(try rows(.starred).count, 0)
        let more = try XCTUnwrap(model.sidebar?.sections.first { $0.key == .directMessages })
        let before = try rows(.directMessages).count
        model.showMore(more)
        await model.idle()
        XCTAssertEqual(try rows(.directMessages).count, before + 1)
        let label = try XCTUnwrap(model.sidebar?.sections.first { $0.key == .directMessages }?.more?.label)
        XCTAssertEqual(label, "sidebar-show-fewer")
    }

    func testFixturePinsTheUnreadRowItOpens() async throws {
        let model = await fixtureModel()
        let unread = try XCTUnwrap(model.sidebar?.sections.first?.rows.first)
        model.select(unread)
        await model.idle()
        XCTAssertEqual(model.request.selected, unread.id)
        XCTAssertEqual(model.request.pinned, unread.id)
    }

    /// Pixels of a view drawn at a fixed width, off screen.
    private func pixels<V: View>(_ view: V) throws -> (size: CGSize, distinct: Int) {
        let renderer = ImageRenderer(content: view.frame(width: 390).background(Color.white))
        renderer.scale = 1
        let image = try XCTUnwrap(renderer.uiImage)
        let cg = try XCTUnwrap(image.cgImage)
        let data = try XCTUnwrap(cg.dataProvider?.data as Data?)
        var seen = Set<[UInt8]>()
        for offset in stride(from: 0, to: data.count - 4, by: 4) {
            seen.insert(Array(data[offset..<offset + 4]))
            if seen.count > 8 { break }
        }
        return (image.size, seen.count)
    }

    func testRowsWithStatusAndBannerDraw() async throws {
        let model = await fixtureModel()
        let rows = try XCTUnwrap(model.sidebar).sections.flatMap(\.rows)
        let withStatus = try XCTUnwrap(rows.first { $0.status != nil })
        let row = try pixels(SidebarRow(row: withStatus, selected: false) {})
        XCTAssertGreaterThanOrEqual(row.size.height, ParlaTokens.mobileTapTarget)
        XCTAssertGreaterThan(row.distinct, 2, "the row drew nothing")
        let banner = try pixels(
            FailureBanner(
                strings: Strings { id, _ in id },
                failure: SessionFailure(text: "Offline", expired: true, canRetry: false),
                retry: {}, signInAgain: {}))
        XCTAssertGreaterThan(banner.distinct, 2, "the banner drew nothing")
    }

    func testSidebarScreenBuildsOverTheFixture() async throws {
        let model = await fixtureModel()
        let host = UIHostingController(
            rootView: NavigationStack { SidebarScreen(strings: Strings { id, _ in id }, model: model) })
        host.view.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        host.view.layoutIfNeeded()
        XCTAssertGreaterThan(host.sizeThatFits(in: CGSize(width: 390, height: 844)).height, 0)
        XCTAssertNotNil(model.sidebar)
    }
}
