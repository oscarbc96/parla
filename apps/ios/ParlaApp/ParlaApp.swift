import ParlaKit
import SwiftUI

@main
struct ParlaApp: App {
    var body: some Scene {
        WindowGroup {
            RootView()
        }
    }
}

/// Where the first-run flow can go from Welcome.
private enum Route: Hashable {
    case service
    case signIn(String)
}

/// Shows the animated brand intro while the core starts, then fades into the
/// first-run flow: Welcome, Choose service, then sign-in (a placeholder until
/// that screen lands). The intro also covers the native launch screen, so the
/// splash is the same mark in both light and dark.
struct RootView: View {
    @State private var showingSplash = true
    @State private var core: ParlaCore?
    @State private var signInOptions: [SignInOption] = []
    @State private var failure: String?
    @State private var path: [Route] = []

    var body: some View {
        ZStack {
            Color("BrandBackground").ignoresSafeArea()
            if showingSplash {
                SplashView()
                    .transition(.opacity)
            } else if let core {
                flow(core)
                    .transition(.opacity)
            } else {
                LaunchFailureView(message: failure ?? "")
                    .transition(.opacity)
            }
        }
        .task { await start() }
    }

    private func flow(_ core: ParlaCore) -> some View {
        let strings = Strings(core: core)
        let options = signInOptions
        return NavigationStack(path: $path) {
            WelcomeView(strings: strings) { path.append(.service) }
                .toolbar(.hidden, for: .navigationBar)
                .navigationDestination(for: Route.self) { route in
                    switch route {
                    case .service:
                        ServiceView(
                            strings: strings,
                            selection: ServiceSelection(options: options),
                            onBack: { path.removeLast() },
                            onContinue: { path.append(.signIn($0.id)) }
                        )
                        .toolbar(.hidden, for: .navigationBar)
                    case .signIn(let id):
                        if let card = options.map(ServiceCard.init).first(where: { $0.id == id }) {
                            SignInPlaceholderView(
                                strings: strings, card: card,
                                onBack: { path.removeLast() }
                            )
                            .toolbar(.hidden, for: .navigationBar)
                        }
                    }
                }
        }
    }

    private func start() async {
        let launched = ContinuousClock.now
        let result = await Task.detached(priority: .userInitiated) { () -> Result<(ParlaCore, [SignInOption]), Error> in
            Result {
                let support = FileManager.default.urls(
                    for: .applicationSupportDirectory,
                    in: .userDomainMask
                )[0]
                let core = try ParlaCore(
                    dataDir: support.appendingPathComponent("Parla", isDirectory: true).path
                )
                core.followSystemLanguage()
                return (core, core.signInOptions())
            }
        }.value
        switch result {
        case .success(let (opened, options)):
            signInOptions = options
            core = opened
        case .failure(let error): failure = "\(error)"
        }
        let minimum = Duration.milliseconds(2200)
        let elapsed = ContinuousClock.now - launched
        if elapsed < minimum {
            try? await Task.sleep(for: minimum - elapsed)
        }
        withAnimation(.easeOut(duration: 0.3)) {
            showingSplash = false
        }
    }
}

/// Shown only when the Rust core cannot open its data directory.
struct LaunchFailureView: View {
    let message: String

    var body: some View {
        Text(message)
            .parlaFont(ParlaTokens.fontSizeMd)
            .foregroundStyle(ParlaTokens.textMuted)
            .multilineTextAlignment(.center)
            .padding(ParlaTokens.space8)
    }
}
