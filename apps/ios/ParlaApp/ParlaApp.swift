import SwiftUI
import ParlaKit

@main
struct ParlaApp: App {
    var body: some Scene {
        WindowGroup {
            LaunchView()
        }
    }
}

/// Placeholder for the first native screen. It proves the Rust core is linked
/// and callable from Swift; replace the body with the real views.
struct LaunchView: View {
    @State private var status = "Starting Parla…"

    var body: some View {
        Text(status)
            .task {
                do {
                    let support = FileManager.default.urls(
                        for: .applicationSupportDirectory,
                        in: .userDomainMask
                    )[0]
                    let core = try ParlaCore(
                        dataDir: support.appendingPathComponent("Parla", isDirectory: true).path
                    )
                    let info = core.info()
                    status = "\(info.name) \(info.version) · \(core.ping())"
                } catch {
                    status = "Parla core failed: \(error)"
                }
            }
    }
}
