import Foundation
import ParlaKit
import Security

/// The phone keychain behind the core's `PlatformKeychain`. Calls are
/// synchronous: the bridge polls each one once, so they stay inline Security
/// framework calls with no queue of their own. One generic password per url
/// (`kSecAttrService`), account in `kSecAttrAccount`, readable after the first
/// unlock and never copied to another device.
final class KeychainStore: PlatformKeychain {
    /// The service name every item of this app is stored under. Tests pass
    /// their own so they never touch real sign-ins.
    private let namespace: String?

    init(namespace: String? = nil) {
        self.namespace = namespace
    }

    private func service(_ url: String) -> String {
        namespace.map { "\($0)/\(url)" } ?? url
    }

    private func query(_ url: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service(url),
        ]
    }

    func read(url: String) throws -> KeychainEntry? {
        var request = query(url)
        request[kSecReturnAttributes as String] = true
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw Self.failure(status) }
        guard let attributes = item as? [String: Any],
            let secret = attributes[kSecValueData as String] as? Data
        else { return nil }
        let account = attributes[kSecAttrAccount as String] as? String ?? ""
        return KeychainEntry(account: account, secret: secret)
    }

    func write(url: String, account: String, secret: Data) throws {
        let changes: [String: Any] = [
            kSecAttrAccount as String: account,
            kSecValueData as String: secret,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var status = SecItemUpdate(query(url) as CFDictionary, changes as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(query(url).merging(changes) { $1 } as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw Self.failure(status) }
    }

    func delete(url: String) throws {
        let status = SecItemDelete(query(url) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Self.failure(status) }
    }

    /// Maps a Security status to the bridge's failure kinds.
    static func failure(_ status: OSStatus) -> KeychainFailure {
        switch status {
        case errSecInteractionNotAllowed:
            return .Locked
        case errSecAuthFailed, errSecMissingEntitlement:
            return .Denied
        default:
            let message = SecCopyErrorMessageString(status, nil) as String? ?? ""
            return .Failed(detail: "\(status) \(message)")
        }
    }
}
