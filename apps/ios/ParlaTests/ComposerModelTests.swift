import ParlaKit
import XCTest

@testable import Parla

@MainActor
final class ComposerModelTests: XCTestCase {
    private let session = FakeWorkspaceSession()

    private func model() -> ComposerModel {
        ComposerModel(session: session, conversation: "C1")
    }

    private func opened() async -> ComposerModel {
        let model = model()
        model.start()
        await model.idle()
        return model
    }

    /// Opened with a typed "hi" the core has already seen.
    private func typed(_ text: String = "hi") async -> ComposerModel {
        let model = await opened()
        model.edit(text)
        await model.idle()
        return model
    }

    /// I-08: no send button until there is text.
    func testSendShowsOnlyOnceThereIsText() {
        XCTAssertFalse(ComposerBar.showsSend(text: ""))
        XCTAssertFalse(ComposerBar.showsSend(text: "  \n "))
        XCTAssertTrue(ComposerBar.showsSend(text: "hi"))
    }

    func testOpenLoadsTheDraftAndThePlaceholderOnce() async {
        session.composerView = ComposerView(draft: "hello", placeholder: "Message #general", canSend: true, alsoSendLabel: nil)
        let model = model()
        XCTAssertFalse(model.ready)
        model.start()
        model.start()
        await model.idle()
        XCTAssertEqual(session.log, ["composer C1"])
        XCTAssertEqual(model.text, "hello")
        XCTAssertEqual(model.placeholder, "Message #general")
        XCTAssertTrue(model.canSend)
        XCTAssertTrue(model.ready)
    }

    func testTypingSetsTheDraftAndCanSendFromTheCore() async {
        let model = await opened()
        model.edit("hi")
        XCTAssertEqual(model.text, "hi")
        await model.idle()
        XCTAssertEqual(session.log, ["composer C1", "draft C1 hi"])
        XCTAssertTrue(model.canSend)
        session.draftState = { _ in ComposerState(canSend: false) }
        model.edit("  ")
        await model.idle()
        XCTAssertFalse(model.canSend, "the core says a blank text cannot be sent")
    }

    func testAnUnchangedTextIsNotSentToTheCoreAgain() async {
        let model = await typed()
        model.edit("hi")
        await model.idle()
        XCTAssertEqual(session.log, ["composer C1", "draft C1 hi"])
    }

    func testTypingBeforeTheDraftIsLoadedIsIgnored() async {
        let model = model()
        model.edit("early")
        await model.idle()
        XCTAssertEqual(model.text, "")
        XCTAssertTrue(session.log.isEmpty)
    }

    func testOnlyTheLatestEditSetsCanSend() async {
        let model = await opened()
        session.draftState = { $0 == "a" ? ComposerState(canSend: true) : ComposerState(canSend: false) }
        model.edit("a")
        model.edit("")
        await model.idle()
        XCTAssertEqual(session.log, ["composer C1", "draft C1 a", "draft C1 "])
        XCTAssertFalse(model.canSend, "the answer for the older edit does not win")
    }

    func testSentClearsTheFieldAndQueuesAnEmptyDraft() async {
        let model = await typed()
        var sent = 0
        model.send { sent += 1 }
        await model.idle()
        XCTAssertEqual(session.log, ["composer C1", "draft C1 hi", "send C1 hi false", "draft C1 "])
        XCTAssertEqual(model.text, "")
        XCTAssertFalse(model.canSend)
        XCTAssertNil(model.rejection)
        XCTAssertEqual(sent, 1)
    }

    func testTextTypedAfterTheTapIsKept() async {
        let model = await typed()
        session.sendBlocking = true
        var sent = 0
        model.send { sent += 1 }
        await session.waitUntilSendEntered()
        model.edit("hi there")
        session.sendBlocking = false
        session.sendGate.signal()
        await model.idle()
        XCTAssertEqual(model.text, "hi there")
        XCTAssertEqual(sent, 1)
        XCTAssertFalse(session.log.contains("draft C1 "), "the field is not cleared, so no empty draft")
    }

    func testRejectedKeepsTheTextAndShowsTheLineUntilTheNextEdit() async {
        session.sendOutcome = .rejected(text: "Not connected yet")
        let model = await typed()
        var sent = 0
        model.send { sent += 1 }
        await model.idle()
        XCTAssertEqual(model.text, "hi")
        XCTAssertEqual(model.rejection, "Not connected yet")
        XCTAssertEqual(sent, 0)
        model.edit("hi!")
        XCTAssertNil(model.rejection)
    }

    func testNothingIsSentWhileTheCoreSaysItCannotBe() async {
        session.draftState = { _ in ComposerState(canSend: false) }
        let model = await typed("   ")
        model.send {}
        await model.idle()
        XCTAssertFalse(session.log.contains { $0.hasPrefix("send ") })
    }

    func testASecondSendIsIgnoredWhileTheFirstRuns() async {
        let model = await typed()
        session.sendBlocking = true
        model.send {}
        await session.waitUntilSendEntered()
        model.send {}
        session.sendBlocking = false
        session.sendGate.signal()
        await model.idle()
        XCTAssertEqual(session.log.filter { $0.hasPrefix("send ") }, ["send C1 hi false"])
    }

    func testLeaveSavesTheDraftOnceAndNothingRunsAfter() async {
        let model = await typed()
        model.leave()
        model.leave()
        await model.idle()
        XCTAssertEqual(session.log.filter { $0 == "leave-composer C1" }.count, 1)
        let before = session.log
        model.edit("late")
        model.send {}
        model.pause()
        model.retrySend("k")
        model.discardSend("k")
        model.start()
        await model.idle()
        XCTAssertEqual(session.log, before)
        XCTAssertEqual(model.text, "hi")
    }

    func testLeaveKeepsTheDraftBeforeItInOrder() async {
        let model = await opened()
        model.edit("hi")
        model.leave()
        await model.idle()
        XCTAssertEqual(session.log, ["composer C1", "draft C1 hi", "leave-composer C1"])
    }

    func testPauseSavesTheDraftWithoutEnding() async {
        let model = await opened()
        model.pause()
        await model.idle()
        XCTAssertEqual(session.log, ["composer C1", "leave-composer C1"])
        model.edit("x")
        await model.idle()
        XCTAssertEqual(session.log.last, "draft C1 x")
    }

    func testRetryAndDiscardCallThrough() async {
        let model = model()
        model.retrySend("k1")
        model.discardSend("k2")
        await model.idle()
        XCTAssertEqual(session.log, ["retry-send k1", "discard-send k2"])
    }
}
