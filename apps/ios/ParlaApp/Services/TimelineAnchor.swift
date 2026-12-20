import ParlaKit

/// Which row keeps its place when older rows land above it. Chosen by item
/// kind, never by reading a key.
enum TimelineAnchor {
    /// The first message of a view (a day divider above it moves with the page).
    static func firstMessageKey(_ items: [TimelineItem]) -> String? {
        items.first { if case .message = $0.kind { true } else { false } }?.key
    }

    /// Whether `key` now has rows above it in `next`: older rows landed.
    static func shifted(from key: String, in next: [String]) -> Bool {
        guard let at = next.firstIndex(of: key) else { return false }
        return at > 0
    }
}
