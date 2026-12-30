import ParlaKit
import SwiftUI

/// A person's profile: the names, title, presence, status and custom fields
/// the core decided to show, and the Message button. Every word is the core's;
/// this lays them out. Presence is a shape and a label, never colour alone.
struct ProfileScreen: View {
    let strings: Strings
    @ObservedObject var model: ProfileModel
    let onTap: (RunTarget) -> Void
    let onOpenConversation: (String) -> Void

    var body: some View {
        Group {
            if let view = model.view {
                ProfileContent(strings: strings, model: model, view: view, onTap: onTap)
            } else {
                ProgressView().tint(ParlaTokens.accentDefault)
                    .accessibilityLabel(strings("mobile-home-loading"))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .navigationTitle(model.view?.name ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .task {
            model.openConversation = onOpenConversation
            model.start()
        }
    }
}

private struct ProfileContent: View {
    let strings: Strings
    @ObservedObject var model: ProfileModel
    let view: ParlaKit.ProfileView
    let onTap: (RunTarget) -> Void
    @ScaledMetric(relativeTo: .title) private var avatar = ParlaTokens.mobileProfileAvatar
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: ParlaTokens.space6) {
                header
                top
                details
                fields
                message
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(ParlaTokens.mobileCardMargin)
        }
    }

    // MARK: Header

    private var header: some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: ParlaTokens.space4))
            : AnyLayout(HStackLayout(alignment: .center, spacing: ParlaTokens.space5))
        return layout {
            Text(view.avatar)
                .parlaFont(ParlaTokens.fontSize2xl, .semibold, relativeTo: .title)
                .foregroundStyle(ParlaTokens.avatarText)
                .frame(width: avatar, height: avatar)
                .background(Color.person(view.name), in: RoundedRectangle(cornerRadius: ParlaTokens.radiusAvatar))
            VStack(alignment: .leading, spacing: ParlaTokens.space1) {
                Text(view.name)
                    .parlaFont(ParlaTokens.fontSize2xl, .semibold, relativeTo: .title)
                    .foregroundStyle(ParlaTokens.textDefault)
                if let secondary = view.secondaryName { muted(secondary) }
                if let title = view.title { muted(title) }
                if let pronouns = view.pronouns { muted(pronouns) }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(view.accessibilityLabel)
        .accessibilityAddTraits(.isHeader)
        .accessibilityIdentifier("mobile-profile-header")
    }

    private func muted(_ text: String) -> some View {
        Text(text)
            .parlaFont(ParlaTokens.mobileFontBody)
            .foregroundStyle(ParlaTokens.textMuted)
    }

    // MARK: Loading and failure

    @ViewBuilder
    private var top: some View {
        switch view.top {
        case .loading:
            ProgressView().tint(ParlaTokens.accentDefault)
                .accessibilityLabel(strings("mobile-home-loading"))
                .frame(maxWidth: .infinity)
        case .failed(let line, let retry):
            VStack(spacing: ParlaTokens.space4) {
                Text(line)
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(ParlaTokens.textMuted)
                Button(retry) { model.retry() }
                    .parlaFont(ParlaTokens.mobileFontBody, .medium)
                    .foregroundStyle(ParlaTokens.textLink)
                    .frame(minHeight: ParlaTokens.mobileTapTarget)
                    .accessibilityIdentifier("mobile-profile-retry")
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
        case .loaded:
            EmptyView()
        }
    }

    // MARK: Presence, status, time

    @ViewBuilder
    private var details: some View {
        if case .loaded = view.top {
            VStack(alignment: .leading, spacing: ParlaTokens.space3) {
                if let deactivated = view.deactivatedLabel { line(deactivated, ParlaTokens.textMuted) }
                if view.presence.kind != .unknown {
                    HStack(spacing: ParlaTokens.space3) {
                        PresenceMark(kind: view.presence.kind)
                        Text(view.presence.label)
                            .parlaFont(ParlaTokens.mobileFontBody)
                            .foregroundStyle(ParlaTokens.textDefault)
                    }
                    // The header's phrase already says it.
                    .accessibilityHidden(true)
                }
                if let status = view.status {
                    HStack(alignment: .firstTextBaseline, spacing: ParlaTokens.space3) {
                        if let emoji = status.emoji {
                            Text(emoji).parlaFont(ParlaTokens.mobileFontBody).accessibilityHidden(true)
                        }
                        VStack(alignment: .leading, spacing: ParlaTokens.space1) {
                            // The header's phrase carries the status text; the end stays.
                            if !status.text.isEmpty {
                                line(status.text, ParlaTokens.textDefault).accessibilityHidden(true)
                            }
                            if let until = status.untilLabel { line(until, ParlaTokens.textMuted) }
                        }
                    }
                }
                if let time = view.localTimeLabel { line(time, ParlaTokens.textMuted) }
                if let call = view.inLiveCallLabel { line(call, ParlaTokens.textMuted) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func line(_ text: String, _ color: Color) -> some View {
        Text(text)
            .parlaFont(ParlaTokens.mobileFontBody)
            .foregroundStyle(color)
    }

    // MARK: Fields

    @ViewBuilder
    private var fields: some View {
        ForEach(Array(view.fields.enumerated()), id: \.offset) { _, field in
            VStack(alignment: .leading, spacing: ParlaTokens.space1) {
                Text(field.label)
                    .parlaFont(ParlaTokens.fontSizeSm, .medium, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
                Text(RunText.attributed(field.value))
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(ParlaTokens.textDefault)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .runLinks(field.value, onTap)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(field.label), \(String(RunText.attributed(field.value).characters))")
            .accessibilityActions {
                ForEach(Array(RunText.actions(field.value).enumerated()), id: \.offset) { _, action in
                    Button(action.label) { onTap(action.target) }
                }
            }
        }
    }

    // MARK: Message

    private var busy: Bool { model.opening || view.messagePending }

    private var messageButtonLabel: some View {
        HStack(spacing: ParlaTokens.space2) {
            if busy {
                ProgressView().tint(ParlaTokens.accentText)
                    .accessibilityLabel(view.messageBusyLabel)
            }
            Text(view.messageLabel)
                .parlaFont(ParlaTokens.mobileFontBody, .semibold)
        }
        .foregroundStyle(ParlaTokens.accentText)
    }

    @ViewBuilder
    private var message: some View {
        if case .loaded = view.top, !view.isOwn {
            VStack(alignment: .leading, spacing: ParlaTokens.space3) {
                Button {
                    model.message()
                } label: {
                    messageButtonLabel
                        .frame(maxWidth: .infinity, minHeight: ParlaTokens.mobileButtonHeight)
                        .parlaGlass(
                            in: RoundedRectangle(cornerRadius: ParlaTokens.mobileButtonRadius, style: .continuous),
                            tint: ParlaTokens.accentDefault)
                }
                .buttonStyle(.plain)
                .disabled(!view.canMessage || busy)
                .opacity(view.canMessage ? 1 : ParlaTokens.opacityDimmed)
                .accessibilityIdentifier("mobile-profile-message")
                if let problem = model.rejection ?? view.messageError {
                    Text(problem)
                        .parlaFont(ParlaTokens.fontSizeMd)
                        .foregroundStyle(ParlaTokens.statusDanger)
                        .accessibilityIdentifier("mobile-profile-message-error")
                        .onAppear { UIAccessibility.post(notification: .announcement, argument: problem) }
                        .onChange(of: problem) { UIAccessibility.post(notification: .announcement, argument: $0) }
                }
            }
        }
    }
}
