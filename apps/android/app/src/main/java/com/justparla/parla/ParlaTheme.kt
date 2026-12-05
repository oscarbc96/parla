package com.justparla.parla

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val BrandBackgroundLight = Color(0xFFF8F7F5)
private val BrandBackgroundDark = Color(0xFF121215)

private val LightColors = lightColorScheme(
    primary = Color(0xFFFD3459),
    background = BrandBackgroundLight,
    surface = BrandBackgroundLight,
    onBackground = Color(0xFF211E4C),
    onSurface = Color(0xFF211E4C),
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFFFD2E57),
    background = BrandBackgroundDark,
    surface = BrandBackgroundDark,
    onBackground = Color(0xFFF4F2EF),
    onSurface = Color(0xFFF4F2EF),
)

@Composable
internal fun ParlaTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    MaterialTheme(
        colorScheme = if (darkTheme) DarkColors else LightColors,
        content = content,
    )
}
