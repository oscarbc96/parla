import ParlaKit
import XCTest

@testable import Parla

private final class FakeSession: SignInSessioning {
    let formValue: SignInForm
    var listener: SignInListener?
    var ranWith: [String: String]?
    var cancels = 0
    var accepted: [String] = []

    init(_ form: SignInForm) { formValue = form }

    func form() -> SignInForm { formValue }
    func fieldStatus(fieldId: String, value: String) -> String? { value.isEmpty ? nil : "looks right: \(value.count)" }
    func run(values: [String: String], listener: SignInListener) {
        ranWith = values
        self.listener = listener
    }
    func acceptHost(host: String) { accepted.append(host) }
    func cancel() { cancels += 1 }
}

private final class FakeService: SignInStarting {
    var sessions: [String: FakeSession] = [:]
    var choices: [SignInChoice]
    /// Option ids whose `start` throws.
    var failing: Set<String> = []

    init(choices: [SignInChoice]) {
        self.choices = choices
        for choice in choices {
            sessions[choice.id] = FakeSession(
                SignInForm(
                    optionId: choice.id, label: choice.label,
                    fields: [SignInFormField(id: "address", label: "Address", kind: .url)],
                    help: nil, steps: ["One", "Two", "Three"], warning: nil, guideUrl: nil, copy: nil))
        }
    }

    func options(providerId: String) -> [SignInChoice] { choices }
    func start(providerId: String, optionId: String) throws -> SignInSessioning {
        if failing.contains(optionId) { throw ParlaError.InvalidInput(detail: "raw detail \(optionId)") }
        return sessions[optionId]!
    }
    func startWeb(providerId: String, optionId: String, web: SignInWebView) throws
        -> WebSignInSessioning
    {
        throw ParlaError.InvalidInput(detail: "not a web option")
    }
    func errorText(_ error: Error) -> String { "localized" }
}

final class FakeBrowser: BrowserPresenting {
    var onUserClosed: (() -> Void)?
    var presented: [String] = []
    var dismissals = 0
    func present(_ url: String) { presented.append(url) }
    func dismiss() { dismissals += 1 }
}

@MainActor
final class SignInModelTests: XCTestCase {
    private var service = FakeService(choices: [
        SignInChoice(id: "browser", label: "Browser"), SignInChoice(id: "paste", label: "Paste"),
    ])
    private let browser = FakeBrowser()
    private var done: [[AddedWorkspace]] = []

    private func model() -> SignInModel {
        let model = SignInModel(
            providerId: "p", service: { self.service }, browser: browser, startFailure: "interrupted",
            onDone: { self.done.append($0) })
        model.load()
        return model
    }

    private func drain() async {
        await withCheckedContinuation { continuation in
            DispatchQueue.main.async { continuation.resume() }
        }
    }

    func testLoadSelectsTheFirstOption() {
        let model = model()
        XCTAssertEqual(model.choices.map(\.id), ["browser", "paste"])
        XCTAssertEqual(model.selectedOption, "browser")
        XCTAssertEqual(model.form?.optionId, "browser")
        XCTAssertEqual(model.phase, .idle)
    }

    func testTypingAsksTheCoreForTheFieldStatus() {
        let model = model()
        model.setValue("abc", for: "address")
        XCTAssertEqual(model.statuses["address"], "looks right: 3")
        model.setValue("", for: "address")
        XCTAssertNil(model.statuses["address"])
    }

    func testRunningShowsProgress() async {
        let model = model()
        model.setValue("host", for: "address")
        model.submit()
        XCTAssertEqual(model.phase, .running(progress: nil))
        XCTAssertEqual(service.sessions["browser"]?.ranWith, ["address": "host"])
        service.sessions["browser"]?.listener?.onProgress(text: "Waiting")
        await drain()
        XCTAssertEqual(model.phase, .running(progress: "Waiting"))
    }

    func testFailureShowsBannerAndKeepsTheFormEditable() async {
        let model = model()
        model.setValue("host", for: "address")
        model.submit()
        service.sessions["browser"]?.listener?.onFailed(text: "Nope")
        await drain()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(model.banner, "Nope")
        XCTAssertEqual(model.values["address"], "host")
        XCTAssertEqual(browser.dismissals, 1)
        model.submit()
        XCTAssertNil(model.banner)
    }

    func testSwitchSelectsTheOptionAndShowsTheReason() async {
        let model = model()
        model.submit()
        service.sessions["browser"]?.listener?.onSwitch(optionId: "paste", reason: "Use paste")
        await drain()
        XCTAssertEqual(model.selectedOption, "paste")
        XCTAssertEqual(model.info, "Use paste")
        XCTAssertEqual(model.form?.optionId, "paste")
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(browser.dismissals, 1)
    }

    func testDoneHandsOverTheCandidateNames() async {
        let model = model()
        model.submit()
        service.sessions["browser"]?.listener?.onDone(
            candidates: [CandidateView(key: "p/1", name: "Acme", ready: true)])
        await drain()
        XCTAssertEqual(model.phase, .done(["Acme"]))
        XCTAssertEqual(done, [[AddedWorkspace(key: "p/1", name: "Acme")]])
        XCTAssertEqual(browser.dismissals, 1)
    }

    private let otherHost = HostConfirmView(typed: "chat.example.org", host: "id.example.net")

    /// A run with a typed address that waits on another host.
    private func asked() async -> SignInModel {
        let model = model()
        model.setValue("chat.example.org", for: "address")
        model.submit()
        service.sessions["browser"]?.listener?.onConfirmHost(confirm: otherHost)
        await drain()
        return model
    }

    func testAnotherHostIsNamedAndNothingIsAcceptedByItself() async {
        let model = await asked()
        XCTAssertEqual(model.phase, .confirming(otherHost))
        XCTAssertTrue(model.isRunning)
        XCTAssertEqual(service.sessions["browser"]?.accepted, [])
        XCTAssertTrue(browser.presented.isEmpty)
        service.sessions["browser"]?.listener?.onProgress(text: "late")
        await drain()
        XCTAssertEqual(model.phase, .confirming(otherHost))
    }

    func testContinueAcceptsTheNamedHostOnce() async {
        let model = await asked()
        model.acceptHost()
        model.acceptHost()
        XCTAssertEqual(service.sessions["browser"]?.accepted, ["id.example.net"])
        XCTAssertEqual(model.phase, .running(progress: nil))
    }

    func testCancellingTheQuestionKeepsTheTypedAddress() async {
        let model = await asked()
        model.cancelRun()
        model.acceptHost()
        XCTAssertEqual(service.sessions["browser"]?.cancels, 1)
        XCTAssertEqual(service.sessions["browser"]?.accepted, [])
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(model.values["address"], "chat.example.org")
    }

    func testDisappearingMidRunCancels() async {
        let model = model()
        model.submit()
        let listener = service.sessions["browser"]?.listener
        model.cancelRun()
        XCTAssertEqual(service.sessions["browser"]?.cancels, 1)
        XCTAssertEqual(model.phase, .idle)
        listener?.onFailed(text: "late")
        await drain()
        XCTAssertNil(model.banner)
    }

    func testClosingTheBrowserCancelsTheRun() {
        let model = model()
        model.submit()
        browser.onUserClosed?()
        XCTAssertEqual(service.sessions["browser"]?.cancels, 1)
        XCTAssertEqual(model.phase, .idle)
    }

    func testCancelWhenIdleIsANoOp() {
        let model = model()
        model.cancelRun()
        XCTAssertEqual(service.sessions["browser"]?.cancels, 0)
    }

    func testSelectIsIgnoredWhileRunning() {
        let model = model()
        model.submit()
        model.select("paste")
        XCTAssertEqual(model.selectedOption, "browser")
    }

    func testGuideOpensInTheBrowser() {
        let model = model()
        model.openGuide("https://example.com/guide")
        XCTAssertEqual(browser.presented, ["https://example.com/guide"])
    }

    func testAFailedStartShowsTheLocalizedTextNotTheRawError() {
        service.failing = ["browser"]
        let model = model()
        XCTAssertEqual(model.banner, "localized")
    }

    func testAFailedSelectShowsTheLocalizedText() {
        let model = model()
        service.failing = ["paste"]
        model.select("paste")
        XCTAssertEqual(model.banner, "localized")
        XCTAssertEqual(model.selectedOption, "browser")
    }

    func testAServiceThatCannotBeCreatedShowsTheStartFailureText() {
        struct Boom: Error {}
        let model = SignInModel(
            providerId: "p", service: { throw Boom() }, browser: browser, startFailure: "interrupted")
        model.load()
        XCTAssertEqual(model.banner, "interrupted")
    }

    func testFieldKindPicksTheKeyboardAndMasking() {
        XCTAssertEqual(FieldInput(.secret), .secure)
        XCTAssertEqual(FieldInput(.url).keyboard, .URL)
        XCTAssertEqual(FieldInput(.email).keyboard, .emailAddress)
        XCTAssertEqual(FieldInput(.text).keyboard, .default)
        XCTAssertEqual(FieldInput(.secret).keyboard, .default)
    }
}

// MARK: Web options

private final class FakeBridge: WebSignInBridging {
    final class View: SignInWebView {
        func load(url: String) {}
        func eval(script: String, done: EvalResult) {}
        func cookies(done: CookiesResult) {}
        func setVisible(visible: Bool) {}
        func done() {}
    }
    let view: SignInWebView = View()
    var configured: (WebViewSetup, WebSignInEvents)?
    @MainActor func configure(setup: WebViewSetup, events: WebSignInEvents) { configured = (setup, events) }
}

private final class FakeWebSession: WebSignInSessioning {
    var listener: SignInListener?
    var ran: [String: String]?
    var cancels = 0
    var setup: WebViewSetup? = WebViewSetup(
        userAgent: "UA", initScripts: ["init();"], messageHandler: "ipc", ephemeral: true,
        allowedMessageOrigins: ["https://login.example.test"], webkitBridgeScript: "bridge();")
    var runnable = true

    func form() -> SignInForm {
        SignInForm(
            optionId: "web", label: "Web", fields: [], help: nil, steps: [], warning: nil,
            guideUrl: nil, copy: nil)
    }
    func fieldStatus(fieldId: String, value: String) -> String? { nil }
    func run(values: [String: String], listener: SignInListener) {
        ran = values
        self.listener = listener
    }
    func acceptHost(host: String) {}
    func cancel() { cancels += 1 }
    func webSetup() -> WebViewSetup? { setup }
    func canRun() -> Bool { runnable }
    func shouldLoad(url: String, isMainFrame: Bool) -> Bool { true }
    func newWindow(url: String, userGesture: Bool) -> Bool { false }
    func pageLoaded(url: String) {}
    func scriptMessage(frameUrl: String, body: String) {}
    var closes = 0
    func webClosed() { closes += 1 }
}

private final class FakeWebService: SignInStarting, @unchecked Sendable {
    let session = FakeWebSession()
    var started: [(String, String)] = []
    var startedOnMain: Bool?
    var failure: Error?
    var plainStarts = 0

    func options(providerId: String) -> [SignInChoice] {
        [SignInChoice(id: "web", label: "Web", web: true), SignInChoice(id: "paste", label: "Paste", web: false)]
    }
    func start(providerId: String, optionId: String) throws -> SignInSessioning {
        plainStarts += 1
        return FakeWebSession()
    }
    func startWeb(providerId: String, optionId: String, web: SignInWebView) throws
        -> WebSignInSessioning
    {
        startedOnMain = Thread.isMainThread
        started.append((providerId, optionId))
        if let failure { throw failure }
        return session
    }
    func errorText(_ error: Error) -> String { "localized" }
}

@MainActor
final class SignInModelWebTests: XCTestCase {
    private let service = FakeWebService()
    private let bridge = FakeBridge()
    private let browser = FakeBrowser()
    /// The model's background hops, held until the test runs them.
    private var pending: [@Sendable () -> Void] = []

    private func model() -> SignInModel {
        let model = SignInModel(
            providerId: "p", service: { self.service }, browser: browser, startFailure: "interrupted",
            makeWeb: { self.bridge }, background: { self.pending.append($0) })
        model.load()
        return model
    }

    private func drain() async {
        await withCheckedContinuation { continuation in
            DispatchQueue.main.async { continuation.resume() }
        }
    }

    /// Runs the held background work on a real background queue, then lets the
    /// main-actor hops that work posted land.
    private func flush() async {
        let work = pending
        pending = []
        let finished = expectation(description: "background work")
        DispatchQueue.global().async {
            work.forEach { $0() }
            finished.fulfill()
        }
        await fulfillment(of: [finished], timeout: 5)
        await drain()
    }

    func testAWebOptionIsListedAndHasNoStartedSession() {
        let model = model()
        XCTAssertTrue(model.isWebSelected)
        XCTAssertTrue(model.canSubmit)
        XCTAssertNil(model.form)
        XCTAssertEqual(service.plainStarts, 0)
    }

    func testSelectingAPlainOptionStartsItNormally() {
        let model = model()
        model.select("paste")
        XCTAssertFalse(model.isWebSelected)
        XCTAssertEqual(service.plainStarts, 1)
        XCTAssertNotNil(model.form)
    }

    func testSubmitStartsTheWebSessionOffMainThenConfiguresAndRuns() async {
        let model = model()
        model.submit()
        XCTAssertEqual(model.phase, .running(progress: nil))
        XCTAssertTrue(service.started.isEmpty, "start_web must not run on the submitting thread")
        await flush()
        XCTAssertEqual(service.startedOnMain, false)
        XCTAssertEqual(service.started.first?.0, "p")
        XCTAssertEqual(service.started.first?.1, "web")
        XCTAssertEqual(bridge.configured?.0.messageHandler, "ipc")
        XCTAssertEqual(bridge.configured?.0.userAgent, "UA")
        XCTAssertNotNil(service.session.ran)
    }

    func testAFailedWebStartShowsTheLocalizedText() async {
        service.failure = ParlaError.InvalidInput(detail: "raw")
        let model = model()
        model.submit()
        await flush()
        XCTAssertEqual(model.banner, "localized")
        XCTAssertEqual(model.phase, .idle)
        XCTAssertNil(bridge.configured)
    }

    func testASessionThatCannotRunIsCancelledAndNeverRun() async {
        service.session.runnable = false
        let model = model()
        model.submit()
        await flush()
        XCTAssertNil(service.session.ran)
        XCTAssertNil(bridge.configured)
        XCTAssertEqual(service.session.cancels, 1)
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(model.banner, "interrupted")
    }

    func testMissingSetupClosesTheViewSoTheCoreGivesTheText() async {
        service.session.setup = nil
        let model = model()
        model.submit()
        await flush()
        XCTAssertEqual(service.session.closes, 1)
        XCTAssertEqual(service.session.cancels, 0)
        XCTAssertNotNil(service.session.ran)
        XCTAssertNil(bridge.configured)
        service.session.listener?.onFailed(text: "closed")
        await drain()
        XCTAssertEqual(model.banner, "closed")
        XCTAssertEqual(model.phase, .idle)
    }

    func testCancelWhileStartingEndsTheLateSession() async {
        let model = model()
        model.submit()
        model.cancelRun()
        await flush()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(service.session.cancels, 1)
        XCTAssertNil(service.session.ran)
    }

    func testTheRunEndsThroughTheSharedListener() async {
        let model = model()
        model.submit()
        await flush()
        service.session.listener?.onFailed(text: "closed")
        await drain()
        XCTAssertEqual(model.banner, "closed")
        XCTAssertEqual(model.phase, .idle)
    }

    func testClosingTheInfoBrowserDoesNotCancelAWebRun() async {
        let model = model()
        model.submit()
        await flush()
        // The core opened an outside link over the web sheet; Done in it must
        // not end the sign-in.
        browser.onUserClosed?()
        XCTAssertEqual(service.session.cancels, 0)
        XCTAssertEqual(model.phase, .running(progress: nil))
    }

    func testAWebPickKeepsTheSessionAndBridgeAlive() async {
        let model = model()
        model.submit()
        await flush()
        let picker = FakePicker()
        model.picking(picker, generation: model.generation)
        XCTAssertEqual(model.phase, .picking)
        XCTAssertNotNil(bridge.configured)
        XCTAssertEqual(service.session.cancels, 0)
        XCTAssertEqual(service.session.closes, 0)
        // The screen going away or the sheet closing leaves the picker alone.
        model.cancelRun()
        browser.onUserClosed?()
        XCTAssertEqual(service.session.cancels, 0)
        XCTAssertEqual(model.phase, .picking)
        XCTAssertEqual(picker.cancels, 0)
    }

    func testAWebRunStillCancelsWhenTheScreenGoesAway() async {
        let model = model()
        model.submit()
        await flush()
        model.cancelRun()
        XCTAssertEqual(service.session.cancels, 1)
        XCTAssertEqual(model.phase, .idle)
    }

    func testAfterAWebRunEndsTheBrowserCloseCancelsAPlainRunAgain() async {
        let model = model()
        model.submit()
        await flush()
        service.session.listener?.onFailed(text: "closed")
        await drain()
        model.select("paste")
        model.submit()
        browser.onUserClosed?()
        XCTAssertEqual(model.phase, .idle)
    }
}
