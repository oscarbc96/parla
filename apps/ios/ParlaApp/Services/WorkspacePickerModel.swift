import Foundation
import ParlaKit

/// What the screen needs of a core `WorkspacePicker`; the seam tests fake.
protocol WorkspacePicking: AnyObject {
    func rows() -> [WorkspaceRowView]
    func canConfirm() -> Bool
    func confirmLabel() -> String
    func cancelLabel() -> String
    func canSkip() -> Bool
    func skipLabel() -> String
    func start(listener: PickerListener)
    func toggle(id: String)
    func confirm()
    func skip()
    func cancel()
}

extension WorkspacePicker: WorkspacePicking {}

/// The workspace picker screen's state (board IosPickWorkspaces). The core owns
/// every rule: rows, ticks, badges, status lines, button texts and when the
/// confirm and skip buttons apply. This holds what is on screen and forwards
/// taps.
@MainActor
final class WorkspacePickerModel: ObservableObject, Hashable {
    @Published private(set) var rows: [WorkspaceRowView] = []
    @Published private(set) var canConfirm = false
    @Published private(set) var canSkip = false
    @Published private(set) var confirmLabel = ""
    @Published private(set) var cancelLabel = ""
    @Published private(set) var skipLabel = ""
    /// A terminal callback was received; later events are dropped.
    private(set) var ended = false
    /// The user left (Cancel or back). A terminal callback that was already
    /// queued on main still arrives after this: the core may have added
    /// workspaces before `cancel()` returned, and they must not be lost.
    private(set) var cancelled = false

    private let picker: WorkspacePicking
    /// `afterCancel` is true when the user had already left the screen.
    private let onDone: (_ added: [AddedWorkspace], _ refreshed: [String], _ afterCancel: Bool) -> Void
    private let onFailed: (String) -> Void
    private let onCancelled: () -> Void
    private var started = false

    init(
        picker: WorkspacePicking,
        onDone: @escaping ([AddedWorkspace], [String], Bool) -> Void,
        onFailed: @escaping (String) -> Void,
        onCancelled: @escaping () -> Void
    ) {
        self.picker = picker
        self.onDone = onDone
        self.onFailed = onFailed
        self.onCancelled = onCancelled
        // Show the core's state before the first `on_rows` arrives.
        refresh()
    }

    /// Reads rows, labels and button state from the picker again: at the start
    /// and after a language change.
    func refresh() {
        guard !ended else { return }
        rows = picker.rows()
        canConfirm = picker.canConfirm()
        readLabels()
    }

    private func readLabels() {
        confirmLabel = picker.confirmLabel()
        cancelLabel = picker.cancelLabel()
        skipLabel = picker.skipLabel()
        canSkip = picker.canSkip()
    }

    nonisolated static func == (a: WorkspacePickerModel, b: WorkspacePickerModel) -> Bool { a === b }
    nonisolated func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }

    /// Begins the picker: the first `on_rows` follows.
    func start() {
        guard !started, !ended, !cancelled else { return }
        started = true
        picker.start(listener: PickerRelay(model: self))
    }

    func toggle(_ id: String) {
        guard !ended, !cancelled else { return }
        picker.toggle(id: id)
    }

    func confirm() {
        guard !ended, !cancelled else { return }
        picker.confirm()
    }

    func skip() {
        guard !ended, !cancelled else { return }
        picker.skip()
    }

    /// The user left the screen (Cancel, or back): stop the picker. A no-op
    /// once the picker ended by itself.
    func cancel() {
        guard !ended, !cancelled else { return }
        cancelled = true
        picker.cancel()
        onCancelled()
    }

    // MARK: Listener callbacks (already on the main actor)

    fileprivate func received(_ rows: [WorkspaceRowView], canConfirm: Bool) {
        guard !ended, !cancelled else { return }
        self.rows = rows
        self.canConfirm = canConfirm
        // Labels and the skip button are read again after every `on_rows`.
        readLabels()
    }

    fileprivate func finished(added: [AddedWorkspace], refreshed: [String]) {
        guard !ended else { return }
        ended = true
        onDone(added, refreshed, cancelled)
    }

    fileprivate func failed(_ text: String) {
        // After a cancel nothing was added and the user left: nothing to show.
        guard !ended, !cancelled else { return }
        ended = true
        onFailed(text)
    }
}

/// Receives the picker's callbacks on a bridge thread and hands them to the
/// main actor in order, holding the model weakly (the picker holds this, so a
/// strong reference would be a cycle).
final class PickerRelay: PickerListener, @unchecked Sendable {
    private weak var model: WorkspacePickerModel?

    init(model: WorkspacePickerModel) { self.model = model }

    private func main(_ work: @escaping @MainActor (WorkspacePickerModel) -> Void) {
        DispatchQueue.main.async { [weak model] in
            guard let model else { return }
            MainActor.assumeIsolated { work(model) }
        }
    }

    func onRows(rows: [WorkspaceRowView], canConfirm: Bool) {
        main { $0.received(rows, canConfirm: canConfirm) }
    }

    func onDone(added: [CandidateView], refreshed: [String]) {
        let workspaces = added.map { AddedWorkspace(key: $0.key, name: $0.name) }
        main { $0.finished(added: workspaces, refreshed: refreshed) }
    }

    func onFailed(text: String) {
        main { $0.failed(text) }
    }
}
