import Foundation

/// A debug-only way to start the first-run flow deeper than Welcome, for
/// screenshots: `-ParlaStartRoute service`, `-ParlaStartRoute signin:<providerId>` or
/// `-ParlaStartRoute picker`, `-ParlaStartRoute sidebar`, `-ParlaStartRoute channel`
/// (the demo's first conversation) or `-ParlaStartRoute channel:<id>`, `-ParlaStartRoute thread` (the first thread of the demo's first
/// conversation), `-ParlaStartRoute profile` (the demo's first person), `-ParlaStartRoute appearance` (the Appearance
/// sheet over the demo's sidebar).
/// Release builds never read it.
enum StartRoute: Equatable {
    case service
    case signIn(String)
    /// The workspace picker over a fixed fake, for screenshots.
    case picker
    /// The sidebar over a fixed fake session, for screenshots.
    case sidebar
    /// A conversation of the demo workspace, for screenshots.
    case channel(String)
    /// The first thread of the demo's first conversation (`-ParlaStartRoute thread`).
    case thread
    /// The profile of the demo's first person (`-ParlaStartRoute profile`).
    case profile
    /// The Appearance sheet over the demo's sidebar.
    case appearance
    /// The person `-ParlaStartRoute profile` shows (the demo's Ada).
    static let defaultPerson = "P0"

    /// The conversation `-ParlaStartRoute channel` opens.
    static let defaultChannel = "C1"

    static func parse(_ arguments: [String]) -> StartRoute? {
        #if DEBUG
            guard let flag = arguments.firstIndex(of: "-ParlaStartRoute"),
                arguments.indices.contains(flag + 1)
            else { return nil }
            let value = arguments[flag + 1]
            if value == "service" { return .service }
            if value == "picker" { return .picker }
            if value == "sidebar" { return .sidebar }
            if value == "channel" { return .channel(defaultChannel) }
            if value == "thread" { return .thread }
            if value == "profile" { return .profile }
            if value == "appearance" { return .appearance }
            if value.hasPrefix("channel:"), value.count > "channel:".count {
                return .channel(String(value.dropFirst("channel:".count)))
            }
            if value.hasPrefix("signin:"), value.count > "signin:".count {
                return .signIn(String(value.dropFirst("signin:".count)))
            }
            return nil
        #else
            return nil
        #endif
    }
}
