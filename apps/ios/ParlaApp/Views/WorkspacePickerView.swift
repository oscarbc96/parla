import ParlaKit
import SwiftUI

/// Board IosPickWorkspaces: the workspaces a sign-in found, one tick each. The
/// core owns every row, label and rule; this only renders `rows()` and
/// forwards taps.
struct WorkspacePickerView: View {
    let strings: Strings
    @ObservedObject var model: WorkspacePickerModel
    /// Applies the system language to the core before labels are read again.
    var applyLocale: () -> Void = {}

    var body: some View {
        ScrollView {
            VStack(spacing: ParlaTokens.space5) {
                ForEach(model.rows, id: \.id) { row in
                    RowView(row: row) { model.toggle(row.id) }
                }
            }
            .padding(.horizontal, ParlaTokens.mobileCardMargin)
            .padding(.top, ParlaTokens.space6)
            .padding(.bottom, ParlaTokens.space6)
        }
        .parlaNoTopScrollEdge()
        .parlaBounceOnOverflow()
        .navigationTitle(strings("signin-picker-title"))
        .navigationBarTitleDisplayMode(.large)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) { bar }
        // Leaving (back) cancels; a no-op once the picker ended by itself.
        .onDisappear { model.cancel() }
        .onReceive(NotificationCenter.default.publisher(for: NSLocale.currentLocaleDidChangeNotification)) { _ in
            applyLocale()
            model.refresh()
        }
    }

    private var bar: some View {
        VStack(spacing: ParlaTokens.space3) {
            Button {
                model.confirm()
            } label: {
                Text(model.confirmLabel)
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
            .disabled(!model.canConfirm)
            .opacity(model.canConfirm ? 1 : ParlaTokens.opacityDimmed)
            HStack(spacing: ParlaTokens.space6) {
                if model.canSkip {
                    Button(model.skipLabel) { model.skip() }
                        .parlaFont(ParlaTokens.mobileFontBody, .medium)
                        .foregroundStyle(ParlaTokens.textLink)
                        .frame(maxWidth: .infinity, minHeight: ParlaTokens.space11)
                }
                Button(model.cancelLabel) { model.cancel() }
                    .parlaFont(ParlaTokens.mobileFontBody, .medium)
                    .foregroundStyle(ParlaTokens.textLink)
                    .frame(maxWidth: .infinity, minHeight: ParlaTokens.space11)
            }
        }
        .padding(.horizontal, ParlaTokens.mobileCardMargin)
        .padding(.vertical, ParlaTokens.space5)
        .frame(maxWidth: .infinity)
        .background(ParlaTokens.bgApp.ignoresSafeArea(edges: .bottom))
    }
}

private struct RowView: View {
    let row: WorkspaceRowView
    let toggle: () -> Void

    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: ParlaTokens.mobileCardRadius, style: .continuous)
    }

    var body: some View {
        Button(action: toggle) {
            HStack(spacing: ParlaTokens.space6) {
                Text(row.initials)
                    .parlaFont(ParlaTokens.fontSizeXl, .semibold)
                    .foregroundStyle(ParlaTokens.avatarText)
                    .frame(width: ParlaTokens.mobileProviderTile, height: ParlaTokens.mobileProviderTile)
                    .background(
                        Color.person(row.name),
                        in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
                    )
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: ParlaTokens.space3) {
                    Text(row.name)
                        .parlaFont(ParlaTokens.fontSizeXl, .semibold)
                        .foregroundStyle(ParlaTokens.textDefault)
                    Text(row.domain)
                        .parlaFont(ParlaTokens.fontSizeMd)
                        .foregroundStyle(ParlaTokens.textMuted)
                    if !row.badges.isEmpty {
                        FlowLayout(spacing: ParlaTokens.space3) {
                            ForEach(row.badges, id: \.self) { badge in
                                Chip(
                                    text: badge, background: ParlaTokens.bgSunken,
                                    foreground: ParlaTokens.textMuted)
                            }
                        }
                    }
                    if let status = row.status {
                        Text(status)
                            .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                            .foregroundStyle(
                                row.statusIsError ? ParlaTokens.statusDanger : ParlaTokens.textMuted)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if row.addState == .signingIn {
                    ProgressView().tint(ParlaTokens.accentDefault)
                }
                Image(systemName: row.selected ? "checkmark.circle.fill" : "circle")
                    .parlaFont(ParlaTokens.fontSize3xl)
                    .foregroundStyle(
                        row.selected ? ParlaTokens.accentDefault : ParlaTokens.borderControl)
                    .accessibilityHidden(true)
            }
            .padding(ParlaTokens.mobileCardPadding)
            .background(ParlaTokens.bgSurface, in: shape)
            .overlay {
                if row.selected {
                    shape.strokeBorder(ParlaTokens.accentDefault, lineWidth: ParlaTokens.mobileCardRing)
                }
            }
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .disabled(!row.enabled)
        .opacity(row.enabled ? 1 : ParlaTokens.opacityDimmed)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(row.selected ? .isSelected : [])
    }
}
