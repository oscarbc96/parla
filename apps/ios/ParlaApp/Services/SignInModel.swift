import Foundation
import ParlaKit

/// What the screen needs of a core `SignInSession`; the seam tests fake.
protocol SignInSessioning: AnyObject {
    func form() -> SignInForm
    func fieldStatus(fieldId: String, value: String) -> String?
    func run(values: [String: String], listener: SignInListener)
    func cancel()
}

extension SignInSession: SignInSessioning {}

/// What the screen needs of the core `SignInService`.
protocol SignInStarting {
    func options(providerId: String) -> [SignInChoice]
    func start(providerId: String, optionId: String) throws -> SignInSessioning
}

/// The real service behind the seam.
struct BridgeSignIn: SignInStarting {
    let service: SignInService

    func options(providerId: String) -> [SignInChoice] {
        service.options(providerId: providerId)
    }

    func start(providerId: String, optionId: String) throws -> SignInSessioning {
        try service.start(providerId: providerId, optionId: optionId)
    }
}

/// Looks of one numbered step.
enum StepState: Equatable {
    case done, current, upcoming
}

enum SignInSteps {
    /// Idle: the first step is current. Running: the first step is done as soon
    /// as the run starts and each progress line moves one step on, up to the
    /// last step. The core reports progress as text, so this is only a mapping
    /// from "how far it has got" to the circles.
    static func states(count: Int, running: Bool, progressLines: Int) -> [StepState] {
        guard count > 0 else { return [] }
        let current = running ? min(1 + progressLines, count - 1) : 0
        return (0..<count).map { $0 < current ? .done : $0 == current ? .current : .upcoming }
    }
}

enum SignInPhase: Equatable {
    case idle
    case running(progress: String?)
    case done([String])

    var isRunning: Bool {
        if case .running = self { return true }
        return false
    }
}

/// The Sign in screen's state. The core owns every rule (what a field looks
/// like, what a url is, when to retry); this only holds what is on screen and
/// forwards input.
@MainActor
final class SignInModel: ObservableObject {
    @Published private(set) var choices: [SignInChoice] = []
    @Published private(set) var selectedOption: String = ""
    @Published private(set) var form: SignInForm?
    @Published private(set) var phase: SignInPhase = .idle
    @Published private(set) var progressLines = 0
    @Published private(set) var banner: String?
    @Published private(set) var info: String?
    @Published private(set) var statuses: [String: String] = [:]
    @Published private(set) var values: [String: String] = [:]

    private let providerId: String
    private let makeService: () throws -> SignInStarting
    private let browser: BrowserPresenting
    private let onDone: ([String]) -> Void
    private var service: SignInStarting?
    private var session: SignInSessioning?
    private var generation = 0

    init(
        providerId: String,
        service: @escaping () throws -> SignInStarting,
        browser: BrowserPresenting,
        onDone: @escaping ([String]) -> Void = { _ in }
    ) {
        self.providerId = providerId
        makeService = service
        self.browser = browser
        self.onDone = onDone
    }

    var isRunning: Bool { phase.isRunning }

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
            banner = "\(error)"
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
        guard let session, !isRunning else { return }
        banner = nil
        info = nil
        progressLines = 0
        phase = .running(progress: nil)
        generation += 1
        session.run(values: values, listener: RunListener(model: self, generation: generation))
    }

    /// The user closed the browser sheet before the run ended: stop and edit.
    func browserClosed() {
        cancelRun()
    }

    /// The screen is going away mid-run.
    func cancelRun() {
        guard isRunning else { return }
        session?.cancel()
        generation += 1
        phase = .idle
        browser.dismiss()
    }

    func openGuide(_ url: String) {
        browser.present(url)
    }

    /// The language changed: labels come back from the core again.
    func refresh() {
        guard let service else { return }
        choices = service.options(providerId: providerId)
        form = session?.form()
    }

    // MARK: Listener callbacks (already on the main actor)

    fileprivate func progress(_ text: String, generation: Int) {
        guard generation == self.generation, isRunning else { return }
        progressLines += 1
        phase = .running(progress: text)
    }

    fileprivate func finished(_ outcome: Outcome, generation: Int) {
        guard generation == self.generation, isRunning else { return }
        browser.dismiss()
        switch outcome {
        case .done(let names):
            phase = .done(names)
            onDone(names)
        case .failed(let text):
            phase = .idle
            banner = text
        case .switched(let option, let reason):
            phase = .idle
            open(option)
            info = reason
        }
    }

    fileprivate enum Outcome {
        case done([String])
        case failed(String)
        case switched(String, String)
    }

    private func open(_ optionId: String) {
        guard let service else { return }
        do {
            session = try service.start(providerId: providerId, optionId: optionId)
            selectedOption = optionId
            form = session?.form()
            values = [:]
            statuses = [:]
        } catch {
            banner = "\(error)"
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

    func onDone(candidates: [CandidateView]) {
        let generation = generation
        let names = candidates.map(\.name)
        main { $0.finished(.done(names), generation: generation) }
    }

    func onSwitch(optionId: String, reason: String) {
        let generation = generation
        main { $0.finished(.switched(optionId, reason), generation: generation) }
    }

    func onFailed(text: String) {
        let generation = generation
        main { $0.finished(.failed(text), generation: generation) }
    }
}
