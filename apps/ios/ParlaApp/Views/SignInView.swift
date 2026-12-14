import ParlaKit
import SwiftUI

/// Third screen (board IosSignIn): the provider's sign-in form, driven by the
/// core. The screen only renders what the core's form describes.
struct SignInView: View {
    let strings: Strings
    @StateObject private var model: SignInModel
    /// Applies the system language to the core before labels are read again.
    let applyLocale: () -> Void

    init(strings: Strings, model: @autoclosure @escaping () -> SignInModel, applyLocale: @escaping () -> Void) {
        self.strings = strings
        _model = StateObject(wrappedValue: model())
        self.applyLocale = applyLocale
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: ParlaTokens.space6) {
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
                    StepList(strings: strings, steps: steps, model: model)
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
            .padding(.horizontal, ParlaTokens.mobileCardMargin)
            .padding(.top, ParlaTokens.space6)
            .padding(.bottom, ParlaTokens.space6)
        }
        .scrollDismissesKeyboard(.interactively)
        .parlaNoTopScrollEdge()
        .parlaBounceOnOverflow()
        .navigationTitle(strings("mobile-signin-title"))
        .navigationBarTitleDisplayMode(.large)
        .background(ParlaTokens.bgApp.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) { continueBar }
        .task { model.load() }
        .onDisappear { model.cancelRun() }
        .onReceive(NotificationCenter.default.publisher(for: NSLocale.currentLocaleDidChangeNotification)) { _ in
            applyLocale()
            model.refresh()
        }
    }

    private var optionBinding: Binding<String> {
        Binding(get: { model.selectedOption }, set: { model.select($0) })
    }

    @ViewBuilder
    private func actions(_ form: SignInForm) -> some View {
        HStack(spacing: ParlaTokens.space6) {
            if let copy = form.copy {
                Button(strings("mobile-signin-copy")) { UIPasteboard.general.string = copy }
                    .buttonStyle(.bordered)
                    .tint(ParlaTokens.accentDefault)
            }
            if let guide = form.guideUrl {
                Button(strings("mobile-signin-guide")) { model.openGuide(guide) }
                    .parlaFont(ParlaTokens.fontSizeMd, .medium)
                    .foregroundStyle(ParlaTokens.textLink)
            }
        }
    }

    private var continueBar: some View {
        Button {
            model.submit()
        } label: {
            HStack(spacing: ParlaTokens.space5) {
                if case .running(let progress) = model.phase {
                    ProgressView().tint(ParlaTokens.accentText)
                    Text(progress ?? strings("mobile-signin-working"))
                } else {
                    Text(strings("mobile-continue"))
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
        .disabled(model.isRunning || model.form == nil)
        .padding(.horizontal, ParlaTokens.mobileCardMargin)
        .padding(.vertical, ParlaTokens.space5)
        .frame(maxWidth: .infinity)
        .background(ParlaTokens.bgApp.ignoresSafeArea(edges: .bottom))
    }
}

/// The numbered steps, each in a circle: done, current or still to come.
private struct StepList: View {
    let strings: Strings
    let steps: [String]
    @ObservedObject var model: SignInModel

    var body: some View {
        let states = SignInSteps.states(
            count: steps.count, running: model.isRunning, progressLines: model.progressLines)
        VStack(alignment: .leading, spacing: ParlaTokens.space5) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, text in
                HStack(alignment: .top, spacing: ParlaTokens.space5) {
                    StepCircle(number: index + 1, state: states[index])
                    Text(text)
                        .parlaFont(ParlaTokens.fontSizeMd)
                        .foregroundStyle(
                            states[index] == .upcoming ? ParlaTokens.textSubtle : ParlaTokens.textDefault)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityElement(children: .combine)
                .accessibilityLabel(label(index, text, states[index]))
            }
        }
    }

    private func label(_ index: Int, _ text: String, _ state: StepState) -> String {
        let id: String
        switch state {
        case .done: id = "mobile-signin-step-done"
        case .current: id = "mobile-signin-step-current"
        case .upcoming: id = "mobile-signin-step-upcoming"
        }
        return strings(id, ["number": "\(index + 1)", "text": text])
    }
}

private struct StepCircle: View {
    let number: Int
    let state: StepState

    var body: some View {
        ZStack {
            Circle().fill(ground)
            if state == .done {
                Image(systemName: "checkmark")
                    .font(.system(size: ParlaTokens.fontSizeXs, weight: .bold))
            } else {
                Text("\(number)").parlaFont(ParlaTokens.fontSizeXs, .semibold, relativeTo: .caption)
            }
        }
        .foregroundStyle(foreground)
        .frame(width: ParlaTokens.mobileStepCircle, height: ParlaTokens.mobileStepCircle)
    }

    private var ground: Color {
        switch state {
        case .done: ParlaTokens.statusSuccessSoft
        case .current: ParlaTokens.accentDefault
        case .upcoming: ParlaTokens.bgSunken
        }
    }

    private var foreground: Color {
        switch state {
        case .done: ParlaTokens.statusSuccess
        case .current: ParlaTokens.accentText
        case .upcoming: ParlaTokens.textSubtle
        }
    }
}

private struct FieldRow: View {
    let field: SignInFormField
    @ObservedObject var model: SignInModel

    var body: some View {
        VStack(alignment: .leading, spacing: ParlaTokens.space3) {
            Text(field.label)
                .parlaFont(ParlaTokens.fontSizeSm, .semibold, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
            Group {
                if field.secret {
                    SecureField("", text: binding)
                } else {
                    TextField("", text: binding)
                }
            }
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .keyboardType(field.secret ? .asciiCapable : .URL)
            .parlaFont(ParlaTokens.mobileFontBody)
            .foregroundStyle(ParlaTokens.textDefault)
            .padding(ParlaTokens.space6)
            .background(
                ParlaTokens.bgSurface,
                in: RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: ParlaTokens.radiusLg, style: .continuous)
                    .strokeBorder(ParlaTokens.borderDefault, lineWidth: 1)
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
