import Foundation
import ParlaKit

/// The composer of one open conversation (not a thread yet) over the
/// workspace's session. The app holds the text field and nothing else: the
/// draft, the send rules (what is blank, slash commands) and every text come
/// from the core. Bridge calls run one at a time on a private serial queue, in
/// the order they were asked (so a `set_draft` queued before a pause is
/// saved by its `leave_composer`), and their results come back to the main
/// actor. No timers, no polling. After `leave` nothing happens.
@MainActor
final class ComposerModel: ObservableObject {
    @Published private(set) var text = ""
    @Published private(set) var placeholder = ""
    @Published private(set) var canSend = false
    /// The core's line for a send it refused; the next edit clears it.
    @Published private(set) var rejection: String?
    /// The core's "Also send to #general" line; only a thread's composer has one.
    @Published private(set) var alsoSendLabel: String?
    /// The toggle's state; it starts over after a send.
    @Published private(set) var alsoSend = false
    /// False until the saved draft has been read; the field is disabled until then.
    @Published private(set) var ready = false

    private let session: SessionProtocol
    private let request: ComposerRequest
    private let queue = DispatchQueue(label: "app.parla.composer")
    private var started = false
    private var left = false
    private var sending = false
    /// Bumped by each edit and by a send that cleared the field: only the
    /// latest edit's answer may set `canSend`.
    private var generation = 0
    /// Bridge calls asked and not yet answered on the main actor (`idle`).
    private var outstanding = 0

    /// `thread` is the root's ts for a thread's composer.
    init(session: SessionProtocol, conversation: String, thread: String? = nil) {
        self.session = session
        self.request = ComposerRequest(conversation: conversation, thread: thread)
    }

    /// Runs `work` on the serial queue (enqueued now, so calls keep their
    /// order) and hands its result to `then` on the main actor.
    private func submit<T: Sendable>(
        _ work: @escaping @Sendable (SessionProtocol, ComposerRequest) -> T,
        then: @escaping @MainActor (ComposerModel, T) -> Void = { _, _ in }
    ) {
        outstanding += 1
        let session = session
        let request = request
        queue.async { [self] in
            let result = work(session, request)
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    self.outstanding -= 1
                    then(self, result)
                }
            }
        }
    }

    /// Resolves once every call asked for so far has been answered (tests).
    func idle() async {
        while outstanding > 0 { await Task.yield() }
    }

    // MARK: Entering

    /// Opens the composer: the saved draft and the placeholder, off the main
    /// thread. Once.
    func start() {
        guard !left, !started else { return }
        started = true
        submit { session, request in session.composer(request: request) } then: { me, view in
            guard !me.left else { return }
            me.placeholder = view.placeholder
            me.text = view.draft
            me.canSend = view.canSend
            me.alsoSendLabel = view.alsoSendLabel
            me.ready = true
        }
    }

    // MARK: From the screen

    /// The field's text changed (the `TextField` binding's setter).
    func edit(_ value: String) {
        guard !left, ready, value != text else { return }
        text = value
        rejection = nil
        generation += 1
        let mine = generation
        submit { session, request in session.setDraft(request: request, text: value) } then: { me, state in
            if !me.left && mine == me.generation { me.canSend = state.canSend }
        }
    }

    /// The "also send" toggle; ignored when the core offers none.
    func setAlsoSend(_ value: Bool) {
        guard !left, alsoSendLabel != nil else { return }
        alsoSend = value
    }

    /// Sends the field's text. `onSent` runs on the main actor once the core
    /// took the message.
    func send(onSent: @escaping @MainActor () -> Void) {
        guard !left, !sending, canSend else { return }
        sending = true
        rejection = nil
        let sentText = text
        let broadcast = alsoSend && alsoSendLabel != nil
        submit { session, request in
            session.send(request: request, text: sentText, broadcast: broadcast)
        } then: { me, outcome in
            me.sending = false
            guard !me.left else { return }
            switch outcome {
            case .sent:
                me.alsoSend = false
                // Keep anything typed after the tap.
                if me.text == sentText {
                    me.generation += 1
                    me.text = ""
                    me.canSend = false
                    // The core's pending text must not save the sent text later.
                    me.submit { session, request in session.setDraft(request: request, text: "") }
                }
                onSent()
            case .rejected(let line):
                me.rejection = line
            }
        }
    }

    func retrySend(_ clientId: String) {
        guard !left else { return }
        submit { session, _ in session.retrySend(clientId: clientId) }
    }

    func discardSend(_ clientId: String) {
        guard !left else { return }
        submit { session, _ in session.discardSend(clientId: clientId) }
    }

    /// The app goes to the background: the core saves the draft.
    func pause() {
        guard !left else { return }
        submit { session, request in session.leaveComposer(request: request) }
    }

    /// Leaving the conversation: the core saves the draft, and nothing after.
    func leave() {
        guard !left else { return }
        left = true
        submit { session, request in session.leaveComposer(request: request) }
    }
}
