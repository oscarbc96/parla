import ParlaKit
import SwiftUI

/// A screen over the sidebar (conversation, thread, profile) with the
/// session's failure banner on top: it stays open over what it cached. The
/// content is told whether the session failed.
struct SessionBanner<Content: View>: View {
    let strings: Strings
    @ObservedObject var session: SessionModel
    let signInAgain: () -> Void
    @ViewBuilder let content: (Bool) -> Content

    var body: some View {
        content(session.banner != nil)
            .safeAreaInset(edge: .top, spacing: 0) {
                if let banner = session.banner {
                    FailureBanner(
                        strings: strings, failure: banner, retry: session.retry,
                        signInAgain: signInAgain)
                    .onAppear {
                        UIAccessibility.post(notification: .announcement, argument: banner.text)
                    }
                }
            }
    }
}
