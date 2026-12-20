import ParlaKit

/// What a list does after new rows or a new scroll target, one decision so the
/// cases cannot race: a jump beats following the newest row.
enum ScrollStep: Equatable {
    case jump(String)
    case newest
    case none
}

/// The scroll bookkeeping a timeline and a thread share: the bottom tracker,
/// the core's scroll target handled once per `seq`, and whether the screen
/// jumped for the latest published view (every list handler of that one update
/// sees it, in whatever order SwiftUI runs them; the next publish clears it).
struct ScrollState {
    private var tracker = BottomTracker()
    private var handledSeq: UInt64?
    private(set) var jumpedThisUpdate = false

    var atBottom: Bool { tracker.atBottom }

    /// A new view was published.
    mutating func published() { jumpedThisUpdate = false }

    /// The row to scroll to, once per `seq` of the core's scroll target.
    mutating func pending(_ target: ScrollTo?) -> String? {
        guard let target, target.seq != handledSeq else { return nil }
        handledSeq = target.seq
        return target.key
    }

    /// Whether `target` is a scroll target not handled yet.
    func isPending(_ target: ScrollTo?) -> Bool {
        guard let target else { return false }
        return target.seq != handledSeq
    }

    /// `newestChanged`: a new last row came. A pending jump wins and clears the
    /// bottom state; otherwise the newest row is followed when the list sat there.
    mutating func step(target: ScrollTo?, live: Bool, newestChanged: Bool) -> ScrollStep {
        if let key = pending(target) {
            tracker.jumped()
            jumpedThisUpdate = true
            return .jump(key)
        }
        if newestChanged, !jumpedThisUpdate, followNewest(live: live) { return .newest }
        return .none
    }

    mutating func followNewest(live: Bool) -> Bool {
        guard live else { return false }
        return tracker.onNewest()
    }

    mutating func userScrolled() { tracker.userScrolled() }

    /// A position report: the value to tell the core, or `nil` while an insert settles.
    mutating func report(_ value: Bool) -> Bool? { tracker.report(value) }
}
