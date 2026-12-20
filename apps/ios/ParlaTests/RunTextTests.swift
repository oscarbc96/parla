import ParlaKit
import SwiftUI
import XCTest

@testable import Parla

private func textRun(
    _ text: String, bold: Bool = false, italic: Bool = false, strike: Bool = false, underline: Bool = false,
    code: Bool = false, subtle: Bool = false, target: RunTarget? = nil
) -> TextRun {
    TextRun(
        text: text, bold: bold, italic: italic, strike: strike, underline: underline, code: code,
        subtle: subtle, target: target, actionLabel: nil)
}

final class RunTextTests: XCTestCase {
    private func only(_ runs: [TextRun]) -> AttributedString.Runs.Element {
        Array(RunText.attributed(runs).runs)[0]
    }

    func testTextIsConcatenatedInOrder() {
        let text = RunText.attributed([textRun("a "), textRun("b", bold: true), textRun(" c")])
        XCTAssertEqual(String(text.characters), "a b c")
        XCTAssertEqual(text.runs.count, 3)
    }

    func testBoldItalicAndCodeAreInlineIntents() {
        XCTAssertEqual(only([textRun("x", bold: true)]).inlinePresentationIntent, .stronglyEmphasized)
        XCTAssertEqual(only([textRun("x", italic: true)]).inlinePresentationIntent, .emphasized)
        XCTAssertEqual(
            only([textRun("x", bold: true, italic: true)]).inlinePresentationIntent,
            [.stronglyEmphasized, .emphasized])
        XCTAssertEqual(only([textRun("x", code: true)]).inlinePresentationIntent, .code)
        XCTAssertNil(only([textRun("x")]).inlinePresentationIntent)
    }

    func testStrikeAndUnderline() {
        XCTAssertEqual(only([textRun("x", strike: true)]).strikethroughStyle, .single)
        XCTAssertEqual(only([textRun("x", underline: true)]).underlineStyle, .single)
        XCTAssertNil(only([textRun("x")]).strikethroughStyle)
    }

    func testSubtleIsMutedAndCodeSitsOnItsChip() {
        XCTAssertEqual(only([textRun("(edited)", subtle: true)]).foregroundColor, ParlaTokens.textMuted)
        let code = only([textRun("x", code: true)])
        XCTAssertEqual(code.foregroundColor, ParlaTokens.codeText)
        XCTAssertEqual(code.backgroundColor, ParlaTokens.codeBg)
    }

    func testEveryTargetedRunLinksToItsIndex() {
        let runs = [
            textRun("see "), textRun("docs", target: .link(url: "https://example.com/a")),
            textRun("tel", target: .link(url: "tel:123")), textRun("js", target: .link(url: "javascript:alert(1)")),
            textRun("@x", target: .broadcast), textRun("#c", target: .conversation(id: "C1")),
        ]
        let links = RunText.attributed(runs).runs.map(\.link)
        XCTAssertEqual(
            links.map { $0?.absoluteString },
            [nil, "x-parla-run:1", "x-parla-run:2", "x-parla-run:3", "x-parla-run:4", "x-parla-run:5"])
        XCTAssertEqual(Array(RunText.attributed(runs).runs)[1].foregroundColor, ParlaTokens.textLink)
    }

    func testAnIndexURLMapsBackToItsTarget() {
        let runs = [textRun("a"), textRun("docs", target: .link(url: "https://example.com/a")), textRun("@x", target: .broadcast)]
        XCTAssertEqual(RunText.target(for: URL(string: "x-parla-run:1")!, in: runs), .link(url: "https://example.com/a"))
        XCTAssertEqual(RunText.target(for: URL(string: "x-parla-run:2")!, in: runs), .broadcast)
        XCTAssertNil(RunText.target(for: URL(string: "x-parla-run:0")!, in: runs), "an untargeted run")
        XCTAssertNil(RunText.target(for: URL(string: "x-parla-run:9")!, in: runs))
        XCTAssertNil(RunText.target(for: URL(string: "https://example.com")!, in: runs), "a foreign address")
        XCTAssertNil(RunText.target(for: URL(string: "x-parla-run:abc")!, in: runs))
    }

    func testActionsFollowTheCoresLabelsInOrder() {
        func labelled(_ text: String, _ target: RunTarget?, _ label: String?) -> TextRun {
            TextRun(
                text: text, bold: false, italic: false, strike: false, underline: false, code: false,
                subtle: false, target: target, actionLabel: label)
        }
        let actions = RunText.actions([
            textRun("plain"), labelled("docs", .link(url: "https://e.c"), "Open link docs"),
            labelled("@here", .broadcast, nil), labelled("#c", .conversation(id: "C1"), "Open #c"),
        ])
        XCTAssertEqual(actions.map(\.label), ["Open link docs", "Open #c"])
        XCTAssertEqual(actions.map(\.target), [.link(url: "https://e.c"), .conversation(id: "C1")])
    }

    func testMentionsOfMeAndBroadcastsUseTheMentionColours() {
        for target in [RunTarget.user(id: "U1", me: true), .group(id: "G1", me: true), .broadcast] {
            let element = only([textRun("@x", target: target)])
            XCTAssertEqual(element.foregroundColor, ParlaTokens.mentionText)
            XCTAssertEqual(element.backgroundColor, ParlaTokens.mentionBg)
        }
    }

    func testOtherTargetsReadAsLinks() {
        for target in [RunTarget.user(id: "U2", me: false), .group(id: "G2", me: false), .conversation(id: "C1")] {
            let element = only([textRun("x", target: target)])
            XCTAssertEqual(element.foregroundColor, ParlaTokens.textLink)
            XCTAssertNil(element.backgroundColor)
        }
    }

    func testCardColourIsRGB() {
        XCTAssertEqual(RunText.color(0xFF0000), Color(red: 1, green: 0, blue: 0))
        XCTAssertEqual(RunText.color(0x00FF80), Color(red: 0, green: 1, blue: 128.0 / 255))
    }
}
