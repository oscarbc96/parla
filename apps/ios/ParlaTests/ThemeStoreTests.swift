import XCTest

@testable import Parla

@MainActor
final class ThemeStoreTests: XCTestCase {
    override func tearDown() async throws {
        ThemeStore.shared.apply(light: [:], dark: [:])
    }

    func testAPickedThemeReplacesOnlyItsColoursInItsAppearance() {
        let before = ThemeStore.shared.revision
        ThemeStore.shared.apply(light: ["bgApp": 0xFF10_2030], dark: [:])
        XCTAssertEqual(ThemeOverrides.value("bgApp", dark: false), 0xFF10_2030)
        XCTAssertNil(ThemeOverrides.value("bgApp", dark: true))
        XCTAssertNil(ThemeOverrides.value("textDefault", dark: false))
        XCTAssertEqual(ThemeStore.shared.revision, before + 1)
        ThemeStore.shared.apply(light: ["bgApp": 0xFF10_2030], dark: [:])
        XCTAssertEqual(ThemeStore.shared.revision, before + 1)
    }
}
