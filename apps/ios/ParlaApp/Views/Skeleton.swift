import SwiftUI

/// Placeholder rows while a screen has nothing to show yet (board IosStates).
/// Still: nothing animates while the app waits.
struct SkeletonRows: View {
    /// What VoiceOver reads when there is no caption.
    let label: String
    /// The line shown above the rows, if any.
    var caption: String?
    @ScaledMetric(relativeTo: .footnote) var avatar = ParlaTokens.mobileTimelineAvatar

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space8) {
            if let caption {
                Text(caption)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
            }
            ForEach(0..<4, id: \.self) { _ in
                HStack(alignment: .top, spacing: ParlaTokens.space5) {
                    bar.frame(width: avatar, height: avatar)
                    VStack(alignment: .leading, spacing: ParlaTokens.space4) {
                        bar.frame(width: ParlaTokens.mobileTimelineImageTile, height: ParlaTokens.space5)
                        bar.frame(height: ParlaTokens.space5)
                    }
                }
            }
        }
        .padding(ParlaTokens.mobileCardMargin)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(caption ?? label)
    }

    private var bar: some View {
        RoundedRectangle(cornerRadius: ParlaTokens.radiusMd, style: .continuous)
            .fill(ParlaTokens.bgSkeleton)
    }
}
