import SwiftUI

/// Second screen (board IosService): pick the service to sign in to first.
struct ServiceView: View {
    let strings: Strings
    @State var selection: ServiceSelection
    let onContinue: (ServiceCard) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: ParlaTokens.space6) {
                Text(strings("onboarding-provider-body"))
                    .parlaFont(ParlaTokens.fontSizeLg)
                    .foregroundStyle(ParlaTokens.textSubtle)
                    .padding(.horizontal, ParlaTokens.mobileCardMargin)

                VStack(spacing: ParlaTokens.space5) {
                    ForEach(selection.available) { card in
                        Button {
                            selection.select(card.id)
                        } label: {
                            ServiceCardView(
                                strings: strings, card: card,
                                selected: selection.isSelected(card))
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(selection.isSelected(card) ? .isSelected : [])
                    }
                }
                .padding(.horizontal, ParlaTokens.mobileCardMargin)

                if !selection.planned.isEmpty {
                    Text(strings("mobile-service-planned"))
                        .parlaFont(ParlaTokens.fontSizeSm, .semibold, relativeTo: .footnote)
                        .foregroundStyle(ParlaTokens.textSubtle)
                        .textCase(.uppercase)
                        .padding(.horizontal, ParlaTokens.mobileCardMargin)
                        .accessibilityAddTraits(.isHeader)
                    VStack(spacing: ParlaTokens.space5) {
                        ForEach(selection.planned) { card in
                            PlannedRow(card: card, label: strings("mobile-service-planned"))
                                .accessibilityHint(strings("mobile-service-planned-hint"))
                        }
                    }
                    .padding(.horizontal, ParlaTokens.mobileCardMargin)
                }

                VStack(alignment: .leading, spacing: ParlaTokens.space3) {
                    Text(strings("onboarding-provider-later"))
                    Text(strings("onboarding-provider-footer"))
                }
                .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textSubtle)
                .padding(.horizontal, ParlaTokens.mobileCardMargin)
            }
            .padding(.top, ParlaTokens.space6)
            .padding(.bottom, ParlaTokens.space6)
        }
        .parlaNoTopScrollEdge()
        .parlaBounceOnOverflow()
        .navigationTitle(strings("onboarding-provider-title"))
        .navigationBarTitleDisplayMode(.large)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            ContinueButton(
                title: selection.selected.map {
                    strings("onboarding-continue", ["provider": $0.name])
                } ?? strings("mobile-continue"),
                enabled: selection.selected != nil
            ) {
                if let card = selection.selected { onContinue(card) }
            }
            .padding(.horizontal, ParlaTokens.mobileCardMargin)
            .padding(.vertical, ParlaTokens.space5)
            .frame(maxWidth: .infinity)
            .background(ParlaTokens.bgApp.ignoresSafeArea(edges: .bottom))
        }
    }
}

private struct ServiceCardView: View {
    let strings: Strings
    let card: ServiceCard
    let selected: Bool

    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: ParlaTokens.mobileCardRadius, style: .continuous)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space5) {
            HStack(alignment: .top, spacing: ParlaTokens.space6) {
                InitialsTile(initials: card.initials, side: ParlaTokens.mobileProviderTile)
                VStack(alignment: .leading, spacing: ParlaTokens.space3) {
                    HStack(alignment: .firstTextBaseline, spacing: ParlaTokens.space4) {
                        Text(card.name)
                            .parlaFont(ParlaTokens.fontSizeXl, .semibold)
                            .foregroundStyle(ParlaTokens.textDefault)
                        Spacer(minLength: 0)
                        if card.available {
                            Chip(
                                text: strings("onboarding-provider-available"),
                                background: ParlaTokens.statusSuccessSoft,
                                foreground: ParlaTokens.statusSuccess)
                        }
                    }
                    Text(card.description)
                        .parlaFont(ParlaTokens.fontSizeMd)
                        .foregroundStyle(ParlaTokens.textMuted)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if card.available {
                FlowLayout(spacing: ParlaTokens.space3) {
                    ForEach(card.capabilities, id: \.self) { capability in
                        Chip(
                            text: capability,
                            background: ParlaTokens.bgSunken,
                            foreground: ParlaTokens.textMuted)
                    }
                }
            }
        }
        .padding(ParlaTokens.mobileCardPadding)
        .background(ParlaTokens.bgSurface, in: shape)
        .overlay {
            if selected {
                shape.strokeBorder(ParlaTokens.accentDefault, lineWidth: ParlaTokens.mobileCardRing)
            }
        }
        .contentShape(shape)
        .accessibilityElement(children: .combine)
    }
}

/// A service that is not available yet: one flat, quiet row.
private struct PlannedRow: View {
    let card: ServiceCard
    let label: String

    var body: some View {
        HStack(spacing: ParlaTokens.space6) {
            InitialsTile(initials: card.initials, side: ParlaTokens.mobilePlannedTile)
            Text(card.name)
                .parlaFont(ParlaTokens.fontSizeLg, .medium)
                .foregroundStyle(ParlaTokens.textDefault)
            Spacer(minLength: ParlaTokens.space4)
            Text(label)
                .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
        }
        .padding(.horizontal, ParlaTokens.mobileCardPadding)
        .padding(.vertical, ParlaTokens.mobilePlannedPaddingY)
        .background(
            ParlaTokens.bgSurface,
            in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
        )
        .opacity(ParlaTokens.opacityPlanned)
        .accessibilityElement(children: .combine)
    }
}

/// The initials of a service or workspace on a rounded tile: a workspace in
/// the colour of its `name`, a service (no `name`) neutral.
struct InitialsTile: View {
    let initials: String
    let side: CGFloat
    var name: String?

    var body: some View {
        Text(initials)
            .parlaFont(ParlaTokens.fontSizeXl, .semibold)
            .foregroundStyle(name == nil ? ParlaTokens.textMuted : ParlaTokens.avatarText)
            .frame(width: side, height: side)
            .background(
                name.map(Color.person) ?? ParlaTokens.bgSunken,
                in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
            )
            .accessibilityHidden(true)
    }
}

struct Chip: View {
    let text: String
    let background: Color
    let foreground: Color

    var body: some View {
        Text(text)
            .parlaFont(ParlaTokens.fontSizeXs, .medium, relativeTo: .caption)
            .foregroundStyle(foreground)
            .padding(.horizontal, ParlaTokens.space4)
            .frame(minHeight: ParlaTokens.mobileChipHeight)
            .background(background, in: Capsule())
    }
}

private struct ContinueButton: View {
    let title: String
    let enabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .parlaFont(ParlaTokens.mobileFontBody, .semibold)
                .foregroundStyle(ParlaTokens.accentText)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity, minHeight: ParlaTokens.mobileButtonHeight)
                .parlaGlass(
                    in: RoundedRectangle(
                        cornerRadius: ParlaTokens.mobileButtonRadius, style: .continuous),
                    tint: ParlaTokens.accentDefault)
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : ParlaTokens.opacityDimmed)
    }
}
