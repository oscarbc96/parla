import Foundation
import ParlaKit

/// One open person's profile over the workspace's session, shaped like
/// `ThreadModel`. The core owns every rule and word (what shows, presence,
/// when a status ends, what "Message" does); this asks for the profile with
/// the clock and zone it reads and pulls again when the core says it changed.
/// Every `open_profile` pairs with one `close_profile` (`leave`, once); a
/// profile never blurs the session's conversation. Nothing runs after `leave`.
@MainActor
final class ProfileModel: ObservableObject, Hashable {
    let user: String
    @Published private(set) var view: ProfileView?
    /// Why "Message" did nothing now (the core's text), until the next try.
    @Published private(set) var rejection: String?
    /// "Message" was asked and its conversation is not here yet.
    @Published private(set) var opening = false
    /// Opens the conversation `id` (the same step as a tapped link to it).
    var openConversation: ((String) -> Void)?

    private let session: SessionProtocol
    private let now: @Sendable () -> Date
    private let zone: @Sendable () -> String
    private let sleep: @Sendable (Duration) async throws -> Void
    private var ready: Bool
    private var requested = false
    private(set) var begun = false
    private(set) var ended = false
    private var paused = false
    /// This screen asked for the direct message and the core is opening it:
    /// the first view that carries `dm_conversation` navigates (only this
    /// request does; a direct message that appears otherwise opens nothing).
    private var awaitingDM = false
    private var pending: Task<Void, Never>?
    private var messaging: Task<Void, Never>?
    private var pulling = false
    private var dirty = false
    private let refresh = OneShotTimer()

    init(
        user: String,
        session: SessionProtocol,
        ready: Bool,
        now: @escaping @Sendable () -> Date = Date.init,
        zone: @escaping @Sendable () -> String = { TimeZone.current.identifier },
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.user = user
        self.session = session
        self.ready = ready
        self.now = now
        self.zone = zone
        self.sleep = sleep
    }

    nonisolated static func == (a: ProfileModel, b: ProfileModel) -> Bool { a === b }
    nonisolated func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }

    // MARK: Entering

    /// The screen is shown: open the profile (once the session is ready) and
    /// pull. Asking again changes nothing.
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
        session.openProfile(user: user)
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
            let request = ProfileRequest(
                user: user, now: Int64(now().timeIntervalSince1970), tz: zone())
            let next = await Task.detached { session.profile(request: request) }.value
            guard !ended else { return }
            if !dirty {
                view = next
                scheduleRefresh(next.refreshAt)
                continueMessage(next)
            }
        } while dirty && !ended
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

    /// Resolves once every pull and "Message" asked for so far has finished (tests).
    func idle() async {
        await messaging?.value
        while let task = pending {
            await task.value
            if !pulling { return }
        }
    }

    // MARK: From the session

    func changed(_ kinds: [ChangeKind]) {
        guard !ended, profileAffected(kinds: kinds, user: user) else { return }
        pull()
    }

    func pause() {
        guard !ended, !paused else { return }
        paused = true
        refresh.cancel()
    }

    func resume() {
        guard !ended, paused else { return }
        paused = false
        pull()
    }

    /// The screen left the route stack: the one `close_profile` of this viewer.
    func leave() {
        guard !ended else { return }
        ended = true
        refresh.cancel()
        awaitingDM = false
        if begun { session.closeProfile(user: user) }
    }

    // MARK: From the screen

    func retry() {
        guard !ended, begun else { return }
        session.retryProfile(user: user)
    }

    /// "Message": the core answers with the conversation, with "being opened"
    /// (the view then carries it) or with why it cannot be done.
    func message() {
        guard !ended, begun, !opening else { return }
        rejection = nil
        opening = true
        let session = session
        let user = user
        messaging = Task { [weak self] in
            let outcome = await Task.detached { session.messagePerson(user: user) }.value
            guard let self, !self.ended else { return }
            self.settle(outcome)
        }
    }

    private func settle(_ outcome: MessageOutcome) {
        switch outcome {
        case .open(let conversation):
            opening = false
            openConversation?(conversation)
        case .pending:
            awaitingDM = true
            // The core set `message_pending` before it answered: a view
            // pulled from here on tells where the ask stands. Any pull in
            // flight is dropped (`dirty`), so a view that predates the ask
            // (an older error, no pending yet) never ends the wait.
            pull()
        case .rejected(let text):
            opening = false
            rejection = text
        }
    }

    /// A view arrived while this screen waits for its direct message: it
    /// opens the conversation once it is there; a view that shows no ask in
    /// flight and no conversation (the error landed) ends the wait.
    private func continueMessage(_ view: ProfileView) {
        guard awaitingDM else { return }
        if let conversation = view.dmConversation {
            awaitingDM = false
            opening = false
            openConversation?(conversation)
        } else if !view.messagePending {
            awaitingDM = false
            opening = false
        }
    }
}
