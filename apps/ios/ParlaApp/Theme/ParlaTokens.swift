// Generated from docs/design/parla.tokens.json: do not edit.
// Run `mise run mobile:tokens` after changing the design tokens.
import SwiftUI
import UIKit

/// Design tokens, named like the Android `ParlaTokens`/`ParlaColors` (camelCase of the token path).
/// Colours follow the light/dark appearance and the increased-contrast setting.
enum ParlaTokens {
    /// Light, dark, high-contrast light and high-contrast dark, as 0xAARRGGBB.
    private static func dynamic(_ light: UInt32, _ dark: UInt32, _ highLight: UInt32, _ highDark: UInt32) -> Color {
        Color(UIColor { traits in
            let isDark = traits.userInterfaceStyle == .dark
            let isHigh = traits.accessibilityContrast == .high
            let value = isHigh ? (isDark ? highDark : highLight) : (isDark ? dark : light)
            return UIColor(
                red: CGFloat((value >> 16) & 0xFF) / 255,
                green: CGFloat((value >> 8) & 0xFF) / 255,
                blue: CGFloat(value & 0xFF) / 255,
                alpha: CGFloat((value >> 24) & 0xFF) / 255
            )
        })
    }

    // MARK: Colours

    static let bgApp = dynamic(0xFFF8F7F5, 0xFF121215, 0xFFFFFFFF, 0xFF000000)
    static let bgSurface = dynamic(0xFFFFFFFF, 0xFF18181C, 0xFFFFFFFF, 0xFF000000)
    static let bgRaised = dynamic(0xFFFFFFFF, 0xFF1E1E24, 0xFFFFFFFF, 0xFF0E0E11)
    static let bgSunken = dynamic(0xFFF1EFEC, 0xFF0E0E11, 0xFFF2F2F2, 0xFF0E0E11)
    static let bgHover = dynamic(0xFFF1EFEC, 0xFF25252D, 0xFFEBEBEB, 0xFF1E1E24)
    static let bgActive = dynamic(0xFFE5E2DD, 0xFF2A2A33, 0xFFE3E3E3, 0xFF2A2A33)
    static let bgSelected = dynamic(0xFFE8E7F5, 0xFF252447, 0xFFE8E7F5, 0xFF2E2D5E)
    static let bgOverlay = dynamic(0x6B121027, 0x99000000, 0x33000000, 0xB3000000)
    static let bgBroadcast = dynamic(0x0D211E4C, 0x148F8CC4, 0xFFF2F2F2, 0xFF14141A)
    static let bgSkeleton = dynamic(0xFFD3CFC8, 0xFF2A2A33, 0xFFCCCCCC, 0xFF3D3D4A)
    static let borderDefault = dynamic(0xFFE5E2DD, 0xFF2A2A33, 0xFF595959, 0xFFFFFFFF)
    static let borderSubtle = dynamic(0xFFEFEDE9, 0xFF212128, 0xFF767676, 0xFFA8A8B6)
    static let borderStrong = dynamic(0xFFD3CFC8, 0xFF3D3D4A, 0xFF000000, 0xFFD0D0DA)
    static let borderControl = dynamic(0xFF8A857C, 0xFF6B6B7B, 0xFF000000, 0xFFB4B4C2)
    static let borderFocus = dynamic(0xFFE44A14, 0xFFFFFFFF, 0xFFB03B0D, 0xFFFFB800)
    static let textDefault = dynamic(0xFF1A1917, 0xFFEDEDF3, 0xFF000000, 0xFFFFFFFF)
    static let textMuted = dynamic(0xFF5A5650, 0xFFB4B4C2, 0xFF2B2926, 0xFFD0D0D0)
    static let textSubtle = dynamic(0xFF6F6A62, 0xFF8A8A99, 0xFF3D3A36, 0xFFC8C8D2)
    static let textLink = dynamic(0xFF4F4C99, 0xFFFF9A6B, 0xFF2E2A66, 0xFFFFB08F)
    static let textOnAccent = dynamic(0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFFFFFFFF)
    static let textInverse = dynamic(0xFFF8F7F5, 0xFF121215, 0xFFFFFFFF, 0xFF000000)
    static let accentDefault = dynamic(0xFF211E4C, 0xFFFE6129, 0xFF121027, 0xFF9E3209)
    static let accentHover = dynamic(0xFF2E2A66, 0xFFFF7A47, 0xFF000000, 0xFF8A2B07)
    static let accentText = dynamic(0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFFFFFFFF)
    static let accentSoft = dynamic(0xFFE8E7F5, 0x29FE6129, 0xFFE8E7F5, 0xFF3A1A0C)
    static let accentSoftText = dynamic(0xFF2E2A66, 0xFFFFB08F, 0xFF211E4C, 0xFFFFB08F)
    static let signalDefault = dynamic(0xFFFE6129, 0xFFFE6129, 0xFFB83A0F, 0xFFFF7A47)
    static let signalSoft = dynamic(0xFFFFE6DB, 0x2EFE6129, 0xFFFFE6DB, 0xFF3A1A0C)
    static let signalText = dynamic(0xFFB83A0F, 0xFFFFB08F, 0xFF8F2A07, 0xFFFFB08F)
    static let viewerBg = dynamic(0xFF0E0D1F, 0xFF0E0D1F, 0xFF0E0D1F, 0xFF0E0D1F)
    static let viewerStage = dynamic(0xFF08071A, 0xFF08071A, 0xFF08071A, 0xFF08071A)
    static let viewerText = dynamic(0xFFEDEDF3, 0xFFEDEDF3, 0xFFFFFFFF, 0xFFFFFFFF)
    static let viewerMuted = dynamic(0xFF9C99CF, 0xFF9C99CF, 0xFFD7D5EE, 0xFFD7D5EE)
    static let viewerBorder = dynamic(0x14FFFFFF, 0x14FFFFFF, 0x80FFFFFF, 0x80FFFFFF)
    static let viewerControlHover = dynamic(0x14FFFFFF, 0x14FFFFFF, 0x26FFFFFF, 0x26FFFFFF)
    static let viewerNavBg = dynamic(0xB8121027, 0xB8121027, 0xE6121027, 0xE6121027)
    static let viewerFocus = dynamic(0xFFFFA611, 0xFFFFA611, 0xFFFFA611, 0xFFFFA611)
    static let viewerPaperSelection = dynamic(0x592F6BFF, 0x592F6BFF, 0x592F6BFF, 0x592F6BFF)
    static let viewerPaperFocus = dynamic(0xFF1D4ED8, 0xFF1D4ED8, 0xFF1D4ED8, 0xFF1D4ED8)
    static let sidebarBg = dynamic(0xFF211E4C, 0xFF17162F, 0xFFF2F2F2, 0xFF000000)
    static let sidebarText = dynamic(0xFFD7D5EE, 0xFFC9C7E6, 0xFF000000, 0xFFFFFFFF)
    static let sidebarTextStrong = dynamic(0xFFFFFFFF, 0xFFFFFFFF, 0xFF000000, 0xFFFFFFFF)
    static let sidebarMuted = dynamic(0xFF9C99CF, 0xFF8F8CC4, 0xFF2B2926, 0xFFD7D5EE)
    static let sidebarHover = dynamic(0x0FFFFFFF, 0x0DFFFFFF, 0x0A000000, 0x26FFFFFF)
    static let sidebarActive = dynamic(0xFF3A3A78, 0xFF2E2D5E, 0xFFE0DEF4, 0xFF3A3A78)
    static let sidebarBorder = dynamic(0x14FFFFFF, 0x0FFFFFFF, 0xFF595959, 0xFFA8A8B6)
    static let sidebarRail = dynamic(0xFF17153A, 0xFF0E0D1F, 0xFFEBEBEB, 0xFF000000)
    static let mentionBg = dynamic(0xFFFFE6DB, 0x2EFE6129, 0xFFFFE6DB, 0xFF3A1A0C)
    static let mentionText = dynamic(0xFFB83A0F, 0xFFFFB08F, 0xFF8F2A07, 0xFFFFB08F)
    static let mentionRow = dynamic(0xFFFFF8EA, 0x1AFFA611, 0xFFFFF1D6, 0xFF2E2000)
    static let badgeBg = dynamic(0xFFDE1F45, 0xFFFD3459, 0xFF8A0F2B, 0xFFFF8FA3)
    static let badgeText = dynamic(0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFF000000)
    static let presenceActive = dynamic(0xFF1F9D6B, 0xFF3DD68C, 0xFF1F7A55, 0xFF5EE8A6)
    static let presenceAway = dynamic(0xFFE08C00, 0xFFFFA611, 0xFFA15C00, 0xFFFFD27A)
    static let presenceDnd = dynamic(0xFFDE1F45, 0xFFFD3459, 0xFF8A0F2B, 0xFFFF8FA3)
    static let statusSuccess = dynamic(0xFF1F7A55, 0xFF3DD68C, 0xFF0F5A3C, 0xFF5EE8A6)
    static let statusSuccessSoft = dynamic(0xFFE3F4EC, 0x243DD68C, 0xFFE3F4EC, 0xFF06261A)
    static let statusWarning = dynamic(0xFFA15C00, 0xFFFFB840, 0xFF6B3D00, 0xFFFFD27A)
    static let statusWarningSoft = dynamic(0xFFFFF1D6, 0x24FFA611, 0xFFFFF1D6, 0xFF2E2000)
    static let statusDanger = dynamic(0xFFB5163A, 0xFFFF5C7A, 0xFF8A0F2B, 0xFFFF8FA3)
    static let statusDangerSoft = dynamic(0xFFFFE1E7, 0x24FD3459, 0xFFFFE1E7, 0xFF3A0A14)
    static let statusInfo = dynamic(0xFF4F4C99, 0xFFA9A6E8, 0xFF2E2A66, 0xFFC9C7F2)
    static let statusInfoSoft = dynamic(0xFFE8E7F5, 0x404F4C99, 0xFFE8E7F5, 0xFF1C1B3A)
    static let statusDangerText = dynamic(0xFFFFFFFF, 0xFF16151F, 0xFFFFFFFF, 0xFF000000)
    static let statusWarningText = dynamic(0xFF000000, 0xFF000000, 0xFFFFFFFF, 0xFF000000)
    static let avatarText = dynamic(0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF)
    static let switchThumb = dynamic(0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF)
    static let scrollbarThumb = dynamic(0x331A1917, 0x33EDEDF3, 0x80000000, 0x80FFFFFF)
    static let scrollbarThumbHover = dynamic(0x551A1917, 0x55EDEDF3, 0xB3000000, 0xB3FFFFFF)
    static let codeBg = dynamic(0xFFF1EFEC, 0xFF0E0E11, 0xFFF2F2F2, 0xFF0E0E11)
    static let codeText = dynamic(0xFF2E2A66, 0xFFFFB08F, 0xFF000000, 0xFFFFFFFF)
    static let codeBorder = dynamic(0xFFE5E2DD, 0xFF2A2A33, 0xFF595959, 0xFF9A9AA8)
    static let codeKeyword = dynamic(0xFFB83A0F, 0xFFFF9A6B, 0xFF8C2907, 0xFFFFB08F)
    static let codeString = dynamic(0xFF1E7652, 0xFF3DD68C, 0xFF0E573A, 0xFF5EE8A6)
    static let codeFunction = dynamic(0xFF4F4C99, 0xFFA9A6E8, 0xFF2E2A66, 0xFFC9C7F2)
    static let codeComment = dynamic(0xFF6C6760, 0xFF9595A3, 0xFF3D3A36, 0xFFC8C8D2)
    static let codeNumber = dynamic(0xFF9A5800, 0xFFFFC966, 0xFF6B3D00, 0xFFFFD27A)
    static let codeType = dynamic(0xFFB5163A, 0xFFFF5C7A, 0xFF8A0F2B, 0xFFFF8FA3)

    // MARK: Accent presets

    static let accentPresetBrand = dynamic(0xFF211E4C, 0xFFFE6129, 0xFF211E4C, 0xFFFE6129)
    static let accentPresetEmber = dynamic(0xFFB83A0F, 0xFFFE6129, 0xFFB83A0F, 0xFFFE6129)
    static let accentPresetAmber = dynamic(0xFFA15C00, 0xFFFFA611, 0xFFA15C00, 0xFFFFA611)
    static let accentPresetCoral = dynamic(0xFFB5163A, 0xFFFD3459, 0xFFB5163A, 0xFFFD3459)
    static let accentPresetInk = dynamic(0xFF4F4C99, 0xFFADAADB, 0xFF4F4C99, 0xFFADAADB)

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
