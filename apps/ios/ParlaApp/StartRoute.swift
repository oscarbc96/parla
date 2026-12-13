import Foundation

/// A debug-only way to start the first-run flow deeper than Welcome, for
/// screenshots: `-ParlaStartRoute service`. Release builds never read it.
enum StartRoute: Equatable {
    case service

    static func parse(_ arguments: [String]) -> StartRoute? {
        #if DEBUG
            guard let flag = arguments.firstIndex(of: "-ParlaStartRoute"),
                arguments.indices.contains(flag + 1)
            else { return nil }
            switch arguments[flag + 1] {
            case "service": return .service
            default: return nil
            }
        #else
            return nil
        #endif
    }
}
