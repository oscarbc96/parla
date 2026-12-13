import SwiftUI

/// Stands in for the sign-in screen until it lands.
struct SignInPlaceholderView: View {
    let strings: Strings
    let card: ServiceCard

    var body: some View {
        VStack(spacing: ParlaTokens.space6) {
            Text(strings("mobile-signin-placeholder", ["name": card.name]))
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.textMuted)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .padding(.horizontal, ParlaTokens.mobileWelcomeSidePadding)
        .navigationTitle(card.name)
        .navigationBarTitleDisplayMode(.inline)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
    }
}
