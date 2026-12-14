import XCTest

@testable import Parla

/// Runs against the simulator keychain under a private namespace.
final class KeychainStoreTests: XCTestCase {
    private let url = "https://keychain-test.invalid/\(UUID().uuidString)"
    private let store = KeychainStore(namespace: "parla-tests")

    override func tearDown() {
        try? store.delete(url: url)
        super.tearDown()
    }

    func testMissingEntryReadsAsNil() throws {
        XCTAssertNil(try store.read(url: url))
    }

    func testWriteReadAndUpsert() throws {
        try store.write(url: url, account: "one", secret: Data([1, 2, 3]))
        let first = try store.read(url: url)
        XCTAssertEqual(first?.account, "one")
        XCTAssertEqual(first?.secret, Data([1, 2, 3]))

        try store.write(url: url, account: "two", secret: Data([9]))
        let second = try store.read(url: url)
        XCTAssertEqual(second?.account, "two")
        XCTAssertEqual(second?.secret, Data([9]))
    }

    func testDeleteRemovesAndMissingIsOk() throws {
        try store.write(url: url, account: "one", secret: Data([1]))
        try store.delete(url: url)
        XCTAssertNil(try store.read(url: url))
        XCTAssertNoThrow(try store.delete(url: url))
    }

    func testFailureMapping() {
        XCTAssertEqual(KeychainStore.failure(errSecInteractionNotAllowed), .locked)
        XCTAssertEqual(KeychainStore.failure(errSecAuthFailed), .denied)
        XCTAssertEqual(KeychainStore.failure(errSecMissingEntitlement), .denied)
        if case .failed(let detail) = KeychainStore.failure(errSecParam) {
            XCTAssertTrue(detail.hasPrefix("\(errSecParam)"))
        } else {
            XCTFail("expected failed")
        }
    }
}
