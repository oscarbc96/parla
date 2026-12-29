import Foundation
import ParlaKit

/// What the screen needs of a core `SignInSession`; the seam tests fake.
protocol SignInSessioning: AnyObject {
    func form() -> SignInForm
    func fieldStatus(fieldId: String, value: String) -> String?
    func run(values: [String: String], listener: SignInListener)
    /// The user agreed to the host `onConfirmHost` named; any other is ignored.
    func acceptHost(host: String)
    func cancel()
}

extension SignInSession: SignInSessioning {}

/// What the screen needs of the core `SignInService`.
protocol SignInStarting {
    func options(providerId: String) -> [SignInChoice]
    func start(providerId: String, optionId: String) throws -> SignInSessioning
    /// Starts a web option. Blocks on the bridge thread: call it off main.
    func startWeb(providerId: String, optionId: String, web: SignInWebView) throws
        -> WebSignInSessioning
    /// The localized line for a failed call; never the raw error text.
    func errorText(_ error: Error) -> String
}

/// The real service behind the seam.
struct BridgeSignIn: SignInStarting {
    let service: SignInService
    /// The line for an error that is not a `ParlaError`.
    let interrupted: String

    func options(providerId: String) -> [SignInChoice] {
        service.options(providerId: providerId)
    }

    func start(providerId: String, optionId: String) throws -> SignInSessioning {
        try service.start(providerId: providerId, optionId: optionId)
    }

    func startWeb(providerId: String, optionId: String, web: SignInWebView) throws
        -> WebSignInSessioning
    {
        try service.startWeb(providerId: providerId, optionId: optionId, web: web)
    }

    func errorText(_ error: Error) -> String {
        guard let error = error as? ParlaError else { return interrupted }
        return service.errorText(error: error)
    }
}

enum SignInPhase: Equatable {
    case idle
    case running(progress: String?)
    /// The sign-in page is on another host: the run waits, with no browser
    /// open, until the user continues or cancels.
    case confirming(HostConfirmView)
    /// The run found several workspaces; the picker screen is up.
    case picking
    case done([String])

    var isRunning: Bool {
        switch self {
        case .running, .confirming: true
        case .idle, .picking, .done: false
        }
    }
}

/// A workspace a sign-in or the picker saved: its key opens it, its name is shown.
struct AddedWorkspace: Equatable {
    let key: String
    let name: String
}

/// The Sign in screen's state. The core owns every rule (what a field looks
/// like, what a url is, when to retry); this only holds what is on screen and
/// forwards input.
@MainActor
final class SignInModel: ObservableObject {
    @Published private(set) var choices: [SignInChoice] = []
    @Published private(set) var selectedOption: String = ""
    @Published private(set) var form: SignInForm?
    @Published private(set) var phase: SignInPhase = .idle {
        didSet { if !phase.isRunning { webRun = false } }
    }
    @Published private(set) var banner: String?
    @Published private(set) var info: String?
    @Published private(set) var statuses: [String: String] = [:]
    @Published private(set) var values: [String: String] = [:]

    private let providerId: String
    private let makeService: () throws -> SignInStarting
    private let browser: BrowserPresenting
    /// Shown when the service cannot be created at all (no service to ask).
    private let startFailure: String
    private let onDone: ([AddedWorkspace]) -> Void
    private let onPick: (WorkspacePickerModel) -> Void
    private let onPickEnded: () -> Void
    private let makeWeb: (() -> WebSignInBridging)?
    private let background: (@escaping @Sendable () -> Void) -> Void
    private var service: SignInStarting?
    private var session: SignInSessioning?
    private(set) var generation = 0
    /// A web sign-in is starting or running.
    private var webRun = false

    init(
        providerId: String,
        service: @escaping () throws -> SignInStarting,
        browser: BrowserPresenting,
        startFailure: String,
        onDone: @escaping ([AddedWorkspace]) -> Void = { _ in },
        onPick: @escaping (WorkspacePickerModel) -> Void = { _ in },
        onPickEnded: @escaping () -> Void = {},
        makeWeb: (() -> WebSignInBridging)? = nil,
        background: @escaping (@escaping @Sendable () -> Void) -> Void = {
            DispatchQueue.global(qos: .userInitiated).async(execute: $0)
        }
    ) {
        self.makeWeb = makeWeb
        self.background = background
        self.providerId = providerId
        makeService = service
        self.browser = browser
        self.startFailure = startFailure
        self.onDone = onDone
        self.onPick = onPick
        self.onPickEnded = onPickEnded
    }

    var isRunning: Bool { phase.isRunning }

    /// The selected option signs in inside the app's web view.
    var isWebSelected: Bool { choices.first { $0.id == selectedOption }?.web ?? false }

    /// A form to run, or a web option (which has none).
    var canSubmit: Bool { form != nil || isWebSelected }

    /// Opens the screen: the provider's options, the first one selected.
    func load() {
        guard service == nil else { return }
        browser.onUserClosed = { [weak self] in
            MainActor.assumeIsolated { self?.browserClosed() }
        }
        do {
            let service = try makeService()
            self.service = service
            choices = service.options(providerId: providerId)
            if let first = choices.first { open(first.id) }
        } catch {
            banner = startFailure
        }
    }

    /// Picks another sign-in option; ignored while a run is live.
    func select(_ optionId: String) {
        guard !isRunning, optionId != selectedOption else { return }
        info = nil
        open(optionId)
    }

    func setValue(_ text: String, for fieldId: String) {
        values[fieldId] = text
        statuses[fieldId] = session?.fieldStatus(fieldId: fieldId, value: text)
    }

    func submit() {
        guard !isRunning else { return }
        if isWebSelected { return submitWeb() }
        guard let session else { return }
        banner = nil
        info = nil
        phase = .running(progress: nil)
        generation += 1
        session.run(values: values, listener: RunListener(model: self, generation: generation))
    }

    /// The user closed the browser sheet before the run ended: stop and edit.
    func browserClosed() {
        // In a web run the sheet is the sign-in page; an outside link the core
        // opens over it (privacy, terms) closes without ending the run.
        guard !webRun else { return }
        cancelRun()
    }

    /// The user continues to the host on screen. The core opens the browser
    /// only for that one.
    func acceptHost() {
        guard case .confirming(let confirm) = phase else { return }
        phase = .running(progress: nil)
        session?.acceptHost(host: confirm.host)
    }

    /// The user cancelled, or the screen is going away mid-run. The typed
    /// values stay.
    func cancelRun() {
        guard isRunning else { return }
        session?.cancel()
        generation += 1
        phase = .idle
        browser.dismiss()
    }

    /// Starts the web option: `start_web` blocks, so it runs off main; the view
    /// is built and the run begins back on main.
    private func submitWeb() {
        guard let service, let makeWeb else { return }
        banner = nil
        info = nil
        phase = .running(progress: nil)
        webRun = true
        generation += 1
        let generation = generation
        let bridge = makeWeb()
        let (providerId, optionId) = (providerId, selectedOption)
        let work = WebStart(service: service, bridge: bridge)
        background { [weak self] in
            let result = work.start(providerId: providerId, optionId: optionId)
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    self?.webStarted(result, bridge: work.bridge, generation: generation)
                }
            }
        }
    }

    private func webStarted(
        _ result: Result<WebSignInSessioning, Error>, bridge: WebSignInBridging, generation: Int
    ) {
        guard generation == self.generation, isRunning else {
            // Cancelled while starting: end the session so the core tears down.
            if case .success(let session) = result { session.cancel() }
            return
        }
        switch result {
        case .failure(let error):
            phase = .idle
            banner = service?.errorText(error) ?? startFailure
        case .success(let session):
            guard session.canRun() else {
                session.cancel()
                phase = .idle
                banner = startFailure
                return
            }
            self.session = session
            if let setup = session.webSetup() {
                bridge.configure(setup: setup, events: session)
            } else {
                // No view to build: report it closed, so the run fails with the
                // core's own text (as on Android).
                session.webClosed()
            }
            session.run(values: [:], listener: RunListener(model: self, generation: generation))
        }
    }

    func openGuide(_ url: String) {
        browser.present(url)
    }

    /// The language changed: labels come back from the core again.
    func refresh() {
        guard let service else { return }
        choices = service.options(providerId: providerId)
        form = isWebSelected ? nil : session?.form()
    }

    // MARK: Listener callbacks (already on the main actor)

    fileprivate func progress(_ text: String, generation: Int) {
        guard generation == self.generation, case .running = phase else { return }
        phase = .running(progress: text)
    }

    fileprivate func confirming(_ confirm: HostConfirmView, generation: Int) {
        guard generation == self.generation, isRunning else { return }
        phase = .confirming(confirm)
    }

    fileprivate func finished(_ outcome: Outcome, generation: Int) {
        guard generation == self.generation, isRunning else { return }
        browser.dismiss()
        switch outcome {
        case .done(let added):
            phase = .done(added.map(\.name))
            onDone(added)
        case .failed(let text):
            phase = .idle
            banner = text
        case .switched(let option, let reason):
            phase = .idle
            open(option)
            info = reason
        }
    }

    /// The run found workspaces to choose from. The session (and, in a web
    /// run, its view and bridge) stays alive until the picker ends.
    func picking(_ picker: WorkspacePicking, generation: Int) {
        guard generation == self.generation, isRunning else {
            picker.cancel()
            return
        }
        browser.dismiss()
        let model = WorkspacePickerModel(
            picker: picker,
            onDone: { [weak self] added, refreshed, afterCancel in
                self?.pickerDone(added, refreshed: refreshed, afterCancel: afterCancel)
            },
            onFailed: { [weak self] text in self?.pickerFailed(text) },
            onCancelled: { [weak self] in self?.pickerCancelled() })
        phase = .picking
        pickerModel = model
        onPick(model)
        model.start()
    }

    private var pickerModel: WorkspacePickerModel?
    /// Names added by a picker whose screen was already left (a terminal that
    /// raced the cancel): recorded, never navigated to.
    private(set) var added: [String] = []

    /// The picker ended with workspaces added. `refreshed` (keys of workspaces
    /// already in the app) is not used yet: iOS has no workspace store to
    /// restart them in.
    private func pickerDone(_ workspaces: [AddedWorkspace], refreshed: [String], afterCancel: Bool) {
        pickerModel = nil
        // The workspaces are saved either way; record them.
        added.append(contentsOf: workspaces.map(\.name))
        guard !afterCancel else { return }
        generation += 1
        phase = .done(workspaces.map(\.name))
        onPickEnded()
        onDone(workspaces)
    }

    private func pickerFailed(_ text: String) {
        pickerModel = nil
        generation += 1
        phase = .idle
        banner = text
        onPickEnded()
    }

    private func pickerCancelled() {
        // `pickerModel` stays: a terminal already queued on main still has to
        // reach it. The picker's own cancel released the core's view.
        generation += 1
        phase = .idle
        onPickEnded()
    }

    fileprivate enum Outcome {
        case done([AddedWorkspace])
        case failed(String)
        case switched(String, String)
    }

    private func open(_ optionId: String) {
        guard let service else { return }
        if choices.first(where: { $0.id == optionId })?.web == true {
            // A web session needs the view, so it starts on submit.
            session = nil
            selectedOption = optionId
            form = nil
            values = [:]
            statuses = [:]
            return
        }
        do {
            session = try service.start(providerId: providerId, optionId: optionId)
            selectedOption = optionId
            form = session?.form()
            values = [:]
            statuses = [:]
        } catch {
            banner = service.errorText(error)
        }
    }
}

/// Receives the core's callbacks on a bridge thread and hands them to the main
/// actor, in order, holding the model weakly.
private final class RunListener: SignInListener, @unchecked Sendable {
    private weak var model: SignInModel?
    private let generation: Int

    init(model: SignInModel, generation: Int) {
        self.model = model
        self.generation = generation
    }

    private func main(_ work: @escaping @MainActor (SignInModel) -> Void) {
        DispatchQueue.main.async { [weak model] in
            guard let model else { return }
            MainActor.assumeIsolated { work(model) }
        }
    }

    func onProgress(text: String) {
        let generation = generation
        main { $0.progress(text, generation: generation) }
    }

    func onConfirmHost(confirm: HostConfirmView) {
        let generation = generation
        main { $0.confirming(confirm, generation: generation) }
    }

    func onDone(candidates: [CandidateView]) {
        let generation = generation
        let added = candidates.map { AddedWorkspace(key: $0.key, name: $0.name) }
        main { $0.finished(.done(added), generation: generation) }
    }

    func onSwitch(optionId: String, reason: String) {
        let generation = generation
        main { $0.finished(.switched(optionId, reason), generation: generation) }
    }

    func onFailed(text: String) {
        let generation = generation
        main { $0.finished(.failed(text), generation: generation) }
    }

    func onPick(picker: WorkspacePicker) {
        let generation = generation
        main { $0.picking(picker, generation: generation) }
    }
}

/// What the background hop carries: the service and the bridge, used on one
/// thread at a time (the call blocks on the core's bridge thread).
private struct WebStart: @unchecked Sendable {
    let service: SignInStarting
    let bridge: WebSignInBridging

    func start(providerId: String, optionId: String) -> Result<WebSignInSessioning, Error> {
        Result { try service.startWeb(providerId: providerId, optionId: optionId, web: bridge.view) }
    }
}
