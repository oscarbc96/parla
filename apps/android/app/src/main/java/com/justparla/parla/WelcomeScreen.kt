package com.justparla.parla

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import com.justparla.parla.core.WelcomeFeature
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens

/**
 * First screen (board AndroidWelcome): the logo, the promise, three reasons
 * and the way in. It scrolls only when the content is taller than the screen.
 */
@Composable
internal fun WelcomeScreen(
    strings: Strings,
    features: List<WelcomeFeature>,
    onStart: () -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            .safeDrawingPadding(),
    ) {
        val minHeight = maxHeight
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .heightIn(min = minHeight)
                .padding(
                    top = ParlaTokens.mobileAndroidWelcomeTopPadding,
                    start = ParlaTokens.mobileWelcomeSidePadding,
                    end = ParlaTokens.mobileWelcomeSidePadding,
                    bottom = ParlaTokens.mobileWelcomeBottomPadding,
                ),
            verticalArrangement = Arrangement.SpaceBetween,
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.mobileWelcomeGap)) {
                Image(
                    painter = painterResource(R.drawable.parla_logo),
                    contentDescription = null,
                    modifier = Modifier.size(ParlaTokens.mobileWelcomeLogo),
                )
                Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4)) {
                    Text(
                        text = strings("mobile-welcome-title"),
                        color = colors.textDefault,
                        fontSize = ParlaTokens.mobileAndroidFontSizeTitle,
                        lineHeight = ParlaTokens.mobileAndroidFontSizeTitleLine,
                        fontWeight = FontWeight.Normal,
                        modifier = Modifier.semantics { heading() },
                    )
                    Text(
                        text = strings("mobile-welcome-subtitle"),
                        color = colors.textMuted,
                        fontSize = ParlaTokens.mobileFontBody,
                    )
                }
                Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space6)) {
                    features.forEach { FeatureRow(it) }
                }
            }
            Column(
                modifier = Modifier.padding(top = ParlaTokens.space8),
                verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
            ) {
                Button(
                    onClick = onStart,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = ParlaTokens.mobileButtonHeight),
                    shape = RoundedCornerShape(ParlaTokens.mobileButtonRadius),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.accentDefault,
                        contentColor = colors.accentText,
                    ),
                ) {
                    Text(
                        text = strings("onboarding-get-started"),
                        fontSize = ParlaTokens.mobileFontBody,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                Text(
                    text = strings("onboarding-footer"),
                    color = colors.textSubtle,
                    fontSize = ParlaTokens.fontSizeXs,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

@Composable
private fun FeatureRow(feature: WelcomeFeature) {
    val colors = ParlaThemeTokens.colors
    Row(
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space6),
        modifier = Modifier.semantics(mergeDescendants = true) {},
    ) {
        Column(
            modifier = Modifier
                .size(ParlaTokens.mobileWelcomeFeatureTile)
                .background(colors.signalSoft, RoundedCornerShape(ParlaTokens.radiusLg)),
            verticalArrangement = Arrangement.Center,
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            // Decorative: the row's title and body say it.
            Icon(
                imageVector = WelcomeGlyph.forIcon(feature.icon).vector(),
                contentDescription = null,
                tint = colors.signalText,
                modifier = Modifier.size(ParlaTokens.space8),
            )
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space2),
        ) {
            Text(
                text = feature.title,
                color = colors.textDefault,
                fontSize = ParlaTokens.mobileFontBody,
                fontWeight = FontWeight.SemiBold,
            )
            // Wraps to as many lines as it needs; never cut with an ellipsis.
            Text(
                text = feature.body,
                color = colors.textMuted,
                fontSize = ParlaTokens.fontSizeMd,
            )
        }
    }
}
