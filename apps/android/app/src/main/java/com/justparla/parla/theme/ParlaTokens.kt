// Generated from docs/design/parla.tokens.json: do not edit.
// Run `mise run mobile:tokens` after changing the design tokens.
@file:Suppress("unused")

package com.justparla.parla.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Every semantic colour of a Parla theme (tokens `theme.<name>.*`). */
data class ParlaColors(
    val bgApp: Color,
    val bgSurface: Color,
    val bgRaised: Color,
    val bgSunken: Color,
    val bgHover: Color,
    val bgActive: Color,
    val bgSelected: Color,
    val bgOverlay: Color,
    val bgBroadcast: Color,
    val bgSkeleton: Color,
    val borderDefault: Color,
    val borderSubtle: Color,
    val borderStrong: Color,
    val borderControl: Color,
    val borderFocus: Color,
    val textDefault: Color,
    val textMuted: Color,
    val textSubtle: Color,
    val textLink: Color,
    val textOnAccent: Color,
    val textInverse: Color,
    val accentDefault: Color,
    val accentHover: Color,
    val accentText: Color,
    val accentSoft: Color,
    val accentSoftText: Color,
    val signalDefault: Color,
    val signalSoft: Color,
    val signalText: Color,
    val viewerBg: Color,
    val viewerStage: Color,
    val viewerText: Color,
    val viewerMuted: Color,
    val viewerBorder: Color,
    val viewerControlHover: Color,
    val viewerNavBg: Color,
    val viewerFocus: Color,
    val viewerPaperSelection: Color,
    val viewerPaperFocus: Color,
    val sidebarBg: Color,
    val sidebarText: Color,
    val sidebarTextStrong: Color,
    val sidebarMuted: Color,
    val sidebarHover: Color,
    val sidebarActive: Color,
    val sidebarBorder: Color,
    val sidebarRail: Color,
    val mentionBg: Color,
    val mentionText: Color,
    val mentionRow: Color,
    val badgeBg: Color,
    val badgeText: Color,
    val presenceActive: Color,
    val presenceAway: Color,
    val presenceDnd: Color,
    val statusSuccess: Color,
    val statusSuccessSoft: Color,
    val statusWarning: Color,
    val statusWarningSoft: Color,
    val statusDanger: Color,
    val statusDangerSoft: Color,
    val statusInfo: Color,
    val statusInfoSoft: Color,
    val statusDangerText: Color,
    val statusWarningText: Color,
    val avatarText: Color,
    val switchThumb: Color,
    val scrollbarThumb: Color,
    val scrollbarThumbHover: Color,
    val selectionBackground: Color,
    val codeBg: Color,
    val codeText: Color,
    val codeBorder: Color,
    val codeKeyword: Color,
    val codeString: Color,
    val codeFunction: Color,
    val codeComment: Color,
    val codeNumber: Color,
    val codeType: Color,
)

/** These colours with a picked theme's overrides, by token name, as 0xAARRGGBB. */
fun ParlaColors.withOverrides(overrides: Map<String, UInt>): ParlaColors {
    if (overrides.isEmpty()) return this
    fun pick(name: String, base: Color) = overrides[name]?.let { Color(it.toInt()) } ?: base
    return ParlaColors(
        bgApp = pick("bgApp", bgApp),
        bgSurface = pick("bgSurface", bgSurface),
        bgRaised = pick("bgRaised", bgRaised),
        bgSunken = pick("bgSunken", bgSunken),
        bgHover = pick("bgHover", bgHover),
        bgActive = pick("bgActive", bgActive),
        bgSelected = pick("bgSelected", bgSelected),
        bgOverlay = pick("bgOverlay", bgOverlay),
        bgBroadcast = pick("bgBroadcast", bgBroadcast),
        bgSkeleton = pick("bgSkeleton", bgSkeleton),
        borderDefault = pick("borderDefault", borderDefault),
        borderSubtle = pick("borderSubtle", borderSubtle),
        borderStrong = pick("borderStrong", borderStrong),
        borderControl = pick("borderControl", borderControl),
        borderFocus = pick("borderFocus", borderFocus),
        textDefault = pick("textDefault", textDefault),
        textMuted = pick("textMuted", textMuted),
        textSubtle = pick("textSubtle", textSubtle),
        textLink = pick("textLink", textLink),
        textOnAccent = pick("textOnAccent", textOnAccent),
        textInverse = pick("textInverse", textInverse),
        accentDefault = pick("accentDefault", accentDefault),
        accentHover = pick("accentHover", accentHover),
        accentText = pick("accentText", accentText),
        accentSoft = pick("accentSoft", accentSoft),
        accentSoftText = pick("accentSoftText", accentSoftText),
        signalDefault = pick("signalDefault", signalDefault),
        signalSoft = pick("signalSoft", signalSoft),
        signalText = pick("signalText", signalText),
        viewerBg = pick("viewerBg", viewerBg),
        viewerStage = pick("viewerStage", viewerStage),
        viewerText = pick("viewerText", viewerText),
        viewerMuted = pick("viewerMuted", viewerMuted),
        viewerBorder = pick("viewerBorder", viewerBorder),
        viewerControlHover = pick("viewerControlHover", viewerControlHover),
        viewerNavBg = pick("viewerNavBg", viewerNavBg),
        viewerFocus = pick("viewerFocus", viewerFocus),
        viewerPaperSelection = pick("viewerPaperSelection", viewerPaperSelection),
        viewerPaperFocus = pick("viewerPaperFocus", viewerPaperFocus),
        sidebarBg = pick("sidebarBg", sidebarBg),
        sidebarText = pick("sidebarText", sidebarText),
        sidebarTextStrong = pick("sidebarTextStrong", sidebarTextStrong),
        sidebarMuted = pick("sidebarMuted", sidebarMuted),
        sidebarHover = pick("sidebarHover", sidebarHover),
        sidebarActive = pick("sidebarActive", sidebarActive),
        sidebarBorder = pick("sidebarBorder", sidebarBorder),
        sidebarRail = pick("sidebarRail", sidebarRail),
        mentionBg = pick("mentionBg", mentionBg),
        mentionText = pick("mentionText", mentionText),
        mentionRow = pick("mentionRow", mentionRow),
        badgeBg = pick("badgeBg", badgeBg),
        badgeText = pick("badgeText", badgeText),
        presenceActive = pick("presenceActive", presenceActive),
        presenceAway = pick("presenceAway", presenceAway),
        presenceDnd = pick("presenceDnd", presenceDnd),
        statusSuccess = pick("statusSuccess", statusSuccess),
        statusSuccessSoft = pick("statusSuccessSoft", statusSuccessSoft),
        statusWarning = pick("statusWarning", statusWarning),
        statusWarningSoft = pick("statusWarningSoft", statusWarningSoft),
        statusDanger = pick("statusDanger", statusDanger),
        statusDangerSoft = pick("statusDangerSoft", statusDangerSoft),
        statusInfo = pick("statusInfo", statusInfo),
        statusInfoSoft = pick("statusInfoSoft", statusInfoSoft),
        statusDangerText = pick("statusDangerText", statusDangerText),
        statusWarningText = pick("statusWarningText", statusWarningText),
        avatarText = pick("avatarText", avatarText),
        switchThumb = pick("switchThumb", switchThumb),
        scrollbarThumb = pick("scrollbarThumb", scrollbarThumb),
        scrollbarThumbHover = pick("scrollbarThumbHover", scrollbarThumbHover),
        selectionBackground = pick("selectionBackground", selectionBackground),
        codeBg = pick("codeBg", codeBg),
        codeText = pick("codeText", codeText),
        codeBorder = pick("codeBorder", codeBorder),
        codeKeyword = pick("codeKeyword", codeKeyword),
        codeString = pick("codeString", codeString),
        codeFunction = pick("codeFunction", codeFunction),
        codeComment = pick("codeComment", codeComment),
        codeNumber = pick("codeNumber", codeNumber),
        codeType = pick("codeType", codeType),
    )
}

val ParlaLight = ParlaColors(
    bgApp = Color(0xFFF8F7F5),
    bgSurface = Color(0xFFFFFFFF),
    bgRaised = Color(0xFFFFFFFF),
    bgSunken = Color(0xFFF1EFEC),
    bgHover = Color(0xFFF1EFEC),
    bgActive = Color(0xFFE5E2DD),
    bgSelected = Color(0xFFE8E7F5),
    bgOverlay = Color(0x6B121027),
    bgBroadcast = Color(0x0D211E4C),
    bgSkeleton = Color(0xFFD3CFC8),
    borderDefault = Color(0xFFE5E2DD),
    borderSubtle = Color(0xFFEFEDE9),
    borderStrong = Color(0xFFD3CFC8),
    borderControl = Color(0xFF8A857C),
    borderFocus = Color(0xFFE44A14),
    textDefault = Color(0xFF1A1917),
    textMuted = Color(0xFF5A5650),
    textSubtle = Color(0xFF6F6A62),
    textLink = Color(0xFF4F4C99),
    textOnAccent = Color(0xFFFFFFFF),
    textInverse = Color(0xFFF8F7F5),
    accentDefault = Color(0xFF211E4C),
    accentHover = Color(0xFF2E2A66),
    accentText = Color(0xFFFFFFFF),
    accentSoft = Color(0xFFE8E7F5),
    accentSoftText = Color(0xFF2E2A66),
    signalDefault = Color(0xFFFE6129),
    signalSoft = Color(0xFFFFE6DB),
    signalText = Color(0xFFB83A0F),
    viewerBg = Color(0xFF0E0D1F),
    viewerStage = Color(0xFF08071A),
    viewerText = Color(0xFFEDEDF3),
    viewerMuted = Color(0xFF9C99CF),
    viewerBorder = Color(0x14FFFFFF),
    viewerControlHover = Color(0x14FFFFFF),
    viewerNavBg = Color(0xB8121027),
    viewerFocus = Color(0xFFFFA611),
    viewerPaperSelection = Color(0x592F6BFF),
    viewerPaperFocus = Color(0xFF1D4ED8),
    sidebarBg = Color(0xFF211E4C),
    sidebarText = Color(0xFFD7D5EE),
    sidebarTextStrong = Color(0xFFFFFFFF),
    sidebarMuted = Color(0xFF9C99CF),
    sidebarHover = Color(0x0FFFFFFF),
    sidebarActive = Color(0xFF3A3A78),
    sidebarBorder = Color(0x14FFFFFF),
    sidebarRail = Color(0xFF17153A),
    mentionBg = Color(0xFFFFE6DB),
    mentionText = Color(0xFFB83A0F),
    mentionRow = Color(0xFFFFF8EA),
    badgeBg = Color(0xFFDE1F45),
    badgeText = Color(0xFFFFFFFF),
    presenceActive = Color(0xFF1F9D6B),
    presenceAway = Color(0xFFE08C00),
    presenceDnd = Color(0xFFDE1F45),
    statusSuccess = Color(0xFF1F7A55),
    statusSuccessSoft = Color(0xFFE3F4EC),
    statusWarning = Color(0xFFA15C00),
    statusWarningSoft = Color(0xFFFFF1D6),
    statusDanger = Color(0xFFB5163A),
    statusDangerSoft = Color(0xFFFFE1E7),
    statusInfo = Color(0xFF4F4C99),
    statusInfoSoft = Color(0xFFE8E7F5),
    statusDangerText = Color(0xFFFFFFFF),
    statusWarningText = Color(0xFF000000),
    avatarText = Color(0xFFFFFFFF),
    switchThumb = Color(0xFFFFFFFF),
    scrollbarThumb = Color(0x331A1917),
    scrollbarThumbHover = Color(0x551A1917),
    selectionBackground = Color(0xFFECEBF6),
    codeBg = Color(0xFFF1EFEC),
    codeText = Color(0xFF2E2A66),
    codeBorder = Color(0xFFE5E2DD),
    codeKeyword = Color(0xFFB83A0F),
    codeString = Color(0xFF1E7652),
    codeFunction = Color(0xFF4F4C99),
    codeComment = Color(0xFF6C6760),
    codeNumber = Color(0xFF9A5800),
    codeType = Color(0xFFB5163A),
)

val ParlaDark = ParlaColors(
    bgApp = Color(0xFF121215),
    bgSurface = Color(0xFF18181C),
    bgRaised = Color(0xFF1E1E24),
    bgSunken = Color(0xFF0E0E11),
    bgHover = Color(0xFF25252D),
    bgActive = Color(0xFF2A2A33),
    bgSelected = Color(0xFF252447),
    bgOverlay = Color(0x99000000),
    bgBroadcast = Color(0x148F8CC4),
    bgSkeleton = Color(0xFF2A2A33),
    borderDefault = Color(0xFF2A2A33),
    borderSubtle = Color(0xFF212128),
    borderStrong = Color(0xFF3D3D4A),
    borderControl = Color(0xFF6B6B7B),
    borderFocus = Color(0xFFFFFFFF),
    textDefault = Color(0xFFEDEDF3),
    textMuted = Color(0xFFB4B4C2),
    textSubtle = Color(0xFF8A8A99),
    textLink = Color(0xFFFF9A6B),
    textOnAccent = Color(0xFF16151F),
    textInverse = Color(0xFF121215),
    accentDefault = Color(0xFFFE6129),
    accentHover = Color(0xFFFF7A47),
    accentText = Color(0xFF16151F),
    accentSoft = Color(0x29FE6129),
    accentSoftText = Color(0xFFFFB08F),
    signalDefault = Color(0xFFFE6129),
    signalSoft = Color(0x2EFE6129),
    signalText = Color(0xFFFFB08F),
    viewerBg = Color(0xFF0E0D1F),
    viewerStage = Color(0xFF08071A),
    viewerText = Color(0xFFEDEDF3),
    viewerMuted = Color(0xFF9C99CF),
    viewerBorder = Color(0x14FFFFFF),
    viewerControlHover = Color(0x14FFFFFF),
    viewerNavBg = Color(0xB8121027),
    viewerFocus = Color(0xFFFFA611),
    viewerPaperSelection = Color(0x592F6BFF),
    viewerPaperFocus = Color(0xFF1D4ED8),
    sidebarBg = Color(0xFF17162F),
    sidebarText = Color(0xFFC9C7E6),
    sidebarTextStrong = Color(0xFFFFFFFF),
    sidebarMuted = Color(0xFF8F8CC4),
    sidebarHover = Color(0x0DFFFFFF),
    sidebarActive = Color(0xFF2E2D5E),
    sidebarBorder = Color(0x0FFFFFFF),
    sidebarRail = Color(0xFF0E0D1F),
    mentionBg = Color(0x2EFE6129),
    mentionText = Color(0xFFFFB08F),
    mentionRow = Color(0x1AFFA611),
    badgeBg = Color(0xFFFD3459),
    badgeText = Color(0xFF16151F),
    presenceActive = Color(0xFF3DD68C),
    presenceAway = Color(0xFFFFA611),
    presenceDnd = Color(0xFFFD3459),
    statusSuccess = Color(0xFF3DD68C),
    statusSuccessSoft = Color(0x243DD68C),
    statusWarning = Color(0xFFFFB840),
    statusWarningSoft = Color(0x24FFA611),
    statusDanger = Color(0xFFFF5C7A),
    statusDangerSoft = Color(0x24FD3459),
    statusInfo = Color(0xFFA9A6E8),
    statusInfoSoft = Color(0x404F4C99),
    statusDangerText = Color(0xFF16151F),
    statusWarningText = Color(0xFF000000),
    avatarText = Color(0xFFFFFFFF),
    switchThumb = Color(0xFFFFFFFF),
    scrollbarThumb = Color(0x33EDEDF3),
    scrollbarThumbHover = Color(0x55EDEDF3),
    selectionBackground = Color(0xFF211F47),
    codeBg = Color(0xFF0E0E11),
    codeText = Color(0xFFFFB08F),
    codeBorder = Color(0xFF2A2A33),
    codeKeyword = Color(0xFFFF9A6B),
    codeString = Color(0xFF3DD68C),
    codeFunction = Color(0xFFA9A6E8),
    codeComment = Color(0xFF9595A3),
    codeNumber = Color(0xFFFFC966),
    codeType = Color(0xFFFF5C7A),
)

val ParlaHighContrastLight = ParlaColors(
    bgApp = Color(0xFFFFFFFF),
    bgSurface = Color(0xFFFFFFFF),
    bgRaised = Color(0xFFFFFFFF),
    bgSunken = Color(0xFFF2F2F2),
    bgHover = Color(0xFFEBEBEB),
    bgActive = Color(0xFFE3E3E3),
    bgSelected = Color(0xFFE8E7F5),
    bgOverlay = Color(0x33000000),
    bgBroadcast = Color(0xFFF2F2F2),
    bgSkeleton = Color(0xFFCCCCCC),
    borderDefault = Color(0xFF595959),
    borderSubtle = Color(0xFF767676),
    borderStrong = Color(0xFF000000),
    borderControl = Color(0xFF000000),
    borderFocus = Color(0xFFB03B0D),
    textDefault = Color(0xFF000000),
    textMuted = Color(0xFF2B2926),
    textSubtle = Color(0xFF3D3A36),
    textLink = Color(0xFF2E2A66),
    textOnAccent = Color(0xFFFFFFFF),
    textInverse = Color(0xFFFFFFFF),
    accentDefault = Color(0xFF121027),
    accentHover = Color(0xFF000000),
    accentText = Color(0xFFFFFFFF),
    accentSoft = Color(0xFFE8E7F5),
    accentSoftText = Color(0xFF211E4C),
    signalDefault = Color(0xFFB83A0F),
    signalSoft = Color(0xFFFFE6DB),
    signalText = Color(0xFF8F2A07),
    viewerBg = Color(0xFF0E0D1F),
    viewerStage = Color(0xFF08071A),
    viewerText = Color(0xFFFFFFFF),
    viewerMuted = Color(0xFFD7D5EE),
    viewerBorder = Color(0x80FFFFFF),
    viewerControlHover = Color(0x26FFFFFF),
    viewerNavBg = Color(0xE6121027),
    viewerFocus = Color(0xFFFFA611),
    viewerPaperSelection = Color(0x592F6BFF),
    viewerPaperFocus = Color(0xFF1D4ED8),
    sidebarBg = Color(0xFFF2F2F2),
    sidebarText = Color(0xFF000000),
    sidebarTextStrong = Color(0xFF000000),
    sidebarMuted = Color(0xFF2B2926),
    sidebarHover = Color(0x0A000000),
    sidebarActive = Color(0xFFE0DEF4),
    sidebarBorder = Color(0xFF595959),
    sidebarRail = Color(0xFFEBEBEB),
    mentionBg = Color(0xFFFFE6DB),
    mentionText = Color(0xFF8F2A07),
    mentionRow = Color(0xFFFFF1D6),
    badgeBg = Color(0xFF8A0F2B),
    badgeText = Color(0xFFFFFFFF),
    presenceActive = Color(0xFF1F7A55),
    presenceAway = Color(0xFFA15C00),
    presenceDnd = Color(0xFF8A0F2B),
    statusSuccess = Color(0xFF0F5A3C),
    statusSuccessSoft = Color(0xFFE3F4EC),
    statusWarning = Color(0xFF6B3D00),
    statusWarningSoft = Color(0xFFFFF1D6),
    statusDanger = Color(0xFF8A0F2B),
    statusDangerSoft = Color(0xFFFFE1E7),
    statusInfo = Color(0xFF2E2A66),
    statusInfoSoft = Color(0xFFE8E7F5),
    statusDangerText = Color(0xFFFFFFFF),
    statusWarningText = Color(0xFFFFFFFF),
    avatarText = Color(0xFFFFFFFF),
    switchThumb = Color(0xFFFFFFFF),
    scrollbarThumb = Color(0x80000000),
    scrollbarThumbHover = Color(0xB3000000),
    selectionBackground = Color(0xFFECEBF6),
    codeBg = Color(0xFFF2F2F2),
    codeText = Color(0xFF000000),
    codeBorder = Color(0xFF595959),
    codeKeyword = Color(0xFF8C2907),
    codeString = Color(0xFF0E573A),
    codeFunction = Color(0xFF2E2A66),
    codeComment = Color(0xFF3D3A36),
    codeNumber = Color(0xFF6B3D00),
    codeType = Color(0xFF8A0F2B),
)

val ParlaHighContrastDark = ParlaColors(
    bgApp = Color(0xFF000000),
    bgSurface = Color(0xFF000000),
    bgRaised = Color(0xFF0E0E11),
    bgSunken = Color(0xFF0E0E11),
    bgHover = Color(0xFF1E1E24),
    bgActive = Color(0xFF2A2A33),
    bgSelected = Color(0xFF2E2D5E),
    bgOverlay = Color(0xB3000000),
    bgBroadcast = Color(0xFF14141A),
    bgSkeleton = Color(0xFF3D3D4A),
    borderDefault = Color(0xFFFFFFFF),
    borderSubtle = Color(0xFFA8A8B6),
    borderStrong = Color(0xFFD0D0DA),
    borderControl = Color(0xFFB4B4C2),
    borderFocus = Color(0xFFFFB800),
    textDefault = Color(0xFFFFFFFF),
    textMuted = Color(0xFFD0D0D0),
    textSubtle = Color(0xFFC8C8D2),
    textLink = Color(0xFFFFB08F),
    textOnAccent = Color(0xFFFFFFFF),
    textInverse = Color(0xFF000000),
    accentDefault = Color(0xFF9E3209),
    accentHover = Color(0xFF8A2B07),
    accentText = Color(0xFFFFFFFF),
    accentSoft = Color(0xFF3A1A0C),
    accentSoftText = Color(0xFFFFB08F),
    signalDefault = Color(0xFFFF7A47),
    signalSoft = Color(0xFF3A1A0C),
    signalText = Color(0xFFFFB08F),
    viewerBg = Color(0xFF0E0D1F),
    viewerStage = Color(0xFF08071A),
    viewerText = Color(0xFFFFFFFF),
    viewerMuted = Color(0xFFD7D5EE),
    viewerBorder = Color(0x80FFFFFF),
    viewerControlHover = Color(0x26FFFFFF),
    viewerNavBg = Color(0xE6121027),
    viewerFocus = Color(0xFFFFA611),
    viewerPaperSelection = Color(0x592F6BFF),
    viewerPaperFocus = Color(0xFF1D4ED8),
    sidebarBg = Color(0xFF000000),
    sidebarText = Color(0xFFFFFFFF),
    sidebarTextStrong = Color(0xFFFFFFFF),
    sidebarMuted = Color(0xFFD7D5EE),
    sidebarHover = Color(0x26FFFFFF),
    sidebarActive = Color(0xFF3A3A78),
    sidebarBorder = Color(0xFFA8A8B6),
    sidebarRail = Color(0xFF000000),
    mentionBg = Color(0xFF3A1A0C),
    mentionText = Color(0xFFFFB08F),
    mentionRow = Color(0xFF2E2000),
    badgeBg = Color(0xFFFF8FA3),
    badgeText = Color(0xFF000000),
    presenceActive = Color(0xFF5EE8A6),
    presenceAway = Color(0xFFFFD27A),
    presenceDnd = Color(0xFFFF8FA3),
    statusSuccess = Color(0xFF5EE8A6),
    statusSuccessSoft = Color(0xFF06261A),
    statusWarning = Color(0xFFFFD27A),
    statusWarningSoft = Color(0xFF2E2000),
    statusDanger = Color(0xFFFF8FA3),
    statusDangerSoft = Color(0xFF3A0A14),
    statusInfo = Color(0xFFC9C7F2),
    statusInfoSoft = Color(0xFF1C1B3A),
    statusDangerText = Color(0xFF000000),
    statusWarningText = Color(0xFF000000),
    avatarText = Color(0xFFFFFFFF),
    switchThumb = Color(0xFFFFFFFF),
    scrollbarThumb = Color(0x80FFFFFF),
    scrollbarThumbHover = Color(0xB3FFFFFF),
    selectionBackground = Color(0xFF211F47),
    codeBg = Color(0xFF0E0E11),
    codeText = Color(0xFFFFFFFF),
    codeBorder = Color(0xFF9A9AA8),
    codeKeyword = Color(0xFFFFB08F),
    codeString = Color(0xFF5EE8A6),
    codeFunction = Color(0xFFC9C7F2),
    codeComment = Color(0xFFC8C8D2),
    codeNumber = Color(0xFFFFD27A),
    codeType = Color(0xFFFF8FA3),
)

/** One-click accent overrides (`accent-presets`): the accent colour per scheme. */
enum class ParlaAccent(val light: Color, val dark: Color) {
    BRAND(Color(0xFF211E4C), Color(0xFFFE6129)),
    EMBER(Color(0xFFB83A0F), Color(0xFFFE6129)),
    AMBER(Color(0xFFA15C00), Color(0xFFFFA611)),
    CORAL(Color(0xFFB5163A), Color(0xFFFD3459)),
    INK(Color(0xFF4F4C99), Color(0xFFADAADB));
}

/** Space, radius and font-size tokens, named by token path (`space6`, `radiusLg`, `fontSizeMd`). */
object ParlaTokens {
    val space0 = 0.dp
    val space1 = 2.dp
    val space2 = 4.dp
    val space3 = 6.dp
    val space4 = 8.dp
    val space5 = 12.dp
    val space6 = 16.dp
    val space7 = 20.dp
    val space8 = 24.dp
    val space9 = 32.dp
    val space10 = 40.dp
    val space11 = 48.dp
    val space12 = 64.dp
    val radiusXs = 4.dp
    val radius2xs = 5.dp
    val radiusSm = 6.dp
    val radiusMd = 8.dp
    val radiusLg = 12.dp
    val radiusChrome = 7.dp
    val radiusXl = 16.dp
    val radius2xl = 20.dp
    val radiusFull = 999.dp
    val radiusTile = 14.dp
    val radiusAvatar = 8.dp
    val radiusFloating = 9.dp
    val radiusControlLg = 10.dp
    val fontSize3xs = 10.sp
    val fontSize2xs = 11.sp
    val fontSizeXs = 12.sp
    val fontSizeSm = 13.sp
    val fontSizeMd = 14.sp
    val fontSizeLg = 15.sp
    val fontSizeXl = 17.sp
    val fontSize2xl = 20.sp
    val fontSize3xl = 24.sp
    val fontSize4xl = 32.sp
    val fontSize5xl = 44.sp
    val fontSizeTitle = 28.sp
    val fontSizeWordmark = 30.sp
    val fontSizeDisplay = 40.sp
    val fontSize6xl = 72.sp
    val mobileWelcomeTopPadding = 96.dp
    val mobileWelcomeSidePadding = 24.dp
    val mobileWelcomeBottomPadding = 40.dp
    val mobileWelcomeGap = 28.dp
    val mobileWelcomeLogo = 64.dp
    val mobileWelcomeFeatureTile = 40.dp
    val mobileButtonHeight = 56.dp
    val mobileButtonRadius = 28.dp
    val mobileCardMargin = 16.dp
    val mobileCardPadding = 16.dp
    val mobileCardRadius = 22.dp
    val mobileCardRing = 2.dp
    val mobileProviderTile = 44.dp
    val mobileChipHeight = 24.dp
    val mobileBorderWidth = 1.dp
    val mobileTapTarget = 48.dp
    val mobileSidebarGlyphColumn = 20.dp
    val mobileSidebarBadgeMin = 20.dp
    val mobileSidebarPresenceDot = 10.dp
    val mobileProfileAvatar = 72.dp
    val mobileProfilePresenceRing = 2.dp
    val mobileTimelineAvatar = 36.dp
    val mobileTimelineIndent = 16.dp
    val mobileTimelineBar = 3.dp
    val mobileTimelineQuotePad = 8.dp
    val mobileTimelineImageTile = 120.dp
    val mobileStepCircle = 26.dp
    val mobileAndroidWelcomeTopPadding = 88.dp
    val mobilePlannedPaddingY = 10.dp
    val mobilePlannedTile = 36.dp
    val mobileFirstSyncTile = 56.dp
    val mobileFirstSyncBar = 8.dp
    val mobileFirstSyncStepMark = 24.dp
    val mobileFontLargeTitle = 34.sp
    val mobileFontFirstSyncTitle = 30.sp
    val mobileFontIntroTitle = 26.sp
    val mobileFontBody = 16.sp
    const val opacityDimmed = 0.5f
    const val opacityPlanned = 0.72f
}
