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

    /// The workspace just added: the first of `keys` that is saved and still
    /// signed in. `nil` when none is (the app then shows the sign-in result).
    func added(_ keys: [String]) async -> WorkspaceEntry? {
        let workspaces = workspaces
        let entries = await Task.detached { workspaces.list() }.value
        return Self.pick(entries, keys: keys)
    }

    nonisolated static func pick(_ entries: [WorkspaceEntry], keys: [String]) -> WorkspaceEntry? {
        for key in keys {
            if let entry = entries.first(where: { $0.key == key && $0.status == .ready }) {
                return entry
            }
        }
        return nil
    }

    /// What a tap on a run with `target` does in workspace `key`: the core's
    /// rule, synchronous and cheap.
    func tap(key: String, target: RunTarget) -> TapAction {
        workspaces.tap(key: key, target: target)
    }

    /// The saved workspace `key` names, from the core's snapshot (memory only).
    func entry(key: String) -> WorkspaceEntry? {
        workspaces.entry(key: key)
    }

    /// The session of `entry`. `Workspaces.open` reads account files, so the
    /// model opens it off the main thread and binds its listener afterwards.
    func model(for entry: WorkspaceEntry) -> SessionModel {
        let workspaces = workspaces
        let key = entry.key
        return SessionModel(
            key: key,
            title: entry.name,
            open: { try workspaces.open(key: key, listener: $0) },
            failureText: { workspaces.errorText(error: $0 as? ParlaError ?? .Io(detail: "")) })
    }
}
