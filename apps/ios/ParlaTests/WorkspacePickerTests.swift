import ParlaKit
import XCTest

@testable import Parla

func row(_ id: String, selected: Bool = false) -> WorkspaceRowView {
    WorkspaceRowView(
        id: id, name: "Name \(id)", domain: "\(id).example", initials: "NA", badges: ["SSO"],
        status: nil, statusIsError: false, selected: selected, enabled: true, addState: .waiting)
}

final class FakePicker: WorkspacePicking {
    var rowsValue = [row("a"), row("b")]
    var confirmText = "Add 0 workspaces"
    var skippable = false
    var listener: PickerListener?
    var toggled: [String] = []
    var confirms = 0
    var skips = 0
    var cancels = 0

    func rows() -> [WorkspaceRowView] { rowsValue }
    func canConfirm() -> Bool { false }
    func confirmLabel() -> String { confirmText }
    func cancelLabel() -> String { "Cancel" }
    func canSkip() -> Bool { skippable }
    func skipLabel() -> String { "Skip" }
    func start(listener: PickerListener) { self.listener = listener }
    func toggle(id: String) { toggled.append(id) }
    func confirm() { confirms += 1 }
    func skip() { skips += 1 }
    func cancel() { cancels += 1 }
}

@MainActor
final class WorkspacePickerModelTests: XCTestCase {
    private let picker = FakePicker()
    private var done: [([AddedWorkspace], [String])] = []
    private var afterCancel: [Bool] = []
    private var failures: [String] = []
    private var cancelled = 0

    private func model() -> WorkspacePickerModel {
        let model = WorkspacePickerModel(
            picker: picker,
            onDone: { self.done.append(($0, $1)); self.afterCancel.append($2) },
            onFailed: { self.failures.append($0) },
            onCancelled: { self.cancelled += 1 })
        model.start()
        return model
    }

    private func drain() async {
        await withCheckedContinuation { continuation in
            DispatchQueue.main.async { continuation.resume() }
        }
    }

    func testLabelsAndStateAreSeededBeforeTheFirstOnRows() {
        picker.skippable = true
        let model = model()
        XCTAssertEqual(model.rows.map(\.id), ["a", "b"])
        XCTAssertEqual(model.confirmLabel, "Add 0 workspaces")
        XCTAssertEqual(model.cancelLabel, "Cancel")
        XCTAssertEqual(model.skipLabel, "Skip")
        XCTAssertTrue(model.canSkip)
    }

    func testRefreshReadsRowsAndLabelsAgain() {
        let model = model()
        picker.confirmText = "Anadir"
        picker.rowsValue = [row("c")]
        model.refresh()
        XCTAssertEqual(model.confirmLabel, "Anadir")
        XCTAssertEqual(model.rows.map(\.id), ["c"])
    }

    func testATerminalQueuedBeforeCancelStillReachesTheApp() async {
        let model = model()
        // The core's terminal is already queued on main when the user leaves.
        picker.listener?.onDone(
            added: [CandidateView(key: "p/1", name: "Acme", ready: true)], refreshed: ["p/2"])
        model.cancel()
        await drain()
        XCTAssertEqual(done.count, 1)
        XCTAssertEqual(done[0].0, [AddedWorkspace(key: "p/1", name: "Acme")])
        XCTAssertEqual(afterCancel, [true])
        XCTAssertEqual(cancelled, 1)
    }

    func testAFailureAfterCancelIsDropped() async {
        let model = model()
        picker.listener?.onFailed(text: "late")
        model.cancel()
        await drain()
        XCTAssertTrue(failures.isEmpty)
    }

    func testRowsRenderWhatTheCoreSends() async {
        let model = model()
        picker.listener?.onRows(rows: [row("a", selected: true), row("b")], canConfirm: true)
        await drain()
        XCTAssertEqual(model.rows.map(\.id), ["a", "b"])
        XCTAssertTrue(model.rows[0].selected)
        XCTAssertEqual(model.confirmLabel, "Add 0 workspaces")
        XCTAssertEqual(model.cancelLabel, "Cancel")
    }

    func testCanConfirmDrivesTheButton() async {
        let model = model()
        picker.listener?.onRows(rows: picker.rowsValue, canConfirm: false)
        await drain()
        XCTAssertFalse(model.canConfirm)
        model.confirm()
        XCTAssertEqual(picker.confirms, 1, "the FFI enforces canConfirm; the model forwards")
        picker.listener?.onRows(rows: picker.rowsValue, canConfirm: true)
        await drain()
        XCTAssertTrue(model.canConfirm)
        model.confirm()
        XCTAssertEqual(picker.confirms, 2)
    }

    func testToggleForwardsTheRowId() {
        let model = model()
        model.toggle("b")
        XCTAssertEqual(picker.toggled, ["b"])
    }

    func testSkipShowsOnlyWhileTheCoreSaysSoAndIsReadAfterEachRows() async {
        let model = model()
        picker.listener?.onRows(rows: picker.rowsValue, canConfirm: false)
        await drain()
        XCTAssertFalse(model.canSkip)
        model.skip()
        XCTAssertEqual(picker.skips, 1, "the FFI enforces canSkip; the model forwards")
        picker.skippable = true
        picker.listener?.onRows(rows: picker.rowsValue, canConfirm: false)
        await drain()
        XCTAssertTrue(model.canSkip)
        XCTAssertEqual(model.skipLabel, "Skip")
        model.skip()
        XCTAssertEqual(picker.skips, 2)
        picker.skippable = false
        picker.listener?.onRows(rows: picker.rowsValue, canConfirm: false)
        await drain()
        XCTAssertFalse(model.canSkip)
    }

    func testDoneHandsOverTheAddedNamesAndRefreshedKeys() async {
        let model = model()
        picker.listener?.onDone(
            added: [CandidateView(key: "p/1", name: "Acme", ready: true)], refreshed: ["p/2"])
        await drain()
        XCTAssertEqual(done.count, 1)
        XCTAssertEqual(done[0].0, [AddedWorkspace(key: "p/1", name: "Acme")])
        XCTAssertEqual(done[0].1, ["p/2"])
        XCTAssertTrue(model.ended)
    }

    func testFailedReportsTheText() async {
        let model = model()
        picker.listener?.onFailed(text: "Nothing added")
        await drain()
        XCTAssertTrue(model.ended)
        XCTAssertEqual(failures, ["Nothing added"])
    }

    func testNothingFollowsATerminalCallback() async {
        let model = model()
        picker.listener?.onFailed(text: "x")
        picker.listener?.onDone(added: [], refreshed: [])
        picker.listener?.onRows(rows: [row("z")], canConfirm: true)
        await drain()
        XCTAssertEqual(failures, ["x"])
        XCTAssertTrue(done.isEmpty)
        XCTAssertEqual(model.rows.map(\.id), ["a", "b"])  // still the seeded rows
        model.cancel()
        XCTAssertEqual(picker.cancels, 0)
    }

    func testCancelStopsThePickerOnce() {
        let model = model()
        model.cancel()
        model.cancel()
        XCTAssertEqual(picker.cancels, 1)
        XCTAssertEqual(cancelled, 1)
    }

    func testCallbacksFromABridgeThreadHopToMain() async {
        let model = model()
        let hopped = expectation(description: "delivered")
        DispatchQueue.global().async {
            self.picker.listener?.onRows(rows: [row("a")], canConfirm: true)
            hopped.fulfill()
        }
        await fulfillment(of: [hopped], timeout: 5)
        await drain()
        XCTAssertEqual(model.rows.map(\.id), ["a"])
        XCTAssertTrue(model.canConfirm)
    }

    func testStartIsIdempotent() {
        let model = model()
        let first = picker.listener
        model.start()
        XCTAssertTrue(first === picker.listener)
    }
}

// MARK: Sign-in model integration

private final class PickSession: SignInSessioning {
    var listener: SignInListener?
    var cancels = 0
    func form() -> SignInForm {
        SignInForm(
            optionId: "o", label: "O", fields: [], help: nil, steps: [], warning: nil, guideUrl: nil,
            copy: nil)
    }
    func fieldStatus(fieldId: String, value: String) -> String? { nil }
    func run(values: [String: String], listener: SignInListener) { self.listener = listener }
    func acceptHost(host: String) {}
    func cancel() { cancels += 1 }
}

private final class PickService: SignInStarting {
    let session = PickSession()
    func options(providerId: String) -> [SignInChoice] { [SignInChoice(id: "o", label: "O")] }
    func start(providerId: String, optionId: String) throws -> SignInSessioning { session }
    func startWeb(providerId: String, optionId: String, web: SignInWebView) throws
        -> WebSignInSessioning
    {
        throw ParlaError.InvalidInput(detail: "no")
    }
    func errorText(_ error: Error) -> String { "localized" }
}

@MainActor
final class SignInPickerFlowTests: XCTestCase {
    private let service = PickService()
    private let picker = FakePicker()
    private var pushed: [WorkspacePickerModel] = []
    private var cancelledSession: Int { service.session.cancels }
    private var ended = 0
    private var done: [[AddedWorkspace]] = []

    private func model() -> SignInModel {
        let model = SignInModel(
            providerId: "p", service: { self.service }, browser: FakeBrowser(), startFailure: "interrupted",
            onDone: { self.done.append($0) },
            onPick: { self.pushed.append($0) },
            onPickEnded: { self.ended += 1 })
        model.load()
        return model
    }

    private func pick(_ model: SignInModel) {
        model.submit()
        model.picking(picker, generation: model.generation)
    }

    func testAPickShowsThePickerAndStartsIt() {
        let model = model()
        pick(model)
        XCTAssertEqual(model.phase, .picking)
        XCTAssertEqual(pushed.count, 1)
        XCTAssertNotNil(picker.listener)
        XCTAssertEqual(service.session.cancels, 0)
    }

    func testAStalePickIsCancelled() {
        let model = model()
        model.submit()
        model.cancelRun()
        model.picking(picker, generation: 0)
        XCTAssertEqual(picker.cancels, 1)
        XCTAssertTrue(pushed.isEmpty)
    }

    func testLeavingTheSignInScreenDoesNotCancelThePickerRun() {
        let model = model()
        pick(model)
        model.cancelRun()
        XCTAssertEqual(service.session.cancels, 0)
        XCTAssertEqual(model.phase, .picking)
    }

    func testDoneRoutesToTheDoneHandling() async {
        let model = model()
        pick(model)
        picker.listener?.onDone(
            added: [CandidateView(key: "p/1", name: "Acme", ready: true)], refreshed: [])
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        XCTAssertEqual(model.phase, .done(["Acme"]))
        XCTAssertEqual(done, [[AddedWorkspace(key: "p/1", name: "Acme")]])
        XCTAssertEqual(ended, 1)
    }

    func testFailedShowsTheBannerAndReturnsToTheForm() async {
        let model = model()
        pick(model)
        picker.listener?.onFailed(text: "No workspace could be added.")
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(model.banner, "No workspace could be added.")
        XCTAssertEqual(ended, 1)
    }

    func testCancelOnBackStopsThePickerAndReturnsToTheForm() {
        let model = model()
        pick(model)
        pushed[0].cancel()
        XCTAssertEqual(picker.cancels, 1)
        XCTAssertEqual(model.phase, .idle)
        // The picker's own cancel releases the core's view; the session is left.
        XCTAssertEqual(cancelledSession, 0)
        XCTAssertEqual(ended, 1)
        model.submit()
        XCTAssertEqual(model.phase, .running(progress: nil))
    }

    func testATerminalRacingTheBackCancelIsRecordedWithoutNavigating() async {
        let model = model()
        pick(model)
        picker.listener?.onDone(
            added: [CandidateView(key: "p/1", name: "Acme", ready: true)], refreshed: [])
        pushed[0].cancel()
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        XCTAssertEqual(model.added, ["Acme"])
        XCTAssertTrue(done.isEmpty)
        XCTAssertEqual(model.phase, .idle)
    }
}

final class PickRouteTests: XCTestCase {
    @MainActor
    func testEndedPickerLeavesTheStackOnlyWhenItIsOnTop() {
        let pick = Route.pick(
            WorkspacePickerModel(
                picker: FakePicker(), onDone: { _, _, _ in }, onFailed: { _ in }, onCancelled: {}))
        XCTAssertEqual(RootView.removingPick([.service, .signIn("p"), pick]), [.service, .signIn("p")])
        // The user already went back: nothing else is removed.
        XCTAssertEqual(RootView.removingPick([.service, .signIn("p")]), [.service, .signIn("p")])
        XCTAssertEqual(RootView.removingPick([]), [])
    }
}
