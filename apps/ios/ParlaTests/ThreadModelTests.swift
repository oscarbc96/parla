import ParlaKit
import XCTest

@testable import Parla

private func threadView(
    top: TopEdgeView = .none, items: [TimelineItem] = [], title: String = "Thread in #general", live: Bool = true,
    refreshAt: Int64? = nil, scrollTo: ScrollTo? = nil
) -> ParlaKit.ThreadView {
    ParlaKit.ThreadView(
        root: nil, top: top, items: items, scrollTo: scrollTo, title: title, refreshAt: refreshAt, live: live)
}

@MainActor
final class ThreadModelTests: XCTestCase {
    private let session = FakeWorkspaceSession()
    private let sleeper = FakeSleeper()
    private let clock: @Sendable () -> Date = { Date(timeIntervalSince1970: 1_000_000) }

    private func model(ready: Bool = true, reply: String? = nil) -> ThreadModel {
        let sleeper = sleeper
        return ThreadModel(
            conversation: "C1", root: "5.1", reply: reply, session: session, ready: ready, now: clock,
            zone: { "Europe/Madrid" }, sleep: { try await sleeper.sleep($0) })
    }

    private func started(reply: String? = nil) async -> ThreadModel {
        let model = model(reply: reply)
        model.start()
        await model.idle()
        return model
    }

    /// The thread calls only, in order.
    private var calls: [String] {
        session.log.filter { call in
            ["open-thread", "close-thread", "focus-thread", "retry-thread"].contains { call.hasPrefix($0) }
        }
    }

    func testOpensThenFocusesThenPullsOnceReady() async {
        let model = model(ready: false)
        model.start()
        await model.idle()
        XCTAssertTrue(calls.isEmpty, "nothing before the session is ready")
        model.sessionReady()
        await model.idle()
        XCTAssertEqual(calls, ["open-thread C1 5.1 -", "focus-thread C1 5.1 false"])
        XCTAssertEqual(model.view?.title, "Thread")
        XCTAssertEqual(session.threadAsks.first?.root, "5.1")
        XCTAssertEqual(session.threadAsks.first?.tz, "Europe/Madrid")
        XCTAssertEqual(session.threadAsks.first?.now, 1_000_000)
    }

    func testAReplyOpensWithItAndDoesNotMarkRead() async {
        _ = await started(reply: "5.3")
        XCTAssertEqual(calls, ["open-thread C1 5.1 5.3", "focus-thread C1 5.1 false"])
    }

    func testStartingTwiceOpensOnce() async {
        let model = await started()
        model.start()
        await model.idle()
        XCTAssertEqual(calls.filter { $0.hasPrefix("open-thread") }.count, 1)
    }

    func testLeaveClosesExactlyOnce() async {
        let model = await started()
        model.leave()
        model.leave()
        XCTAssertEqual(calls.filter { $0.hasPrefix("close-thread") }, ["close-thread C1 5.1"])
        XCTAssertTrue(model.ended)
    }

    func testLeavingBeforeItOpenedClosesNothing() async {
        let model = model(ready: false)
        model.start()
        model.leave()
        model.sessionReady()
        await model.idle()
        XCTAssertTrue(calls.isEmpty)
    }

    func testAJumpWhenOpenMovesItAndKeepsTheViewerCount() async {
        let model = await started()
        model.jump(to: "5.4")
        XCTAssertEqual(
            calls, ["open-thread C1 5.1 -", "focus-thread C1 5.1 false", "open-thread C1 5.1 5.4", "close-thread C1 5.1"])
    }

    func testAJumpBeforeItOpenedRidesTheOpen() async {
        let model = model(ready: false)
        model.start()
        model.jump(to: "5.4")
        model.sessionReady()
        await model.idle()
        XCTAssertEqual(calls, ["open-thread C1 5.1 5.4", "focus-thread C1 5.1 false"])
    }

    func testNoJumpAfterLeaving() async {
        let model = await started()
        model.leave()
        model.jump(to: "5.4")
        XCTAssertFalse(calls.contains("open-thread C1 5.1 5.4"))
    }

    func testAffectedKindsPullAgainOthersDoNot() async {
        let model = await started()
        model.changed([.thread(conversation: "C1", root: "9.9")])
        model.changed([.timeline(conversation: "C1")])
        await model.idle()
        XCTAssertEqual(session.threadAsks.count, 1)
        model.changed([.thread(conversation: "C1", root: "5.1")])
        await model.idle()
        XCTAssertEqual(session.threadAsks.count, 2)
    }

    func testNoPullAfterLeaving() async {
        let model = await started()
        model.leave()
        model.changed([.thread(conversation: "C1", root: "5.1")])
        await model.idle()
        XCTAssertEqual(session.threadAsks.count, 1)
    }

    func testRefreshAtSchedulesOnePullAndLeaveCancelsIt() async {
        session.threadScript = [1: threadView(refreshAt: 1_000_030)]
        let model = await started()
        await waitForSleep()
        XCTAssertEqual(sleeper.waits, [.seconds(30)])
        model.leave()
        XCTAssertEqual(sleeper.cancelled, 1)
    }

    func testRefreshFiresOnePull() async {
        session.threadScript = [1: threadView(refreshAt: 1_000_030)]
        let model = await started()
        let wait = ContinuousClock.now + .seconds(5)
        while sleeper.stillPending < 1 && ContinuousClock.now < wait { await Task.yield() }
        sleeper.fire()
        await model.idle()
        let deadline = ContinuousClock.now + .seconds(5)
        while session.threadAsks.count < 2 && ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertEqual(session.threadAsks.count, 2)
    }

    func testPausedHasNoWaitAndResumePullsOnce() async {
        session.threadScript = [1: threadView(refreshAt: 1_000_030)]
        let model = await started()
        await waitForSleep()
        model.pause()
        XCTAssertEqual(sleeper.cancelled, 1)
        model.resume()
        await model.idle()
        XCTAssertEqual(session.threadAsks.count, 2)
    }

    /// The refresh wait is registered by a task the pull started.
    private func waitForSleep() async {
        let deadline = ContinuousClock.now + .seconds(5)
        while sleeper.stillPending < 1 && ContinuousClock.now < deadline { await Task.yield() }
    }

    func testBottomIsReportedOnlyOnChange() async {
        let model = await started()
        model.setAtBottom(true, epoch: model.markerEpoch)
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true"])
        model.setAtBottom(false, epoch: model.markerEpoch)
        model.setAtBottom(false, epoch: model.markerEpoch)
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true", "false", "true"])
    }

    /// The `atBottom` values of every `focus_thread`, in order.
    private var focuses: [String] {
        calls.filter { $0.hasPrefix("focus-thread") }.map { String($0.split(separator: " ").last!) }
    }

    private let landing = { (scrollTo: ScrollTo?) in threadView(top: .none, scrollTo: scrollTo) }

    private func landPage(_ model: ThreadModel, _ view: ParlaKit.ThreadView, call n: Int) async {
        session.threadScript[n] = view
        model.changed([.thread(conversation: "C1", root: "5.1")])
        await model.idle()
    }

    func testAReplyIsNeverMarkedReadWhileLoadingOrBeforeTheJump() async {
        session.threadScript = [1: threadView(top: .loading(text: "Loading"))]
        let model = await started(reply: "5.3")
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false"], "the loading list's marker is not a reading position")
        await landPage(model, landing(ScrollTo(key: "m:3", seq: 1)), call: 2)
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false"], "the page landed but the jump has not run")
        XCTAssertEqual(model.scrollStep(newestChanged: false), .jump("m:3"))
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true"], "the marker after the jump is a real position")
    }

    func testNoReplyIsNotMarkedReadBeforeTheFirstPage() async {
        session.threadScript = [1: threadView(top: .loading(text: "Loading"))]
        let model = await started()
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false"])
        await landPage(model, landing(nil), call: 2)
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true"])
    }

    func testAReplyTheCoreNeverScrollsToOpensTheGateOnTheFirstPage() async {
        session.threadScript = [1: threadView(top: .loading(text: "Loading"))]
        let model = await started(reply: "5.3")
        await landPage(model, landing(nil), call: 2)
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true"])
    }

    func testAJumpOnAnOpenThreadClosesTheGateUntilItRuns() async {
        let model = await started()
        model.setAtBottom(true, epoch: model.markerEpoch)
        model.jump(to: "5.4")
        XCTAssertEqual(focuses, ["false", "true", "false"], "the jump leaves the bottom at once")
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true", "false"], "the jump has not run yet")
        await landPage(model, landing(ScrollTo(key: "m:4", seq: 1)), call: 2)
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true", "false"], "the target is pending")
        XCTAssertEqual(model.scrollStep(newestChanged: false), .jump("m:4"))
        model.setAtBottom(true, epoch: model.markerEpoch)
        XCTAssertEqual(focuses, ["false", "true", "false", "true"])
    }

    func testAStaleMarkerReportAfterTheGateOpenedIsDropped() async {
        session.threadScript = [1: threadView(top: .loading(text: "Loading"))]
        let model = await started()
        let old = model.markerEpoch
        await landPage(model, landing(nil), call: 2)
        XCTAssertNotEqual(model.markerEpoch, old)
        model.setAtBottom(true, epoch: model.markerEpoch)
        model.setAtBottom(false, epoch: old)
        XCTAssertEqual(focuses, ["false", "true"])
    }

    func testAScrollTargetJumpsOncePerSeqAndBeatsFollowNewest() async {
        session.threadScript = [1: threadView(scrollTo: ScrollTo(key: "m:5", seq: 1))]
        let model = await started()
        XCTAssertEqual(model.scrollStep(newestChanged: true), .jump("m:5"))
        XCTAssertTrue(model.jumpedThisUpdate)
        XCTAssertEqual(model.scrollStep(newestChanged: false), .none)
    }

    func testFollowNewestWithoutAJumpAndTheJumpHoldsOnlyItsUpdate() async {
        let model = await started()
        XCTAssertEqual(model.scrollStep(newestChanged: true), .newest)
        session.threadScript = [2: threadView(scrollTo: ScrollTo(key: "m:5", seq: 1))]
        model.changed([.thread(conversation: "C1", root: "5.1")])
        await model.idle()
        XCTAssertEqual(model.scrollStep(newestChanged: false), .jump("m:5"))
        session.threadScript = [3: threadView(scrollTo: ScrollTo(key: "m:5", seq: 1))]
        model.changed([.thread(conversation: "C1", root: "5.1")])
        await model.idle()
        XCTAssertFalse(model.jumpedThisUpdate)
    }

    func testNoFollowNewestWhenNotLive() async {
        session.threadScript = [1: threadView(live: false)]
        let model = await started()
        XCTAssertEqual(model.scrollStep(newestChanged: true), .none)
    }

    func testRetryAsksTheCore() async {
        let model = await started()
        model.retry()
        XCTAssertEqual(calls.last, "retry-thread C1 5.1")
    }

    func testTheComposerIsTheThreadsAndSendsWithTheToggle() async {
        session.composerView = ComposerView(
            draft: "", placeholder: "Reply…", canSend: true, alsoSendLabel: "Also send to #general")
        let model = await started()
        XCTAssertEqual(session.composerAsks.first?.thread, "5.1")
        XCTAssertEqual(model.composer.alsoSendLabel, "Also send to #general")
        model.composer.edit("hi")
        model.composer.setAlsoSend(true)
        model.send()
        await model.idle()
        XCTAssertTrue(session.log.contains("send C1 hi true"))
        XCTAssertEqual(model.sendCount, 1)
        XCTAssertFalse(model.composer.alsoSend, "the toggle starts over after a send")
    }

    func testAConversationComposerHasNoToggle() async {
        let composer = ComposerModel(session: session, conversation: "C1")
        composer.start()
        await composer.idle()
        XCTAssertNil(composer.alsoSendLabel)
        composer.setAlsoSend(true)
        XCTAssertFalse(composer.alsoSend)
    }
}

@MainActor
final class ThreadSessionTests: XCTestCase {
    private let session = FakeWorkspaceSession()
    private let box = ListenerBox()

    private func readySession() async -> SessionModel {
        let session = session
        let box = box
        let model = SessionModel(
            key: "W1", title: "Northwind", open: { box.record($0); return session }, failureText: { _ in "" })
        await model.opened()
        box.listener?.onReady()
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        await model.idle()
        return model
    }

    func testTheThreadOnScreenIsReusedAndAnotherReplacesIt() async {
        let s = await readySession()
        let a = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        XCTAssertTrue(s.thread(conversation: "C1", root: "5.1", reply: "5.2") === a)
        let b = s.thread(conversation: "C1", root: "6.1", reply: nil)!
        XCTAssertFalse(a === b)
    }

    func testClosingEndsTheThreadOnce() async {
        let s = await readySession()
        let a = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        a.start()
        await a.idle()
        s.close(a)
        s.close(a)
        XCTAssertEqual(session.log.filter { $0.hasPrefix("close-thread") }, ["close-thread C1 5.1"])
    }

    func testTheSessionChangesPauseAndLeaveReachTheThread() async {
        let s = await readySession()
        let a = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        a.start()
        await a.idle()
        box.listener?.onChanged(kinds: [.thread(conversation: "C1", root: "5.1")])
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        await a.idle()
        XCTAssertEqual(session.threadAsks.count, 2)
        s.leave()
        XCTAssertTrue(a.ended)
        XCTAssertEqual(session.log.filter { $0.hasPrefix("close-thread") }, ["close-thread C1 5.1"])
    }
}
