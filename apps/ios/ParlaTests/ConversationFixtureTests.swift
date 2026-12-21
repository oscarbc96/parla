import ParlaKit
import SwiftUI
import XCTest

@testable import Parla

/// The demo workspace of the core, through the models the app uses: its real
/// timeline, rendered.
@MainActor
final class ConversationFixtureTests: XCTestCase {
    private var environment: SessionEnvironment?
    private let strings = Strings { id, _ in id }

    private func sessionModel() async throws -> SessionModel {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let core = try ParlaCore(dataDir: dir.path)
        let (environment, entry) = try SidebarFixture.environment(core: core)
        self.environment = environment
        let model = environment.model(for: entry)
        await model.opened()
        let deadline = ContinuousClock.now + .seconds(20)
        while ContinuousClock.now < deadline {
            if case .ready = model.phase { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        return model
    }

    /// The conversation, once the core's first page left the loading state.
    private func opened(_ id: String) async throws -> ConversationModel {
        let session = try await sessionModel()
        let conversation = try XCTUnwrap(session.conversation(id: id, title: id))
        conversation.start()
        let deadline = ContinuousClock.now + .seconds(20)
        while ContinuousClock.now < deadline {
            await conversation.idle()
            if let view = conversation.view {
                if case .loading = view.top {} else if case .none = view.top {} else { return conversation }
            }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("\(id) never loaded: \(String(describing: conversation.view?.top))")
        return conversation
    }

    private func rows(_ view: ParlaKit.TimelineView) -> [MessageRow] {
        view.items.compactMap { if case .message(let row) = $0.kind { row } else { nil } }
    }

    func testGeneralHasDayNewAndMessagesAndOffersOlderOnes() async throws {
        let conversation = try await opened("C1")
        let view = try XCTUnwrap(conversation.view)
        guard case .loadOlder = view.top else { return XCTFail("top \(view.top)") }
        let kinds = view.items.map(\.kind)
        XCTAssertTrue(kinds.contains { if case .day = $0 { true } else { false } })
        XCTAssertEqual(kinds.filter { if case .new = $0 { true } else { false } }.count, 1)
        XCTAssertEqual(rows(view).count, 50)
        XCTAssertEqual(Set(view.items.map(\.key)).count, view.items.count, "keys are unique")
    }

    func testRoadmapIsEmptyAndTheDirectMessageStartsWithItsIntro() async throws {
        let roadmap = try await opened("C6")
        guard case .empty? = roadmap.view?.top else { return XCTFail("top \(String(describing: roadmap.view?.top))") }
        let direct = try await opened("D0")
        guard case .intro(let title, _)? = direct.view?.top else { return XCTFail("top") }
        XCTAssertEqual(title, "Ada Lovelace")
        XCTAssertEqual(rows(try XCTUnwrap(direct.view)).count, 3)
    }

    /// Height and number of distinct pixels of a view drawn at a fixed width.
    private func render<V: View>(_ view: V) throws -> (height: CGFloat, distinct: Int) {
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
        return (image.size.height, seen.count)
    }

    func testEveryDemoRowDraws() async throws {
        let conversation = try await opened("C1")
        let all = rows(try XCTUnwrap(conversation.view))
        for row in all {
            let drawn = try render(MessageRowView(strings: strings, row: row, onTap: { _ in }))
            XCTAssertGreaterThan(drawn.height, 0, row.ts)
            if !row.blocks.isEmpty { XCTAssertGreaterThan(drawn.distinct, 1, "\(row.ts) drew nothing") }
        }
        // A grouped row is shorter than the same row with its header.
        let first = try XCTUnwrap(all.first { !$0.grouped && !$0.notice && !$0.blocks.isEmpty })
        var grouped = first
        grouped.grouped = true
        XCTAssertLessThan(
            try render(MessageRowView(strings: strings, row: grouped, onTap: { _ in })).height,
            try render(MessageRowView(strings: strings, row: first, onTap: { _ in })).height)
    }

    func testTheScreenBuildsOverEveryTopEdge() async throws {
        for id in ["C1", "C6", "D0"] {
            let conversation = try await opened(id)
            let host = UIHostingController(
                rootView: NavigationStack { ConversationScreen(strings: strings, model: conversation, onTap: { _ in }, onThread: { _ in }) })
            host.view.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
            host.view.layoutIfNeeded()
            XCTAssertGreaterThan(host.sizeThatFits(in: CGSize(width: 390, height: 844)).height, 0, id)
        }
    }
}
