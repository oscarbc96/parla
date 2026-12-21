/// Whether the list follows the newest message. A row added at the end pushes
/// the viewport off the bottom before the scroll that keeps it there runs; that
/// shift must not be reported as "scrolled away".
struct BottomTracker {
    private(set) var atBottom = true
    private var settling = false

    /// A new last row is shown: whether to scroll to it (it was at the bottom).
    mutating func onNewest() -> Bool {
        settling = atBottom
        return settling
    }

    /// The person moved the list: any later report is theirs, not an insert's.
    /// Covers an insert that never pushed the marker off screen, which would
    /// otherwise leave the settling armed and swallow a real scroll away.
    mutating func userScrolled() {
        settling = false
    }

    /// The list jumped to a message: no insert is settling (the next report is
    /// the jump's, not an insert's). Whether it is at the bottom is the marker's
    /// next report, so a jump to a row near the newest keeps following.
    mutating func jumped() {
        settling = false
    }

    /// A position report: the value to tell the core, or `nil` while the
    /// insert settles. The scroll to the new row brings the bottom marker back
    /// into view, which ends the settling.
    mutating func report(_ value: Bool) -> Bool? {
        if settling {
            if !value { return nil }
            settling = false
        }
        atBottom = value
        return value
    }
}
