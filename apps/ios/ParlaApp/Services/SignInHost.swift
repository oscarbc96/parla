import ParlaKit
import SafariServices
import UIKit

/// Where the sign-in screen shows web pages: the in-app browser sheet.
protocol BrowserPresenting: AnyObject {
    /// Called on the main thread when the user closes the sheet themselves.
    var onUserClosed: (() -> Void)? { get set }
    func present(_ url: String)
    func dismiss()
}

/// The core's `PlatformHost`: opens the page a sign-in needs in an in-app
/// browser sheet (not `ASWebAuthenticationSession`: the core waits for a
/// loopback redirect, not a custom scheme). Everything UIKit happens on the
/// main thread; `open_url` may be called on the bridge thread and returns at
/// once.
final class SignInHost: NSObject, PlatformHost, BrowserPresenting, SFSafariViewControllerDelegate,
    @unchecked Sendable
{
    var onUserClosed: (() -> Void)?
    private var sheet: SFSafariViewController?

    func openUrl(url: String) {
        DispatchQueue.main.async { self.present(url) }
    }

    func present(_ url: String) {
        // Main thread only. The in-app browser accepts web pages and nothing else.
        guard let page = URL(string: url), ["http", "https"].contains(page.scheme?.lowercased())
        else { return }
        if let open = sheet {
            sheet = nil
            open.dismiss(animated: false) { self.present(url) }
            return
        }
        guard let top = Self.topViewController() else { return }
        let controller = SFSafariViewController(url: page)
        controller.dismissButtonStyle = .cancel
        controller.modalPresentationStyle = .pageSheet
        controller.delegate = self
        sheet = controller
        top.present(controller, animated: true)
    }

    func dismiss() {
        let close = {
            self.sheet?.dismiss(animated: true)
            self.sheet = nil
        }
        if Thread.isMainThread { close() } else { DispatchQueue.main.async(execute: close) }
    }

    func safariViewControllerDidFinish(_ controller: SFSafariViewController) {
        sheet = nil
        onUserClosed?()
    }

    private static func topViewController() -> UIViewController? {
        let scene = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive }
        var top = scene?.windows.first { $0.isKeyWindow }?.rootViewController
        while let next = top?.presentedViewController { top = next }
        return top
    }
}
