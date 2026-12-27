import ParlaKit
import SwiftUI

/// Third screen (board IosSignIn): the provider's sign-in form, driven by the
/// core. The screen only renders what the core's form describes.
struct SignInView: View {
    let strings: Strings
    /// The brand name of the service being signed in to.
    let providerName: String
    @StateObject private var model: SignInModel
    /// Applies the system language to the core before labels are read again.
    let applyLocale: () -> Void

    init(
        strings: Strings, providerName: String, model: @autoclosure @escaping () -> SignInModel,
        applyLocale: @escaping () -> Void
    ) {
        self.strings = strings
        self.providerName = providerName
        _model = StateObject(wrappedValue: model())
        self.applyLocale = applyLocale
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: ParlaTokens.space6) {
                // The question replaces the form, so the host is always in
                // sight; the form comes back on Cancel.
                if case .confirming(let confirm) = model.phase {
                    HostConfirmCard(strings: strings, confirm: confirm)
                } else {
                    formContent
                }
            }
            .padding(.horizontal, ParlaTokens.mobileCardMargin)
            .padding(.top, ParlaTokens.space6)
            .padding(.bottom, ParlaTokens.space6)
        }
        .scrollDismissesKeyboard(.interactively)
        .parlaNoTopScrollEdge()
        .parlaBounceOnOverflow()
        .navigationTitle(strings("sign-in-title", ["provider": providerName]))
        .navigationBarTitleDisplayMode(.large)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if case .confirming = model.phase { hostConfirmBar } else { continueBar }
        }
        .task { model.load() }
        .onDisappear { model.cancelRun() }
        .onReceive(NotificationCenter.default.publisher(for: NSLocale.currentLocaleDidChangeNotification)) { _ in
            applyLocale()
            model.refresh()
        }
    }

    @ViewBuilder
    private var formContent: some View {
        if let help = model.form?.help {
            Text(help)
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.textMuted)
        }
        if model.choices.count > 1 {
            Picker(strings("mobile-signin-method"), selection: optionBinding) {
                ForEach(model.choices, id: \.id) { Text($0.label).tag($0.id) }
            }
            .pickerStyle(.segmented)
            .disabled(model.isRunning)
        }
        if let steps = model.form?.steps, !steps.isEmpty {
            StepList(steps: steps)
        }
        if let banner = model.banner {
            Banner(text: banner, symbol: "exclamationmark.triangle.fill",
                   ground: ParlaTokens.statusDangerSoft, foreground: ParlaTokens.statusDanger)
        }
        if let info = model.info {
            Banner(text: info, symbol: "info.circle.fill",
                   ground: ParlaTokens.statusInfoSoft, foreground: ParlaTokens.statusInfo)
        }
        if let form = model.form {
            ForEach(form.fields, id: \.id) { field in
                FieldRow(field: field, model: model)
            }
            if let warning = form.warning {
                Banner(text: warning, symbol: "exclamationmark.circle.fill",
                       ground: ParlaTokens.statusWarningSoft, foreground: ParlaTokens.statusWarning)
            }
            actions(form)
        }
    }

    private var optionBinding: Binding<String> {
        Binding(get: { model.selectedOption }, set: { model.select($0) })
    }

    @ViewBuilder
    private func actions(_ form: SignInForm) -> some View {
        HStack(spacing: ParlaTokens.space6) {
            if let copy = form.copy {
                Button(strings("sign-in-copy")) { UIPasteboard.general.string = copy }
                    .buttonStyle(.bordered)
                    .tint(ParlaTokens.accentDefault)
            }
            if let guide = form.guideUrl {
                Button(strings("sign-in-guide")) { model.openGuide(guide) }
                    .parlaFont(ParlaTokens.fontSizeMd, .medium)
                    .foregroundStyle(ParlaTokens.textLink)
            }
        }
    }

    private var hostConfirmBar: some View {
        VStack(spacing: ParlaTokens.space3) {
            Button {
                model.acceptHost()
            } label: {
                Text(strings("mobile-continue"))
                    .parlaFont(ParlaTokens.mobileFontBody, .semibold)
                    .foregroundStyle(ParlaTokens.accentText)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity, minHeight: ParlaTokens.mobileButtonHeight)
                    .parlaGlass(
                        in: RoundedRectangle(cornerRadius: ParlaTokens.mobileButtonRadius, style: .continuous),
                        tint: ParlaTokens.accentDefault)
            }
            .buttonStyle(.plain)
            Button(strings("sign-in-cancel")) { model.cancelRun() }
                .parlaFont(ParlaTokens.mobileFontBody, .medium)
                .foregroundStyle(ParlaTokens.textLink)
                .frame(maxWidth: .infinity, minHeight: ParlaTokens.space11)
        }
        .padding(.horizontal, ParlaTokens.mobileCardMargin)
        .padding(.vertical, ParlaTokens.space5)
        .frame(maxWidth: .infinity)
        .background(ParlaTokens.bgApp.ignoresSafeArea(edges: .bottom))
    }

    private var continueBar: some View {
        VStack(spacing: ParlaTokens.space3) {
            Button {
                model.submit()
            } label: {
                HStack(spacing: ParlaTokens.space5) {
                    if model.isRunning {
                        ProgressView().tint(ParlaTokens.accentText)
                        Text(strings("sign-in-waiting"))
                    } else {
                        Text(strings("sign-in-submit"))
                    }
                }
                .parlaFont(ParlaTokens.mobileFontBody, .semibold)
                .foregroundStyle(ParlaTokens.accentText)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity, minHeight: ParlaTokens.mobileButtonHeight)
                .parlaGlass(
                    in: RoundedRectangle(cornerRadius: ParlaTokens.mobileButtonRadius, style: .continuous),
                    tint: ParlaTokens.accentDefault)
            }
            .buttonStyle(.plain)
            .disabled(model.isRunning || !model.canSubmit)
            if case .running(let progress?) = model.phase {
                Text(progress)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .accessibilityAddTraits(.updatesFrequently)
            }
        }
        .padding(.horizontal, ParlaTokens.mobileCardMargin)
        .padding(.vertical, ParlaTokens.space5)
        .frame(maxWidth: .infinity)
        .background(ParlaTokens.bgApp.ignoresSafeArea(edges: .bottom))
    }
}

/// The sign-in page is on another host than the typed address: names it whole
/// (wrapped, never shortened) before any browser opens.
private struct HostConfirmCard: View {
    let strings: Strings
    let confirm: HostConfirmView
    @AccessibilityFocusState private var focused: Bool

    private var args: [String: String] { ["typed": confirm.typed, "host": confirm.host] }

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space5) {
            Text(strings("mobile-signin-other-host", args))
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.textDefault)
            Text(confirm.host)
                .parlaFont(ParlaTokens.fontSizeXl, .bold, design: .monospaced)
                .foregroundStyle(ParlaTokens.textDefault)
            Text(strings("mobile-signin-other-host-hint"))
                .parlaFont(ParlaTokens.fontSizeMd, relativeTo: .callout)
                .foregroundStyle(ParlaTokens.textMuted)
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(ParlaTokens.mobileCardPadding)
        .background(
            ParlaTokens.bgSurface,
            in: RoundedRectangle(cornerRadius: ParlaTokens.mobileCardRadius, style: .continuous)
        )
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
            strings("mobile-signin-other-host-label", args) + ". "
                + strings("mobile-signin-other-host-hint")
        )
        .accessibilityFocused($focused)
        // VoiceOver reads the question at once: it moves onto the card.
        .onAppear { DispatchQueue.main.async { focused = true } }
    }
}

/// The numbered steps, each in a circle. A static list: the core reports
/// progress as text, shown under the button, not as a step position.
private struct StepList: View {
    let steps: [String]

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space5) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, text in
                HStack(alignment: .top, spacing: ParlaTokens.space5) {
                    StepCircle(number: index + 1)
                    Text(text)
                        .parlaFont(ParlaTokens.fontSizeMd)
                        .foregroundStyle(ParlaTokens.textDefault)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}

private struct StepCircle: View {
    let number: Int

    var body: some View {
        Text("\(number)")
            .parlaFont(ParlaTokens.fontSizeXs, .semibold, relativeTo: .caption)
            .foregroundStyle(ParlaTokens.accentText)
            .frame(width: ParlaTokens.mobileStepCircle, height: ParlaTokens.mobileStepCircle)
            .background(ParlaTokens.accentDefault, in: Circle())
    }
}

/// How a field is typed into, from what the core says it holds.
enum FieldInput: Equatable {
    case secure, url, email, plain

    init(_ kind: SignInFieldKind) {
        switch kind {
        case .secret: self = .secure
        case .url: self = .url
        case .email: self = .email
        case .text: self = .plain
        }
    }

    var keyboard: UIKeyboardType {
        switch self {
        case .secure, .plain: .default
        case .url: .URL
        case .email: .emailAddress
        }
    }
}

private struct FieldRow: View {
    let field: SignInFormField
    @ObservedObject var model: SignInModel

    private var input: FieldInput { FieldInput(field.kind) }

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space3) {
            Text(field.label)
                .parlaFont(ParlaTokens.fontSizeSm, .semibold, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
            Group {
                if input == .secure {
                    SecureField("", text: binding)
                } else {
                    TextField("", text: binding)
                }
            }
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .keyboardType(input.keyboard)
            .parlaFont(ParlaTokens.mobileFontBody)
            .foregroundStyle(ParlaTokens.textDefault)
            .padding(ParlaTokens.space6)
            .background(
                ParlaTokens.bgSurface,
                in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
                    .strokeBorder(ParlaTokens.borderDefault, lineWidth: ParlaTokens.mobileBorderWidth)
            )
            .disabled(model.isRunning)
            .opacity(model.isRunning ? ParlaTokens.opacityDimmed : 1)
            .accessibilityLabel(field.label)
            if let status = model.statuses[field.id] {
                Text(status)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
            }
        }
    }

    private var binding: Binding<String> {
        Binding(
            get: { model.values[field.id] ?? "" },
            set: { model.setValue($0, for: field.id) })
    }
}

private struct Banner: View {
    let text: String
    let symbol: String
    let ground: Color
    let foreground: Color

    var body: some View {
        HStack(alignment: .top, spacing: ParlaTokens.space5) {
            Image(systemName: symbol).accessibilityHidden(true)
            Text(text).frame(maxWidth: .infinity, alignment: .leading)
        }
        .parlaFont(ParlaTokens.fontSizeMd, relativeTo: .callout)
        .foregroundStyle(foreground)
        .padding(ParlaTokens.space6)
        .background(ground, in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous))
        .accessibilityElement(children: .combine)
    }
}
