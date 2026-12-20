import ParlaKit
import SwiftUI
import XCTest

@testable import Parla

/// Where a core `TapAction` takes the route stack.
@MainActor
final class TapRouteTests: XCTestCase {
    private let session = FakeWorkspaceSession()
    private let box = ListenerBox()

    private func readySession(key: String = "W1") async -> SessionModel {
        let session = session
        let box = box
        let model = SessionModel(
            key: key, title: "Northwind", open: { box.record($0); return session }, failureText: { _ in "" })
        await model.opened()
        box.listener?.onReady()
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        await model.idle()
        return model
    }

    private func open(
        _ id: String, workspace: String = "W1", message: String? = nil
    ) -> TapAction {
        .openConversation(workspace: workspace, conversation: id, message: message)
    }

    func testAWebLinkGoesToTheSystem() {
        let step = RootView.follow(.openUrl(url: "https://example.com/a"), shown: [], path: [])
        guard case .openURL(let url) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(url.absoluteString, "https://example.com/a")
    }

    func testAnAddressThatIsNotAURLDoesNothing() {
        guard case .none = RootView.follow(.openUrl(url: ""), shown: [], path: []) else {
            return XCTFail("expected none")
        }
    }

    func testNoneDoesNothing() async {
        let s = await readySession()
        for action in [
            TapAction.none
        ] {
            guard case .none = RootView.follow(action, shown: [s], path: [.session(s)]) else {
                return XCTFail("\(action)")
            }
        }
    }

    func testAnUnknownWorkspaceDoesNothing() async {
        let s = await readySession()
        guard case .none = RootView.follow(open("C1", workspace: "W9"), shown: [s], path: [.session(s)]) else {
            return XCTFail("expected none")
        }
    }

    func testAConversationOpensOnTopOfItsSession() async {
        let s = await readySession()
        let step = RootView.follow(open("C2"), shown: [s], path: [.session(s)])
        guard case .show(let owner, let conversation, let path, let jump) = step else { return XCTFail("\(step)") }
        XCTAssertTrue(owner === s)
        XCTAssertEqual(conversation.id, "C2")
        XCTAssertNil(jump)
        XCTAssertEqual(path, [.session(s), .conversation(s, conversation)])
    }

    func testFollowingSelectsNothing() async {
        let s = await readySession()
        _ = RootView.follow(open("C2"), shown: [s], path: [.session(s)])
        await s.idle()
        XCTAssertTrue(session.selects.isEmpty)
    }

    // MARK: Performing a step

    func testPerformOpensAnAddressAndKeepsTheStack() async {
        let s = await readySession()
        var opened: [URL] = []
        let url = URL(string: "https://example.com")!
        let next = RootView.perform(.openURL(url), path: [.session(s)], openURL: { opened.append($0) }) { _ in }
        XCTAssertEqual(opened, [url])
        XCTAssertEqual(next, [.session(s)])
    }

    func testPerformShowsTheConversationSelectsItAndJumpsOnTheShownModel() async {
        let s = await readySession()
        let step = RootView.follow(open("C2", message: "7.1"), shown: [s], path: [.session(s)])
        let next = RootView.perform(step, path: [.session(s)], openURL: { _ in }) { _ in }
        guard case .conversation(_, let c)? = next.last else { return XCTFail("\(next)") }
        await s.idle()
        XCTAssertEqual(s.request.selected, "C2")
        c.start()
        await c.idle()
        XCTAssertEqual(session.conversationLog, ["open C2", "focus C2 true", "jump C2 7.1"])
    }

    func testPerformNonePerformsNothing() async {
        let s = await readySession()
        let next = RootView.perform(.none, path: [.session(s)], openURL: { _ in XCTFail("opened") }) { _ in }
        XCTAssertEqual(next, [.session(s)])
        await s.idle()
        XCTAssertTrue(session.selects.isEmpty)
    }

    func testTheReplacedConversationClosesWithoutABlur() async {
        let s = await readySession()
        let first = s.conversation(id: "C1", title: "one")!
        first.start()
        await first.idle()
        let step = RootView.follow(open("C2"), shown: [s], path: [.session(s), .conversation(s, first)])
        guard case .show(_, let second, _, _) = step else { return XCTFail("\(step)") }
        second.start()
        await second.idle()
        s.close(first)
        XCTAssertFalse(session.conversationLog.contains("blur"))
        XCTAssertTrue(first.ended)
        XCTAssertFalse(second.ended)
    }

    func testAConversationReplacesTheOneOnTop() async {
        let s = await readySession()
        let first = s.conversation(id: "C1", title: "one")!
        let step = RootView.follow(open("C2"), shown: [s], path: [.session(s), .conversation(s, first)])
        guard case .show(_, let second, let path, _) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(path, [.session(s), .conversation(s, second)])
        XCTAssertFalse(path.contains(.conversation(s, first)))
    }

    func testTheConversationAlreadyOnScreenIsKept() async {
        let s = await readySession()
        let first = s.conversation(id: "C1", title: "one")!
        let step = RootView.follow(open("C1", message: "9.1"), shown: [s], path: [.session(s), .conversation(s, first)])
        guard case .show(_, let same, let path, let jump) = step else { return XCTFail("\(step)") }
        XCTAssertTrue(same === first)
        XCTAssertEqual(path, [.session(s), .conversation(s, first)])
        XCTAssertEqual(jump, "9.1")
    }

    func testASessionNotOnTheStackGetsPushedWithItsConversation() async {
        let s = await readySession()
        let step = RootView.follow(open("C2"), shown: [s], path: [])
        guard case .show(_, let conversation, let path, _) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(path, [.session(s), .conversation(s, conversation)])
    }

    func testTheTitleIsTheSidebarLabelThenTheId() async {
        session.sidebarRows = [
            SidebarRowView(
                key: "C2", id: "C2", label: "random", kind: .channel, unread: false, mentions: 0, muted: false,
                level: .default, presence: nil, members: 0, liveCall: nil, external: false,
                peer: nil, status: nil, accessibilityLabel: "random")
        ]
        let s = await readySession()
        func title(_ id: String) -> String? {
            guard case .show(_, let c, _, _) = RootView.follow(open(id), shown: [s], path: []) else { return nil }
            return c.title
        }
        XCTAssertEqual(title("C2"), "random")
        XCTAssertEqual(title("C3"), "C3")
    }

    // MARK: Threads

    private func thread(
        _ root: String, conversation: String = "C1", reply: String? = nil, workspace: String = "W1"
    ) -> TapAction {
        .openThread(workspace: workspace, conversation: conversation, root: root, reply: reply)
    }

    func testAThreadOpensOnItsConversationOnItsSession() async {
        let s = await readySession()
        let step = RootView.follow(thread("5.1", reply: "5.3"), shown: [s], path: [.session(s)])
        guard case .showThread(let owner, let conversation, let model, let path, let jump) = step else {
            return XCTFail("\(step)")
        }
        XCTAssertTrue(owner === s)
        XCTAssertEqual(conversation.id, "C1")
        XCTAssertEqual(model.root, "5.1")
        XCTAssertNil(jump, "the reply rides the open of a new thread")
        XCTAssertEqual(path, [.session(s), .conversation(s, conversation), .thread(s, model)])
    }

    func testAThreadOverItsOpenConversationKeepsTheConversation() async {
        let s = await readySession()
        let c = s.conversation(id: "C1", title: "one")!
        let step = RootView.follow(thread("5.1"), shown: [s], path: [.session(s), .conversation(s, c)])
        guard case .showThread(_, let same, let model, let path, _) = step else { return XCTFail("\(step)") }
        XCTAssertTrue(same === c)
        XCTAssertEqual(path, [.session(s), .conversation(s, c), .thread(s, model)])
    }

    func testAThreadOfAnotherConversationReplacesTheConversationAndTheThread() async {
        let s = await readySession()
        let c = s.conversation(id: "C1", title: "one")!
        let old = s.thread(conversation: "C1", root: "1.1", reply: nil)!
        let step = RootView.follow(
            thread("9.1", conversation: "C2"), shown: [s],
            path: [.session(s), .conversation(s, c), .thread(s, old)])
        guard case .showThread(_, let other, let model, let path, _) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(other.id, "C2")
        XCTAssertEqual(path, [.session(s), .conversation(s, other), .thread(s, model)])
    }

    func testAnotherThreadOfTheSameConversationReplacesTheOneOnTop() async {
        let s = await readySession()
        let c = s.conversation(id: "C1", title: "one")!
        let old = s.thread(conversation: "C1", root: "1.1", reply: nil)!
        let step = RootView.follow(
            thread("2.2"), shown: [s], path: [.session(s), .conversation(s, c), .thread(s, old)])
        guard case .showThread(_, _, let model, let path, _) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(path, [.session(s), .conversation(s, c), .thread(s, model)])
        XCTAssertFalse(path.contains(.thread(s, old)))
    }

    func testTheThreadAlreadyOnTopJumpsInsteadOfOpeningAgain() async {
        let s = await readySession()
        let c = s.conversation(id: "C1", title: "one")!
        let open = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        let before: [Route] = [.session(s), .conversation(s, c), .thread(s, open)]
        let step = RootView.follow(thread("5.1", reply: "5.4"), shown: [s], path: before)
        guard case .showThread(_, _, let same, let path, let jump) = step else { return XCTFail("\(step)") }
        XCTAssertTrue(same === open)
        XCTAssertEqual(path, before)
        XCTAssertEqual(jump, "5.4")
    }

    func testAThreadOfAnUnknownWorkspaceDoesNothing() async {
        let s = await readySession()
        guard case .none = RootView.follow(thread("5.1", workspace: "W9"), shown: [s], path: [.session(s)]) else {
            return XCTFail("expected none")
        }
    }

    func testPerformShowsTheThreadAndJumpsOnTheOpenOne() async {
        let s = await readySession()
        let c = s.conversation(id: "C1", title: "one")!
        let open = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        open.start()
        await open.idle()
        let path: [Route] = [.session(s), .conversation(s, c), .thread(s, open)]
        let step = RootView.follow(thread("5.1", reply: "5.4"), shown: [s], path: path)
        let next = RootView.perform(step, path: path, openURL: { _ in }) { _ in }
        XCTAssertEqual(next, path)
        XCTAssertTrue(session.log.suffix(2) == ["open-thread C1 5.1 5.4", "close-thread C1 5.1"])
    }

    func testAConversationLinkDropsTheThreadsOfItsSession() async {
        let s = await readySession()
        let c = s.conversation(id: "C1", title: "one")!
        let t = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        let step = RootView.follow(open("C2"), shown: [s], path: [.session(s), .conversation(s, c), .thread(s, t)])
        guard case .show(_, let second, let path, _) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(path, [.session(s), .conversation(s, second)])
    }

    func testThreadsThatLeftTheStackAreTheRemovedOnes() async {
        let s = await readySession()
        let t = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        let shown = RootView.threads(in: [.session(s), .thread(s, t)])
        XCTAssertEqual(shown.count, 1)
        XCTAssertEqual(RootView.removedThreads(shown, from: [.session(s)]).count, 1)
        XCTAssertTrue(RootView.removedThreads(shown, from: [.session(s), .thread(s, t)]).isEmpty)
    }

    // MARK: People

    private func person(_ user: String, workspace: String = "W1") -> TapAction {
        .showPerson(workspace: workspace, user: user)
    }

    func testAPersonOpensTheirProfileOnTheSession() async {
        let s = await readySession()
        let step = RootView.follow(person("U2"), shown: [s], path: [.session(s)])
        guard case .showProfile(let owner, let model, let path) = step else { return XCTFail("\(step)") }
        XCTAssertTrue(owner === s)
        XCTAssertEqual(model.user, "U2")
        XCTAssertEqual(path, [.session(s), .profile(s, model)])
    }

    func testAPersonOverAThreadKeepsTheScreensUnderIt() async {
        let s = await readySession()
        let c = s.conversation(id: "C1", title: "one")!
        let t = s.thread(conversation: "C1", root: "5.1", reply: nil)!
        let before: [Route] = [.session(s), .conversation(s, c), .thread(s, t)]
        let step = RootView.follow(person("U2"), shown: [s], path: before)
        guard case .showProfile(_, let model, let path) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(path, before + [.profile(s, model)])
    }

    func testAnotherPersonReplacesTheProfileOnTop() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        let step = RootView.follow(person("U3"), shown: [s], path: [.session(s), .profile(s, a)])
        guard case .showProfile(_, let b, let path) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(path, [.session(s), .profile(s, b)])
    }

    func testTheSamePersonAlreadyOnTopKeepsItsModelAndTheStack() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        let before: [Route] = [.session(s), .profile(s, a)]
        let step = RootView.follow(person("U2"), shown: [s], path: before)
        guard case .showProfile(_, let same, let path) = step else { return XCTFail("\(step)") }
        XCTAssertTrue(same === a)
        XCTAssertEqual(path, before)
    }

    func testAPersonOfAnUnknownWorkspaceDoesNothing() async {
        let s = await readySession()
        guard case .none = RootView.follow(person("U2", workspace: "W9"), shown: [s], path: [.session(s)]) else {
            return XCTFail("expected none")
        }
    }

    func testAConversationLinkDropsTheProfilesOfItsSession() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        let step = RootView.follow(open("C2"), shown: [s], path: [.session(s), .profile(s, a)])
        guard case .show(_, let c, let path, _) = step else { return XCTFail("\(step)") }
        XCTAssertEqual(path, [.session(s), .conversation(s, c)])
    }

    func testPerformShowsTheProfileAndReturnsItsStack() async {
        let s = await readySession()
        let step = RootView.follow(person("U2"), shown: [s], path: [.session(s)])
        let next = RootView.perform(step, path: [.session(s)], openURL: { _ in }) { _ in }
        guard case .profile(_, let model)? = next.last else { return XCTFail("\(next)") }
        XCTAssertEqual(model.user, "U2")
    }

    func testProfilesThatLeftTheStackAreTheRemovedOnes() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        let shown = RootView.profiles(in: [.session(s), .profile(s, a)])
        XCTAssertEqual(shown.count, 1)
        XCTAssertEqual(RootView.removedProfiles(shown, from: [.session(s)]).count, 1)
        XCTAssertTrue(RootView.removedProfiles(shown, from: [.session(s), .profile(s, a)]).isEmpty)
    }

    func testPerformGivesTheProfileTheSessionsWayOut() async {
        let s = await readySession()
        var dismissed = 0
        let step = RootView.follow(person("U2"), shown: [s], path: [.session(s)])
        _ = RootView.perform(step, path: [.session(s)], openURL: { _ in }) { _ in dismissed += 1 }
        s.dismissConversation?()
        XCTAssertEqual(dismissed, 1, "a session failure pops the profile")
    }

    func testANewProfileOpensBeforeTheOldOneCloses() async {
        let s = await readySession()
        let a = s.profile(user: "U2")!
        a.start()
        await a.idle()
        let shown = RootView.profiles(in: [.session(s), .profile(s, a)])
        let step = RootView.follow(person("U3"), shown: [s], path: [.session(s), .profile(s, a)])
        guard case .showProfile(_, let b, let path) = step else { return XCTFail("\(step)") }
        RootView.switchProfiles(from: shown, to: path)
        await b.idle()
        let profileCalls = session.log.filter { $0.hasSuffix("U2") || $0.hasSuffix("U3") }
            .filter { $0.contains("-profile ") }
        XCTAssertEqual(profileCalls, ["open-profile U2", "open-profile U3", "close-profile U2"])
    }
}
