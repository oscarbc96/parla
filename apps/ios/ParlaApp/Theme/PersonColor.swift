import ParlaKit
import SwiftUI

extension Color {
    /// The avatar fill behind `name`'s initials: the colour the desktop draws
    /// for that name, darker while increased contrast is on. Its text is
    /// `ParlaTokens.avatarText`.
    static func person(_ name: String) -> Color {
        Color(UIColor { traits in
            let value = personColor(name: name, highContrast: traits.accessibilityContrast == .high)
            return UIColor(
                red: CGFloat((value >> 16) & 0xFF) / 255,
                green: CGFloat((value >> 8) & 0xFF) / 255,
                blue: CGFloat(value & 0xFF) / 255,
                alpha: 1
            )
        })
    }
}
