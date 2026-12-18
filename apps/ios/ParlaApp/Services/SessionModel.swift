import Foundation
import ParlaKit

/// The opened workspace's screen state. The core owns every rule: the first
/// sync steps, the sidebar's sections, order, labels and counts. This holds
/// the few view choices the sidebar request carries (selected row, folded
/// sections, direct messages shown in full) and pulls the view again when one
/// of them, or the data behind it, changes.
@MainActor
final class SessionModel: ObservableObject, Hashable {
    enum Phase {
        case firstSync(FirstSyncView)
        case ready
        case failed(SessionFailure)
    }

    @Published private(set) var phase: Phase
    @Published private(set) var sidebar: SidebarView?
    @Published private(set) var request = SidebarRequest(
        selected: nil, pinned: nil, dmsExpanded: false, collapsed: [])
    /// The workspace's name, for the screen title.
    let title: String

    private var session: SessionProtocol?
    private(set) var ended = false
    private var pending: Task<Void, Never>?

    /// `open` is `Workspaces.open(key:listener:)`; `failureText` is
    /// `Workspaces.errorText(error:)`. A failed open shows as a failure.
    init(
        title: String,
        open: (SessionListener) throws -> SessionProtocol,
        failureText: (Error) -> String
    ) {
        self.title = title
        phase = .failed(SessionFailure(text: "", expired: false, canRetry: false))
        do {
            let opened = try open(SessionRelay(model: self))
            session = opened
            phase = .firstSync(opened.firstSync())
        } catch {
            phase = .failed(
                SessionFailure(text: failureText(error), expired: false, canRetry: false))
        }
    }

    nonisolated static func == (a: SessionModel, b: SessionModel) -> Bool { a === b }
    nonisolated func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }

    /// The change kinds that make the sidebar different.
    nonisolated static func pulls(_ kinds: [ChangeKind]) -> Bool {
        kinds.contains { $0 == .sidebar || $0 == .presence || $0 == .conversations || $0 == .members }
    }

    // MARK: User actions

    /// Folds or unfolds a section; only ones the core says can fold.
    func toggle(_ section: SidebarSectionView) {
        guard !ended, section.collapsible else { return }
        if let index = request.collapsed.firstIndex(of: section.key) {
            request.collapsed.remove(at: index)
        } else {
            request.collapsed.append(section.key)
        }
        pull()
    }

    /// The "Show more" or "Show fewer" row. Only the direct messages cap.
    func showMore(_ section: SidebarSectionView) {
        guard !ended, section.more != nil, section.key == .directMessages else { return }
        request.dmsExpanded.toggle()
        pull()
    }

    /// Selects a row. A row that was unread stays in "Unreads" while selected.
    func select(_ row: SidebarRowView) {
        guard !ended else { return }
        request.selected = row.id
        request.pinned = row.unread ? row.id : nil
        pull()
    }

    func retry() {
        guard !ended else { return }
        session?.retry()
    }

    /// The screen was left: end the session. A later callback is dropped.
    func leave() {
        guard !ended else { return }
        ended = true
        session?.end()
    }

    /// Pulls the sidebar again. `sidebar()` locks the workspace state, so it runs
    /// off the main thread; pulls queue behind each other so a result never
    /// overtakes a newer request, and nothing runs when nothing changed.
    private func pull() {
        guard let session, case .ready = phase else { return }
        let request = self.request
        let previous = pending
        pending = Task { [weak self] in
            await previous?.value
            guard let self, !self.ended else { return }
            let view = await Task.detached { session.sidebar(request: request) }.value
            guard !self.ended else { return }
            self.sidebar = view
        }
    }

    /// Resolves once every pull asked for so far has published (tests).
    func idle() async { await pending?.value }

    // MARK: Listener callbacks (already on the main actor)

    fileprivate func firstSync(_ view: FirstSyncView) {
        guard !ended else { return }
        phase = .firstSync(view)
    }

    func markReady() {
        guard !ended else { return }
        phase = .ready
        pull()
    }

    fileprivate func failed(_ failure: SessionFailure) {
        guard !ended else { return }
        phase = .failed(failure)
    }

    fileprivate func changed(_ kinds: [ChangeKind]) {
        guard !ended, Self.pulls(kinds) else { return }
        pull()
    }
}

/// Receives the session's callbacks on a bridge thread and hands them to the
/// main actor in order, holding the model weakly (the session holds this).
final class SessionRelay: SessionListener, @unchecked Sendable {
    private weak var model: SessionModel?

    init(model: SessionModel) { self.model = model }

    private func main(_ work: @escaping @MainActor (SessionModel) -> Void) {
        DispatchQueue.main.async { [weak model] in
            guard let model else { return }
            MainActor.assumeIsolated { work(model) }
        }
    }

    func onFirstSync(view: FirstSyncView) { main { $0.firstSync(view) } }
    func onReady() { main { $0.markReady() } }
    func onFailed(failure: SessionFailure) { main { $0.failed(failure) } }
    func onChanged(kinds: [ChangeKind]) { main { $0.changed(kinds) } }
}
