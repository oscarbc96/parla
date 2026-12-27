import Foundation
import ParlaKit

/// The theme files of the core: stored, checked and resolved in the bridge.
protocol ThemePort {
    func choices() -> ThemeChoices
    func importTheme(_ data: Data) -> ThemeImport
    func select(dark: Bool, name: String) throws
    func remove(dark: Bool, name: String) throws
    func colors(dark: Bool) -> [String: UInt32]
}

struct CoreThemes: ThemePort {
    let core: ParlaCore

    func choices() -> ThemeChoices { core.themeChoices() }
    func importTheme(_ data: Data) -> ThemeImport { core.importTheme(bytes: data) }
    func select(dark: Bool, name: String) throws { try core.selectTheme(dark: dark, name: name) }
    func remove(dark: Bool, name: String) throws { try core.removeTheme(dark: dark, name: name) }
    func colors(dark: Bool) -> [String: UInt32] { core.themeColors(dark: dark) }
}

/// The Appearance screen's state; every change applies the picked colours.
@MainActor
final class AppearanceModel: ObservableObject {
    /// One byte over the bridge's limit, so it refuses a larger file without reading it all.
    static let readLimit = 256 * 1024 + 1

    @Published private(set) var choices: ThemeChoices
    /// Why the last action failed, to show; nil after one that worked.
    @Published private(set) var message: String?

    private let port: ThemePort

    init(port: ThemePort) {
        self.port = port
        choices = port.choices()
        apply()
    }

    /// Imports the file the system picker gave; `failed` is what to say when it cannot be read.
    func importFile(_ url: URL, failed: String) {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        importData(AppearanceModel.read(url), failed: failed)
    }

    func importData(_ data: Data?, failed: String) {
        if let data {
            if case .rejected(let why) = port.importTheme(data) {
                message = why
            } else {
                message = nil
            }
        } else {
            message = failed
        }
        apply()
    }

    func select(dark: Bool, name: String, failed: String) {
        change(failed) { try port.select(dark: dark, name: name) }
    }

    func remove(dark: Bool, name: String, failed: String) {
        change(failed) { try port.remove(dark: dark, name: name) }
    }

    /// At most `readLimit` bytes of the file; nil when it cannot be read.
    static func read(_ url: URL) -> Data? {
        guard let file = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? file.close() }
        var data = Data()
        do {
            while data.count < readLimit, let chunk = try file.read(upToCount: readLimit - data.count),
                !chunk.isEmpty
            {
                data.append(chunk)
            }
        } catch {
            return nil
        }
        return data
    }

    private func change(_ failed: String, _ action: () throws -> Void) {
        do {
            try action()
            message = nil
        } catch {
            message = failed
        }
        apply()
    }

    private func apply() {
        choices = port.choices()
        ThemeStore.shared.apply(light: port.colors(dark: false), dark: port.colors(dark: true))
    }
}
