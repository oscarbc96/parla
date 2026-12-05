import SwiftUI
import ParlaKit

@main
struct ParlaApp: App {
    var body: some Scene {
        WindowGroup {
            RootView()
        }
    }
}

/// Shows the animated brand intro while the core starts, then fades into the
/// first screen. The intro also covers the native launch screen, so the splash
/// is the same mark in both light and dark.
struct RootView: View {
    @State private var showingSplash = true
    @State private var status = "Starting Parla…"

    var body: some View {
        ZStack {
            Color("BrandBackground").ignoresSafeArea()
            if showingSplash {
                SplashView()
                    .transition(.opacity)
            } else {
                LaunchView(status: status)
                    .transition(.opacity)
            }
        }
        .task { await start() }
    }

    private func start() async {
        let started = ContinuousClock.now
        status = await Task.detached(priority: .userInitiated) {
            do {
                let support = FileManager.default.urls(
                    for: .applicationSupportDirectory,
                    in: .userDomainMask
                )[0]
                let core = try ParlaCore(
                    dataDir: support.appendingPathComponent("Parla", isDirectory: true).path
                )
                let info = core.info()
                return "\(info.name) \(info.version) · \(core.ping())"
            } catch {
                return "Parla core failed: \(error)"
            }
        }.value
        let minimum = Duration.milliseconds(2200)
        let elapsed = ContinuousClock.now - started
        if elapsed < minimum {
            try? await Task.sleep(for: minimum - elapsed)
        }
        withAnimation(.easeOut(duration: 0.3)) {
            showingSplash = false
        }
    }
}

/// Placeholder for the first native screen. It proves the Rust core is linked
/// and callable from Swift; replace the body with the real views.
struct LaunchView: View {
    let status: String

    var body: some View {
        Text(status)
            .multilineTextAlignment(.center)
            .padding(24)
    }
}
