import ParlaKit
import SwiftUI
import XCTest

@testable import Parla

private func timelineView(
    _ conversation: String = "C1", top: TopEdgeView = .none, items: [TimelineItem] = [], live: Bool = true,
    refreshAt: Int64? = nil, scrollTo: ScrollTo? = nil
) -> ParlaKit.TimelineView {
    ParlaKit.TimelineView(
        conversation: conversation, top: top, items: items, live: live, refreshAt: refreshAt, scrollTo: scrollTo)
}

private func row(_ id: String, label: String) -> SidebarRowView {
    SidebarRowView(
        key: id, id: id, label: label, kind: .channel, unread: false, mentions: 0, muted: false,
        level: .default, presence: nil, members: 0, liveCall: nil, external: false,
        peer: nil, status: nil, accessibilityLabel: label)
}

private func messageRow() -> MessageRow {
    MessageRow(
        ts: "1", author: "Ann", authorId: nil, initials: "A", timeText: "10:00", grouped: false, notice: false,
        broadcast: false, ephemeral: false, ephemeralText: nil, broadcastContext: nil, mentionsMe: false,
        edited: false, delivery: .sent, clientId: nil, a11yName: "Ann", blocks: [], files: [], reactions: [], thread: nil)
}

@MainActor
final class ConversationModelTests: XCTestCase {
    private let session = FakeWorkspaceSession()
    private let sleeper = FakeSleeper()
    private let box = ListenerBox()
    /// Unix second 1,000,000.
    private let clock: @Sendable () -> Date = { Date(timeIntervalSince1970: 1_000_000) }

    private func model(ready: Bool = true, id: String = "C1") -> ConversationModel {
        let sleeper = sleeper
        return ConversationModel(
            id: id, title: "general", session: session, ready: ready, now: clock,
            zone: { "Europe/Madrid" }, sleep: { try await sleeper.sleep($0) })
    }

    private func started(id: String = "C1") async -> ConversationModel {
        let model = model(id: id)
        model.start()
        await model.idle()
        return model
    }

    private func until(_ what: String, _ condition: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(5)
        while !condition() && ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertTrue(condition(), what)
    }

    // MARK: Jumping to a message

    func testAJumpBeforeTheConversationBeganIsSentAfterItOpens() async {
        let model = model(ready: false)
        model.start()
        model.jump(to: "123.4")
        await model.idle()
        XCTAssertTrue(session.conversationLog.isEmpty)
        model.sessionReady()
        await model.idle()
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true", "jump C1 123.4"])
    }

    func testAJumpAfterTheConversationBeganIsSentAtOnce() async {
        let model = await started()
        model.jump(to: "123.4")
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true", "jump C1 123.4"])
    }

    func testNoJumpAfterLeaving() async {
        let model = await started()
        model.leave()
        model.jump(to: "1")
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true"])
    }

    func testAScrollTargetScrollsOncePerSeq() async {
        let model = model()
        session.timelineScript = [1: timelineView(scrollTo: ScrollTo(key: "m:5", seq: 1))]
        model.start()
        await model.idle()
        XCTAssertEqual(model.pendingScroll(), "m:5")
        XCTAssertNil(model.pendingScroll(), "the same seq scrolls once")
        session.timelineScript = [2: timelineView(scrollTo: ScrollTo(key: "m:5", seq: 2))]
        model.changed([.timeline(conversation: "C1")])
        await model.idle()
        XCTAssertEqual(model.pendingScroll(), "m:5", "a new seq scrolls again")
    }

    func testAPendingScrollSuppressesFollowNewest() async {
        let model = model()
        session.timelineScript = [1: timelineView(scrollTo: ScrollTo(key: "m:5", seq: 1))]
        model.start()
        await model.idle()
        XCTAssertEqual(model.scrollStep(newestChanged: true), .jump("m:5"))
    }

    func testFollowNewestStillWorksWithoutAJump() async {
        let model = await started()
        XCTAssertEqual(model.scrollStep(newestChanged: true), .newest)
        XCTAssertEqual(model.scrollStep(newestChanged: false), .none)
    }

    func testAJumpClearsSettlingSoLeavingTheBottomIsReported() async {
        let model = model()
        session.timelineScript = [1: timelineView(scrollTo: ScrollTo(key: "m:5", seq: 1))]
        model.start()
        await model.idle()
        model.setAtBottom(true)
        _ = model.followNewest()  // a new row arms the settling
        XCTAssertEqual(model.scrollStep(newestChanged: false), .jump("m:5"))
        model.setAtBottom(false)  // the jump moved the list off the bottom
        XCTAssertEqual(session.conversationLog.last, "focus C1 false")
    }

    func testAJumpBeatsFollowNewestInTheSameUpdateWhateverTheOrder() async {
        let model = await started()
        model.setAtBottom(true)
        session.timelineScript = [2: timelineView(scrollTo: ScrollTo(key: "m:5", seq: 1))]
        model.changed([.timeline(conversation: "C1")])
        await model.idle()
        XCTAssertEqual(model.scrollStep(newestChanged: false), .jump("m:5"), "the seq handler runs first")
        XCTAssertEqual(model.scrollStep(newestChanged: true), .none, "the newest row handler must not pull to the bottom")
        XCTAssertTrue(model.jumpedThisUpdate, "the keys handler skips the prepend anchor")
    }

    func testAJumpOnlyHoldsItsOwnUpdate() async {
        let items = [TimelineItem(key: "d:1", kind: .day(label: "Today"))]
        let model = model()
        session.timelineScript = [1: timelineView(items: items, scrollTo: ScrollTo(key: "d:1", seq: 1))]
        model.start()
        await model.idle()
        XCTAssertFalse(model.jumpedThisUpdate)
        XCTAssertEqual(model.scrollStep(newestChanged: false), .jump("d:1"))
        XCTAssertTrue(model.jumpedThisUpdate)
        let older = [TimelineItem(key: "d:0", kind: .day(label: "b"))] + items
        session.timelineScript = [2: timelineView(items: older, scrollTo: ScrollTo(key: "d:1", seq: 1))]
        model.changed([.timeline(conversation: "C1")])
        await model.idle()
        XCTAssertFalse(model.jumpedThisUpdate, "a later prepend keeps its anchor")
        XCTAssertEqual(model.scrollStep(newestChanged: false), .none)
    }

    func testNoScrollTargetDoesNothing() async {
        let model = await started()
        XCTAssertNil(model.pendingScroll())
    }

    // MARK: Entering

    func testOpensThenFocusesAtTheBottomThenPullsOnce() async {
        let model = await started()
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true"])
        XCTAssertEqual(session.timelineAsks.count, 1)
        XCTAssertNotNil(model.view)
        model.start()
        await model.idle()
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true"], "starting twice changes nothing")
    }

    func testNothingOpensBeforeTheSessionIsReady() async {
        let model = model(ready: false)
        model.start()
        await model.idle()
        XCTAssertTrue(session.conversationLog.isEmpty)
        XCTAssertTrue(session.timelineAsks.isEmpty)
        model.sessionReady()
        await model.idle()
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true"])
        XCTAssertEqual(session.timelineAsks.count, 1)
    }

    func testFocusAtOpenCarriesWhereTheListWas() async {
        let model = model()
        model.setAtBottom(false)
        model.start()
        await model.idle()
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 false"])
    }

    // MARK: Composer

    func testTheComposerStartsOnlyOnceTheSessionIsReady() async {
        let model = model(ready: false)
        model.start()
        await model.idle()
        XCTAssertTrue(session.log.isEmpty)
        XCTAssertFalse(model.composer.ready)
        model.sessionReady()
        await model.idle()
        XCTAssertEqual(session.log.filter { $0 == "composer C1" }.count, 1)
        XCTAssertTrue(model.composer.ready)
    }

    func testPauseAndLeaveReachTheComposer() async {
        let model = await started()
        model.pause()
        await model.idle()
        XCTAssertEqual(session.log.filter { $0 == "leave-composer C1" }.count, 1)
        model.resume()
        model.leave()
        await model.idle()
        XCTAssertEqual(session.log.filter { $0 == "leave-composer C1" }.count, 2)
    }

    func testSendingBumpsTheSendCountOnlyWhenTheCoreTookTheMessage() async {
        let model = await started()
        model.composer.edit("hi")
        await model.idle()
        session.sendOutcome = .rejected(text: "No")
        model.send()
        await model.idle()
        XCTAssertEqual(model.sendCount, 0)
        session.sendOutcome = .sent(clientId: "k1")
        model.send()
        await model.idle()
        XCTAssertEqual(model.sendCount, 1)
        XCTAssertEqual(session.log.filter { $0 == "send C1 hi false" }.count, 2)
    }

    // MARK: Pulling

    func testThePullRunsOffTheMainThreadWithTheInjectedClockAndZone() async {
        _ = await started()
        XCTAssertEqual(session.timelineOnMain, [false])
        XCTAssertEqual(session.timelineAsks, [TimelineRequest(conversation: "C1", now: 1_000_000, tz: "Europe/Madrid")])
    }

    func testOnlyAChangeOfThisConversationOrTheMembersPulls() async {
        let model = await started()
        model.changed([.timeline(conversation: "C2")])
        model.changed([.conversations, .sidebar, .connection])
        await model.idle()
        XCTAssertEqual(session.timelineAsks.count, 1)
        model.changed([.connection, .timeline(conversation: "C1")])
        await model.idle()
        XCTAssertEqual(session.timelineAsks.count, 2)
        model.changed([.members])
        await model.idle()
        XCTAssertEqual(session.timelineAsks.count, 3)
        XCTAssertEqual(session.timelineMaxInFlight, 1)
    }

    func testPullsCoalesceAndNeverPublishAStaleView() async {
        session.timelineBlocking = true
        session.timelineScript = [
            1: timelineView(top: .loading(text: "stale")), 2: timelineView(top: .empty(text: "fresh")),
        ]
        let model = model()
        model.start()
        await session.waitUntilTimelineEntered()
        // Three changes while the first pull runs: one more pull, no more.
        model.changed([.timeline(conversation: "C1")])
        model.changed([.timeline(conversation: "C1")])
        model.changed([.members])
        session.timelineBlocking = false
        session.timelineGate.signal()
        await model.idle()
        XCTAssertEqual(session.timelineAsks.count, 2)
        XCTAssertEqual(session.timelineMaxInFlight, 1)
        guard case .empty(let text)? = model.view?.top else { return XCTFail("the latest view must show") }
        XCTAssertEqual(text, "fresh")
    }

    func testAHeaderChangeDuringAPullIsNotOverwritten() async {
        var old = timelineView()
        old.header = ConversationHeader(kind: .direct, subtitle: "Active")
        var new = timelineView()
        new.header = ConversationHeader(kind: .direct, subtitle: "Away")
        session.timelineBlocking = true
        session.timelineScript = [1: old, 2: new]
        let model = model()
        model.start()
        await session.waitUntilTimelineEntered()
        // The held pull has read the state from before the change.
        session.headerValue = new.header
        model.changed([.header(conversation: "C1")])
        session.timelineBlocking = false
        session.timelineGate.signal()
        await model.idle()
        XCTAssertEqual(model.view?.header?.subtitle, "Away")
    }

    func testAViewOfAnotherConversationIsNotShown() async {
        session.timelineScript = [1: timelineView("C2", top: .empty(text: "x"))]
        let model = await started()
        XCTAssertNil(model.view)
    }

    // MARK: The refresh

    func testOneWaitUntilRefreshAtThenOnePull() async {
        session.timelineScript = [1: timelineView(refreshAt: 1_000_060)]
        let model = await started()
        await until("the wait started") { self.sleeper.waits.count == 1 }
        XCTAssertEqual(sleeper.waits, [.seconds(60)])
        await until("the wait is pending") { self.sleeper.stillPending == 1 }
        sleeper.fire()
        await until("the re-pull ran") { self.session.timelineAsks.count == 2 }
        await Task.yield()
        XCTAssertEqual(sleeper.waits.count, 1, "that view ends nothing: no second wait")
        XCTAssertFalse(model.ended)
    }

    func testAPullReplacesThePendingWait() async {
        session.timelineScript = [1: timelineView(refreshAt: 1_000_060), 2: timelineView(refreshAt: 1_000_120)]
        let model = await started()
        await until("the first wait") { self.sleeper.waits.count == 1 }
        model.changed([.members])
        await model.idle()
        // The fake records a wait before it holds it: wait for both.
        await until("the second wait") { self.sleeper.waits.count == 2 && self.sleeper.stillPending == 1 }
        XCTAssertEqual(sleeper.waits, [.seconds(60), .seconds(120)])
        XCTAssertEqual(sleeper.cancelled, 1)
        XCTAssertEqual(sleeper.stillPending, 1)
    }

    func testPauseDropsTheWaitAndResumePulls() async {
        session.timelineScript = [1: timelineView(refreshAt: 1_000_060)]
        let model = await started()
        await until("the wait started") { self.sleeper.waits.count == 1 }
        model.pause()
        await until("cancelled") { self.sleeper.cancelled == 1 }
        XCTAssertEqual(session.timelineAsks.count, 1)
        model.resume()
        await until("pulled on resume") { self.session.timelineAsks.count == 2 }
    }

    func testLeaveDropsTheWaitAndNothingRunsAfter() async {
        session.timelineScript = [1: timelineView(refreshAt: 1_000_060)]
        let model = await started()
        await until("the wait started") { self.sleeper.waits.count == 1 }
        model.leave()
        await until("cancelled") { self.sleeper.cancelled == 1 }
        model.changed([.timeline(conversation: "C1")])
        model.resume()
        model.setAtBottom(false)
        model.loadOlder()
        model.retry()
        await model.idle()
        XCTAssertEqual(session.timelineAsks.count, 1)
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true"])
    }

    func testLeaveWhileAPullIsInFlightPublishesNothing() async {
        session.timelineBlocking = true
        let model = model()
        model.start()
        await session.waitUntilTimelineEntered()
        model.leave()
        session.timelineBlocking = false
        session.timelineGate.signal()
        await model.idle()
        XCTAssertNil(model.view)
        XCTAssertTrue(sleeper.waits.isEmpty)
    }

    // MARK: Actions

    func testFocusIsForwardedOnlyWhenItChanges() async {
        let model = await started()
        model.setAtBottom(true)
        model.setAtBottom(false)
        model.setAtBottom(false)
        model.setAtBottom(true)
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true", "focus C1 false", "focus C1 true"])
    }

    func testLoadOlderOnlyWhileTheCoreOffersIt() async {
        session.timelineScript = [1: timelineView(top: .loadingOlder), 2: timelineView(top: .loadOlder)]
        let model = await started()
        model.loadOlder()
        XCTAssertFalse(session.conversationLog.contains("older C1"))
        model.changed([.members])
        await model.idle()
        model.loadOlder()
        XCTAssertEqual(session.conversationLog.last, "older C1")
    }

    func testTheAutomaticLoadWaitsForTheFirstPositionAtTheBottom() async {
        session.timelineScript = [1: timelineView(top: .loadOlder)]
        let model = await started()
        XCTAssertFalse(model.positioned)
        model.autoLoadOlder()
        XCTAssertFalse(session.conversationLog.contains("older C1"), "the list is still going to the newest")
        model.setAtBottom(true)
        XCTAssertTrue(model.positioned)
        model.autoLoadOlder()
        XCTAssertEqual(session.conversationLog.filter { $0 == "older C1" }.count, 1)
    }

    func testTheAutomaticLoadAsksOncePerPageOfRowsButTheButtonAlwaysAsks() async {
        let one = [TimelineItem(key: "a", kind: .day(label: "Today"))]
        let two = one + [TimelineItem(key: "b", kind: .day(label: "Now"))]
        session.timelineScript = [
            1: timelineView(top: .loadOlder, items: one), 2: timelineView(top: .loadOlder, items: one),
            3: timelineView(top: .loadOlder, items: two),
        ]
        let model = await started()
        model.setAtBottom(true)
        model.autoLoadOlder()
        // The page failed: the same rows come back with the offer, and it is not asked again.
        model.changed([.members])
        await model.idle()
        model.autoLoadOlder()
        XCTAssertEqual(session.conversationLog.filter { $0 == "older C1" }.count, 1)
        model.loadOlder()
        XCTAssertEqual(session.conversationLog.filter { $0 == "older C1" }.count, 2)
        // A page landed: the next one is asked once more.
        model.changed([.members])
        await model.idle()
        model.autoLoadOlder()
        XCTAssertEqual(session.conversationLog.filter { $0 == "older C1" }.count, 3)
    }

    func testRetryIsForwarded() async {
        let model = await started()
        model.retry()
        XCTAssertEqual(session.conversationLog.last, "retry C1")
    }

    func testTheNewestRowIsFollowedOnlyWhileLiveAndAtTheBottom() async {
        session.timelineScript = [1: timelineView(live: false), 2: timelineView(live: true)]
        let model = await started()
        XCTAssertFalse(model.followNewest(), "a window detached from the newest")
        model.changed([.members])
        await model.idle()
        XCTAssertTrue(model.followNewest())
        // The insert pushes the viewport off the bottom: that is not "scrolled away".
        model.setAtBottom(false)
        XCTAssertEqual(session.conversationLog.filter { $0.hasPrefix("focus") }.count, 1)
        // The scroll to the new row brings the bottom back: that ends the shift.
        model.setAtBottom(true)
        model.setAtBottom(false)
        XCTAssertEqual(session.conversationLog.last, "focus C1 false")
        XCTAssertFalse(model.followNewest(), "the person scrolled away")
    }

    func testScrollingAwayAfterAnInsertThatNeverShiftedIsReported() async {
        session.timelineScript = [1: timelineView(live: true)]
        let model = await started()
        model.setAtBottom(true)
        // The bottom marker stays on screen through the insert: no report comes.
        XCTAssertTrue(model.followNewest())
        // The person then drags the list up.
        model.userScrolled()
        model.setAtBottom(false)
        XCTAssertEqual(session.conversationLog.last, "focus C1 false")
        XCTAssertFalse(model.followNewest())
    }

    func testThePrependAnchorIsTheFirstMessageNotADivider() {
        let items = [
            TimelineItem(key: "d/2026-01-01", kind: .day(label: "Jan 1")),
            TimelineItem(key: "m/1", kind: .new(text: "New")),
            TimelineItem(key: "m/2", kind: .message(row: messageRow())),
            TimelineItem(key: "m/3", kind: .message(row: messageRow())),
        ]
        XCTAssertEqual(TimelineAnchor.firstMessageKey(items), "m/2")
        XCTAssertNil(TimelineAnchor.firstMessageKey(Array(items.prefix(2))))
        XCTAssertEqual(TimelineAnchor.shifted(from: "m/2", in: ["d/x", "m/0", "m/2"]), true)
        XCTAssertEqual(TimelineAnchor.shifted(from: "m/2", in: ["m/2", "m/3"]), false)
        XCTAssertEqual(TimelineAnchor.shifted(from: "m/2", in: ["m/9"]), false)
    }

    func testRemovingASessionsConversationsKeepsTheSession() async throws {
        let a = await sessionModel()
        let one = try XCTUnwrap(a.conversation(id: "C1", title: "one"))
        let path: [Route] = [.session(a), .conversation(a, one)]
        XCTAssertEqual(RootView.removingConversations(of: a, from: path).count, 1)
        guard case .session = RootView.removingConversations(of: a, from: path).last else { return XCTFail("kept") }
    }

    func testKeysFollowTheCore() {
        XCTAssertTrue(timelineAffected(kinds: [.timeline(conversation: "C1")], conversation: "C1"))
        XCTAssertFalse(timelineAffected(kinds: [.timeline(conversation: "C2")], conversation: "C1"))
    }

    // MARK: Through the session model

    private func sessionModel() async -> SessionModel {
        let session = session
        let box = box
        let sleeper = sleeper
        let model = SessionModel(
            title: "Northwind", open: { box.record($0); return session }, failureText: { _ in "" },
            now: clock, sleep: { try await sleeper.sleep($0) })
        await model.opened()
        box.listener?.onReady()
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        await model.idle()
        return model
    }

    private func drain() async {
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
    }

    func testOpeningARowSelectsItAndOpensItsConversation() async throws {
        let sessionModel = await sessionModel()
        let conversation = try XCTUnwrap(sessionModel.conversation(for: row("C1", label: "general")))
        conversation.start()
        await conversation.idle()
        await sessionModel.idle()
        XCTAssertEqual(sessionModel.request.selected, "C1")
        XCTAssertEqual(conversation.title, "general")
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true"])
        // The same row again is the same model.
        XCTAssertTrue(sessionModel.conversation(for: row("C1", label: "general")) === conversation)
    }

    func testAConversationOpenedBeforeReadyWaitsForIt() async throws {
        let session = session
        let box = box
        let model = SessionModel(title: "x", open: { box.record($0); return session }, failureText: { _ in "" })
        await model.opened()
        let conversation = try XCTUnwrap(model.conversation(id: "C1", title: "C1"))
        conversation.start()
        await drain()
        XCTAssertTrue(session.conversationLog.isEmpty)
        box.listener?.onReady()
        await drain()
        await conversation.idle()
        XCTAssertEqual(session.conversationLog, ["open C1", "focus C1 true"])
    }

    func testChangesPauseAndResumeReachTheOpenConversation() async throws {
        let sessionModel = await sessionModel()
        let conversation = try XCTUnwrap(sessionModel.conversation(for: row("C1", label: "general")))
        conversation.start()
        await conversation.idle()
        box.listener?.onChanged(kinds: [.timeline(conversation: "C1")])
        await drain()
        await conversation.idle()
        XCTAssertEqual(session.timelineAsks.count, 2)
        box.listener?.onChanged(kinds: [.timeline(conversation: "C2")])
        await drain()
        await conversation.idle()
        XCTAssertEqual(session.timelineAsks.count, 2)
        sessionModel.pause()
        sessionModel.resume()
        await conversation.idle()
        await until("resume pulled") { self.session.timelineAsks.count == 3 }
    }

    func testTheTitleFollowsTheSidebar() async throws {
        let sessionModel = await sessionModel()
        let conversation = try XCTUnwrap(sessionModel.conversation(id: "a", title: "a"))
        XCTAssertEqual(conversation.title, "a")
        // The fake sidebar has no rows: the title stays.
        sessionModel.select(row("a", label: "alpha"))
        await sessionModel.idle()
        XCTAssertEqual(conversation.title, "a")
        conversation.rename("alpha")
        XCTAssertEqual(conversation.title, "alpha")
    }

    func testClosingBlursOnlyWhileItIsTheCurrentOne() async throws {
        let sessionModel = await sessionModel()
        let first = try XCTUnwrap(sessionModel.conversation(id: "C1", title: "one"))
        first.start()
        await first.idle()
        let second = try XCTUnwrap(sessionModel.conversation(id: "C2", title: "two"))
        second.start()
        await second.idle()
        // The first one is popped after the second took the focus: no blur.
        sessionModel.close(first)
        XCTAssertFalse(session.conversationLog.contains("blur"))
        XCTAssertTrue(first.ended)
        sessionModel.close(second)
        XCTAssertEqual(session.conversationLog.filter { $0 == "blur" }.count, 1)
        sessionModel.close(second)
        XCTAssertEqual(session.conversationLog.filter { $0 == "blur" }.count, 1)
    }

    func testClosingOneThatNeverOpenedDoesNotBlur() async throws {
        let sessionModel = await sessionModel()
        let conversation = try XCTUnwrap(sessionModel.conversation(id: "C1", title: "one"))
        sessionModel.close(conversation)
        XCTAssertTrue(session.conversationLog.isEmpty)
    }

    func testLeavingTheSessionEndsItsConversation() async throws {
        let sessionModel = await sessionModel()
        let conversation = try XCTUnwrap(sessionModel.conversation(id: "C1", title: "one"))
        sessionModel.leave()
        XCTAssertTrue(conversation.ended)
        XCTAssertNil(sessionModel.conversation(id: "C2", title: "two"))
    }

    func testConversationsLeavingTheRouteStackClose() async throws {
        let a = await sessionModel()
        let one = try XCTUnwrap(a.conversation(id: "C1", title: "one"))
        let path: [Route] = [.session(a), .conversation(a, one)]
        XCTAssertEqual(RootView.conversations(in: path).count, 1)
        let entry: RootView.OpenConversation = (a, one)
        XCTAssertTrue(RootView.removedConversations([entry], from: path).isEmpty)
        XCTAssertEqual(RootView.removedConversations([entry], from: [.session(a)]).count, 1)
    }
}
