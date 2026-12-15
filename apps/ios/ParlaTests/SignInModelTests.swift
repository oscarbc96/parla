import ParlaKit
import XCTest

@testable import Parla

private final class FakeSession: SignInSessioning {
    let formValue: SignInForm
    var listener: SignInListener?
    var ranWith: [String: String]?
    var cancels = 0

    init(_ form: SignInForm) { formValue = form }

    func form() -> SignInForm { formValue }
    func fieldStatus(fieldId: String, value: String) -> String? { value.isEmpty ? nil : "looks right: \(value.count)" }
    func run(values: [String: String], listener: SignInListener) {
        ranWith = values
        self.listener = listener
    }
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
    func errorText(_ error: Error) -> String { "localized" }
}

private final class FakeBrowser: BrowserPresenting {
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
    private var done: [[String]] = []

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
        XCTAssertEqual(done, [["Acme"]])
        XCTAssertEqual(browser.dismissals, 1)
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
