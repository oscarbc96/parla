// Hand-kept until the tokens generator (`mobile:tokens`, PR #603) emits the
// `mobile` group of docs/design/parla.tokens.json. Values mirror that group.
import CoreGraphics

extension ParlaTokens {
    // `opacity.dimmed` (unitless, group `opacity`): pending generator support in mobile:tokens.
    static let opacityDimmed: Double = 0.5

    static let mobileWelcomeTopPadding: CGFloat = 96
    static let mobileWelcomeSidePadding: CGFloat = 24
    static let mobileWelcomeBottomPadding: CGFloat = 40
    static let mobileWelcomeGap: CGFloat = 28
    static let mobileWelcomeLogo: CGFloat = 64
    static let mobileWelcomeFeatureTile: CGFloat = 40
    static let mobileButtonHeight: CGFloat = 56
    static let mobileButtonRadius: CGFloat = 28
    static let mobileCardMargin: CGFloat = 16
    static let mobileCardPadding: CGFloat = 16
    static let mobileCardRadius: CGFloat = 22
    static let mobileCardRing: CGFloat = 2
    static let mobileProviderTile: CGFloat = 44
    static let mobileChipHeight: CGFloat = 24
    static let mobileFontLargeTitle: CGFloat = 34
    static let mobileFontBody: CGFloat = 16
}
