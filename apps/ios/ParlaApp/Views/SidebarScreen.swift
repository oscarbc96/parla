import ParlaKit
import SwiftUI

/// What VoiceOver reads for a row: the core's label, then each extra fact as a
/// core-localised phrase. No wording lives here.
enum SidebarRowText {
    static func accessibility(_ row: SidebarRowView, strings: Strings) -> String {
        var parts = [row.label]
        if row.unread { parts.append(strings("mobile-sidebar-unread")) }
        if row.mentions > 0 {
            parts.append(strings("mobile-sidebar-mentions", ["count": String(row.mentions)]))
        }
        if row.muted { parts.append(strings("mobile-sidebar-muted")) }
        switch row.presence {
        case .active: parts.append(strings("mobile-sidebar-presence-active"))
        case .away: parts.append(strings("mobile-sidebar-presence-away"))
        case nil: break
        }
        if let call = row.liveCall {
            parts.append(strings("mobile-sidebar-live-call", ["count": String(call)]))
        }
        if row.external { parts.append(strings("mobile-sidebar-external")) }
        return parts.joined(separator: ", ")
    }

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
    /// Applies the system language to the core before the view is pulled again.
    var applyLocale: () -> Void = {}

    var body: some View {
        Group {
            switch model.phase {
            case .firstSync(let view): FirstSyncScreen(view: view)
            case .failed(let failure): FailureScreen(strings: strings, failure: failure, retry: model.retry)
            case .ready: list
            }
        }
        .navigationTitle(model.title)
        .navigationBarTitleDisplayMode(.inline)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .onDisappear { model.leave() }
    }

    private var list: some View {
        List {
            ForEach(model.sidebar?.sections ?? [], id: \.key) { section in
                Section {
                    ForEach(section.rows, id: \.key) { row in
                        SidebarRow(
                            row: row, strings: strings, selected: model.request.selected == row.id
                        ) { model.select(row) }
                    }
                    if let more = section.more {
                        Button(more.label) { model.showMore(section) }
                            .parlaFont(ParlaTokens.fontSizeMd, .medium)
                            .foregroundStyle(ParlaTokens.textLink)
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
    let strings: Strings
    let selected: Bool
    let tap: () -> Void

    var body: some View {
        Button(action: tap) {
            HStack(spacing: ParlaTokens.space5) {
                Image(systemName: SidebarRowText.glyph(row.kind))
                    .parlaFont(ParlaTokens.fontSizeMd)
                    .foregroundStyle(ParlaTokens.textMuted)
                    .frame(width: ParlaTokens.space7)
                    .accessibilityHidden(true)
                Text(row.label)
                    .parlaFont(ParlaTokens.fontSizeXl, row.unread ? .bold : .regular)
                    .foregroundStyle(ParlaTokens.textDefault)
                    .lineLimit(1)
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
                        .frame(minWidth: ParlaTokens.space7, minHeight: ParlaTokens.space7)
                        .background(ParlaTokens.badgeBg, in: Capsule())
                        .accessibilityHidden(true)
                }
                if let presence = row.presence {
                    PresenceMark(presence: presence)
                }
            }
            .opacity(row.muted ? ParlaTokens.opacityDimmed : 1)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRowBackground(selected ? ParlaTokens.bgSelected : ParlaTokens.bgSurface)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(SidebarRowText.accessibility(row, strings: strings))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// Active is a filled dot, away a ring: the shape says it, not only the colour.
struct PresenceMark: View {
    let presence: SidebarPresence

    var body: some View {
        Group {
            switch presence {
            case .active:
                Circle().fill(ParlaTokens.presenceActive)
            case .away:
                Circle().strokeBorder(ParlaTokens.presenceAway, lineWidth: ParlaTokens.space1)
            }
        }
        .frame(width: ParlaTokens.space4, height: ParlaTokens.space4)
        .accessibilityHidden(true)
    }
}

/// The plain first-sync view: the core's title, body, progress and steps.
struct FirstSyncScreen: View {
    let view: FirstSyncView

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: ParlaTokens.space6) {
                Text(view.title)
                    .parlaFont(ParlaTokens.fontSize2xl, .semibold, relativeTo: .title2)
                    .foregroundStyle(ParlaTokens.textDefault)
                Text(view.body)
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(ParlaTokens.textMuted)
                ProgressView(value: Double(view.percent), total: 100)
                    .tint(ParlaTokens.accentDefault)
                Text(view.percentText)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
                ForEach(Array(view.steps.enumerated()), id: \.offset) { _, step in
                    HStack(alignment: .top, spacing: ParlaTokens.space5) {
                        Image(systemName: icon(step.state))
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
                    Text(failed).foregroundStyle(ParlaTokens.statusDanger)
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

struct FailureScreen: View {
    let strings: Strings
    let failure: SessionFailure
    let retry: () -> Void

    var body: some View {
        VStack(spacing: ParlaTokens.space6) {
            Text(failure.text)
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.statusDanger)
                .multilineTextAlignment(.center)
            if failure.canRetry {
                Button(strings("mobile-signin-retry"), action: retry)
                    .parlaFont(ParlaTokens.mobileFontBody, .medium)
                    .foregroundStyle(ParlaTokens.textLink)
                    .frame(minHeight: ParlaTokens.space11)
            }
        }
        .padding(ParlaTokens.mobileCardMargin)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
