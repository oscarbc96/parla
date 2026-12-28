import XCTest

@testable import Parla

final class StartRouteTests: XCTestCase {
    func testDeliberatelyBrokenForCI() {
        XCTFail("PAR-451: deliberate failure, removed in the next commit")
    }

    func testThreadParses() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "thread"]), .thread)
    }

    func testProfileParses() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "profile"]), .profile)
    }

    func testNoArgumentStartsOnWelcome() {
        XCTAssertNil(StartRoute.parse(["Parla"]))
    }

    func testServiceArgument() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "service"]), .service)
    }

    func testSignInArgumentCarriesTheProvider() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "signin:native"]), .signIn("native"))
        XCTAssertNil(StartRoute.parse(["Parla", "-ParlaStartRoute", "signin:"]))
    }

    func testUnknownOrMissingValueIsIgnored() {
        XCTAssertNil(StartRoute.parse(["Parla", "-ParlaStartRoute", "nope"]))
        XCTAssertNil(StartRoute.parse(["Parla", "-ParlaStartRoute"]))
    }

    func testChannelArgumentDefaultsToC1AndCarriesAnId() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "channel"]), .channel("C1"))
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "channel:C6"]), .channel("C6"))
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "channel:D0"]), .channel("D0"))
        XCTAssertNil(StartRoute.parse(["Parla", "-ParlaStartRoute", "channel:"]))
    }

    func testParsesAppearance() {
        XCTAssertEqual(StartRoute.parse(["Parla", "-ParlaStartRoute", "appearance"]), .appearance)
    }
}
