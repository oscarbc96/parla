import SwiftUI
import Lottie

/// The brand intro animation on the theme background. It plays the two second
/// intro and stops before the idle loop, so the hand-off to the app is the same
/// length on every launch.
struct SplashView: View {
    @Environment(\.colorScheme) private var colorScheme

    private var animationName: String {
        colorScheme == .dark ? "parla-logo-intro-dark" : "parla-logo-intro"
    }

    var body: some View {
        LottieView(animation: .named(animationName))
            .playbackMode(.playing(.marker("intro", loopMode: .playOnce)))
            .resizable()
            .frame(width: 240, height: 240)
            .accessibilityLabel("Parla")
    }
}
