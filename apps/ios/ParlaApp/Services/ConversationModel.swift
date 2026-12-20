import Foundation
import ParlaKit

/// One open conversation over the workspace's session. The core owns every
/// rule (day and "New" dividers, grouping, the top edge, texts, when a text
/// next changes); this asks for the timeline with the clock and zone it reads
/// and pulls again when the core says it changed. Nothing runs after `leave`.
@MainActor
final class ConversationModel: ObservableObject, Hashable {
    let id: String
    /// The sidebar row's label; follows it.
    @Published private(set) var title: String
    @Published private(set) var view: TimelineView?
    /// The list reached the newest message once: before that (iOS 16 starts at
    /// the top) the top marker is not armed, or loading older rows would
    /// yank the first scroll.
    @Published private(set) var positioned = false
    /// The composer of this conversation; the core owns its rules.
    let composer: ComposerModel
    /// Messages the core took from the composer: the screen scrolls to the newest.
    @Published private(set) var sendCount = 0
    /// The row count the automatic load of older rows last asked at: a page
    /// that failed brings the same count back and is not asked again in a loop.
    private var requestedAt: Int?

    private let session: SessionProtocol
    private let now: @Sendable () -> Date
    private let zone: @Sendable () -> String
    private let sleep: @Sendable (Duration) async throws -> Void
    private var ready: Bool
    private var requested = false
    private(set) var begun = false
    private(set) var ended = false
    private var paused = false
    private var tracker = BottomTracker()
    private var lastFocus: Bool?
    private var pending: Task<Void, Never>?
    /// A pull is in flight; a change meanwhile sets `dirty` and the pull runs
    /// again with a fresh request.
    private var pulling = false
    private var dirty = false
    /// A message to jump to, waiting for the conversation to begin.
    private var wantedJump: String?
    /// The `seq` of the last scroll target the screen handled.
    private var handledSeq: UInt64?
    /// The screen jumped for the latest published timeline. Every list handler
    /// of that one update sees it, in whatever order SwiftUI runs them; the
    /// next publish clears it.
    private(set) var jumpedThisUpdate = false
    /// The one pending re-pull, for the next time a text on show changes.
    private let refresh = OneShotTimer()

    /// `ready` says whether the session already called `on_ready`: `open` is
    /// ignored before it, so it waits for `sessionReady()`.
    init(
        id: String,
        title: String,
        session: SessionProtocol,
        ready: Bool,
        now: @escaping @Sendable () -> Date = Date.init,
        zone: @escaping @Sendable () -> String = { TimeZone.current.identifier },
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.id = id
        self.title = title
        self.session = session
        self.composer = ComposerModel(session: session, conversation: id)
        self.ready = ready
        self.now = now
        self.zone = zone
        self.sleep = sleep
    }

    nonisolated static func == (a: ConversationModel, b: ConversationModel) -> Bool { a === b }
    nonisolated func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }

    // MARK: Entering

    /// The screen is shown: open the conversation (once the session is ready),
    /// focus it, and pull. Asking again changes nothing.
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
        let bottom = tracker.atBottom
        session.open(conversation: id)
        session.focus(conversation: id, atBottom: bottom)
        lastFocus = bottom
        if let ts = wantedJump {
            wantedJump = nil
            session.focusMessage(conversation: id, ts: ts)
        }
        composer.start()
        pull()
    }

    // MARK: Pulling

    /// Asks for the timeline off the main thread (it locks the workspace
    /// state). One pull is in flight at most; a change meanwhile pulls again
    /// with a fresh request, and a result for an older ask is never shown.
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
            let request = TimelineRequest(
                conversation: id, now: Int64(now().timeIntervalSince1970), tz: zone())
            let next = await Task.detached { session.timeline(request: request) }.value
            guard !ended else { return }
            if !dirty && next.conversation == id {
                jumpedThisUpdate = false
                view = next
                scheduleRefresh(next.refreshAt)
            }
        } while dirty && !ended
    }

    /// One wait until the core's next change of a text on show, then one pull.
    /// Each pull replaces the wait; none while paused.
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

    /// One `on_changed` batch: the core says whether it touches this timeline.
    func changed(_ kinds: [ChangeKind]) {
        guard !ended, timelineAffected(kinds: kinds, conversation: id) else { return }
        pull()
    }

    func pause() {
        guard !ended, !paused else { return }
        paused = true
        refresh.cancel()
        composer.pause()
    }

    /// Texts may have moved while the wait was off: pull once.
    func resume() {
        guard !ended, paused else { return }
        paused = false
        pull()
    }

    /// A sidebar pull carried this row's label.
    func rename(_ label: String) {
        guard !ended, label != title else { return }
        title = label
    }

    /// The screen left the route stack: nothing runs after this. (The session
    /// blurs it, see `SessionModel.close`.)
    func leave() {
        guard !ended else { return }
        ended = true
        refresh.cancel()
        composer.leave()
    }

    // MARK: From the screen

    /// The send button: the composer sends its text; the list follows it down.
    func send() {
        guard !ended else { return }
        composer.send { [weak self] in self?.sendCount += 1 }
    }

    /// Show the message `ts` (a tap on a link to it): the core opens the
    /// conversation around it and the timeline then carries `scroll_to`. Sent
    /// after `open` and `focus` when the conversation has not begun yet.
    func jump(to ts: String) {
        guard !ended else { return }
        if begun {
            session.focusMessage(conversation: id, ts: ts)
        } else {
            wantedJump = ts
        }
    }

    /// The row to scroll to, once per `seq` of the core's scroll target.
    func pendingScroll() -> String? {
        guard let target = view?.scrollTo, target.seq != handledSeq else { return nil }
        handledSeq = target.seq
        return target.key
    }

    /// What the list does after new rows or a new scroll target, one decision
    /// so the cases cannot race: a jump beats following the newest row.
    enum ScrollStep: Equatable {
        case jump(String)
        case newest
        case none
    }

    /// `newestChanged`: a new last row came. A pending jump wins and clears the
    /// bottom state; otherwise the newest row is followed when the list sat there.
    func scrollStep(newestChanged: Bool) -> ScrollStep {
        if let key = pendingScroll() {
            tracker.jumped()
            jumpedThisUpdate = true
            return .jump(key)
        }
        if newestChanged, !jumpedThisUpdate, followNewest() { return .newest }
        return .none
    }

    /// Whether the newest message is on screen; the core hears it only when it
    /// changes.
    func setAtBottom(_ value: Bool) {
        guard !ended else { return }
        if value && !positioned { positioned = true }
        guard let reported = tracker.report(value) else { return }
        guard begun, lastFocus != reported else { return }
        lastFocus = reported
        session.focus(conversation: id, atBottom: reported)
    }

    /// A new last row came: whether the screen scrolls to it.
    func followNewest() -> Bool {
        guard let view, view.live else { return false }
        return tracker.onNewest()
    }

    /// The person started scrolling the list.
    func userScrolled() {
        tracker.userScrolled()
    }

    /// Whether the list sits at its newest message.
    var atBottom: Bool { tracker.atBottom }

    /// The person asked for the page before the first row (the button).
    func loadOlder() {
        guard !ended, begun, case .loadOlder = view?.top else { return }
        session.loadOlder(conversation: id)
    }

    /// The top of the list came into view: load the page before it, once per
    /// page of rows and only after the list reached the newest message.
    func autoLoadOlder() {
        guard positioned, requestedAt != view?.items.count else { return }
        guard !ended, begun, case .loadOlder = view?.top else { return }
        requestedAt = view?.items.count
        session.loadOlder(conversation: id)
    }

    /// After a failed first page.
    func retry() {
        guard !ended, begun else { return }
        session.retryHistory(conversation: id)
    }
}
