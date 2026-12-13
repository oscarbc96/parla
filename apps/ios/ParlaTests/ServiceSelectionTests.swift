import ParlaKit
import XCTest

@testable import Parla

final class ServiceSelectionTests: XCTestCase {
    private func option(_ id: String, _ name: String, available: Bool) -> SignInOption {
        SignInOption(
            id: id, name: name, initials: "XY", description: "About \(name)",
            available: available,
            capabilities: available ? ["Messages", "Threads"] : [])
    }

    private var options: [SignInOption] {
        [
            option("one", "Alpha", available: true),
            option("two", "Beta Server", available: true),
            option("later", "Gamma Chat", available: false),
        ]
    }

    /// What the core hands over: already split, with the default named.
    private func sections(_ options: [SignInOption]) -> SignInSections {
        let available = options.filter(\.available)
        return SignInSections(
            available: available, planned: options.filter { !$0.available },
            defaultId: available.first?.id)
    }

    func testKeepsTheCoreSectionsInOrder() {
        let selection = ServiceSelection(sections: sections(options))
        XCTAssertEqual(selection.available.map(\.id), ["one", "two"])
        XCTAssertEqual(selection.planned.map(\.id), ["later"])
    }

    func testTheCoreDefaultStartsSelected() {
        let selection = ServiceSelection(sections: sections(options))
        XCTAssertEqual(selection.selected?.id, "one")
    }

    func testSelectingAnAvailableServiceMovesTheSelection() {
        var selection = ServiceSelection(sections: sections(options))
        selection.select("two")
        XCTAssertEqual(selection.selected?.name, "Beta Server")
        XCTAssertTrue(selection.isSelected(selection.available[1]))
        XCTAssertFalse(selection.isSelected(selection.available[0]))
    }

    func testAPlannedOrUnknownServiceCannotBeSelected() {
        var selection = ServiceSelection(sections: sections(options))
        selection.select("later")
        XCTAssertEqual(selection.selected?.id, "one")
        selection.select("nope")
        XCTAssertEqual(selection.selected?.id, "one")
    }

    func testNothingIsSelectedWhenNothingIsAvailable() {
        let selection = ServiceSelection(sections: sections([option("later", "Gamma", available: false)]))
        XCTAssertNil(selection.selected)
    }

    func testCardCarriesTheCoreTextAsIs() {
        let card = ServiceCard(options[0])
        XCTAssertEqual(card.initials, "XY")
        XCTAssertEqual(card.description, "About Alpha")
        XCTAssertEqual(card.capabilities, ["Messages", "Threads"])
    }
}
