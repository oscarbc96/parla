import SwiftUI

/// Minimal result of a finished sign-in: the workspaces it found. The
/// workspace picker (the next slice) replaces it.
struct SignInResultView: View {
    let strings: Strings
    let names: [String]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: ParlaTokens.space6) {
                Text(strings("mobile-signin-result-body"))
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(ParlaTokens.textMuted)
                VStack(spacing: ParlaTokens.space5) {
                    ForEach(Array(names.enumerated()), id: \.offset) { _, name in
                        Text(name)
                            .parlaFont(ParlaTokens.fontSizeLg, .semibold)
                            .foregroundStyle(ParlaTokens.textDefault)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(ParlaTokens.mobileCardPadding)
                            .background(
                                ParlaTokens.bgSurface,
                                in: RoundedRectangle(
                                    cornerRadius: ParlaTokens.mobileCardRadius, style: .continuous))
                    }
                }
            }
            .padding(.horizontal, ParlaTokens.mobileCardMargin)
            .padding(.top, ParlaTokens.space6)
        }
        .parlaNoTopScrollEdge()
        .navigationTitle(strings("mobile-signin-result-title"))
        .navigationBarTitleDisplayMode(.large)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
    }
}
