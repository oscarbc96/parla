import Foundation
import ParlaKit

/// The app's one saved-workspaces service: lists them and opens a session.
@MainActor
final class SessionEnvironment {
    private let workspaces: WorkspacesProtocol

    init(workspaces: WorkspacesProtocol) { self.workspaces = workspaces }

    /// The workspace to open at launch: the core's `launchKey` (the one just
    /// added and not yet open, else the one used last, else the first saved). Both read account files, so they run off
    /// the main thread.
    func atLaunch() async -> WorkspaceEntry? {
        let workspaces = workspaces
        return await Task.detached { Self.launch(workspaces.list(), key: workspaces.launchKey()) }.value
    }

    /// An expired workspace opens too: its screen offers to sign in again.
    nonisolated static func launch(_ entries: [WorkspaceEntry], key: String?) -> WorkspaceEntry? {
        entries.first { $0.key == key }
    }

    /// The workspace just added: the first of `keys` that is saved and still
    /// signed in. `nil` when none is (the app then shows the sign-in result).
    /// The core keeps it until it is open, so a restart before that opens it.
    func added(_ keys: [String]) async -> WorkspaceEntry? {
        let workspaces = workspaces
        return await Task.detached {
            let entry = Self.pick(workspaces.list(), keys: keys)
            if let entry { workspaces.prefer(key: entry.key) }
            return entry
        }.value
    }

    /// The user went to `key`: a different workspace kept by `added` no longer
    /// wins. It writes a file, so it runs off the main thread.
    func chose(key: String) {
        let workspaces = workspaces
        Task.detached { workspaces.chose(key: key) }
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
            initials: entry.initials,
            open: { try workspaces.open(key: key, listener: $0) },
            failureText: { workspaces.errorText(error: $0 as? ParlaError ?? .Io(detail: "")) })
    }
}
