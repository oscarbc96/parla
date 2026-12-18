#if DEBUG
    import Foundation
    import ParlaKit

    /// A fixed fake picker for screenshots (`-ParlaStartRoute picker`): three
    /// rows, one already added, one signing in. Labels come from the core's
    /// catalog like the real ones. Debug builds only.
    final class PickerFixture: WorkspacePicking {
        private let strings: Strings

        private init(strings: Strings) { self.strings = strings }

        @MainActor
        static func model(strings: Strings) -> WorkspacePickerModel {
            WorkspacePickerModel(
                picker: PickerFixture(strings: strings), onDone: { _, _, _ in }, onFailed: { _ in },
                onCancelled: {})
        }

        func rows() -> [WorkspaceRowView] {
            [
                WorkspaceRowView(
                    id: "north", name: "Northwind", domain: "northwind", initials: "NO",
                    badges: [strings("signin-picker-sso")], status: nil, statusIsError: false,
                    selected: true, enabled: true, addState: .waiting),
                WorkspaceRowView(
                    id: "acme", name: "Acme Labs", domain: "acme-labs", initials: "AL", badges: [],
                    status: strings("signin-picker-added"), statusIsError: false, selected: false,
                    enabled: false, addState: .done),
                WorkspaceRowView(
                    id: "globex", name: "Globex", domain: "globex", initials: "GL",
                    badges: [strings("signin-picker-2fa")],
                    status: strings("signin-picker-state-signing-in"), statusIsError: false,
                    selected: true, enabled: false, addState: .signingIn),
            ]
        }
        func canConfirm() -> Bool { true }
        func confirmLabel() -> String { strings("signin-picker-add", ["count": "2"]) }
        func cancelLabel() -> String { strings("signin-picker-cancel") }
        func canSkip() -> Bool { false }
        func skipLabel() -> String { strings("signin-picker-skip") }
        func start(listener: PickerListener) {}
        func toggle(id: String) {}
        func confirm() {}
        func skip() {}
        func cancel() {}
    }
#endif
