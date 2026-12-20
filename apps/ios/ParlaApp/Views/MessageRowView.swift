import ParlaKit
import SwiftUI

/// The symbol of a file kind. The name and its screen reader text come from
/// the core.
enum FileGlyph {
    static func symbol(_ kind: FilePartKind) -> String {
        switch kind {
        case .image: "photo"
        case .video: "video"
        case .audio: "waveform"
        case .pdf: "doc.richtext"
        case .snippet: "chevron.left.forwardslash.chevron.right"
        case .list: "list.bullet"
        case .canvas: "square.and.pencil"
        case .other: "doc"
        }
    }
}

/// One message of the timeline, drawn as the core describes it. Read only:
/// pictures and files are placeholders, reactions do not open yet.
struct MessageRowView: View {
    let strings: Strings
    let row: MessageRow
    /// A tap on a link, mention or conversation name: the screen's owner asks the core what it does.
    let onTap: (RunTarget) -> Void
    /// A tap on the thread summary, with the root's ts; `nil` where the row is
    /// not a way into a thread (the thread's own root).
    var onThread: ((String) -> Void)?
    @ScaledMetric(relativeTo: .footnote) private var avatar = ParlaTokens.mobileTimelineAvatar
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        HStack(alignment: .top, spacing: ParlaTokens.space5) {
            // At accessibility text sizes the column would eat the line: names carry the row.
            if !typeSize.isAccessibilitySize { avatarColumn }
            VStack(alignment: .leading, spacing: ParlaTokens.space1) {
                if !row.grouped && !row.notice { header }
                if let context = row.broadcastContext {
                    Text(context.text)
                        .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                        .foregroundStyle(ParlaTokens.textMuted)
                }
                ForEach(Array(row.blocks.enumerated()), id: \.offset) { _, block in
                    BlockView(block: block, notice: row.notice, onTap: onTap)
                }
                ForEach(Array(row.files.enumerated()), id: \.offset) { _, file in
                    FileChip(file: file)
                }
                if !row.reactions.isEmpty { reactions }
                if let thread = row.thread { threadSummary(thread) }
                if let text = row.ephemeralText {
                    Text(text)
                        .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                        .foregroundStyle(ParlaTokens.textMuted)
                }
                delivery
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, ParlaTokens.mobileCardMargin)
        .padding(.vertical, ParlaTokens.space2)
        .background(ground)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(row.a11yName)
        .accessibilityActions {
            // The row reads as one element: its links and mentions stay reachable
            // as actions, named by the core.
            ForEach(Array(actions.enumerated()), id: \.offset) { _, action in
                Button(action.label) { onTap(action.target) }
            }
            if let thread = row.thread, let onThread {
                Button(thread.text) { onThread(thread.rootTs) }
            }
        }
    }

    private var actions: [(label: String, target: RunTarget)] {
        row.blocks.flatMap { RunText.actions(RunText.runs(of: $0.kind)) }
    }

    private var ground: Color {
        if row.mentionsMe { return ParlaTokens.mentionRow }
        if row.broadcast { return ParlaTokens.bgBroadcast }
        return .clear
    }

    /// The initials on a neutral tile; blank (same width) when grouped or a notice.
    @ViewBuilder
    private var avatarColumn: some View {
        if row.grouped || row.notice {
            Color.clear.frame(width: avatar, height: 1)
        } else {
            Text(row.initials)
                .parlaFont(ParlaTokens.fontSizeSm, .semibold, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
                .frame(width: avatar, height: avatar)
                .background(ParlaTokens.bgSunken, in: RoundedRectangle(cornerRadius: ParlaTokens.radiusAvatar))
        }
    }

    private var header: some View {
        HStack(alignment: .firstTextBaseline, spacing: ParlaTokens.space3) {
            Text(row.author)
                .parlaFont(ParlaTokens.mobileFontBody, .semibold)
                .foregroundStyle(ParlaTokens.textDefault)
            Text(row.timeText)
                .parlaFont(ParlaTokens.fontSizeXs, relativeTo: .caption)
                .foregroundStyle(ParlaTokens.textMuted)
        }
    }

    private var reactions: some View {
        FlowLayout(spacing: ParlaTokens.space3) {
            ForEach(Array(row.reactions.enumerated()), id: \.offset) { _, reaction in
                HStack(spacing: ParlaTokens.space2) {
                    Text(reaction.emoji).parlaFont(ParlaTokens.fontSizeMd)
                    Text(String(reaction.count))
                        .parlaFont(ParlaTokens.fontSizeXs, .medium, relativeTo: .caption)
                        .foregroundStyle(reaction.mine ? ParlaTokens.accentSoftText : ParlaTokens.textMuted)
                }
                .padding(.horizontal, ParlaTokens.space4)
                .frame(minHeight: ParlaTokens.mobileChipHeight)
                .background(
                    reaction.mine ? ParlaTokens.accentSoft : ParlaTokens.bgSunken,
                    in: Capsule()
                )
                .overlay(
                    Capsule().strokeBorder(
                        reaction.mine ? ParlaTokens.accentDefault : Color.clear,
                        lineWidth: ParlaTokens.mobileBorderWidth)
                )
            }
        }
    }

    @ViewBuilder
    private func threadSummary(_ thread: ThreadSummaryView) -> some View {
        if let onThread {
            Button { onThread(thread.rootTs) } label: { threadLine(thread) }
                .buttonStyle(.plain)
                .frame(minHeight: ParlaTokens.mobileTapTarget, alignment: .leading)
                .accessibilityIdentifier("mobile-thread-summary")
        } else {
            threadLine(thread)
        }
    }

    private func threadLine(_ thread: ThreadSummaryView) -> some View {
        HStack(spacing: ParlaTokens.space3) {
            Text(thread.text)
                .parlaFont(ParlaTokens.fontSizeSm, .medium, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textLink)
            if !thread.latest.isEmpty {
                Text(thread.latest)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
            }
        }
    }

    @ViewBuilder
    private var delivery: some View {
        switch row.delivery {
        case .sent:
            EmptyView()
        case .sending:
            Text(strings("mobile-timeline-sending"))
                .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
        case .failed(let text, let note):
            VStack(alignment: .leading, spacing: ParlaTokens.space1) {
                Text(text)
                if let note { Text(note) }
            }
            .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
            .foregroundStyle(ParlaTokens.statusDanger)
        }
    }
}

/// One block of a body, inside its quote bars and card boxes.
private struct BlockView: View {
    let block: RunBlock
    let notice: Bool
    let onTap: (RunTarget) -> Void
    @ScaledMetric private var indent = ParlaTokens.mobileTimelineIndent
    @ScaledMetric private var quotePad = ParlaTokens.mobileTimelineQuotePad
    @ScaledMetric private var bar = ParlaTokens.mobileTimelineBar
    @ScaledMetric private var tile = ParlaTokens.mobileTimelineImageTile

    var body: some View {
        var content = AnyView(inner)
        if block.card > 0 {
            for _ in 0..<Int(block.card) {
                content = AnyView(
                    content
                        .padding(ParlaTokens.space4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(ParlaTokens.bgSunken, in: RoundedRectangle(cornerRadius: ParlaTokens.radiusMd))
                        .overlay(alignment: .leading) {
                            Rectangle().fill(cardColor).frame(width: bar)
                        }
                        .clipShape(RoundedRectangle(cornerRadius: ParlaTokens.radiusMd)))
            }
        }
        for _ in 0..<Int(block.quote) {
            content = AnyView(
                content
                    .padding(.leading, quotePad)
                    .overlay(alignment: .leading) {
                        Rectangle().fill(ParlaTokens.borderStrong).frame(width: bar)
                    })
        }
        return content
    }

    private var cardColor: Color {
        block.color.map(RunText.color) ?? ParlaTokens.borderStrong
    }


    private func text(_ runs: [TextRun], size: CGFloat = ParlaTokens.mobileFontBody, weight: Font.Weight = .regular)
        -> some View
    {
        Text(RunText.attributed(runs))
            .parlaFont(size, weight)
            .foregroundStyle(notice ? ParlaTokens.textMuted : ParlaTokens.textDefault)
            .frame(maxWidth: .infinity, alignment: .leading)
            .runLinks(runs, onTap)
    }

    @ViewBuilder
    private var inner: some View {
        switch block.kind {
        case .text(let runs):
            text(runs)
        case .heading(let runs), .cardTitle(let runs):
            text(runs, size: ParlaTokens.fontSizeXl, weight: .semibold)
        case .context(let runs):
            Text(RunText.attributed(runs))
                .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                .foregroundStyle(ParlaTokens.textMuted)
                .frame(maxWidth: .infinity, alignment: .leading)
                .runLinks(runs, onTap)
        case .listItem(let marker, let level, let runs):
            HStack(alignment: .firstTextBaseline, spacing: ParlaTokens.space3) {
                Text(marker)
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(ParlaTokens.textMuted)
                text(runs)
            }
            .padding(.leading, indent * CGFloat(level))
        case .checkItem(let level, let checked, let runs):
            HStack(alignment: .firstTextBaseline, spacing: ParlaTokens.space3) {
                Image(systemName: checked ? "checkmark.square.fill" : "square")
                    .parlaFont(ParlaTokens.mobileFontBody)
                    .foregroundStyle(checked ? ParlaTokens.accentDefault : ParlaTokens.textMuted)
                text(runs)
            }
            .padding(.leading, indent * CGFloat(level))
        case .code(_, let code):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(code)
                    .parlaFont(ParlaTokens.fontSizeMd, design: .monospaced)
                    .foregroundStyle(ParlaTokens.codeText)
                    .fixedSize(horizontal: true, vertical: true)
                    .padding(ParlaTokens.space4)
            }
            .background(ParlaTokens.codeBg, in: RoundedRectangle(cornerRadius: ParlaTokens.radiusMd))
            .overlay(
                RoundedRectangle(cornerRadius: ParlaTokens.radiusMd)
                    .strokeBorder(ParlaTokens.codeBorder, lineWidth: ParlaTokens.mobileBorderWidth))
        case .divider:
            Rectangle().fill(ParlaTokens.borderDefault).frame(height: ParlaTokens.mobileBorderWidth)
        case .field(let label, let value):
            VStack(alignment: .leading, spacing: ParlaTokens.space1) {
                Text(RunText.attributed(label))
                    .parlaFont(ParlaTokens.fontSizeSm, .semibold, relativeTo: .footnote)
                    .foregroundStyle(ParlaTokens.textMuted)
                    .runLinks(label, onTap)
                text(value)
            }
        case .tableRow(let header, let cells):
            HStack(alignment: .top, spacing: ParlaTokens.space5) {
                ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
                    Text(RunText.attributed(cell))
                        .parlaFont(ParlaTokens.fontSizeMd, header ? .semibold : .regular)
                        .foregroundStyle(ParlaTokens.textDefault)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .runLinks(cell, onTap)
                }
            }
        case .image(let alt, let label):
            VStack(spacing: ParlaTokens.space3) {
                Image(systemName: "photo")
                    .parlaFont(ParlaTokens.fontSize3xl)
                Text(label)
                    .parlaFont(ParlaTokens.fontSizeSm, relativeTo: .footnote)
                    .lineLimit(2)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(alt.isEmpty ? label : alt)
            .foregroundStyle(ParlaTokens.textMuted)
            .frame(maxWidth: .infinity, minHeight: tile)
            .background(ParlaTokens.bgSunken, in: RoundedRectangle(cornerRadius: ParlaTokens.radiusMd))
        case .call(let label):
            HStack(spacing: ParlaTokens.space3) {
                Image(systemName: "phone.fill")
                    .foregroundStyle(ParlaTokens.statusSuccess)
                Text(label).foregroundStyle(ParlaTokens.textDefault)
            }
            .parlaFont(ParlaTokens.mobileFontBody)
        case .fallback(let text):
            Text(text)
                .parlaFont(ParlaTokens.mobileFontBody)
                .foregroundStyle(ParlaTokens.textMuted)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// An attachment as a placeholder: its kind's symbol and its name.
private struct FileChip: View {
    let file: FilePart

    var body: some View {
        HStack(spacing: ParlaTokens.space4) {
            Image(systemName: file.removed ? "trash" : FileGlyph.symbol(file.kind))
                .parlaFont(ParlaTokens.fontSizeXl)
            VStack(alignment: .leading, spacing: 0) {
                if !file.removed {
                    Text(file.name)
                        .parlaFont(ParlaTokens.fontSizeMd, .medium)
                        .lineLimit(1)
                }
                Text(file.kindLabel)
                    .parlaFont(ParlaTokens.fontSizeXs, relativeTo: .caption)
                    .foregroundStyle(ParlaTokens.textMuted)
            }
        }
        .foregroundStyle(file.removed ? ParlaTokens.textMuted : ParlaTokens.textDefault)
        .padding(ParlaTokens.space4)
        .background(ParlaTokens.bgSunken, in: RoundedRectangle(cornerRadius: ParlaTokens.radiusMd))
    }
}

extension View {
    /// Sends a tap on one of `runs` up as its target; the core decides what it
    /// does, and the system opens nothing by itself.
    fileprivate func runLinks(_ runs: [TextRun], _ onTap: @escaping (RunTarget) -> Void) -> some View {
        tint(ParlaTokens.textLink).environment(
            \.openURL,
            OpenURLAction { url in
                if let target = RunText.target(for: url, in: runs) { onTap(target) }
                return .handled
            })
    }
}
