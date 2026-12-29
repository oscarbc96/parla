import ParlaKit
import SwiftUI

/// The glyph of a conversation kind. What VoiceOver reads, the core's
/// `accessibility_label`, is used as it comes.
enum SidebarRowText {
    static func glyph(_ kind: SidebarKind) -> String {
        switch kind {
        case .channel: "number"
        case .privateChannel: "lock"
        case .direct: "person"
        case .group: "person.2"
        }
    }
}

/// The workspace's sidebar: the core's sections and rows, drawn as given.
struct SidebarScreen: View {
    let strings: Strings
    @ObservedObject var model: SessionModel
    /// The expired session's way out: back to choosing a service to sign in.
    var signInAgain: () -> Void = {}
    /// A row was tapped: the app opens its conversation.
    var onOpen: (SidebarRowView) -> Void = { _ in }
    /// The themes, offered from this screen's header; none in previews and tests.
    var appearance: AppearanceModel? = nil
    /// Opens with the Appearance sheet up (the `appearance` screenshot route).
    var startsOnAppearance = false
    @State private var choosingTheme = false
    /// Redraws this screen, alive under the Appearance sheet, when a theme is picked.
    @ObservedObject private var theme = ThemeStore.shared

    var body: some View {
        Group {
            switch model.phase {
            case .opening:
                SkeletonRows(label: strings("mobile-home-loading"))
            case .firstSync(let view): FirstSyncScreen(view: view, initials: model.initials, name: model.title)
            case .failed(let failure):
                FailureScreen(
                    strings: strings, failure: failure, retry: model.retry, signInAgain: signInAgain)
            case .ready:
                VStack(spacing: 0) {
                    if let banner = model.banner {
                        FailureBanner(
                            strings: strings, failure: banner, retry: model.retry,
                            signInAgain: signInAgain)
                    }
                    list.id(theme.revision)
                }
            }
        }
        .navigationTitle(model.title)
        .navigationBarTitleDisplayMode(.inline)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .toolbar {
            if appearance != nil {
                ToolbarItem(placement: .navigationBarTrailing) {
                    Button {
                        choosingTheme = true
                    } label: {
                        Image(systemName: "paintpalette")
                    }
                    .accessibilityLabel(strings("mobile-appearance"))
                }
            }
        }
        .onAppear { if startsOnAppearance { choosingTheme = true } }
        .sheet(isPresented: $choosingTheme) {
            if let appearance {
                AppearanceScreen(strings: strings, model: appearance)
            }
        }
    }

    private var list: some View {
        List {
            ForEach(model.sidebar?.sections ?? [], id: \.key) { section in
                Section {
                    ForEach(section.rows, id: \.key) { row in
                        SidebarRow(row: row, selected: model.request.selected == row.id) {
                            onOpen(row)
                        }
                    }
                    if let more = section.more {
                        Button(more.label) { model.showMore(section) }
                            .parlaFont(ParlaTokens.fontSizeMd, .medium)
                            .foregroundStyle(ParlaTokens.textLink)
                            .frame(minHeight: ParlaTokens.mobileTapTarget)
                            .listRowBackground(ParlaTokens.bgSurface)
                    }
                } header: {
                    SectionHeader(strings: strings, section: section) { model.toggle(section) }
                }
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
    }
}

private struct SectionHeader: View {
    let strings: Strings
    let section: SidebarSectionView
    let toggle: () -> Void

    var body: some View {
        if section.collapsible {
            Button(action: toggle) {
                HStack(spacing: ParlaTokens.space3) {
                    Image(systemName: section.collapsed ? "chevron.right" : "chevron.down")
                        .parlaFont(ParlaTokens.fontSize2xs, .semibold)
                        .accessibilityHidden(true)
                    Text(section.title)
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, minHeight: ParlaTokens.mobileTapTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .parlaFont(ParlaTokens.fontSizeSm, .semibold, relativeTo: .footnote)
            .foregroundStyle(ParlaTokens.textMuted)
            .accessibilityAddTraits(.isHeader)
            .accessibilityValue(
                strings(section.collapsed ? "mobile-sidebar-collapsed" : "mobile-sidebar-expanded"))
        } else {
            Text(section.title)
                .parlaFont(ParlaTokens.fontSizeSm, .semibold, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
                .accessibilityAddTraits(.isHeader)
        }
    }
}

struct SidebarRow: View {
    let row: SidebarRowView
    let selected: Bool
    let tap: () -> Void
    @ScaledMetric private var glyphColumn = ParlaTokens.mobileSidebarGlyphColumn
    @ScaledMetric private var badgeMin = ParlaTokens.mobileSidebarBadgeMin

    /// A muted row reads in the muted text colour (4.5:1 or better on both
    /// themes), never faded.
    private var labelColor: Color { row.muted ? ParlaTokens.textMuted : ParlaTokens.textDefault }

    var body: some View {
        Button(action: tap) {
            HStack(spacing: ParlaTokens.space5) {
                Image(systemName: SidebarRowText.glyph(row.kind))
                    .parlaFont(ParlaTokens.fontSizeXl)
                    .foregroundStyle(ParlaTokens.textMuted)
                    .frame(width: glyphColumn)
                    .accessibilityHidden(true)
                HStack(spacing: ParlaTokens.space3) {
                    Text(row.label)
                        .parlaFont(ParlaTokens.fontSizeXl, row.unread ? .bold : .regular)
                        .foregroundStyle(labelColor)
                        .lineLimit(1)
                    if let status = row.status {
                        // The emoji and its text are two views, as on the desktop.
                        HStack(spacing: ParlaTokens.space2) {
                            Text(status.glyph)
                                .parlaFont(ParlaTokens.fontSizeMd, relativeTo: .footnote)
                            if let text = status.text {
                                Text(text)
                                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                                    .foregroundStyle(ParlaTokens.textMuted)
                                    .lineLimit(1)
                            }
                        }
                        .layoutPriority(-1)
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if row.liveCall != nil {
                    Image(systemName: "phone.fill")
                        .parlaFont(ParlaTokens.fontSizeSm)
                        .foregroundStyle(ParlaTokens.statusSuccess)
                        .accessibilityHidden(true)
                }
                if row.external {
                    Image(systemName: "arrow.up.right.square")
                        .parlaFont(ParlaTokens.fontSizeSm)
                        .foregroundStyle(ParlaTokens.textMuted)
                        .accessibilityHidden(true)
                }
                if row.mentions > 0 {
                    Text(String(row.mentions))
                        .parlaFont(ParlaTokens.fontSizeXs, .semibold, relativeTo: .caption)
                        .foregroundStyle(ParlaTokens.badgeText)
                        .padding(.horizontal, ParlaTokens.space3)
                        .frame(minWidth: badgeMin, minHeight: badgeMin)
                        .background(ParlaTokens.badgeBg, in: Capsule())
                        .accessibilityHidden(true)
                }
                if let presence = row.presence {
                    PresenceMark(presence: presence)
                }
            }
            .frame(minHeight: ParlaTokens.mobileTapTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRowBackground(selected ? ParlaTokens.bgSelected : ParlaTokens.bgSurface)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(row.accessibilityLabel)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// A failure over the sidebar: the data on screen stays, the banner says what
/// went wrong and what to do (try again, or sign in again once expired).
struct FailureBanner: View {
    let strings: Strings
    let failure: SessionFailure
    let retry: () -> Void
    let signInAgain: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space4) {
            Text(failure.text)
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.statusDanger)
            FailureActions(
                strings: strings, failure: failure, retry: retry, signInAgain: signInAgain,
                retryId: "mobile-session-retry-now")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(ParlaTokens.mobileCardMargin)
        .background(ParlaTokens.bgRaised)
        .accessibilityElement(children: .contain)
    }
}

/// The one action a failure offers: sign in again when the session expired,
/// else try again when the core says it can.
struct FailureActions: View {
    let strings: Strings
    let failure: SessionFailure
    let retry: () -> Void
    let signInAgain: () -> Void
    var retryId = "mobile-signin-retry"

    /// The string id of the one action a failure offers, if any.
    static func actionId(_ failure: SessionFailure, retryId: String) -> String? {
        if failure.expired { return "mobile-session-sign-in-again" }
        return failure.canRetry ? retryId : nil
    }

    var body: some View {
        if let id = Self.actionId(failure, retryId: retryId) {
            Button(strings(id), action: failure.expired ? signInAgain : retry)
                .parlaFont(ParlaTokens.mobileFontBody, .medium)
                .foregroundStyle(ParlaTokens.textLink)
                .frame(minHeight: ParlaTokens.mobileTapTarget)
        }
    }
}

/// The plain first-sync view: the core's title, body, progress and steps.
struct FirstSyncScreen: View {
    let view: FirstSyncView
    let initials: String
    let name: String
    @ScaledMetric private var mark = ParlaTokens.mobileFirstSyncStepMark

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: ParlaTokens.space6) {
                InitialsTile(initials: initials, side: ParlaTokens.mobileFirstSyncTile, name: name)
                Text(view.title)
                    .parlaFont(ParlaTokens.mobileFontFirstSyncTitle, .bold, relativeTo: .title)
                    .foregroundStyle(ParlaTokens.textDefault)
                Text(view.body)
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(ParlaTokens.textMuted)
                ProgressView(value: Double(view.percent), total: 100)
                    .progressViewStyle(ThickBarStyle())
                Text(view.percentText)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
                ForEach(Array(view.steps.enumerated()), id: \.offset) { _, step in
                    HStack(alignment: .top, spacing: ParlaTokens.space5) {
                        Image(systemName: icon(step.state))
                            .resizable()
                            .scaledToFit()
                            .frame(width: mark, height: mark)
                            .foregroundStyle(
                                step.state == .done ? ParlaTokens.statusSuccess : ParlaTokens.textMuted
                            )
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: ParlaTokens.space1) {
                            Text(step.label)
                                .parlaFont(ParlaTokens.fontSizeLg, step.state == .now ? .semibold : .regular)
                                .foregroundStyle(ParlaTokens.textDefault)
                            Text(step.detail)
                                .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                                .foregroundStyle(ParlaTokens.textMuted)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
                if let failed = view.failedText {
                    Text(failed)
                        .parlaFont(ParlaTokens.mobileFontBody)
                        .foregroundStyle(ParlaTokens.statusDanger)
                }
            }
            .padding(ParlaTokens.mobileCardMargin)
        }
    }

    private func icon(_ state: SyncStepState) -> String {
        switch state {
        case .todo: "circle"
        case .now: "circle.dotted"
        case .done: "checkmark.circle.fill"
        }
    }
}

/// The first sync's bar, thicker than the system's. It keeps giving
/// VoiceOver the value.
private struct ThickBarStyle: ProgressViewStyle {
    func makeBody(configuration: Configuration) -> some View {
        GeometryReader { space in
            ZStack(alignment: .leading) {
                Capsule().fill(ParlaTokens.bgSunken)
                Capsule().fill(ParlaTokens.accentDefault)
                    .frame(width: space.size.width * (configuration.fractionCompleted ?? 0))
            }
        }
        .frame(height: ParlaTokens.mobileFirstSyncBar)
        .accessibilityElement()
        .accessibilityValue(Text(configuration.fractionCompleted ?? 0, format: .percent))
    }
}

struct FailureScreen: View {
    let strings: Strings
    let failure: SessionFailure
    let retry: () -> Void
    var signInAgain: () -> Void = {}

    var body: some View {
        VStack(spacing: ParlaTokens.space6) {
            Text(failure.text)
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.statusDanger)
                .multilineTextAlignment(.center)
            FailureActions(strings: strings, failure: failure, retry: retry, signInAgain: signInAgain)
        }
        .padding(ParlaTokens.mobileCardMargin)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
