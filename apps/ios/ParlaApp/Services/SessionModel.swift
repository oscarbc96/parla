import Foundation
import ParlaKit

/// The opened workspace's screen state. The core owns every rule: the first
/// sync steps, the sidebar's sections, order, labels and counts, the pin rule
/// of a selection. This holds the few view choices the sidebar request carries
/// (selected row, folded sections, direct messages shown in full) and pulls the
/// view again when one of them, or the data behind it, changes.
@MainActor
final class SessionModel: ObservableObject, Hashable {
    enum Phase {
        /// The session is being opened (off the main thread).
        case opening
        case firstSync(FirstSyncView)
        case ready
        /// Failed before the sidebar was ever shown.
        case failed(SessionFailure)
    }

    @Published private(set) var phase: Phase = .opening
    @Published private(set) var sidebar: SidebarView?
    @Published private(set) var request = SidebarRequest(
        selected: nil, pinned: nil, dmsExpanded: false, collapsed: [], now: nil)
    /// A failure after the sidebar was shown: a banner over it, which keeps
    /// pulling (the data is still good, just maybe stale).
    @Published private(set) var banner: SessionFailure?
    /// The workspace's name, for the screen title.
    let title: String
    /// The workspace's initials, for the first sync tile.
    let initials: String
    /// The workspace key (`WorkspaceEntry.key`): what a tap action names.
    let key: String

    private var session: SessionProtocol?
    private(set) var ended = false
    private var paused = false
    private var opening: Task<Void, Never>?
    private var pending: Task<Void, Never>?
    /// A pull is in flight; a request that changes meanwhile sets `dirty`
    /// and the same pull runs again with the latest request.
    private var pulling = false
    private var dirty = false
    private var wantedSelection: String?
    /// The conversation on screen, if any (the screen holds it).
    private weak var current: ConversationModel?
    /// The thread on screen, if any (the screen holds it).
    private weak var currentThread: ThreadModel?
    /// The profile on screen, if any (the screen holds it).
    private weak var currentProfile: ProfileModel?
    /// Set by the screen that owns the route stack: pops this session's
    /// conversation when a failure arrives after the sidebar was shown, so the
    /// sidebar with its banner is what the person sees (as on Android).
    var dismissConversation: (() -> Void)?
    /// The one pending re-pull, for the earliest status that ends on screen.
    private let expiry = OneShotTimer()
    private let now: @Sendable () -> Date
    private let sleep: @Sendable (Duration) async throws -> Void

    /// `open` is `Workspaces.open(key:listener:)`; it runs off the main thread
    /// (it reads account files). `failureText` is `Workspaces.errorText(error:)`.
    /// A failed open shows as a failure. `now` and `sleep` are the clock and the
    /// wait the status expiry uses (tests replace them).
    init(
        key: String = "",
        title: String,
        initials: String = "",
        open: @escaping @Sendable (SessionListener) throws -> SessionProtocol,
        failureText: @escaping (Error) -> String,
        now: @escaping @Sendable () -> Date = Date.init,
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.key = key
        self.title = title
        self.initials = initials
        self.now = now
        self.sleep = sleep
        let relay = SessionRelay(model: self)
        opening = Task { [weak self] in
            let result = await Task.detached { Result { try open(relay) } }.value
            guard let self else { return }
            switch result {
            case .success(let opened): self.attach(opened)
            case .failure(let error):
                self.phase = .failed(
                    SessionFailure(text: failureText(error), expired: false, canRetry: false))
            }
        }
    }

    nonisolated static func == (a: SessionModel, b: SessionModel) -> Bool { a === b }
    nonisolated func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }

    /// Resolves once the session is open (tests).
    func opened() async { await opening?.value }

    private func attach(_ opened: SessionProtocol) {
        guard !ended else {
            opened.end()
            return
        }
        session = opened
        if paused { opened.pause() }
        // A callback may have come first: keep what it said.
        if case .opening = phase { phase = .firstSync(opened.firstSync()) }
        // `ready` may have been called before the session was bound.
        pull()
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

    /// The "Show more" or "Show fewer" row of a section that has one.
    func showMore(_ section: SidebarSectionView) {
        guard !ended, section.more != nil else { return }
        request.dmsExpanded.toggle()
        pull()
    }

    /// Opens a row: the core says what the request becomes (the selection and
    /// the pin), and it is asked off the main thread with the next pull.
    func select(_ row: SidebarRowView) { select(id: row.id) }

    /// Selects a conversation by id (a tap on a link to it).
    func select(id: String) {
        guard !ended else { return }
        wantedSelection = id
        pull()
    }

    /// The sidebar's label of conversation `id`, when the sidebar has the row.
    func label(of id: String) -> String? {
        sidebar?.sections.lazy.flatMap(\.rows).first { $0.id == id }?.label
    }

    /// Opens a row: selects it (the core's pin rule) and returns the model of
    /// its conversation. `nil` while the session is not open yet.
    func conversation(for row: SidebarRowView) -> ConversationModel? {
        guard !ended, session != nil else { return nil }
        select(row)
        return conversation(id: row.id, title: row.label)
    }

    /// The model of conversation `id`, the one on screen when it is that one.
    /// The title follows the sidebar's label once a pull carries it.
    func conversation(id: String, title: String) -> ConversationModel? {
        guard !ended, let session else { return nil }
        if let current, !current.ended, current.id == id { return current }
        var ready = false
        if case .ready = phase { ready = true }
        let model = ConversationModel(
            id: id, title: title, session: session, ready: ready,
            now: now, sleep: sleep)
        if paused { model.pause() }
        current = model
        return model
    }

    /// The conversation screen left the route stack: it ends, and the core
    /// hears the blur unless another conversation took the focus meanwhile.
    func close(_ model: ConversationModel) {
        let wasBegun = model.begun
        model.leave()
        guard current === model else { return }
        current = nil
        if wasBegun, !ended { session?.blur() }
    }

    /// The model of thread `root` of `conversation`, the one on screen when it
    /// is that one; `reply` is the message to show (a tapped link).
    func thread(conversation: String, root: String, reply: String?) -> ThreadModel? {
        guard !ended, let session else { return nil }
        if let currentThread, !currentThread.ended, currentThread.shows(conversation: conversation, root: root) {
            return currentThread
        }
        var ready = false
        if case .ready = phase { ready = true }
        let model = ThreadModel(
            conversation: conversation, root: root, reply: reply, session: session, ready: ready,
            now: now, sleep: sleep)
        if paused { model.pause() }
        currentThread = model
        return model
    }

    /// The thread screen left the route stack: it ends and the core hears its
    /// one `close_thread`.
    func close(_ model: ThreadModel) {
        model.leave()
        if currentThread === model { currentThread = nil }
    }

    /// The model of `user`'s profile, the one on screen when it is that person
    /// (a repeat tap must not open a second viewer).
    func profile(user: String) -> ProfileModel? {
        guard !ended, let session else { return nil }
        if let currentProfile, !currentProfile.ended, currentProfile.user == user { return currentProfile }
        var ready = false
        if case .ready = phase { ready = true }
        let model = ProfileModel(user: user, session: session, ready: ready, now: now, sleep: sleep)
        if paused { model.pause() }
        currentProfile = model
        return model
    }

    /// The profile screen left the route stack: it ends and the core hears its
    /// one `close_profile`.
    func close(_ model: ProfileModel) {
        model.leave()
        if currentProfile === model { currentProfile = nil }
    }

    func retry() {
        guard !ended else { return }
        banner = nil
        session?.retry()
    }

    /// The app went to the background: the provider is suspended.
    func pause() {
        guard !ended else { return }
        paused = true
        expiry.cancel()
        current?.pause()
        currentThread?.pause()
        currentProfile?.pause()
        session?.pause()
    }

    /// The app is in the foreground again.
    func resume() {
        guard !ended else { return }
        paused = false
        session?.resume()
        current?.resume()
        currentThread?.resume()
        currentProfile?.resume()
        // A status may have ended while in the background.
        pull()
    }

    /// The screen left the route stack: end the session. A later callback is
    /// dropped. (Dropping the model ends it as well: the session closes itself.)
    func leave() {
        guard !ended else { return }
        ended = true
        expiry.cancel()
        current?.leave()
        current = nil
        currentThread?.leave()
        currentThread = nil
        currentProfile?.leave()
        currentProfile = nil
        session?.end()
    }

    /// Pulls the sidebar. `sidebar()` and `select()` lock the workspace state,
    /// so they run off the main thread. One pull is in flight at most; a
    /// request that changes meanwhile pulls again with the latest request when
    /// it finishes, and a result for an older request is never shown.
    private func pull() {
        guard let session, case .ready = phase else { return }
        if pulling {
            dirty = true
            return
        }
        pulling = true
        pending = Task { [weak self] in
            await self?.drain(session)
        }
    }

    private func drain(_ session: SessionProtocol) async {
        defer { pulling = false }
        repeat {
            dirty = false
            if let id = wantedSelection {
                wantedSelection = nil
                let current = request
                let next = await Task.detached { session.select(request: current, id: id) }.value
                guard !ended else { return }
                request.selected = next.selected
                request.pinned = next.pinned
            }
            let current = request
            let view = await Task.detached { session.sidebar(request: current) }.value
            guard !ended else { return }
            if !dirty {
                sidebar = view
                if let open = self.current,
                    let row = view.sections.lazy.flatMap(\.rows).first(where: { $0.id == open.id })
                {
                    open.rename(row.label)
                }
                scheduleExpiry(view.nextExpiry)
            }
        } while dirty && !ended
    }

    /// One wait until the core's earliest status end, then one pull. Each pull
    /// replaces the wait; none while paused. No repeating timer: the next
    /// deadline comes with the view that pull returns.
    private func scheduleExpiry(_ deadline: Int64?) {
        expiry.cancel()
        guard let deadline, !paused, !ended else { return }
        let wait = max(0, Double(deadline) - now().timeIntervalSince1970)
        let sleep = sleep
        expiry.task = Task { [weak self] in
            do { try await sleep(.seconds(wait)) } catch { return }
            guard !Task.isCancelled else { return }
            self?.pull()
        }
    }

    /// Resolves once every pull asked for so far has published (tests).
    func idle() async {
        while let task = pending {
            await task.value
            if !pulling { return }
        }
    }

    // MARK: Listener callbacks (already on the main actor)

    fileprivate func firstSync(_ view: FirstSyncView) {
        guard !ended else { return }
        // The sidebar stays once shown.
        if case .ready = phase { return }
        phase = .firstSync(view)
    }

    func markReady() {
        guard !ended else { return }
        banner = nil
        phase = .ready
        current?.sessionReady()
        currentThread?.sessionReady()
        currentProfile?.sessionReady()
        pull()
    }

    fileprivate func failed(_ failure: SessionFailure) {
        guard !ended else { return }
        if case .ready = phase {
            banner = failure
            dismissConversation?()
        } else {
            phase = .failed(failure)
        }
    }

    fileprivate func changed(_ kinds: [ChangeKind]) {
        guard !ended else { return }
        current?.changed(kinds)
        currentThread?.changed(kinds)
        currentProfile?.changed(kinds)
        guard sidebarAffected(kinds: kinds) else { return }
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
