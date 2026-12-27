import Foundation

/// The picked themes' colours over the generated tokens, by token name, as
/// 0xAARRGGBB. Read by every `ParlaTokens` colour, from any thread.
enum ThemeOverrides {
    private static let lock = NSLock()
    // Guarded by `lock`.
    nonisolated(unsafe) private static var light: [String: UInt32] = [:]
    nonisolated(unsafe) private static var dark: [String: UInt32] = [:]

    static func value(_ name: String, dark isDark: Bool) -> UInt32? {
        lock.withLock { isDark ? dark[name] : light[name] }
    }

    /// Whether anything changed.
    static func set(light newLight: [String: UInt32], dark newDark: [String: UInt32]) -> Bool {
        lock.withLock {
            if newLight == light && newDark == dark { return false }
            light = newLight
            dark = newDark
            return true
        }
    }
}

/// Tells the screens on show that the colours changed.
@MainActor
final class ThemeStore: ObservableObject {
    static let shared = ThemeStore()
    @Published private(set) var revision = 0

    func apply(light: [String: UInt32], dark: [String: UInt32]) {
        if ThemeOverrides.set(light: light, dark: dark) { revision += 1 }
    }
}
