import ParlaKit
import SwiftUI

/// Appearance: a Light and a Dark theme choice, and theme files to import or remove.
struct AppearanceScreen: View {
    let strings: Strings
    @ObservedObject var model: AppearanceModel
    @ObservedObject private var theme = ThemeStore.shared
    @Environment(\.dismiss) private var dismiss
    @State private var picking = false

    var body: some View {
        NavigationStack {
            List {
                if let message = model.message {
                    Text(message)
                        .parlaFont(ParlaTokens.mobileFontBody)
                        .foregroundStyle(ParlaTokens.statusDanger)
                        .listRowBackground(ParlaTokens.bgSurface)
                }
                slot(strings("mobile-theme-light"), model.choices.light, dark: false)
                slot(strings("mobile-theme-dark"), model.choices.dark, dark: true)
                Section {
                    Button(strings("mobile-theme-import")) { picking = true }
                        .parlaFont(ParlaTokens.mobileFontBody)
                        .foregroundStyle(ParlaTokens.textLink)
                        .listRowBackground(ParlaTokens.bgSurface)
                } footer: {
                    Text(strings("mobile-appearance-follows-system"))
                        .foregroundStyle(ParlaTokens.textMuted)
                }
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .id(theme.revision)
            .background(ParlaTokens.bgApp.ignoresSafeArea())
            .navigationTitle(strings("mobile-appearance"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(strings("first-sync-done")) { dismiss() }
                }
            }
            // The system's own picker: the app gets the one file the person chose.
            .fileImporter(isPresented: $picking, allowedContentTypes: [.json, .data]) { result in
                let failed = strings("mobile-theme-error-save")
                switch result {
                case .success(let url): model.importFile(url, failed: failed)
                case .failure: model.importData(nil, failed: failed)
                }
            }
        }
    }

    private func slot(_ title: String, _ choices: [ThemeChoice], dark: Bool) -> some View {
        Section {
            ForEach(choices, id: \.name) { choice in
                Button {
                    model.select(dark: dark, name: choice.name, failed: strings("mobile-theme-error-save"))
                } label: {
                    HStack {
                        Text(choice.label)
                            .parlaFont(ParlaTokens.mobileFontBody)
                            .foregroundStyle(ParlaTokens.textDefault)
                        Spacer(minLength: 0)
                        if choice.selected {
                            Image(systemName: "checkmark")
                                .foregroundStyle(ParlaTokens.textLink)
                                .accessibilityHidden(true)
                        }
                    }
                    .frame(minHeight: ParlaTokens.mobileTapTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .listRowBackground(ParlaTokens.bgSurface)
                .accessibilityAddTraits(choice.selected ? .isSelected : [])
                .swipeActions {
                    if choice.removable {
                        Button(strings("mobile-theme-remove"), role: .destructive) {
                            model.remove(dark: dark, name: choice.name, failed: strings("mobile-theme-error-save"))
                        }
                    }
                }
            }
        } header: {
            Text(title)
                .foregroundStyle(ParlaTokens.textMuted)
        }
    }
}
