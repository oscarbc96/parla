import Foundation
import ParlaKit
import SwiftUI

/// The core's styled runs as one `AttributedString`: this only maps flags to
/// attributes and picks colours from the tokens; what is bold, a mention or a
/// link is the core's.
enum RunText {
    /// The schemes a tapped link may open. Anything else draws as a link but
    /// does not open (a message must not start another app).
    static let openable: Set<String> = ["http", "https", "mailto"]

    static func attributed(_ runs: [TextRun]) -> AttributedString {
        var out = AttributedString()
        for run in runs { out.append(piece(run)) }
        return out
    }

    private static func piece(_ run: TextRun) -> AttributedString {
        var text = AttributedString(run.text)
        var intent: InlinePresentationIntent = []
        if run.bold { intent.insert(.stronglyEmphasized) }
        if run.italic { intent.insert(.emphasized) }
        if run.code { intent.insert(.code) }
        if !intent.isEmpty { text.inlinePresentationIntent = intent }
        if run.strike { text.strikethroughStyle = .single }
        if run.underline { text.underlineStyle = .single }
        if run.subtle { text.foregroundColor = ParlaTokens.textMuted }
        if run.code {
            text.foregroundColor = ParlaTokens.codeText
            text.backgroundColor = ParlaTokens.codeBg
        }
        switch run.target {
        case .link(let url):
            text.foregroundColor = ParlaTokens.textLink
            if let parsed = URL(string: url), let scheme = parsed.scheme?.lowercased(), openable.contains(scheme) {
                text.link = parsed
            }
        case .user(_, let me), .group(_, let me):
            if me { mention(&text) } else { text.foregroundColor = ParlaTokens.textLink }
        case .broadcast:
            mention(&text)
        case .conversation:
            text.foregroundColor = ParlaTokens.textLink
        case nil:
            break
        }
        return text
    }

    private static func mention(_ text: inout AttributedString) {
        text.foregroundColor = ParlaTokens.mentionText
        text.backgroundColor = ParlaTokens.mentionBg
    }

    /// The text runs of a block, in reading order.
    static func runs(of kind: RunBlockKind) -> [TextRun] {
        switch kind {
        case .text(let runs), .heading(let runs), .cardTitle(let runs), .context(let runs),
            .listItem(_, _, let runs), .checkItem(_, _, let runs):
            runs
        case .field(let label, let value): label + value
        case .tableRow(_, let cells): cells.flatMap { $0 }
        case .code, .divider, .image, .call, .fallback: []
        }
    }

    /// The links a screen reader can open from a row: their text and address,
    /// only for the schemes `openable` allows.
    static func links(_ runs: [TextRun]) -> [(name: String, url: URL)] {
        runs.compactMap { run in
            guard case .link(let url)? = run.target, let parsed = URL(string: url),
                let scheme = parsed.scheme?.lowercased(), openable.contains(scheme)
            else { return nil }
            return (run.text, parsed)
        }
    }

    /// A card's colour (0xRRGGBB, as the core sends it). This bar is the
    /// provider's data, not a theme colour, so it is not a `ParlaTokens` value
    /// (the caller falls back to `borderStrong` when there is none).
    static func color(_ rgb: UInt32) -> Color {
        Color(
            red: Double((rgb >> 16) & 0xFF) / 255, green: Double((rgb >> 8) & 0xFF) / 255,
            blue: Double(rgb & 0xFF) / 255)
    }
}
