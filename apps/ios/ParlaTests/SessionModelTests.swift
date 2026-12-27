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
    /// The rows the sidebar view carries (one channels section).
    var sidebarRows: [SidebarRowView] = []
    /// The rows that are unread: the core's pin rule needs to know.
    var unreadIds: Set<String> = ["a"]
    /// When set, a `sidebar` call signals `entered` and waits for `gate`.
    var blocking = false
    let entered = DispatchSemaphore(value: 0)
    let gate = DispatchSemaphore(value: 0)
    var requests: [SidebarRequest] { lock.withLock { recorded } }
    /// The `nextExpiry` the nth view carries (1-based call number); none otherwise.
    var expiries: [Int: Int64] = [:]
    private(set) var ends = 0
    private(set) var retries = 0
    private(set) var pauses = 0
    private(set) var resumes = 0
    private var calls = 0

    func key() -> String { "fake/a" }
    func firstSync() -> FirstSyncView {
        FirstSyncView(
            title: "Setting up", body: "", percent: 10, percentText: "10%", steps: [], phase: .syncing, done: false,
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
        return SidebarView(
            sections: [section(.channels, rows: sidebarRows, more: nil).with(title: title)],
            nextExpiry: expiries[n])
    }

    func nextUnread(request: SidebarRequest) -> String? { fatalError("unused") }
    func prevUnread(request: SidebarRequest) -> String? { fatalError("unused") }
    func adjacentConversation(request: SidebarRequest, forward: Bool) -> String? { fatalError("unused") }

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
    func watchVisible(conversationIds: [String]) {}

    // The conversation calls, recorded in order as short words ("open C1", "focus C1 true", "blur").
    private var recordedCalls: [String] = []
    private var timelineRequests: [TimelineRequest] = []
    private var timelineRanOnMain: [Bool] = []
    /// Scripts the nth timeline call (1-based); the default is an empty view of the asked conversation.
    var timelineScript: [Int: ParlaKit.TimelineView] = [:]
    /// When set, a `timeline` call signals `timelineEntered` and waits for `timelineGate`.
    var timelineBlocking = false
    let timelineEntered = DispatchSemaphore(value: 0)
    let timelineGate = DispatchSemaphore(value: 0)
    private var timelineCalls = 0
    private var timelineInFlight = 0
    private(set) var timelineMaxInFlight = 0
    var log: [String] { lock.withLock { recordedCalls } }
    /// `log` without the composer calls (the conversation tests that predate the composer).
    var conversationLog: [String] {
        let composerWords = ["composer ", "draft ", "leave-composer ", "send ", "retry-send ", "discard-send ", "open-thread ", "close-thread ", "focus-thread ", "retry-thread ", "thread ", "open-profile ", "close-profile ", "retry-profile ", "profile ", "message-person "]
        return log.filter { call in !composerWords.contains { call.hasPrefix($0) } }
    }
    var timelineAsks: [TimelineRequest] { lock.withLock { timelineRequests } }
    var timelineOnMain: [Bool] { lock.withLock { timelineRanOnMain } }

    func open(conversation: String) { lock.withLock { recordedCalls.append("open \(conversation)") } }
    func focus(conversation: String, atBottom: Bool) {
        lock.withLock { recordedCalls.append("focus \(conversation) \(atBottom)") }
    }
    func blur() { lock.withLock { recordedCalls.append("blur") } }
    func focusMessage(conversation: String, ts: String) {
        lock.withLock { recordedCalls.append("jump \(conversation) \(ts)") }
    }
    func openThread(conversation: String, root: String, reply: String?) {
        lock.withLock { recordedCalls.append("open-thread \(conversation) \(root) \(reply ?? "-")") }
    }
    func closeThread(conversation: String, root: String) {
        lock.withLock { recordedCalls.append("close-thread \(conversation) \(root)") }
    }
    func focusThread(conversation: String, root: String, atBottom: Bool) {
        lock.withLock { recordedCalls.append("focus-thread \(conversation) \(root) \(atBottom)") }
    }
    func retryThread(conversation: String, root: String) {
        lock.withLock { recordedCalls.append("retry-thread \(conversation) \(root)") }
    }
    func openProfile(user: String) { lock.withLock { recordedCalls.append("open-profile \(user)") } }
    func closeProfile(user: String) { lock.withLock { recordedCalls.append("close-profile \(user)") } }
    func retryProfile(user: String) { lock.withLock { recordedCalls.append("retry-profile \(user)") } }
    /// Scripts the nth profile call (1-based); the default is a loaded profile of the asked person.
    var profileScript: [Int: ParlaKit.ProfileView] = [:]
    private var profileCalls = 0
    private var profileRequests: [ProfileRequest] = []
    var profileAsks: [ProfileRequest] { lock.withLock { profileRequests } }
    func profile(request: ProfileRequest) -> ParlaKit.ProfileView {
        let n = lock.withLock { () -> Int in
            recordedCalls.append("profile \(request.user)")
            profileRequests.append(request)
            profileCalls += 1
            return profileCalls
        }
        // A held call (the nth) waits here, so a view can land late.
        lock.withLock { profileGate[n] }?.wait()
        return lock.withLock { profileScript[n] } ?? sampleProfile(name: request.user)
    }
    /// Makes the nth profile call wait until the test signals the semaphore.
    var profileGate: [Int: DispatchSemaphore] = [:]
    /// Makes `messagePerson` wait until the test signals the semaphore.
    var messageGate: DispatchSemaphore?
    /// What `messagePerson` answers.
    var messageOutcome = MessageOutcome.pending
    func messagePerson(user: String) -> MessageOutcome {
        messageGate?.wait()
        return lock.withLock {
            recordedCalls.append("message-person \(user)")
            return messageOutcome
        }
    }
    /// Scripts the nth thread call (1-based); the default is an empty view titled "Thread".
    var threadScript: [Int: ParlaKit.ThreadView] = [:]
    private var threadCalls = 0
    private var threadRequests: [ThreadRequest] = []
    var threadAsks: [ThreadRequest] { lock.withLock { threadRequests } }
    func thread(request: ThreadRequest) -> ParlaKit.ThreadView {
        let n = lock.withLock { () -> Int in
            recordedCalls.append("thread \(request.conversation) \(request.root)")
            threadRequests.append(request)
            threadCalls += 1
            return threadCalls
        }
        return lock.withLock { threadScript[n] }
            ?? ParlaKit.ThreadView(root: nil, top: .none, items: [], scrollTo: nil, title: "Thread", refreshAt: nil, live: true)
    }
    /// What `header` answers.
    var headerValue: ConversationHeader?
    func header(conversation: String) -> ConversationHeader? { lock.withLock { headerValue } }
    func loadOlder(conversation: String) { lock.withLock { recordedCalls.append("older \(conversation)") } }
    func retryHistory(conversation: String) { lock.withLock { recordedCalls.append("retry \(conversation)") } }
    func timeline(request: TimelineRequest) -> ParlaKit.TimelineView {
        let (block, n): (Bool, Int) = lock.withLock {
            timelineRequests.append(request)
            timelineRanOnMain.append(Thread.isMainThread)
            timelineInFlight += 1
            timelineMaxInFlight = max(timelineMaxInFlight, timelineInFlight)
            timelineCalls += 1
            return (timelineBlocking, timelineCalls)
        }
        if block {
            timelineEntered.signal()
            timelineGate.wait()
        }
        lock.withLock { timelineInFlight -= 1 }
        return lock.withLock { timelineScript[n] }
            ?? ParlaKit.TimelineView(conversation: request.conversation, top: .none, items: [], live: true, refreshAt: nil, scrollTo: nil)
    }

    func waitUntilTimelineEntered() async {
        await withCheckedContinuation { c in
            DispatchQueue.global().async {
                self.timelineEntered.wait()
                c.resume()
            }
        }
    }

    // The composer calls, recorded in `log`: "composer C1", "draft C1 hi", "leave-composer C1",
    // "send C1 hi false", "retry-send x", "discard-send x".
    /// What `composer` answers.
    var composerView = ComposerView(draft: "", placeholder: "Message #general", canSend: false, alsoSendLabel: nil)
    /// What `setDraft` answers for a text; the default can send any non-empty text.
    var draftState: @Sendable (String) -> ComposerState = { ComposerState(canSend: !$0.isEmpty) }
    /// What `send` answers.
    var sendOutcome = SendOutcome.sent(clientId: "k1")
    /// When set, a `send` call signals `sendEntered` and waits for `sendGate`.
    var sendBlocking = false
    let sendEntered = DispatchSemaphore(value: 0)
    let sendGate = DispatchSemaphore(value: 0)

    private var composerRequests: [ComposerRequest] = []
    var composerAsks: [ComposerRequest] { lock.withLock { composerRequests } }
    func composer(request: ComposerRequest) -> ComposerView {
        lock.withLock {
            composerRequests.append(request)
            recordedCalls.append("composer \(request.conversation)")
            return composerView
        }
    }
    func setDraft(request: ComposerRequest, text: String) -> ComposerState {
        let answer = lock.withLock { () -> @Sendable (String) -> ComposerState in
            recordedCalls.append("draft \(request.conversation) \(text)")
            return draftState
        }
        return answer(text)
    }
    func leaveComposer(request: ComposerRequest) {
        lock.withLock { recordedCalls.append("leave-composer \(request.conversation)") }
    }
    func send(request: ComposerRequest, text: String, broadcast: Bool) -> SendOutcome {
        let (block, outcome) = lock.withLock { () -> (Bool, SendOutcome) in
            recordedCalls.append("send \(request.conversation) \(text) \(broadcast)")
            return (sendBlocking, sendOutcome)
        }
        if block {
            sendEntered.signal()
            sendGate.wait()
        }
        return outcome
    }
    func retrySend(clientId: String) { lock.withLock { recordedCalls.append("retry-send \(clientId)") } }
    func discardSend(clientId: String) { lock.withLock { recordedCalls.append("discard-send \(clientId)") } }

    func waitUntilSendEntered() async {
        await withCheckedContinuation { c in
            DispatchQueue.global().async {
                self.sendEntered.wait()
                c.resume()
            }
        }
    }
}

/// A wait the test releases by hand: records each requested duration, and
/// whether it was cancelled before it ended.
final class FakeSleeper: @unchecked Sendable {
    private let lock = NSLock()
    private var pending: [Int: CheckedContinuation<Void, Error>] = [:]
    private var next = 0
    private(set) var waits: [Duration] = []
    private(set) var cancelled = 0

    func sleep(_ duration: Duration) async throws {
        let id = lock.withLock { () -> Int in
            next += 1
            waits.append(duration)
            return next
        }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { c in
                // Cancelled before it got here: end at once (the handler already ran).
                let gone = lock.withLock { () -> Bool in
                    if Task.isCancelled { return true }
                    pending[id] = c
                    return false
                }
                if gone { c.resume(throwing: CancellationError()) }
            }
        } onCancel: {
            let c = lock.withLock { () -> CheckedContinuation<Void, Error>? in
                cancelled += 1
                return pending.removeValue(forKey: id)
            }
            c?.resume(throwing: CancellationError())
        }
    }

    /// Ends the oldest wait still pending, as if its time came.
    func fire() {
        let c = lock.withLock { () -> CheckedContinuation<Void, Error>? in
            guard let id = pending.keys.min() else { return nil }
            return pending.removeValue(forKey: id)
        }
        c?.resume()
    }

    var stillPending: Int { lock.withLock { pending.count } }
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

    private let sleeper = FakeSleeper()
    private var fixtureEnvironment: SessionEnvironment?
    /// The clock the expiry reads: unix second 1,000,000.
    private let clock: @Sendable () -> Date = { Date(timeIntervalSince1970: 1_000_000) }

    private func model(open: (@Sendable (SessionListener) throws -> SessionProtocol)? = nil) -> SessionModel {
        let session = session
        let box = box
        let sleeper = sleeper
        return SessionModel(
            title: "Northwind",
            open: open ?? { box.record($0); return session },
            failureText: { _ in "failed" },
            now: clock,
            sleep: { try await sleeper.sleep($0) })
    }

    /// Waits (main actor yields) until `condition` holds.
    private func until(_ what: String, _ condition: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(5)
        while !condition() && ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertTrue(condition(), what)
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

    // MARK: Selecting by id

    func testSelectingAConversationByIdAsksTheCore() async {
        let model = await readyModel()
        model.select(id: "b")
        await model.idle()
        XCTAssertEqual(session.selects, ["b"])
        XCTAssertEqual(model.request.selected, "b")
    }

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

    func testFailureAfterReadyDismissesTheOpenConversationOnly() async {
        let model = await readyModel()
        var dismissed = 0
        model.dismissConversation = { dismissed += 1 }
        box.listener?.onFailed(failure: SessionFailure(text: "Offline", expired: false, canRetry: true))
        await drain()
        XCTAssertEqual(dismissed, 1)
        XCTAssertEqual(model.banner?.text, "Offline")
    }

    func testFailureBeforeReadyDoesNotDismissAnything() async {
        let model = await openedModel()
        var dismissed = 0
        model.dismissConversation = { dismissed += 1 }
        box.listener?.onFailed(failure: SessionFailure(text: "No network", expired: false, canRetry: true))
        await drain()
        XCTAssertEqual(dismissed, 0)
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

    // MARK: Status expiry

    func testTheEarliestExpiryRePullsOnceAtItsDeadline() async {
        session.expiries = [1: 1_000_060]
        let model = await readyModel()
        await until("the wait started") { self.sleeper.waits.count == 1 }
        XCTAssertEqual(sleeper.waits, [.seconds(60)])
        XCTAssertEqual(session.requests.count, 1)
        sleeper.fire()
        await until("the re-pull ran") { self.session.requests.count == 2 }
        await model.idle()
        // That view ends nothing: no second wait, no loop.
        await drain()
        XCTAssertEqual(sleeper.waits.count, 1)
        XCTAssertEqual(session.requests.count, 2)
    }

    func testAPullReplacesThePendingExpiry() async {
        session.expiries = [1: 1_000_060, 2: 1_000_120]
        let model = await readyModel()
        await until("the first wait") { self.sleeper.waits.count == 1 }
        model.showMore(SidebarSectionView(
            key: .directMessages, title: "", collapsed: false, collapsible: true, rows: [],
            more: SidebarShowMore(hidden: 1, expanded: false, label: "")))
        await model.idle()
        await until("the second wait") { self.sleeper.waits.count == 2 }
        XCTAssertEqual(sleeper.waits, [.seconds(60), .seconds(120)])
        XCTAssertEqual(sleeper.cancelled, 1, "the first wait was replaced")
        XCTAssertEqual(sleeper.stillPending, 1)
        sleeper.fire()
        await until("one re-pull") { self.session.requests.count == 3 }
        XCTAssertEqual(sleeper.waits.count, 2)
    }

    func testPauseDropsTheWaitAndResumePullsAgain() async {
        session.expiries = [1: 1_000_060]
        let model = await readyModel()
        await until("the wait started") { self.sleeper.waits.count == 1 }
        model.pause()
        await until("the wait was cancelled") { self.sleeper.cancelled == 1 }
        XCTAssertEqual(session.requests.count, 1)
        model.resume()
        await model.idle()
        await until("pulled on resume") { self.session.requests.count == 2 }
    }

    func testLeaveDropsTheWait() async {
        session.expiries = [1: 1_000_060]
        let model = await readyModel()
        await until("the wait started") { self.sleeper.waits.count == 1 }
        model.leave()
        await until("the wait was cancelled") { self.sleeper.cancelled == 1 }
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

    /// I-01: launch opens the core's `launch_key` workspace, not the first ready one.
    func testLaunchOpensTheWorkspaceTheCoreNames() {
        let entries = [entry("p/1", .ready), entry("p/2", .ready), entry("p/3", .expired)]
        XCTAssertEqual(SessionEnvironment.launch(entries, key: "p/2")?.key, "p/2")
        // An expired one opens too: its screen offers to sign in again.
        XCTAssertEqual(SessionEnvironment.launch(entries, key: "p/3")?.key, "p/3")
        XCTAssertNil(SessionEnvironment.launch(entries, key: "p/9"))
        XCTAssertNil(SessionEnvironment.launch(entries, key: nil))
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

    // MARK: The fixture, through the model

    /// The demo workspace of the core, opened as the app opens a saved one.
    private func fixtureModel() async throws -> SessionModel {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let core = try ParlaCore(dataDir: dir.path)
        let (environment, entry) = try SidebarFixture.environment(core: core)
        // The environment keeps the core's session thread alive, as the app's does.
        fixtureEnvironment = environment
        let model = environment.model(for: entry)
        await model.opened()
        // The demo's realtime events (stars, presence, a call) arrive after ready.
        let deadline = ContinuousClock.now + .seconds(20)
        while ContinuousClock.now < deadline {
            await drain()
            await model.idle()
            let sections = model.sidebar?.sections ?? []
            if sections.contains(where: { $0.key == .starred })
                && sections.flatMap(\.rows).contains(where: { $0.liveCall != nil })
            {
                return model
            }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("the demo never settled: \(String(describing: model.phase)) \(model.sidebar?.sections.map { "\($0.key):\($0.rows.count)" } ?? []) live=\(model.sidebar?.sections.flatMap(\.rows).filter { $0.liveCall != nil }.count ?? -1) banner=\(String(describing: model.banner))")
        return model
    }

    func testFixtureFoldsAndShowsMoreThroughTheModel() async throws {
        let model = try await fixtureModel()
        func section(_ key: SidebarSectionKey) throws -> SidebarSectionView {
            try XCTUnwrap(model.sidebar?.sections.first { $0.key == key })
        }
        let starred = try section(.starred)
        XCTAssertFalse(starred.rows.isEmpty)
        model.toggle(starred)
        await model.idle()
        XCTAssertTrue(try section(.starred).collapsed)
        let dms = try section(.directMessages)
        let hidden = try XCTUnwrap(dms.more).hidden
        XCTAssertGreaterThan(hidden, 0)
        model.showMore(dms)
        await model.idle()
        let expanded = try section(.directMessages)
        XCTAssertEqual(expanded.rows.count, dms.rows.count + Int(hidden))
        XCTAssertTrue(try XCTUnwrap(expanded.more).expanded)
    }

    func testFixtureSelectionRunsTheCoresPinRule() async throws {
        let model = try await fixtureModel()
        let unread = try XCTUnwrap(
            model.sidebar?.sections.first { $0.key == .unreads }?.rows.first)
        model.select(unread)
        await model.idle()
        XCTAssertEqual(model.request.selected, unread.id)
        XCTAssertEqual(model.request.pinned, unread.id)
    }

    func testFixtureCarriesAStatusAndItsExpiry() async throws {
        let model = try await fixtureModel()
        let rows = try XCTUnwrap(model.sidebar).sections.flatMap(\.rows)
        XCTAssertNotNil(rows.first { $0.status != nil })
        XCTAssertNotNil(model.sidebar?.nextExpiry)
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
        let model = try await fixtureModel()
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
        let model = try await fixtureModel()
        let host = UIHostingController(
            rootView: NavigationStack { SidebarScreen(strings: Strings { id, _ in id }, model: model) })
        host.view.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        host.view.layoutIfNeeded()
        XCTAssertGreaterThan(host.sizeThatFits(in: CGSize(width: 390, height: 844)).height, 0)
        XCTAssertNotNil(model.sidebar)
    }
}
