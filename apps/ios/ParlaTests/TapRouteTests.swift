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

    func testThePartsNotYetShownDoNothing() async {
        let s = await readySession()
        for action in [
            TapAction.openThread(workspace: "W1", conversation: "C1", root: "1", reply: nil),
            .showPerson(workspace: "W1", user: "U1"), .none,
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
}
