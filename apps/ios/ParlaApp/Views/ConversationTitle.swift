import SwiftUI

/// The navigation bar's title: the name (with its kind's glyph) over a line.
struct ConversationTitle: View {
    var glyph: String?
    let title: String
    let subtitle: String

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: ParlaTokens.space2) {
                if let glyph {
                    Image(systemName: glyph)
                        .parlaFont(ParlaTokens.fontSizeSm, .semibold)
                        .accessibilityHidden(true)
                }
                Text(title)
                    .parlaFont(ParlaTokens.mobileFontBody, .semibold)
            }
            .foregroundStyle(ParlaTokens.textDefault)
            if !subtitle.isEmpty {
                Text(subtitle)
                    .parlaFont(ParlaTokens.fontSizeXs, relativeTo: .caption)
                    .foregroundStyle(ParlaTokens.textMuted)
            }
        }
        .lineLimit(1)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}
