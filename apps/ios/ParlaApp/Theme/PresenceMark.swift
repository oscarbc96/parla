import ParlaKit
import SwiftUI

/// A person's presence as a shape, never colour alone: active is a filled
/// dot, away a ring, do not disturb a barred dot, offline a dashed ring.
/// Unknown draws nothing. Shared by the sidebar rows and the profile.
struct PresenceMark: View {
    let kind: PresenceKind
    /// The stroke of a ring or bar: thin on a sidebar row, heavier on the profile.
    let ring: CGFloat
    @ScaledMetric private var side = ParlaTokens.mobileSidebarPresenceDot

    /// The profile's mark.
    init(kind: PresenceKind) {
        self.kind = kind
        ring = ParlaTokens.mobileProfilePresenceRing
    }

    /// A sidebar row's mark.
    init(presence: SidebarPresence) {
        switch presence {
        case .active: kind = .active
        case .away: kind = .away
        }
        ring = ParlaTokens.mobileBorderWidth
    }

    var body: some View {
        Group {
            switch kind {
            case .active:
                Circle().fill(ParlaTokens.presenceActive)
            case .away:
                Circle().strokeBorder(ParlaTokens.presenceAway, lineWidth: ring)
            case .dnd:
                Circle().fill(ParlaTokens.presenceDnd)
                    .overlay(
                        Rectangle().fill(ParlaTokens.bgApp)
                            .frame(height: ring)
                            .padding(.horizontal, side / 5))
            case .offline:
                Circle().strokeBorder(
                    ParlaTokens.textSubtle,
                    style: StrokeStyle(
                        lineWidth: ring, dash: [side / 5, side / 5]))
            case .unknown:
                EmptyView()
            }
        }
        .frame(width: side, height: side)
        .accessibilityHidden(true)
    }
}
