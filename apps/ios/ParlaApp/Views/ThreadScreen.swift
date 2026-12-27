import ParlaKit
import SwiftUI

/// A thread: the root message, then the replies the core holds, drawn as
/// given, and the thread's composer under them. The core words the title, the
/// top edge and every row.
struct ThreadScreen: View {
    let strings: Strings
    @ObservedObject var model: ThreadModel
    let onTap: (RunTarget) -> Void

    var body: some View {
        Group {
            if let view = model.view {
                ThreadList(strings: strings, model: model, view: view, onTap: onTap)
            } else {
                SkeletonRows(
                    label: strings("mobile-home-loading"), caption: strings("mobile-loading-history"))
            }
        }
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .navigationTitle(model.view?.title ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if let view = model.view, !view.heading.isEmpty {
                ToolbarItem(placement: .principal) {
                    ConversationTitle(title: view.heading, subtitle: view.subtitle)
                }
            }
        }
        .task { model.start() }
    }
}

private let threadBottomId = "parla.thread.bottom"

private struct ThreadList: View {
    let strings: Strings
    @ObservedObject var model: ThreadModel
    let view: ParlaKit.ThreadView
    let onTap: (RunTarget) -> Void

    private var keys: [String] { view.items.map(\.key) }

    /// Does what the model decides; whether it jumped.
    @discardableResult
    private func scroll(_ proxy: ScrollViewProxy, newestChanged: Bool) -> Bool {
        switch model.scrollStep(newestChanged: newestChanged) {
        case .jump(let key):
            proxy.scrollTo(key, anchor: .center)
            return true
        case .newest:
            proxy.scrollTo(threadBottomId, anchor: .bottom)
            return false
        case .none:
            return false
        }
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if let root = view.root {
                        MessageRowView(strings: strings, row: root.withoutThreadSummary, onTap: onTap)
                            .accessibilityIdentifier("mobile-thread-root")
                        // The reply count sits on the rule, not under the root.
                        if let count = root.thread?.text {
                            LabelledRule(
                                label: count, color: ParlaTokens.textMuted, line: ParlaTokens.borderDefault)
                        } else {
                            Rectangle().fill(ParlaTokens.borderDefault)
                                .frame(height: ParlaTokens.mobileBorderWidth)
                                .padding(.vertical, ParlaTokens.space2)
                                .accessibilityHidden(true)
                        }
                    }
                    ThreadTop(strings: strings, edge: view.top, model: model)
                    ForEach(view.items, id: \.key) { item in
                        ItemView(strings: strings, item: item, composer: model.composer, onTap: onTap)
                    }
                    Color.clear.frame(height: 1).id(threadBottomId)
                        .background {
                            // Re-created when the position gate opens, so a marker already
                            // on screen reports again.
                            // Each report carries its marker's epoch; the model drops a stale
                            // one (the old marker's disappear can arrive after the new appear).
                            let epoch = model.markerEpoch
                            Color.clear.id(epoch)
                                .onAppear { model.setAtBottom(true, epoch: epoch) }
                                .onDisappear { model.setAtBottom(false, epoch: epoch) }
                        }
                }
            }
            // No bottom anchor: a short thread reads from its root at the top; a long one
            // scrolls to the newest reply on appear (below).
            .scrollDismissesKeyboard(.interactively)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                ComposerBar(strings: strings, composer: model.composer) { model.send() }
            }
            .parlaOnUserScroll { model.userScrolled() }
            .onAppear {
                // A jump to a reply (a tapped link) wins over the newest row.
                if case .jump(let key) = model.scrollStep(newestChanged: false) {
                    proxy.scrollTo(key, anchor: .center)
                } else if view.live {
                    // Before iOS 17 the list starts at the top: go to the newest.
                    proxy.scrollTo(threadBottomId, anchor: .bottom)
                }
            }
            .onChange(of: view.scrollTo?.seq) { _ in
                scroll(proxy, newestChanged: false)
            }
            .onChange(of: model.sendCount) { _ in
                proxy.scrollTo(threadBottomId, anchor: .bottom)
            }
            .onChange(of: keys.last) { _ in
                scroll(proxy, newestChanged: true)
            }
        }
    }
}

/// What sits above the first reply: the core's loading line or its failure with
/// a retry. A thread has no older page.
private struct ThreadTop: View {
    let strings: Strings
    let edge: TopEdgeView
    @ObservedObject var model: ThreadModel

    var body: some View {
        switch edge {
        case .loading(let text):
            SkeletonRows(label: text, caption: strings("mobile-loading-history"))
        case .failed(let title, let hint, let retry):
            VStack(spacing: ParlaTokens.space4) {
                Text(title)
                    .parlaFont(ParlaTokens.mobileFontBody, .semibold)
                    .foregroundStyle(ParlaTokens.textDefault)
                note(hint)
                if !retry.isEmpty {
                    Button(retry) { model.retry() }
                        .parlaFont(ParlaTokens.mobileFontBody, .medium)
                        .foregroundStyle(ParlaTokens.textLink)
                        .frame(minHeight: ParlaTokens.mobileTapTarget)
                        .accessibilityIdentifier("mobile-thread-retry")
                }
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(ParlaTokens.mobileCardMargin)
        case .none, .empty, .loadOlder, .loadingOlder, .intro:
            EmptyView()
        }
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .parlaFont(ParlaTokens.mobileFontBody)
            .foregroundStyle(ParlaTokens.textMuted)
    }
}

extension MessageRow {
    /// The row without its "N replies" line, for a thread's own root.
    var withoutThreadSummary: MessageRow {
        var row = self
        row.thread = nil
        return row
    }
}
