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

    init(choices: [SignInChoice]) {
        self.choices = choices
        for choice in choices {
            sessions[choice.id] = FakeSession(
                SignInForm(
                    optionId: choice.id, label: choice.label,
                    fields: [SignInFormField(id: "address", label: "Address", secret: false)],
                    help: nil, steps: ["One", "Two", "Three"], warning: nil, guideUrl: nil, copy: nil))
        }
    }

    func options(providerId: String) -> [SignInChoice] { choices }
    func start(providerId: String, optionId: String) throws -> SignInSessioning { sessions[optionId]! }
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
            providerId: "p", service: { self.service }, browser: browser, onDone: { self.done.append($0) })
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
        XCTAssertEqual(model.progressLines, 1)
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

    func testStepStates() {
        XCTAssertEqual(SignInSteps.states(count: 3, running: false, progressLines: 0), [.current, .upcoming, .upcoming])
        XCTAssertEqual(SignInSteps.states(count: 3, running: true, progressLines: 0), [.done, .current, .upcoming])
        XCTAssertEqual(SignInSteps.states(count: 3, running: true, progressLines: 1), [.done, .done, .current])
        XCTAssertEqual(SignInSteps.states(count: 3, running: true, progressLines: 9), [.done, .done, .current])
        XCTAssertEqual(SignInSteps.states(count: 1, running: true, progressLines: 2), [.current])
        XCTAssertEqual(SignInSteps.states(count: 0, running: true, progressLines: 0), [])
    }
}
