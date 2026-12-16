import UIKit

/// What the sheet needs of UIKit; the seam tests fake.
@MainActor
protocol SheetHosting: AnyObject {
    /// Presents the one sheet. `completion(true)` once it is on screen, false
    /// when it could not be presented.
    func show(completion: @escaping (Bool) -> Void)
    /// Dismisses the sheet and anything presented above it (an in-app browser
    /// over the sign-in page), then calls `completion`.
    func hide(completion: @escaping () -> Void)
}

/// Orders show and hide requests: a transition runs to its completion before
/// the next starts, so a hide followed at once by a show never presents
/// mid-dismissal. Main thread only.
@MainActor
final class SheetCoordinator {
    private let host: SheetHosting
    private var wanted = false
    private var shown = false
    private var busy = false
    private var closed = false

    init(host: SheetHosting) { self.host = host }

    func setVisible(_ visible: Bool) {
        guard !closed else { return }
        wanted = visible
        pump()
    }

    /// The sign-in ended: hide for good.
    func close() {
        closed = true
        wanted = false
        pump()
    }

    /// The user swiped the sheet away: it is already gone.
    func dismissedByUser() {
        shown = false
        wanted = false
    }

    private func pump() {
        guard !busy else { return }
        if wanted && !shown {
            busy = true
            host.show { [self] presented in
                busy = false
                shown = presented
                if presented { pump() }
            }
        } else if !wanted && shown {
            busy = true
            host.hide { [self] in
                busy = false
                shown = false
                pump()
            }
        }
    }
}

/// The real host: one navigation controller around the web view, reused for
/// every show.
@MainActor
final class SheetHost: NSObject, SheetHosting, UIAdaptivePresentationControllerDelegate {
    private let navigation: UINavigationController
    private let onSwipeDismiss: () -> Void

    init(content: UIView, onClose: @escaping () -> Void, onSwipeDismiss: @escaping () -> Void) {
        let controller = UIViewController()
        controller.view = content
        controller.navigationItem.rightBarButtonItem = UIBarButtonItem(
            systemItem: .close, primaryAction: UIAction { _ in onClose() })
        navigation = UINavigationController(rootViewController: controller)
        navigation.modalPresentationStyle = .pageSheet
        self.onSwipeDismiss = onSwipeDismiss
        super.init()
        navigation.presentationController?.delegate = self
    }

    func show(completion: @escaping (Bool) -> Void) {
        if navigation.presentingViewController != nil { return completion(true) }
        guard let top = SignInHost.topViewController() else { return completion(false) }
        top.present(navigation, animated: true) { completion(true) }
    }

    func hide(completion: @escaping () -> Void) {
        // The presenter dismisses the sheet with whatever sits above it.
        guard let presenter = navigation.presentingViewController else { return completion() }
        presenter.dismiss(animated: true, completion: completion)
    }

    nonisolated func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        MainActor.assumeIsolated { onSwipeDismiss() }
    }
}
