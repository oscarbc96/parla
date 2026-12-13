import Foundation
import ParlaKit

/// The shared mobile strings: every text comes from the core's Fluent catalog
/// (`crates/mobile/ffi/i18n`), so iOS and Android say the same thing.
struct Strings {
    private let lookup: (String, [String: String]) -> String

    init(core: ParlaCore) {
        lookup = { id, args in core.localize(id: id, args: args) }
    }

    /// For previews and tests.
    init(lookup: @escaping (String, [String: String]) -> String) {
        self.lookup = lookup
    }

    func callAsFunction(_ id: String, _ args: [String: String] = [:]) -> String {
        lookup(id, args)
    }

    /// Where the keys live, named for the platform (a catalog id).
    static let keystoreId = "mobile-keystore-ios"
}

extension ParlaCore {
    /// Applies the system language to the core's strings.
    func followSystemLanguage() {
        setLocale(code: Locale.preferredLanguages.first ?? "en")
    }
}
