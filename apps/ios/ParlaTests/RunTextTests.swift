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

    func testLinkActionsListOnlyTheOpenableLinksByTheirText() {
        let links = RunText.links([
            textRun("see "), textRun("the docs", target: .link(url: "https://example.com/a")),
            textRun("mail", target: .link(url: "mailto:a@b.c")),
            textRun("bad", target: .link(url: "tel:123")), textRun("@x", target: .broadcast),
        ])
        XCTAssertEqual(links.map(\.name), ["the docs", "mail"])
        XCTAssertEqual(links.map(\.url.absoluteString), ["https://example.com/a", "mailto:a@b.c"])
    }

    func testLinksOpenOnlyWebAndMailAddresses() {
        let web = only([textRun("site", target: .link(url: "https://example.com/a?b=1"))])
        XCTAssertEqual(web.link, URL(string: "https://example.com/a?b=1"))
        XCTAssertEqual(web.foregroundColor, ParlaTokens.textLink)
        XCTAssertEqual(only([textRun("m", target: .link(url: "mailto:a@b.c"))]).link, URL(string: "mailto:a@b.c"))
        XCTAssertNil(only([textRun("x", target: .link(url: "tel:123"))]).link)
        XCTAssertNil(only([textRun("x", target: .link(url: "javascript:alert(1)"))]).link)
        XCTAssertNil(only([textRun("x", target: .link(url: "not a url"))]).link)
    }

    func testMentionsOfMeAndBroadcastsUseTheMentionColours() {
        for target in [RunTarget.user(id: "U1", me: true), .group(id: "G1", me: true), .broadcast] {
            let element = only([textRun("@x", target: target)])
            XCTAssertEqual(element.foregroundColor, ParlaTokens.mentionText)
            XCTAssertEqual(element.backgroundColor, ParlaTokens.mentionBg)
        }
    }

    func testOtherTargetsReadAsLinksWithoutAnAddress() {
        for target in [RunTarget.user(id: "U2", me: false), .group(id: "G2", me: false), .conversation(id: "C1")] {
            let element = only([textRun("x", target: target)])
            XCTAssertEqual(element.foregroundColor, ParlaTokens.textLink)
            XCTAssertNil(element.backgroundColor)
            XCTAssertNil(element.link)
        }
    }

    func testCardColourIsRGB() {
        XCTAssertEqual(RunText.color(0xFF0000), Color(red: 1, green: 0, blue: 0))
        XCTAssertEqual(RunText.color(0x00FF80), Color(red: 0, green: 1, blue: 128.0 / 255))
    }
}
