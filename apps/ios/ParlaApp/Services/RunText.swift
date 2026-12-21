import Foundation
import ParlaKit
import SwiftUI

/// The core's styled runs as one `AttributedString`: this only maps flags to
/// attributes and picks colours from the tokens; what is bold, a mention or a
/// link is the core's.
enum RunText {
    /// Every run with a target links to `x-parla-run:<index>` (its place in the
    /// block's runs): the view maps a tapped address back to the run's target
    /// and hands it to the core, which decides what the tap does.
    private static let scheme = "x-parla-run"

    static func attributed(_ runs: [TextRun]) -> AttributedString {
        var out = AttributedString()
        for (index, run) in runs.enumerated() { out.append(piece(run, index: index)) }
        return out
    }

    /// The target of the run a tapped address names; `nil` for an address
    /// that is not one of these (or names a run without a target).
    static func target(for url: URL, in runs: [TextRun]) -> RunTarget? {
        guard url.scheme == scheme, let index = Int(url.absoluteString.dropFirst(scheme.count + 1)),
            runs.indices.contains(index)
        else { return nil }
        return runs[index].target
    }

    /// The accessibility actions of a block: each run whose tap has a name
    /// from the core, in reading order.
    static func actions(_ runs: [TextRun]) -> [(label: String, target: RunTarget)] {
        runs.compactMap { run in
            guard let label = run.actionLabel, let target = run.target else { return nil }
            return (label, target)
        }
    }

    private static func piece(_ run: TextRun, index: Int) -> AttributedString {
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
        case .link:
            text.foregroundColor = ParlaTokens.textLink
        case .user(_, let me), .group(_, let me):
            if me { mention(&text) } else { text.foregroundColor = ParlaTokens.textLink }
        case .broadcast:
            mention(&text)
        case .conversation:
            text.foregroundColor = ParlaTokens.textLink
        case nil:
            break
        }
        if run.target != nil { text.link = URL(string: "\(scheme):\(index)") }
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

    /// A card's colour (0xRRGGBB, as the core sends it). This bar is the
    /// provider's data, not a theme colour, so it is not a `ParlaTokens` value
    /// (the caller falls back to `borderStrong` when there is none).
    static func color(_ rgb: UInt32) -> Color {
        Color(
            red: Double((rgb >> 16) & 0xFF) / 255, green: Double((rgb >> 8) & 0xFF) / 255,
            blue: Double(rgb & 0xFF) / 255)
    }
}
