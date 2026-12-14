package com.justparla.parla

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.LargeTopAppBar
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import com.justparla.parla.core.SignInOption
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens

/** Second screen (board AndroidService): pick the service to sign in to first. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ServiceScreen(
    strings: Strings,
    selection: ServiceSelection,
    onSelect: (String) -> Unit,
    onBack: () -> Unit,
    onContinue: (SignInOption) -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    // Platform collapsing title: large while at the top, inline once the list scrolls.
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    // LargeTopAppBar swaps headlineMedium (expanded) for titleLarge (collapsed);
    // both sizes come from the tokens.
    val typography = MaterialTheme.typography.let {
        it.copy(
            headlineMedium = it.headlineMedium.copy(fontSize = ParlaTokens.fontSizeTitle),
            titleLarge = it.titleLarge.copy(fontSize = ParlaTokens.fontSize2xl),
        )
    }
    Scaffold(
        modifier = Modifier.nestedScroll(scrollBehavior.nestedScrollConnection),
        containerColor = colors.bgApp,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            // No divider: the bar sits on the app ground and never changes colour.
            MaterialTheme(typography = typography) {
                LargeTopAppBar(
                    title = {
                        Text(
                            text = strings("onboarding-provider-title"),
                            color = colors.textDefault,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.semantics { heading() },
                        )
                    },
                    navigationIcon = {
                        // IconButton is 48dp, the minimum touch target. System back
                        // and predictive back go through the same BackHandler.
                        IconButton(onClick = onBack) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                                contentDescription = strings("onboarding-back"),
                                tint = colors.textDefault,
                            )
                        }
                    },
                    colors = TopAppBarDefaults.topAppBarColors(
                        containerColor = colors.bgApp,
                        scrolledContainerColor = colors.bgApp,
                        titleContentColor = colors.textDefault,
                    ),
                    scrollBehavior = scrollBehavior,
                )
            }
        },
        bottomBar = {
            // Opaque on the app ground, so cards never show behind it.
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.bgApp)
                    .windowInsetsPadding(
                        WindowInsets.safeDrawing.only(
                            WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal,
                        ),
                    )
                    .padding(
                        horizontal = ParlaTokens.mobileCardMargin,
                        vertical = ParlaTokens.space5,
                    ),
                verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
            ) {
                val chosen = selection.selected
                Button(
                    onClick = { chosen?.let(onContinue) },
                    enabled = chosen != null,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = ParlaTokens.mobileButtonHeight),
                    shape = RoundedCornerShape(ParlaTokens.mobileButtonRadius),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.accentDefault,
                        contentColor = colors.accentText,
                        disabledContainerColor = colors.accentDefault.copy(alpha = ParlaTokens.opacityDimmed),
                        disabledContentColor = colors.accentText.copy(alpha = ParlaTokens.opacityDimmed),
                    ),
                ) {
                    Text(
                        text = chosen?.let { strings("onboarding-continue", mapOf("provider" to it.name)) }
                            ?: strings("mobile-continue"),
                        fontSize = ParlaTokens.mobileFontBody,
                        fontWeight = FontWeight.SemiBold,
                        textAlign = TextAlign.Center,
                    )
                }
                Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space2)) {
                    Text(
                        text = strings("onboarding-provider-later"),
                        color = colors.textSubtle,
                        fontSize = ParlaTokens.fontSizeSm,
                    )
                    Text(
                        text = strings("onboarding-provider-footer"),
                        color = colors.textSubtle,
                        fontSize = ParlaTokens.fontSizeSm,
                    )
                }
            }
        },
    ) { inner ->
        // Scrolls only when the cards are taller than the room; no overscroll
        // effect either way (see ParlaApp).
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(inner)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
                .verticalScroll(rememberScrollState())
                .padding(bottom = ParlaTokens.space6),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space6),
        ) {
            // The intro is the first scroll item, under the collapsing title.
            Text(
                text = strings("onboarding-provider-body"),
                color = colors.textMuted,
                fontSize = ParlaTokens.fontSizeSm,
                modifier = Modifier.padding(horizontal = ParlaTokens.mobileCardMargin),
            )
            Column(
                modifier = Modifier
                    .padding(horizontal = ParlaTokens.mobileCardMargin)
                    .selectableGroup(),
                verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
            ) {
                selection.available.forEach { card ->
                    AvailableCard(strings, card, selection.isSelected(card)) { onSelect(card.id) }
                }
            }
            if (selection.planned.isNotEmpty()) {
                Text(
                    text = strings("mobile-service-planned"),
                    color = colors.textSubtle,
                    fontSize = ParlaTokens.fontSizeSm,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier
                        .padding(horizontal = ParlaTokens.mobileCardMargin)
                        .semantics { heading() },
                )
                Column {
                    selection.planned.forEach { PlannedRow(strings, it) }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AvailableCard(
    strings: Strings,
    card: SignInOption,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    val shape = RoundedCornerShape(ParlaTokens.radiusXl)
    Row(
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space6),
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.bgSurface, shape)
            .then(
                if (selected) Modifier.border(ParlaTokens.mobileCardRing, colors.accentDefault, shape)
                else Modifier,
            )
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick)
            .padding(ParlaTokens.mobileCardPadding),
    ) {
        InitialsTile(card.initials, ParlaTokens.mobileProviderTile, ParlaTokens.fontSizeXl)
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space3),
        ) {
            Text(
                text = card.name,
                color = colors.textDefault,
                fontSize = ParlaTokens.fontSizeXl,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = card.description,
                color = colors.textMuted,
                fontSize = ParlaTokens.fontSizeMd,
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space3),
                verticalArrangement = Arrangement.spacedBy(ParlaTokens.space3),
            ) {
                Chip(
                    text = strings("onboarding-provider-available"),
                    background = colors.statusSuccessSoft,
                    foreground = colors.statusSuccess,
                )
                card.capabilities.forEach {
                    Chip(text = it, background = colors.bgSunken, foreground = colors.textMuted)
                }
            }
        }
    }
}

/** A roadmap service: dimmed, informational, never selectable. */
@Composable
private fun PlannedRow(strings: Strings, card: SignInOption) {
    val colors = ParlaThemeTokens.colors
    val hint = strings("mobile-service-planned-hint")
    Row(
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space6),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .alpha(ParlaTokens.opacityDimmed)
            .semantics(mergeDescendants = true) { stateDescription = hint }
            .padding(
                horizontal = ParlaTokens.space7,
                vertical = ParlaTokens.mobileAndroidPlannedPaddingY,
            ),
    ) {
        InitialsTile(card.initials, ParlaTokens.mobileAndroidPlannedTile, ParlaTokens.fontSizeMd)
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space1),
        ) {
            Text(
                text = card.name,
                color = colors.textDefault,
                fontSize = ParlaTokens.mobileFontBody,
                fontWeight = FontWeight.Medium,
            )
            Text(
                text = card.description,
                color = colors.textSubtle,
                fontSize = ParlaTokens.fontSizeSm,
            )
        }
    }
}

@Composable
private fun InitialsTile(
    initials: String,
    side: Dp,
    size: TextUnit,
) {
    val colors = ParlaThemeTokens.colors
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .size(side)
            .background(colors.bgSunken, RoundedCornerShape(ParlaTokens.radiusLg)),
    ) {
        // Decorative: the name next to it says it.
        Text(
            text = initials,
            color = colors.textMuted,
            fontSize = size,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clearAndSetSemantics {},
        )
    }
}

@Composable
private fun Chip(text: String, background: Color, foreground: Color) {
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .heightIn(min = ParlaTokens.mobileChipHeight)
            .background(background, RoundedCornerShape(ParlaTokens.radiusFull))
            .padding(horizontal = ParlaTokens.space4),
    ) {
        Text(
            text = text,
            color = foreground,
            fontSize = ParlaTokens.fontSizeXs,
            fontWeight = FontWeight.Medium,
        )
    }
}
