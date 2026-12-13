import SwiftUI

/// Stands in for the sign-in screen until it lands.
struct SignInPlaceholderView: View {
    let strings: Strings
    let card: ServiceCard
    let onBack: () -> Void

    var body: some View {
        VStack(spacing: ParlaTokens.space6) {
            Text(strings("mobile-signin-placeholder", ["name": card.name]))
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.textMuted)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .padding(.horizontal, ParlaTokens.mobileWelcomeSidePadding)
        .toolbarBackground(.hidden, for: .navigationBar)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .safeAreaInset(edge: .top, spacing: 0) {
            GlassBackButton(label: strings("onboarding-back"), action: onBack)
                .padding(.horizontal, ParlaTokens.mobileCardMargin)
                .padding(.top, ParlaTokens.space3)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
