import ParlaKit
import SwiftUI

/// A conversation's timeline: the core's top edge, day and "New" dividers and
/// message rows, drawn as given, and the composer under them. No threads or
/// reactions to tap yet.
struct ConversationScreen: View {
    let strings: Strings
    @ObservedObject var model: ConversationModel
    /// The session failed: the bar says the messages are the cached ones.
    var offline = false
    /// A tap on a link, mention or conversation name in a message.
    let onTap: (RunTarget) -> Void
    /// A tap on a thread summary: the root's ts.
    let onThread: (String) -> Void

    var body: some View {
        Group {
            if let view = model.view {
                TimelineList(strings: strings, model: model, view: view, onTap: onTap, onThread: onThread)
            } else {
                SkeletonRows(
                    label: strings("mobile-home-loading"), caption: strings("mobile-loading-history"))
            }
        }
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .navigationTitle(model.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if let header = model.view?.header {
                ToolbarItem(placement: .principal) {
                    // A channel's "#" or lock; a person or a group has none.
                    ConversationTitle(
                        glyph: header.kind == .channel || header.kind == .privateChannel
                            ? SidebarRowText.glyph(header.kind) : nil,
                        title: model.title,
                        subtitle: offline ? strings("mobile-session-offline-cached") : header.subtitle)
                }
            }
        }
        .task { model.start() }
    }
}

private let bottomId = "parla.timeline.bottom"

private struct TimelineList: View {
    let strings: Strings
    @ObservedObject var model: ConversationModel
    let view: ParlaKit.TimelineView
    let onTap: (RunTarget) -> Void
    let onThread: (String) -> Void
    /// The first message last shown: older rows landing above it keep it in place.
    @State private var shownAnchor: String?

    private var keys: [String] { view.items.map(\.key) }

    /// Does what the model decides; whether it jumped.
    @discardableResult
    private func scroll(_ proxy: ScrollViewProxy, newestChanged: Bool) -> Bool {
        switch model.scrollStep(newestChanged: newestChanged) {
        case .jump(let key):
            proxy.scrollTo(key, anchor: .center)
            return true
        case .newest:
            proxy.scrollTo(bottomId, anchor: .bottom)
            return false
        case .none:
            return false
        }
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    TopEdge(
                        strings: strings, edge: view.top, kind: view.header?.kind, model: model)
                    ForEach(view.items, id: \.key) { item in
                        ItemView(strings: strings, item: item, composer: model.composer, onTap: onTap, onThread: onThread)
                    }
                    Color.clear.frame(height: 1).id(bottomId)
                        .onAppear { model.setAtBottom(true) }
                        .onDisappear { model.setAtBottom(false) }
                }
            }
            .parlaBottomAnchor()
            .scrollDismissesKeyboard(.interactively)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                ComposerBar(strings: strings, composer: model.composer) { model.send() }
            }
            .parlaOnUserScroll { model.userScrolled() }
            .onAppear {
                shownAnchor = TimelineAnchor.firstMessageKey(view.items)
                // A jump to a message (a tapped link) wins over the newest row.
                if case .jump(let key) = model.scrollStep(newestChanged: false) {
                    proxy.scrollTo(key, anchor: .center)
                } else if view.live {
                    // Before iOS 17 the list starts at the top: go to the newest.
                    proxy.scrollTo(bottomId, anchor: .bottom)
                }
            }
            .onChange(of: view.scrollTo?.seq) { _ in
                scroll(proxy, newestChanged: false)
            }
            .onChange(of: model.sendCount) { _ in
                proxy.scrollTo(bottomId, anchor: .bottom)
            }
            .onChange(of: keys.last) { _ in
                // The bottom marker coming back into view ends the insert shift
                // (`BottomTracker.report`).
                scroll(proxy, newestChanged: true)
            }
            .onChange(of: keys) { next in
                defer { shownAnchor = TimelineAnchor.firstMessageKey(view.items) }
                // A jump in this update (from any handler) is where the list goes, not the old anchor.
                if scroll(proxy, newestChanged: false) || model.jumpedThisUpdate { return }
                // Older rows landed above while reading up: keep the first message in place.
                // At the bottom the list stays at the newest.
                if !model.atBottom, let anchor = shownAnchor, TimelineAnchor.shifted(from: anchor, in: next) {
                    proxy.scrollTo(anchor, anchor: .top)
                }
            }
        }
    }
}

extension View {
    /// Starts at the newest message from iOS 17; earlier systems scroll there
    /// once (see `TimelineList`).
    @ViewBuilder
    func parlaBottomAnchor() -> some View {
        if #available(iOS 17, *) {
            self.defaultScrollAnchor(.bottom)
        } else {
            self
        }
    }

    /// Calls `action` when the person starts moving the list. iOS 18 reports
    /// the scroll phase; earlier systems watch the drag alongside the scroll
    /// (on iOS 18 such a drag can block the scroll, so it is not used there).
    @ViewBuilder
    func parlaOnUserScroll(_ action: @escaping () -> Void) -> some View {
        if #available(iOS 18, *) {
            self.onScrollPhaseChange { _, phase in
                if phase == .interacting { action() }
            }
        } else {
            self.simultaneousGesture(DragGesture().onChanged { _ in action() })
        }
    }
}

/// What sits above the first row, or in its place while there are none.
private struct TopEdge: View {
    let strings: Strings
    let edge: TopEdgeView
    let kind: SidebarKind?
    @ObservedObject var model: ConversationModel
    @ScaledMetric private var introTile = ParlaTokens.mobileProviderTile

    var body: some View {
        switch edge {
        case .none:
            EmptyView()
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
                }
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(ParlaTokens.mobileCardMargin)
        case .empty(let text):
            note(text)
                .frame(maxWidth: .infinity)
                .padding(ParlaTokens.mobileCardMargin)
        case .loadOlder:
            VStack(spacing: 0) {
                // Scrolling to the top asks for the page before it (once per
                // page), once the list has reached the newest message.
                if model.positioned {
                    Color.clear.frame(height: 1).onAppear { model.autoLoadOlder() }
                }
                // And a button, for VoiceOver and for a page that failed.
                Button(strings("mobile-timeline-load-older")) { model.loadOlder() }
                    .parlaFont(ParlaTokens.mobileFontBody, .medium)
                    .foregroundStyle(ParlaTokens.textLink)
                    .frame(maxWidth: .infinity, minHeight: ParlaTokens.mobileTapTarget)
                    .accessibilityIdentifier("mobile-timeline-load-older")
            }
        case .loadingOlder:
            ProgressView().tint(ParlaTokens.accentDefault)
                .accessibilityLabel(strings("mobile-home-loading"))
                .frame(maxWidth: .infinity)
                .padding(ParlaTokens.space6)
        case .intro(let title, let line):
            VStack(alignment: .leading, spacing: ParlaTokens.space4) {
                if let kind {
                    Image(systemName: SidebarRowText.glyph(kind))
                        .parlaFont(ParlaTokens.fontSize2xl, .semibold)
                        .foregroundStyle(ParlaTokens.textMuted)
                        .frame(width: introTile, height: introTile)
                        .background(
                            ParlaTokens.bgSunken,
                            in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
                        )
                        .accessibilityHidden(true)
                }
                Text(title)
                    .parlaFont(ParlaTokens.mobileFontIntroTitle, .bold, relativeTo: .title)
                    .foregroundStyle(ParlaTokens.textDefault)
                Text(line)
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(ParlaTokens.textMuted)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(ParlaTokens.mobileCardMargin)
            .accessibilityElement(children: .combine)
        }
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .parlaFont(ParlaTokens.mobileFontBody)
            .foregroundStyle(ParlaTokens.textMuted)
    }
}

struct ItemView: View {
    let strings: Strings
    let item: TimelineItem
    let composer: ComposerModel
    let onTap: (RunTarget) -> Void
    /// A tap on a thread summary; `nil` where the thread is already open.
    var onThread: ((String) -> Void)?

    var body: some View {
        switch item.kind {
        case .day(let label):
            LabelledRule(label: label, color: ParlaTokens.textMuted, line: ParlaTokens.borderDefault)
        case .new(let text):
            LabelledRule(label: text, color: ParlaTokens.signalText, line: ParlaTokens.signalDefault)
        case .message(let row):
            VStack(alignment: .leading, spacing: 0) {
                MessageRowView(strings: strings, row: row, onTap: onTap, onThread: onThread)
                // Siblings of the row, not inside it: its children are not read.
                if case .failed = row.delivery, let clientId = row.clientId {
                    FailedActions(strings: strings, clientId: clientId, composer: composer)
                }
            }
        }
    }
}

/// Retry and Discard under a message that could not be sent, indented like the
/// text column of the row above.
private struct FailedActions: View {
    let strings: Strings
    let clientId: String
    let composer: ComposerModel
    @ScaledMetric(relativeTo: .footnote) private var avatar = ParlaTokens.mobileTimelineAvatar
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        HStack(spacing: ParlaTokens.space5) {
            Button(strings("mobile-composer-retry")) { composer.retrySend(clientId) }
                .accessibilityIdentifier("mobile-composer-retry")
            Button(strings("mobile-composer-discard")) { composer.discardSend(clientId) }
                .foregroundStyle(ParlaTokens.statusDanger)
                .accessibilityIdentifier("mobile-composer-discard")
        }
        .parlaFont(ParlaTokens.mobileFontBody, .medium)
        .foregroundStyle(ParlaTokens.textLink)
        .frame(minHeight: ParlaTokens.mobileTapTarget)
        .padding(.leading, typeSize.isAccessibilitySize ? 0 : avatar + ParlaTokens.space5)
        .padding(.horizontal, ParlaTokens.mobileCardMargin)
    }
}

/// The message field and its send button. The core words the hint, decides what
/// can be sent and says why a send was refused.
struct ComposerBar: View {
    /// The send button appears once there is something to send.
    nonisolated static func showsSend(text: String) -> Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    let strings: Strings
    @ObservedObject var composer: ComposerModel
    let send: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space2) {
            if let line = composer.rejection {
                Text(line)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.statusDanger)
                    .padding(.horizontal, ParlaTokens.space5)
            }
            if let label = composer.alsoSendLabel {
                Toggle(
                    label,
                    isOn: Binding(get: { composer.alsoSend }, set: { composer.setAlsoSend($0) })
                )
                .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
                .tint(ParlaTokens.accentDefault)
                .padding(.horizontal, ParlaTokens.space5)
                .accessibilityIdentifier("mobile-thread-also-send")
            }
            HStack(alignment: .bottom, spacing: ParlaTokens.space4) {
                TextField(
                    composer.placeholder,
                    text: Binding(get: { composer.text }, set: { composer.edit($0) }),
                    axis: .vertical
                )
                .lineLimit(1...5)
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.textDefault)
                .disabled(!composer.ready)
                .padding(.horizontal, ParlaTokens.space5)
                .padding(.vertical, ParlaTokens.space4)
                .parlaGlass(in: RoundedRectangle(cornerRadius: ParlaTokens.radiusXl, style: .continuous))
                .accessibilityIdentifier("mobile-composer-field")
                if Self.showsSend(text: composer.text) {
                    Button(action: send) {
                        Image(systemName: "arrow.up.circle.fill")
                            .parlaFont(ParlaTokens.fontSize3xl)
                            .foregroundStyle(composer.canSend ? ParlaTokens.accentDefault : ParlaTokens.textSubtle)
                            .frame(minWidth: ParlaTokens.mobileTapTarget, minHeight: ParlaTokens.mobileTapTarget)
                    }
                    .disabled(!composer.canSend)
                    .keyboardShortcut(.return, modifiers: .command)
                    .accessibilityLabel(strings("mobile-composer-send"))
                    .accessibilityIdentifier("mobile-composer-send")
                }
            }
        }
        .padding(.horizontal, ParlaTokens.space5)
        .padding(.vertical, ParlaTokens.space4)
        // The messages fade out under the floating field.
        .background(
            LinearGradient(
                colors: [ParlaTokens.bgApp.opacity(0), ParlaTokens.bgApp],
                startPoint: .top, endPoint: .center
            )
            .ignoresSafeArea(edges: .bottom))
        .onChange(of: composer.rejection) { line in
            // The line appears under the field: say it too.
            if let line { UIAccessibility.post(notification: .announcement, argument: line) }
        }
    }
}

/// A line with a centred label: a day, or where the unread messages start.
struct LabelledRule: View {
    let label: String
    let color: Color
    let line: Color

    var body: some View {
        HStack(spacing: ParlaTokens.space5) {
            rule
            Text(label)
                .parlaFont(ParlaTokens.fontSizeXs, .semibold, relativeTo: .caption)
                .foregroundStyle(color)
                .lineLimit(1)
                .layoutPriority(1)
            rule
        }
        .padding(.horizontal, ParlaTokens.mobileCardMargin)
        .padding(.vertical, ParlaTokens.space4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityAddTraits(.isHeader)
    }

    private var rule: some View {
        Rectangle().fill(line).frame(height: ParlaTokens.mobileBorderWidth)
    }
}
