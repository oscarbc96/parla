package com.justparla.parla.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf

/** The picked themes' colours over the generated tokens, by token name. */
internal object ThemeOverrides {
    var light by mutableStateOf<Map<String, UInt>>(emptyMap())
    var dark by mutableStateOf<Map<String, UInt>>(emptyMap())
}

/** The full Parla palette for screens that need more than Material roles. */
internal val LocalParlaColors = staticCompositionLocalOf { ParlaLight }

/** Read the full palette (signal, sunken, sidebar, status...) inside a [ParlaTheme]. */
internal object ParlaThemeTokens {
    val colors: ParlaColors
        @Composable
        @ReadOnlyComposable
        get() = LocalParlaColors.current
}

private fun ParlaColors.lightScheme(): ColorScheme = lightColorScheme(
    primary = accentDefault,
    onPrimary = accentText,
    primaryContainer = accentSoft,
    onPrimaryContainer = accentSoftText,
    secondary = signalDefault,
    secondaryContainer = signalSoft,
    onSecondaryContainer = signalText,
    background = bgApp,
    onBackground = textDefault,
    surface = bgSurface,
    onSurface = textDefault,
    surfaceVariant = bgSunken,
    onSurfaceVariant = textMuted,
    surfaceContainer = bgRaised,
    surfaceContainerHigh = bgHover,
    surfaceContainerHighest = bgActive,
    outline = borderControl,
    outlineVariant = borderDefault,
    error = statusDanger,
    errorContainer = statusDangerSoft,
    onErrorContainer = statusDangerText,
    inverseSurface = textDefault,
    inverseOnSurface = textInverse,
    scrim = bgOverlay,
)

private fun ParlaColors.darkScheme(): ColorScheme = darkColorScheme(
    primary = accentDefault,
    onPrimary = accentText,
    primaryContainer = accentSoft,
    onPrimaryContainer = accentSoftText,
    secondary = signalDefault,
    secondaryContainer = signalSoft,
    onSecondaryContainer = signalText,
    background = bgApp,
    onBackground = textDefault,
    surface = bgSurface,
    onSurface = textDefault,
    surfaceVariant = bgSunken,
    onSurfaceVariant = textMuted,
    surfaceContainer = bgRaised,
    surfaceContainerHigh = bgHover,
    surfaceContainerHighest = bgActive,
    outline = borderControl,
    outlineVariant = borderDefault,
    error = statusDanger,
    errorContainer = statusDangerSoft,
    onErrorContainer = statusDangerText,
    inverseSurface = textDefault,
    inverseOnSurface = textInverse,
    scrim = bgOverlay,
)

@Composable
internal fun ParlaTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val overrides = if (darkTheme) ThemeOverrides.dark else ThemeOverrides.light
    val colors = remember(darkTheme, overrides) {
        (if (darkTheme) ParlaDark else ParlaLight).withOverrides(overrides)
    }
    CompositionLocalProvider(LocalParlaColors provides colors) {
        MaterialTheme(
            colorScheme = if (darkTheme) colors.darkScheme() else colors.lightScheme(),
            content = content,
        )
    }
}
