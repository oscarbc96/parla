import ParlaKit
import XCTest

@testable import Parla

/// A loaded profile of `name`, for the fake session; every word is the fake's.
func sampleProfile(
    name: String, top: ProfileTop = .loaded, refreshAt: Int64? = nil, messageError: String? = nil,
    dm: String? = nil, pending: Bool = false
) -> ParlaKit.ProfileView {
    ParlaKit.ProfileView(
        top: top, name: name, secondaryName: nil, title: "Analyst", pronouns: nil, avatar: "AL",
        presence: PresenceView(kind: .active, label: "Active"), status: nil, localTimeLabel: nil,
        inLiveCallLabel: nil, fields: [], isOwn: false, canMessage: true, messageLabel: "Message",
        deactivatedLabel: nil, messageError: messageError, messagePending: pending, messageBusyLabel: "Opening the conversation", dmConversation: dm, accessibilityLabel: name,
        refreshAt: refreshAt)
}

@MainActor
final class ProfileModelTests: XCTestCase {
    private let session = FakeWorkspaceSession()
    private let sleeper = FakeSleeper()
    private let box = ListenerBox()
    private let clock: @Sendable () -> Date = { Date(timeIntervalSince1970: 1_000_000) }

    private func model(ready: Bool = true) -> ProfileModel {
        let sleeper = sleeper
        return ProfileModel(
            user: "U2", session: session, ready: ready, now: clock, zone: { "Europe/Madrid" },
            sleep: { try await sleeper.sleep($0) })
    }

    private func started() async -> ProfileModel {
        let model = model()
        model.start()
        await model.idle()
        return model
    }

    /// The profile calls only, in order.
    private var calls: [String] {
        session.log.filter { call in
            ["open-profile", "close-profile", "retry-profile", "message-person"].contains { call.hasPrefix($0) }
        }
    }

    private func waitForSleep() async {
        let deadline = ContinuousClock.now + .seconds(5)
        while sleeper.stillPending < 1 && ContinuousClock.now < deadline { await Task.yield() }
    }

    func testOpensOnceReadyAndPullsWithTheClockAndZone() async {
        let model = model(ready: false)
        model.start()
        await model.idle()
        XCTAssertTrue(calls.isEmpty, "nothing before the session is ready")
        model.sessionReady()
        await model.idle()
        XCTAssertEqual(calls, ["open-profile U2"])
        XCTAssertEqual(model.view?.name, "U2")
        XCTAssertEqual(session.profileAsks.first?.user, "U2")
        XCTAssertEqual(session.profileAsks.first?.tz, "Europe/Madrid")
        XCTAssertEqual(session.profileAsks.first?.now, 1_000_000)
    }

    func testStartingTwiceOpensOnce() async {
        let model = await started()
        model.start()
        await model.idle()
        XCTAssertEqual(calls, ["open-profile U2"])
    }

    func testLeaveClosesExactlyOnceAndNeverBlurs() async {
        let model = await started()
        model.leave()
        model.leave()
        XCTAssertEqual(calls, ["open-profile U2", "close-profile U2"])
        XCTAssertFalse(session.log.contains("blur"))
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

    func testAffectedKindsPullAgainOthersDoNot() async {
        let model = await started()
        model.changed([.profile(user: "U9")])
        model.changed([.timeline(conversation: "C1")])
        await model.idle()
        XCTAssertEqual(session.profileAsks.count, 1)
        model.changed([.profile(user: "U2")])
        await model.idle()
        XCTAssertEqual(session.profileAsks.count, 2)
        model.changed([.presence])
        await model.idle()
        XCTAssertEqual(session.profileAsks.count, 3)
    }

    func testNoPullAfterLeaving() async {
        let model = await started()
        model.leave()
        model.changed([.profile(user: "U2")])
        await model.idle()
        XCTAssertEqual(session.profileAsks.count, 1)
    }

    func testRefreshAtSchedulesOnePullAndLeaveCancelsIt() async {
        session.profileScript = [1: sampleProfile(name: "A", refreshAt: 1_000_060)]
        let model = await started()
        await waitForSleep()
        XCTAssertEqual(sleeper.waits, [.seconds(60)])
        model.leave()
        XCTAssertEqual(sleeper.cancelled, 1)
    }

    func testRefreshFiresOnePull() async {
        session.profileScript = [1: sampleProfile(name: "A", refreshAt: 1_000_060)]
        let model = await started()
        await waitForSleep()
        sleeper.fire()
        let deadline = ContinuousClock.now + .seconds(5)
        while session.profileAsks.count < 2 && ContinuousClock.now < deadline { await Task.yield() }
        await model.idle()
        XCTAssertEqual(session.profileAsks.count, 2)
    }

    func testPausedHasNoWaitAndResumePullsOnce() async {
        session.profileScript = [1: sampleProfile(name: "A", refreshAt: 1_000_060)]
        let model = await started()
        await waitForSleep()
        model.pause()
        XCTAssertEqual(sleeper.cancelled, 1)
        model.resume()
        await model.idle()
        XCTAssertEqual(session.profileAsks.count, 2)
    }

    func testRetryAsksTheCoreOnlyWhenOpen() async {
        let model = model(ready: false)
        model.start()
        model.retry()
        XCTAssertTrue(calls.isEmpty)
        model.sessionReady()
        await model.idle()
        model.retry()
        XCTAssertEqual(calls, ["open-profile U2", "retry-profile U2"])
    }

    // MARK: Message

    func testAnExistingDirectMessageOpensItsConversation() async {
        session.messageOutcome = .open(conversation: "D2")
        let model = await started()
        var opened: [String] = []
        model.openConversation = { opened.append($0) }
        model.message()
        await model.idle()
        XCTAssertEqual(opened, ["D2"])
        XCTAssertFalse(model.opening)
        XCTAssertEqual(calls.last, "message-person U2")
    }

    func testPendingWaitsForTheViewThatCarriesTheConversation() async {
        session.messageOutcome = .pending
        // The pull after the settle: the core says it is still opening it.
        session.profileScript = [2: sampleProfile(name: "A", pending: true)]
        let model = await started()
        var opened: [String] = []
        model.openConversation = { opened.append($0) }
        model.message()
        await model.idle()
        XCTAssertEqual(opened, [])
        XCTAssertTrue(model.opening, "the button waits meanwhile")
        // A repeat tap while waiting asks nothing.
        model.message()
        await model.idle()
        XCTAssertEqual(calls.filter { $0.hasPrefix("message-person") }.count, 1)
        session.profileScript = [3: sampleProfile(name: "A", dm: "D2")]
        model.changed([.conversations])
        await model.idle()
        XCTAssertEqual(opened, ["D2"])
        XCTAssertFalse(model.opening)
        // Later views open nothing again.
        model.changed([.conversations])
        await model.idle()
        XCTAssertEqual(opened, ["D2"])
    }

    func testADirectMessageThatAppearsWithoutARequestOpensNothing() async {
        session.profileScript = [2: sampleProfile(name: "A", dm: "D2")]
        let model = await started()
        var opened: [String] = []
        model.openConversation = { opened.append($0) }
        model.changed([.conversations])
        await model.idle()
        XCTAssertEqual(model.view?.dmConversation, "D2")
        XCTAssertEqual(opened, [])
    }

    func testAFailedPendingShowsTheCoresErrorAndAllowsAnotherTry() async {
        session.messageOutcome = .pending
        session.profileScript = [
            2: sampleProfile(name: "A", pending: true),
            3: sampleProfile(name: "A", pending: true),
            4: sampleProfile(name: "A", messageError: "Could not open the conversation."),
        ]
        let model = await started()
        var opened: [String] = []
        model.openConversation = { opened.append($0) }
        model.message()
        await model.idle()
        model.changed([.profile(user: "U2")])
        await model.idle()
        XCTAssertTrue(model.opening, "a view that is still pending keeps the wait")
        model.changed([.profile(user: "U2")])
        await model.idle()
        XCTAssertEqual(model.view?.messageError, "Could not open the conversation.")
        XCTAssertFalse(model.opening)
        XCTAssertEqual(opened, [])
        model.message()
        await model.idle()
        XCTAssertEqual(calls.filter { $0.hasPrefix("message-person") }.count, 2)
    }

    /// The core's error lands, and its view is pulled, before the answer
    /// `Pending` reaches the screen: the wait must still end.
    func testAnErrorViewThatLandsBeforeThePendingSettleEndsTheWait() async {
        let gate = DispatchSemaphore(value: 0)
        session.messageGate = gate
        session.messageOutcome = .pending
        let model = await started()
        model.message()
        // The pull (the 2nd) shows the error while `message_person` has not returned.
        session.profileScript = [2: sampleProfile(name: "A", messageError: "Could not open the conversation.")]
        model.changed([.profile(user: "U2")])
        let deadline = ContinuousClock.now + .seconds(5)
        while model.view?.messageError == nil && ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertNotNil(model.view?.messageError)
        gate.signal()
        await model.idle()
        XCTAssertFalse(model.opening, "the pull after the settle shows no ask in flight")
    }

    /// A pull that was in flight before a second try, and shows the first
    /// try's error, lands after the second try's `Pending`: it must not end it.
    func testAStaleInFlightPullOnASecondTryDoesNotEndTheWait() async {
        session.messageOutcome = .pending
        session.profileScript = [2: sampleProfile(name: "A", pending: true)]
        let model = await started()
        model.message()
        await model.idle()
        session.profileScript = [3: sampleProfile(name: "A", messageError: "Could not open the conversation.")]
        model.changed([.profile(user: "U2")])
        await model.idle()
        XCTAssertFalse(model.opening)
        // Second try; a pull (the 4th) held in the core shows the old error.
        let gate = DispatchSemaphore(value: 0)
        session.profileGate = [4: gate]
        session.profileScript = [
            4: sampleProfile(name: "A", messageError: "Could not open the conversation."),
            5: sampleProfile(name: "A", pending: true),
        ]
        model.changed([.profile(user: "U2")])
        let deadline = ContinuousClock.now + .seconds(5)
        while session.profileAsks.count < 4 && ContinuousClock.now < deadline { await Task.yield() }
        model.message()
        while !(session.log.filter { $0.hasPrefix("message-person") }.count == 2 && model.opening)
            && ContinuousClock.now < deadline
        { await Task.yield() }
        gate.signal()
        await model.idle()
        XCTAssertTrue(model.opening, "the stale view is dropped; the fresh one is still pending")
        XCTAssertNil(model.view?.messageError)
        XCTAssertTrue(model.view?.messagePending == true)
    }

    func testRejectedShowsItsTextUntilTheNextTry() async {
        session.messageOutcome = .rejected(text: "Not connected yet.")
        let model = await started()
        model.message()
        await model.idle()
        XCTAssertEqual(model.rejection, "Not connected yet.")
        XCTAssertFalse(model.opening)
        session.messageOutcome = .pending
        model.message()
        XCTAssertNil(model.rejection)
        await model.idle()
    }

    func testNothingOpensAfterLeavingWhileAskingForAMessage() async {
        session.messageOutcome = .pending
        let model = await started()
        var opened: [String] = []
        model.openConversation = { opened.append($0) }
        model.message()
        await model.idle()
        model.leave()
        model.changed([.conversations])
        await model.idle()
        XCTAssertEqual(opened, [])
    }

    // MARK: From the session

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

    func testTheProfileOnScreenIsReusedForTheSamePersonAndAnotherReplacesIt() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        XCTAssertTrue(s.profile(user: "U2") === a)
        a.start()
        await a.idle()
        _ = s.profile(user: "U2")
        XCTAssertEqual(calls, ["open-profile U2"], "a repeat tap opens no second viewer")
        let b = s.profile(user: "U3")!
        XCTAssertFalse(a === b)
    }

    func testClosingEndsTheProfileOnce() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        a.start()
        await a.idle()
        s.close(a)
        s.close(a)
        XCTAssertEqual(calls, ["open-profile U2", "close-profile U2"])
        XCTAssertFalse(session.log.contains("blur"))
        XCTAssertFalse(s.profile(user: "U2") === a, "an ended model is not reused")
    }

    func testTheSessionChangesPauseAndLeaveReachTheProfile() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        a.start()
        await a.idle()
        box.listener?.onChanged(kinds: [.profile(user: "U2")])
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        await a.idle()
        XCTAssertEqual(session.profileAsks.count, 2)
        s.leave()
        XCTAssertTrue(a.ended)
        XCTAssertEqual(calls, ["open-profile U2", "close-profile U2"])
    }

    func testAProfileAskedBeforeTheSessionIsReadyOpensWhenItIs() async {
        let session = session
        let box = box
        let s = SessionModel(
            key: "W1", title: "Northwind", open: { box.record($0); return session }, failureText: { _ in "" })
        await s.opened()
        let a = s.profile(user: "U2")!
        a.start()
        XCTAssertTrue(calls.isEmpty)
        box.listener?.onReady()
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        await a.idle()
        XCTAssertEqual(calls, ["open-profile U2"])
    }
}
