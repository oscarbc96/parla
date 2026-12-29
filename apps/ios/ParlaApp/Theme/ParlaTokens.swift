// Generated from docs/design/parla.tokens.json: do not edit.
// Run `mise run mobile:tokens` after changing the design tokens.
import SwiftUI
import UIKit

/// Design tokens, named like the Android `ParlaTokens`/`ParlaColors` (camelCase of the token path).
/// Colours follow the light/dark appearance and the increased-contrast setting;
/// a picked theme's colours (`ThemeOverrides`) win over both.
enum ParlaTokens {
    /// Light, dark, high-contrast light and high-contrast dark, as 0xAARRGGBB.
    private static func dynamic(_ name: String, _ light: UInt32, _ dark: UInt32, _ highLight: UInt32, _ highDark: UInt32) -> Color {
        Color(UIColor { traits in
            let isDark = traits.userInterfaceStyle == .dark
            let isHigh = traits.accessibilityContrast == .high
            let value = ThemeOverrides.value(name, dark: isDark)
                ?? (isHigh ? (isDark ? highDark : highLight) : (isDark ? dark : light))
            return UIColor(
                red: CGFloat((value >> 16) & 0xFF) / 255,
                green: CGFloat((value >> 8) & 0xFF) / 255,
                blue: CGFloat(value & 0xFF) / 255,
                alpha: CGFloat((value >> 24) & 0xFF) / 255
            )
        })
    }

    // MARK: Colours

    static let bgApp: Color = dynamic("bgApp", 0xFFF8F7F5, 0xFF121215, 0xFFFFFFFF, 0xFF000000)
    static let bgSurface: Color = dynamic("bgSurface", 0xFFFFFFFF, 0xFF18181C, 0xFFFFFFFF, 0xFF000000)
    static let bgRaised: Color = dynamic("bgRaised", 0xFFFFFFFF, 0xFF1E1E24, 0xFFFFFFFF, 0xFF0E0E11)
    static let bgSunken: Color = dynamic("bgSunken", 0xFFF1EFEC, 0xFF0E0E11, 0xFFF2F2F2, 0xFF0E0E11)
    static let bgHover: Color = dynamic("bgHover", 0xFFF1EFEC, 0xFF25252D, 0xFFEBEBEB, 0xFF1E1E24)
    static let bgActive: Color = dynamic("bgActive", 0xFFE5E2DD, 0xFF2A2A33, 0xFFE3E3E3, 0xFF2A2A33)
    static let bgSelected: Color = dynamic("bgSelected", 0xFFE8E7F5, 0xFF252447, 0xFFE8E7F5, 0xFF2E2D5E)
    static let bgOverlay: Color = dynamic("bgOverlay", 0x6B121027, 0x99000000, 0x33000000, 0xB3000000)
    static let bgBroadcast: Color = dynamic("bgBroadcast", 0x0D211E4C, 0x148F8CC4, 0xFFF2F2F2, 0xFF14141A)
    static let bgSkeleton: Color = dynamic("bgSkeleton", 0xFFD3CFC8, 0xFF2A2A33, 0xFFCCCCCC, 0xFF3D3D4A)
    static let borderDefault: Color = dynamic("borderDefault", 0xFFE5E2DD, 0xFF2A2A33, 0xFF595959, 0xFFFFFFFF)
    static let borderSubtle: Color = dynamic("borderSubtle", 0xFFEFEDE9, 0xFF212128, 0xFF767676, 0xFFA8A8B6)
    static let borderStrong: Color = dynamic("borderStrong", 0xFFD3CFC8, 0xFF3D3D4A, 0xFF000000, 0xFFD0D0DA)
    static let borderControl: Color = dynamic("borderControl", 0xFF8A857C, 0xFF6B6B7B, 0xFF000000, 0xFFB4B4C2)
    static let borderFocus: Color = dynamic("borderFocus", 0xFFE44A14, 0xFFFFFFFF, 0xFFB03B0D, 0xFFFFB800)
    static let textDefault: Color = dynamic("textDefault", 0xFF1A1917, 0xFFEDEDF3, 0xFF000000, 0xFFFFFFFF)
    static let textMuted: Color = dynamic("textMuted", 0xFF5A5650, 0xFFB4B4C2, 0xFF2B2926, 0xFFD0D0D0)
    static let textSubtle: Color = dynamic("textSubtle", 0xFF6F6A62, 0xFF8A8A99, 0xFF3D3A36, 0xFFC8C8D2)
    static let textLink: Color = dynamic("textLink", 0xFF4F4C99, 0xFFFF9A6B, 0xFF2E2A66, 0xFFFFB08F)
    static let textOnAccent: Color = dynamic("textOnAccent", 0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFFFFFFFF)
    static let textInverse: Color = dynamic("textInverse", 0xFFF8F7F5, 0xFF121215, 0xFFFFFFFF, 0xFF000000)
    static let accentDefault: Color = dynamic("accentDefault", 0xFF211E4C, 0xFFFE6129, 0xFF121027, 0xFF9E3209)
    static let accentHover: Color = dynamic("accentHover", 0xFF2E2A66, 0xFFFF7A47, 0xFF000000, 0xFF8A2B07)
    static let accentText: Color = dynamic("accentText", 0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFFFFFFFF)
    static let accentSoft: Color = dynamic("accentSoft", 0xFFE8E7F5, 0x29FE6129, 0xFFE8E7F5, 0xFF3A1A0C)
    static let accentSoftText: Color = dynamic("accentSoftText", 0xFF2E2A66, 0xFFFFB08F, 0xFF211E4C, 0xFFFFB08F)
    static let signalDefault: Color = dynamic("signalDefault", 0xFFFE6129, 0xFFFE6129, 0xFFB83A0F, 0xFFFF7A47)
    static let signalSoft: Color = dynamic("signalSoft", 0xFFFFE6DB, 0x2EFE6129, 0xFFFFE6DB, 0xFF3A1A0C)
    static let signalText: Color = dynamic("signalText", 0xFFB83A0F, 0xFFFFB08F, 0xFF8F2A07, 0xFFFFB08F)
    static let viewerBg: Color = dynamic("viewerBg", 0xFF0E0D1F, 0xFF0E0D1F, 0xFF0E0D1F, 0xFF0E0D1F)
    static let viewerStage: Color = dynamic("viewerStage", 0xFF08071A, 0xFF08071A, 0xFF08071A, 0xFF08071A)
    static let viewerText: Color = dynamic("viewerText", 0xFFEDEDF3, 0xFFEDEDF3, 0xFFFFFFFF, 0xFFFFFFFF)
    static let viewerMuted: Color = dynamic("viewerMuted", 0xFF9C99CF, 0xFF9C99CF, 0xFFD7D5EE, 0xFFD7D5EE)
    static let viewerBorder: Color = dynamic("viewerBorder", 0x14FFFFFF, 0x14FFFFFF, 0x80FFFFFF, 0x80FFFFFF)
    static let viewerControlHover: Color = dynamic("viewerControlHover", 0x14FFFFFF, 0x14FFFFFF, 0x26FFFFFF, 0x26FFFFFF)
    static let viewerNavBg: Color = dynamic("viewerNavBg", 0xB8121027, 0xB8121027, 0xE6121027, 0xE6121027)
    static let viewerFocus: Color = dynamic("viewerFocus", 0xFFFFA611, 0xFFFFA611, 0xFFFFA611, 0xFFFFA611)
    static let viewerPaperSelection: Color = dynamic("viewerPaperSelection", 0x592F6BFF, 0x592F6BFF, 0x592F6BFF, 0x592F6BFF)
    static let viewerPaperFocus: Color = dynamic("viewerPaperFocus", 0xFF1D4ED8, 0xFF1D4ED8, 0xFF1D4ED8, 0xFF1D4ED8)
    static let sidebarBg: Color = dynamic("sidebarBg", 0xFF211E4C, 0xFF17162F, 0xFFF2F2F2, 0xFF000000)
    static let sidebarText: Color = dynamic("sidebarText", 0xFFD7D5EE, 0xFFC9C7E6, 0xFF000000, 0xFFFFFFFF)
    static let sidebarTextStrong: Color = dynamic("sidebarTextStrong", 0xFFFFFFFF, 0xFFFFFFFF, 0xFF000000, 0xFFFFFFFF)
    static let sidebarMuted: Color = dynamic("sidebarMuted", 0xFF9C99CF, 0xFF8F8CC4, 0xFF2B2926, 0xFFD7D5EE)
    static let sidebarHover: Color = dynamic("sidebarHover", 0x0FFFFFFF, 0x0DFFFFFF, 0x0A000000, 0x26FFFFFF)
    static let sidebarActive: Color = dynamic("sidebarActive", 0xFF3A3A78, 0xFF2E2D5E, 0xFFE0DEF4, 0xFF3A3A78)
    static let sidebarBorder: Color = dynamic("sidebarBorder", 0x14FFFFFF, 0x0FFFFFFF, 0xFF595959, 0xFFA8A8B6)
    static let sidebarRail: Color = dynamic("sidebarRail", 0xFF17153A, 0xFF0E0D1F, 0xFFEBEBEB, 0xFF000000)
    static let mentionBg: Color = dynamic("mentionBg", 0xFFFFE6DB, 0x2EFE6129, 0xFFFFE6DB, 0xFF3A1A0C)
    static let mentionText: Color = dynamic("mentionText", 0xFFB83A0F, 0xFFFFB08F, 0xFF8F2A07, 0xFFFFB08F)
    static let mentionRow: Color = dynamic("mentionRow", 0xFFFFF8EA, 0x1AFFA611, 0xFFFFF1D6, 0xFF2E2000)
    static let badgeBg: Color = dynamic("badgeBg", 0xFFDE1F45, 0xFFFD3459, 0xFF8A0F2B, 0xFFFF8FA3)
    static let badgeText: Color = dynamic("badgeText", 0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFF000000)
    static let presenceActive: Color = dynamic("presenceActive", 0xFF1F9D6B, 0xFF3DD68C, 0xFF1F7A55, 0xFF5EE8A6)
    static let presenceAway: Color = dynamic("presenceAway", 0xFFE08C00, 0xFFFFA611, 0xFFA15C00, 0xFFFFD27A)
    static let presenceDnd: Color = dynamic("presenceDnd", 0xFFDE1F45, 0xFFFD3459, 0xFF8A0F2B, 0xFFFF8FA3)
    static let statusSuccess: Color = dynamic("statusSuccess", 0xFF1F7A55, 0xFF3DD68C, 0xFF0F5A3C, 0xFF5EE8A6)
    static let statusSuccessSoft: Color = dynamic("statusSuccessSoft", 0xFFE3F4EC, 0x243DD68C, 0xFFE3F4EC, 0xFF06261A)
    static let statusWarning: Color = dynamic("statusWarning", 0xFFA15C00, 0xFFFFB840, 0xFF6B3D00, 0xFFFFD27A)
    static let statusWarningSoft: Color = dynamic("statusWarningSoft", 0xFFFFF1D6, 0x24FFA611, 0xFFFFF1D6, 0xFF2E2000)
    static let statusDanger: Color = dynamic("statusDanger", 0xFFB5163A, 0xFFFF5C7A, 0xFF8A0F2B, 0xFFFF8FA3)
    static let statusDangerSoft: Color = dynamic("statusDangerSoft", 0xFFFFE1E7, 0x24FD3459, 0xFFFFE1E7, 0xFF3A0A14)
    static let statusInfo: Color = dynamic("statusInfo", 0xFF4F4C99, 0xFFA9A6E8, 0xFF2E2A66, 0xFFC9C7F2)
    static let statusInfoSoft: Color = dynamic("statusInfoSoft", 0xFFE8E7F5, 0x404F4C99, 0xFFE8E7F5, 0xFF1C1B3A)
    static let statusDangerText: Color = dynamic("statusDangerText", 0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFF000000)
    static let statusWarningText: Color = dynamic("statusWarningText", 0xFF000000, 0xFF000000, 0xFFFFFFFF, 0xFF000000)
    static let avatarText: Color = dynamic("avatarText", 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF)
    static let switchThumb: Color = dynamic("switchThumb", 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF)
    static let scrollbarThumb: Color = dynamic("scrollbarThumb", 0x331A1917, 0x33EDEDF3, 0x80000000, 0x80FFFFFF)
    static let scrollbarThumbHover: Color = dynamic("scrollbarThumbHover", 0x551A1917, 0x55EDEDF3, 0xB3000000, 0xB3FFFFFF)
    static let selectionBackground: Color = dynamic("selectionBackground", 0xFFECEBF6, 0xFF211F47, 0xFFECEBF6, 0xFF211F47)
    static let chart1: Color = dynamic("chart1", 0xFF1A63BD, 0xFF338CED, 0xFF1A63BD, 0xFF338CED)
    static let chart2: Color = dynamic("chart2", 0xFFC04A0C, 0xFFE76624, 0xFFC04A0C, 0xFFE76624)
    static let chart3: Color = dynamic("chart3", 0xFF00806A, 0xFF00A888, 0xFF00806A, 0xFF00A888)
    static let chart4: Color = dynamic("chart4", 0xFF946200, 0xFFD28E05, 0xFF946200, 0xFFD28E05)
    static let chart5: Color = dynamic("chart5", 0xFFC23A7A, 0xFFE24D8B, 0xFFC23A7A, 0xFFE24D8B)
    static let chart6: Color = dynamic("chart6", 0xFF006B12, 0xFF0AAC23, 0xFF006B12, 0xFF0AAC23)
    static let chart7: Color = dynamic("chart7", 0xFF5636CF, 0xFF9887EF, 0xFF5636CF, 0xFF9887EF)
    static let chart8: Color = dynamic("chart8", 0xFFC02026, 0xFFEB6263, 0xFFC02026, 0xFFEB6263)
    static let codeBg: Color = dynamic("codeBg", 0xFFF1EFEC, 0xFF0E0E11, 0xFFF2F2F2, 0xFF0E0E11)
    static let codeText: Color = dynamic("codeText", 0xFF2E2A66, 0xFFFFB08F, 0xFF000000, 0xFFFFFFFF)
    static let codeBorder: Color = dynamic("codeBorder", 0xFFE5E2DD, 0xFF2A2A33, 0xFF595959, 0xFF9A9AA8)
    static let codeKeyword: Color = dynamic("codeKeyword", 0xFFB83A0F, 0xFFFF9A6B, 0xFF8C2907, 0xFFFFB08F)
    static let codeString: Color = dynamic("codeString", 0xFF1E7652, 0xFF3DD68C, 0xFF0E573A, 0xFF5EE8A6)
    static let codeFunction: Color = dynamic("codeFunction", 0xFF4F4C99, 0xFFA9A6E8, 0xFF2E2A66, 0xFFC9C7F2)
    static let codeComment: Color = dynamic("codeComment", 0xFF6C6760, 0xFF9595A3, 0xFF3D3A36, 0xFFC8C8D2)
    static let codeNumber: Color = dynamic("codeNumber", 0xFF9A5800, 0xFFFFC966, 0xFF6B3D00, 0xFFFFD27A)
    static let codeType: Color = dynamic("codeType", 0xFFB5163A, 0xFFFF5C7A, 0xFF8A0F2B, 0xFFFF8FA3)

    // MARK: Accent presets

    static let accentPresetBrand: Color = dynamic("accentPresetBrand", 0xFF211E4C, 0xFFFE6129, 0xFF211E4C, 0xFFFE6129)
    static let accentPresetEmber: Color = dynamic("accentPresetEmber", 0xFFB83A0F, 0xFFFE6129, 0xFFB83A0F, 0xFFFE6129)
    static let accentPresetAmber: Color = dynamic("accentPresetAmber", 0xFFA15C00, 0xFFFFA611, 0xFFA15C00, 0xFFFFA611)
    static let accentPresetCoral: Color = dynamic("accentPresetCoral", 0xFFB5163A, 0xFFFD3459, 0xFFB5163A, 0xFFFD3459)
    static let accentPresetInk: Color = dynamic("accentPresetInk", 0xFF4F4C99, 0xFFADAADB, 0xFF4F4C99, 0xFFADAADB)

    // MARK: Space, radius and font size (points)

    static let space0: CGFloat = 0
    static let space1: CGFloat = 2
    static let space2: CGFloat = 4
    static let space3: CGFloat = 6
    static let space4: CGFloat = 8
    static let space5: CGFloat = 12
    static let space6: CGFloat = 16
    static let space7: CGFloat = 20
    static let space8: CGFloat = 24
    static let space9: CGFloat = 32
    static let space10: CGFloat = 40
    static let space11: CGFloat = 48
    static let space12: CGFloat = 64
    static let radiusXs: CGFloat = 4
    static let radius2xs: CGFloat = 5
    static let radiusSm: CGFloat = 6
    static let radiusMd: CGFloat = 8
    static let radiusLg: CGFloat = 12
    static let radiusChrome: CGFloat = 7
    static let radiusXl: CGFloat = 16
    static let radius2xl: CGFloat = 20
    static let radiusFull: CGFloat = 999
    static let radiusTile: CGFloat = 14
    static let radiusAvatar: CGFloat = 8
    static let radiusFloating: CGFloat = 9
    static let radiusControlLg: CGFloat = 10
    static let fontSize3xs: CGFloat = 10
    static let fontSize2xs: CGFloat = 11
    static let fontSizeXs: CGFloat = 12
    static let fontSizeSm: CGFloat = 13
    static let fontSizeMd: CGFloat = 14
    static let fontSizeLg: CGFloat = 15
    static let fontSizeXl: CGFloat = 17
    static let fontSize2xl: CGFloat = 20
    static let fontSize3xl: CGFloat = 24
    static let fontSize4xl: CGFloat = 32
    static let fontSize5xl: CGFloat = 44
    static let fontSizeTitle: CGFloat = 28
    static let fontSizeWordmark: CGFloat = 30
    static let fontSizeDisplay: CGFloat = 40
    static let fontSize6xl: CGFloat = 72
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
    static let mobileBorderWidth: CGFloat = 1
    static let mobileTapTarget: CGFloat = 48
    static let mobileSidebarGlyphColumn: CGFloat = 20
    static let mobileSidebarBadgeMin: CGFloat = 20
    static let mobileSidebarPresenceDot: CGFloat = 10
    static let mobileProfileAvatar: CGFloat = 72
    static let mobileProfilePresenceRing: CGFloat = 2
    static let mobileTimelineAvatar: CGFloat = 36
    static let mobileTimelineIndent: CGFloat = 16
    static let mobileTimelineBar: CGFloat = 3
    static let mobileTimelineQuotePad: CGFloat = 8
    static let mobileTimelineImageTile: CGFloat = 120
    static let mobileStepCircle: CGFloat = 26
    static let mobilePlannedPaddingY: CGFloat = 10
    static let mobilePlannedTile: CGFloat = 36
    static let mobileFirstSyncTile: CGFloat = 56
    static let mobileFirstSyncBar: CGFloat = 8
    static let mobileFirstSyncStepMark: CGFloat = 24
    static let mobileFontLargeTitle: CGFloat = 34
    static let mobileFontFirstSyncTitle: CGFloat = 30
    static let mobileFontIntroTitle: CGFloat = 26
    static let mobileFontBody: CGFloat = 16

    // MARK: Opacity

    static let opacityDimmed: Double = 0.5
    static let opacityPlanned: Double = 0.72
}
