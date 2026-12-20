import Foundation
import ParlaKit

/// One open thread over the workspace's session, shaped like
/// `ConversationModel`. The core owns every rule (rows, dividers, the top edge,
/// the title, when a text next changes, what marks the thread read); this asks
/// for the thread with the clock and zone it reads and pulls again when the
/// core says it changed. Every `open_thread` pairs with one `close_thread`
/// (`leave`, once). Nothing runs after `leave`.
@MainActor
final class ThreadModel: ObservableObject, Hashable {
    let conversation: String
    let root: String
    @Published private(set) var view: ThreadView?
    /// The thread's composer; the core owns its rules.
    let composer: ComposerModel
    /// Messages the core took from the composer: the screen scrolls to the newest.
    @Published private(set) var sendCount = 0
    /// Counts the times the position gate opened; the screen keys its bottom
    /// marker on it so the marker reports its real state again (a marker that
    /// was already on screen fires no new appear).
    @Published private(set) var markerEpoch = 0

    private let session: SessionProtocol
    private let now: @Sendable () -> Date
    private let zone: @Sendable () -> String
    private let sleep: @Sendable (Duration) async throws -> Void
    private var ready: Bool
    private var requested = false
    private(set) var begun = false
    private(set) var ended = false
    private var paused = false
    private var scroll = ScrollState()
    private var lastFocus: Bool?
    /// The position gate. Marker reports mean nothing until the first view whose
    /// top is not Loading is published and, when the thread opened at a reply
    /// (or `jump(to:)` moved it), until the screen ran the core's scroll to it.
    /// It never stays shut: a published non-loading view with no unhandled
    /// scroll target ends the wait (the core never found the reply).
    private var markersOpen = false
    private var awaitingJump = false
    /// The reply to show, until the thread opens with it.
    private var reply: String?
    private var pending: Task<Void, Never>?
    private var pulling = false
    private var dirty = false
    private let refresh = OneShotTimer()

    init(
        conversation: String,
        root: String,
        reply: String?,
        session: SessionProtocol,
        ready: Bool,
        now: @escaping @Sendable () -> Date = Date.init,
        zone: @escaping @Sendable () -> String = { TimeZone.current.identifier },
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.conversation = conversation
        self.root = root
        self.reply = reply
        self.session = session
        self.composer = ComposerModel(session: session, conversation: conversation, thread: root)
        self.ready = ready
        self.now = now
        self.zone = zone
        self.sleep = sleep
    }

    nonisolated static func == (a: ThreadModel, b: ThreadModel) -> Bool { a === b }
    nonisolated func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }

    /// Whether this model shows that thread.
    func shows(conversation: String, root: String) -> Bool {
        self.conversation == conversation && self.root == root
    }

    // MARK: Entering

    /// The screen is shown: open the thread (once the session is ready), focus
    /// it, and pull. Asking again changes nothing.
    func start() {
        guard !ended, !requested else { return }
        requested = true
        begin()
    }

    /// The session called `on_ready`.
    func sessionReady() {
        ready = true
        begin()
    }

    private func begin() {
        guard requested, ready, !begun, !ended else { return }
        begun = true
        session.openThread(conversation: conversation, root: root, reply: reply)
        // Never at the bottom yet: the first page has not landed and nothing has
        // scrolled. The marker reports (gated) say when it is.
        awaitingJump = reply != nil
        reply = nil
        session.focusThread(conversation: conversation, root: root, atBottom: false)
        lastFocus = false
        composer.start()
        pull()
    }

    // MARK: Pulling

    private func pull() {
        guard begun, !ended else { return }
        if pulling {
            dirty = true
            return
        }
        pulling = true
        pending = Task { [weak self] in await self?.drain() }
    }

    private func drain() async {
        defer { pulling = false }
        let session = session
        repeat {
            dirty = false
            let request = ThreadRequest(
                conversation: conversation, root: root, now: Int64(now().timeIntervalSince1970), tz: zone())
            let next = await Task.detached { session.thread(request: request) }.value
            guard !ended else { return }
            if !dirty {
                scroll.published()
                view = next
                settleGate()
                scheduleRefresh(next.refreshAt)
            }
        } while dirty && !ended
    }

    /// Opens the position gate when the published view allows it.
    private func settleGate() {
        guard !markersOpen, let view else { return }
        if case .loading = view.top { return }
        if awaitingJump {
            if scroll.isPending(view.scrollTo) { return }
            awaitingJump = false
        }
        markersOpen = true
        markerEpoch += 1
    }

    private func scheduleRefresh(_ deadline: Int64?) {
        refresh.cancel()
        guard let deadline, !paused, !ended else { return }
        let wait = max(0, Double(deadline) - now().timeIntervalSince1970)
        let sleep = sleep
        refresh.task = Task { [weak self] in
            do { try await sleep(.seconds(wait)) } catch { return }
            guard !Task.isCancelled else { return }
            self?.pull()
        }
    }

    /// Resolves once every pull asked for so far has published (tests).
    func idle() async {
        await composer.idle()
        while let task = pending {
            await task.value
            if !pulling { return }
        }
    }

    // MARK: From the session

    func changed(_ kinds: [ChangeKind]) {
        guard !ended, threadAffected(kinds: kinds, conversation: conversation, root: root) else { return }
        pull()
    }

    func pause() {
        guard !ended, !paused else { return }
        paused = true
        refresh.cancel()
        composer.pause()
    }

    func resume() {
        guard !ended, paused else { return }
        paused = false
        pull()
    }

    /// The screen left the route stack: the one `close_thread` of this viewer.
    func leave() {
        guard !ended else { return }
        ended = true
        refresh.cancel()
        composer.leave()
        if begun { session.closeThread(conversation: conversation, root: root) }
    }

    // MARK: From the screen

    func send() {
        guard !ended else { return }
        composer.send { [weak self] in self?.sendCount += 1 }
    }

    /// Show the reply `ts` (a tap on a link to it) in the thread already open:
    /// a second `open_thread` with it moves the jump, and a `close_thread`
    /// keeps this screen one viewer.
    func jump(to ts: String) {
        guard !ended else { return }
        if begun {
            session.openThread(conversation: conversation, root: root, reply: ts)
            session.closeThread(conversation: conversation, root: root)
            awaitingJump = true
            markersOpen = false
            // Leaving the bottom does not wait on the marker's event order.
            if lastFocus == true {
                lastFocus = false
                session.focusThread(conversation: conversation, root: root, atBottom: false)
            }
        } else {
            reply = ts
        }
    }

    func retry() {
        guard !ended, begun else { return }
        session.retryThread(conversation: conversation, root: root)
    }

    var jumpedThisUpdate: Bool { scroll.jumpedThisUpdate }
    var atBottom: Bool { scroll.atBottom }

    func scrollStep(newestChanged: Bool) -> ScrollStep {
        let step = scroll.step(target: view?.scrollTo, live: view?.live ?? false, newestChanged: newestChanged)
        if case .jump = step, awaitingJump {
            awaitingJump = false
            settleGate()
        }
        return step
    }

    /// Whether the newest reply is on screen; the core hears it only when it
    /// changes (and only a resumed session marks anything read). `epoch` is the
    /// marker's `markerEpoch`; a report from an older marker is dropped.
    func setAtBottom(_ value: Bool, epoch: Int) {
        guard !ended, markersOpen, epoch == markerEpoch, let reported = scroll.report(value) else { return }
        guard begun, lastFocus != reported else { return }
        lastFocus = reported
        session.focusThread(conversation: conversation, root: root, atBottom: reported)
    }

    func userScrolled() { scroll.userScrolled() }
}
