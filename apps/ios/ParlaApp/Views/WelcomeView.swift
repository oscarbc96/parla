import ParlaKit
import SwiftUI

/// First screen (board IosWelcome): the logo, the promise, three reasons and
/// the way in. It scrolls when text is longer than the screen is tall.
struct WelcomeView: View {
    let strings: Strings
    /// The reasons, worded by the core for this platform.
    let features: [WelcomeFeature]
    let onStart: () -> Void

    /// Maps the core's neutral icon ids to SF Symbols.
    private func symbol(for icon: String) -> String {
        switch icon {
        case "battery": "bolt"
        case "encrypted": "lock.shield"
        default: "square.grid.2x2"
        }
    }

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: ParlaTokens.mobileWelcomeGap) {
                    Image("ParlaLogo")
                        .resizable()
                        .scaledToFit()
                        .frame(width: ParlaTokens.mobileWelcomeLogo, height: ParlaTokens.mobileWelcomeLogo)
                        .accessibilityHidden(true)

                    VStack(alignment: .leading, spacing: ParlaTokens.space4) {
                        Text(strings("mobile-welcome-title"))
                            .parlaFont(ParlaTokens.mobileFontLargeTitle, .bold, relativeTo: .largeTitle)
                            .foregroundStyle(ParlaTokens.textDefault)
                            .accessibilityAddTraits(.isHeader)
                        Text(strings("mobile-welcome-subtitle"))
                            .parlaFont(ParlaTokens.mobileFontBody)
                            .foregroundStyle(ParlaTokens.textMuted)
                    }

                    VStack(alignment: .leading, spacing: ParlaTokens.space6) {
                        ForEach(features, id: \.id) { feature in
                            FeatureRow(
                                symbol: symbol(for: feature.icon),
                                title: feature.title,
                                text: feature.body)
                        }
                    }

                    Spacer(minLength: ParlaTokens.space6)

                    VStack(spacing: ParlaTokens.space5) {
                        Button(action: onStart) {
                            Text(strings("onboarding-get-started"))
                                .parlaFont(ParlaTokens.mobileFontBody, .semibold)
                                .foregroundStyle(ParlaTokens.accentText)
                                .frame(maxWidth: .infinity, minHeight: ParlaTokens.mobileButtonHeight)
                                .parlaGlass(
                                    in: RoundedRectangle(
                                        cornerRadius: ParlaTokens.mobileButtonRadius,
                                        style: .continuous),
                                    tint: ParlaTokens.accentDefault)
                        }
                        .buttonStyle(.plain)
                        Text(strings("onboarding-footer"))
                            .parlaFont(ParlaTokens.fontSizeXs, relativeTo: .footnote)
                            .foregroundStyle(ParlaTokens.textSubtle)
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: .infinity)
                    }
                }
                .padding(.top, ParlaTokens.mobileWelcomeTopPadding)
                .padding(.horizontal, ParlaTokens.mobileWelcomeSidePadding)
                .padding(.bottom, ParlaTokens.mobileWelcomeBottomPadding)
                .frame(minHeight: proxy.size.height, alignment: .top)
            }
        }
        .parlaNoTopScrollEdge()
        .parlaBounceOnOverflow()
        .toolbarBackground(.hidden, for: .navigationBar)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
    }
}

private struct FeatureRow: View {
    let symbol: String
    let title: String
    let text: String

    var body: some View {
        HStack(alignment: .top, spacing: ParlaTokens.space6) {
            Image(systemName: symbol)
                .parlaFont(ParlaTokens.fontSizeXl, .semibold)
                .foregroundStyle(ParlaTokens.signalText)
                .frame(width: ParlaTokens.mobileWelcomeFeatureTile, height: ParlaTokens.mobileWelcomeFeatureTile)
                .background(
                    ParlaTokens.signalSoft,
                    in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
                )
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: ParlaTokens.space2) {
                Text(title)
                    .parlaFont(ParlaTokens.mobileFontBody, .semibold)
                    .foregroundStyle(ParlaTokens.textDefault)
                    .fixedSize(horizontal: false, vertical: true)
                Text(text)
                    .parlaFont(ParlaTokens.fontSizeMd)
                    .foregroundStyle(ParlaTokens.textMuted)
                    // Wrap to as many lines as it needs; never cut with "...".
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .combine)
    }
}
