#if DEBUG
    import Foundation
    import ParlaKit

    /// The demo workspace for screenshots (`-ParlaStartRoute sidebar`). It is the
    /// core's own session over the domain's fake provider, so opening, the first
    /// sync, the sidebar and selecting all run the real code; this holds no
    /// sidebar rule. Debug builds only: Release builds link a core without the
    /// `fixture` feature.
    enum SidebarFixture {
        struct Missing: Error {}

        /// The demo's workspace service and its one saved workspace. The service
        /// owns the session thread: keep it for as long as the session is shown.
        @MainActor
        static func environment(core: ParlaCore) throws -> (SessionEnvironment, WorkspaceEntry) {
            let workspaces = try core.fixtureWorkspaces()
            guard let entry = workspaces.list().first else { throw Missing() }
            return (SessionEnvironment(workspaces: workspaces), entry)
        }
    }
#endif
