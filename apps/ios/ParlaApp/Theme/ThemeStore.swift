import SwiftUI
import UIKit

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

/// Its value changes with the picked theme. It affects colour appearance, so
/// UIKit resolves the dynamic colours on screen again.
@available(iOS 17.0, *)
private struct ThemeRevisionTrait: UITraitDefinition {
    static let defaultValue = 0
    static let affectsColorAppearance = true
}

/// Tells the screens on show that the colours changed.
@MainActor
final class ThemeStore: ObservableObject {
    static let shared = ThemeStore()
    @Published private(set) var revision = 0

    func apply(light: [String: UInt32], dark: [String: UInt32]) {
        guard ThemeOverrides.set(light: light, dark: dark) else { return }
        revision += 1
        redrawWindows()
    }

    /// The `ParlaTokens` colours stay the same values across themes, so SwiftUI
    /// sees no change in them: the windows have to be told.
    private func redrawWindows() {
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows {
                if #available(iOS 17.0, *) {
                    window.traitOverrides[ThemeRevisionTrait.self] = revision
                } else {
                    // No custom traits yet: the other appearance and back.
                    let chosen = window.overrideUserInterfaceStyle
                    window.overrideUserInterfaceStyle =
                        window.traitCollection.userInterfaceStyle == .dark ? .light : .dark
                    window.overrideUserInterfaceStyle = chosen
                }
            }
        }
    }
}
