import XCTest

@testable import Parla

final class StartRouteTests: XCTestCase {
    func testNoArgumentStartsOnWelcome() {
        XCTAssertNil(StartRoute.parse(["Parla"]))
    }

    func testServiceArgument() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "service"]), .service)
    }

    func testUnknownOrMissingValueIsIgnored() {
        XCTAssertNil(StartRoute.parse(["Parla", "-ParlaStartRoute", "nope"]))
        XCTAssertNil(StartRoute.parse(["Parla", "-ParlaStartRoute"]))
    }
}
