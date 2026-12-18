import Foundation
import ParlaKit

/// The app's one saved-workspaces service: lists them and opens a session.
@MainActor
final class SessionEnvironment {
    private let workspaces: WorkspacesProtocol

    init(workspaces: WorkspacesProtocol) { self.workspaces = workspaces }

    /// The first workspace that is still signed in, if any. `list()` reads
    /// account files, so it runs off the main thread.
    func firstReady() async -> WorkspaceEntry? {
        let workspaces = workspaces
        return await Task.detached { workspaces.list().first { $0.status == .ready } }.value
    }

    func model(for entry: WorkspaceEntry) -> SessionModel {
        let workspaces = workspaces
        return SessionModel(
            title: entry.name,
            open: { try workspaces.open(key: entry.key, listener: $0) },
            failureText: { workspaces.errorText(error: $0 as? ParlaError ?? .Io(detail: "")) })
    }
}
