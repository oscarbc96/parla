package com.justparla.parla.firstsync

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import com.justparla.parla.Strings
import com.justparla.parla.core.FirstSyncListView
import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SyncStepKind
import com.justparla.parla.core.SyncStepState
import com.justparla.parla.core.SyncStepView
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens

/**
 * First sync (board AndroidFirstSync): title, body, the core's progress and
 * the step list. Every text comes from the core; steps differ by shape
 * (empty ring, ring with dot, tick) as well as colour.
 */
@Composable
internal fun FirstSyncScreen(
    strings: Strings,
    providerName: String,
    state: FirstSyncState,
    list: FirstSyncListView?,
    onRetry: () -> Unit,
    onSignInAgain: () -> Unit,
    onOpen: () -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            .safeDrawingPadding()
            .verticalScroll(rememberScrollState())
            .padding(ParlaTokens.mobileCardMargin),
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space6),
    ) {
        state.view?.let { SyncBody(strings, it, list) }
        state.failure?.let { Failure(strings, providerName, it, onRetry, onSignInAgain) }
        Text(text = strings("mobile-first-sync-note"), color = colors.textSubtle, fontSize = ParlaTokens.fontSizeSm)
        // Home opens this workspace and its setup starts again there; others still
        // waiting are set up when they are opened. After a failure with a button of
        // its own, this one is not the filled one.
        val failureHasButton = state.failure?.let { it.expired || it.canRetry } == true
        ActionButton(strings("mobile-first-sync-open"), onOpen, filled = !failureHasButton)
    }
}

@Composable
private fun SyncBody(strings: Strings, view: FirstSyncView, list: FirstSyncListView?) {
    val colors = ParlaThemeTokens.colors
    Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space6)) {
        Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4)) {
            Text(
                text = view.title,
                color = colors.textDefault,
                fontSize = ParlaTokens.fontSize3xl,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.semantics { heading() },
            )
            Text(text = view.body, color = colors.textMuted, fontSize = ParlaTokens.mobileFontBody)
        }
        Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space3)) {
            LinearProgressIndicator(
                progress = { view.percent.toInt().coerceIn(0, 100) / 100f },
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = ParlaTokens.space4),
                color = colors.accentDefault,
                trackColor = colors.bgSunken,
                gapSize = ParlaTokens.space0,
                drawStopIndicator = {},
            )
            Text(text = view.percentText, color = colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
        }
        Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5)) {
            val keystore = strings("mobile-first-sync-store-android")
            view.steps.forEach { StepRow(it, stepDetail(it, keystore)) }
        }
        if (list != null && list.others.isNotEmpty()) OtherWorkspaces(list)
    }
}

/** The other workspaces of the list, each waiting, in progress or done, as the core words it. */
@Composable
private fun OtherWorkspaces(list: FirstSyncListView) {
    val colors = ParlaThemeTokens.colors
    Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4)) {
        Text(text = list.nextText, color = colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
        list.others.forEach { row ->
            Row(
                horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth().semantics(mergeDescendants = true) { stateDescription = row.statusText },
            ) {
                Text(
                    text = row.name,
                    color = if (row.done) colors.textDefault else colors.textMuted,
                    fontSize = ParlaTokens.mobileFontBody,
                    modifier = Modifier.weight(1f),
                )
                Text(text = row.statusText, color = colors.textSubtle, fontSize = ParlaTokens.fontSizeSm)
            }
        }
    }
}

@Composable
private fun StepRow(step: SyncStepView, detail: String) {
    val colors = ParlaThemeTokens.colors
    val stateText = step.stateText
    Row(
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().semantics(mergeDescendants = true) { stateDescription = stateText },
    ) {
        StepMark(step.state)
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = step.label,
                color = if (step.state == SyncStepState.TODO) colors.textMuted else colors.textDefault,
                fontSize = ParlaTokens.mobileFontBody,
                fontWeight = if (step.state == SyncStepState.NOW) FontWeight.SemiBold else FontWeight.Normal,
            )
            if (detail.isNotEmpty()) {
                Text(text = detail, color = colors.textSubtle, fontSize = ParlaTokens.fontSizeSm)
            }
        }
    }
}

/** The core's detail, except the opened store's: Android keeps keys in the Keystore, not a keychain. */
internal fun stepDetail(step: SyncStepView, keystore: String): String =
    if (step.kind == SyncStepKind.STORE && step.state == SyncStepState.DONE) keystore else step.detail

/** Todo: empty ring. Now: ring with a dot. Done: filled disc with a tick. */
@Composable
private fun StepMark(state: SyncStepState) {
    val colors = ParlaThemeTokens.colors
    val size = ParlaTokens.mobileStepCircle
    when (state) {
        SyncStepState.TODO -> Box(
            Modifier.size(size).border(ParlaTokens.mobileBorderWidth, colors.borderStrong, CircleShape),
        )
        SyncStepState.NOW -> Box(
            Modifier.size(size).border(ParlaTokens.mobileCardRing, colors.accentDefault, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Box(Modifier.size(ParlaTokens.space4).background(colors.accentDefault, CircleShape))
        }
        SyncStepState.DONE -> Box(
            Modifier.size(size).background(colors.statusSuccess, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            // Decorative: the row's text says what is done.
            Icon(
                imageVector = Icons.Filled.Check,
                contentDescription = null,
                tint = colors.textOnAccent,
                modifier = Modifier.size(ParlaTokens.space6),
            )
        }
    }
}

@Composable
private fun Failure(
    strings: Strings,
    providerName: String,
    failure: SessionFailure,
    onRetry: () -> Unit,
    onSignInAgain: () -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.statusDangerSoft, RoundedCornerShape(ParlaTokens.radiusXl))
            .padding(ParlaTokens.mobileCardPadding)
            .semantics { liveRegion = LiveRegionMode.Assertive },
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        Text(text = failure.text, color = colors.statusDangerText, fontSize = ParlaTokens.mobileFontBody)
        if (failure.expired) {
            ActionButton(strings("sign-in-title", mapOf("provider" to providerName)), onSignInAgain)
        } else if (failure.canRetry) {
            ActionButton(strings("mobile-signin-retry"), onRetry)
        }
    }
}

@Composable
private fun ActionButton(text: String, onClick: () -> Unit, filled: Boolean = true) {
    val colors = ParlaThemeTokens.colors
    val modifier = Modifier.fillMaxWidth().heightIn(min = ParlaTokens.mobileButtonHeight)
    val shape = RoundedCornerShape(ParlaTokens.mobileButtonRadius)
    val label: @Composable RowScope.() -> Unit = {
        Text(text = text, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.SemiBold)
    }
    if (!filled) {
        OutlinedButton(onClick = onClick, modifier = modifier, shape = shape, content = label)
        return
    }
    Button(
        onClick = onClick,
        modifier = modifier,
        shape = shape,
        colors = ButtonDefaults.buttonColors(containerColor = colors.accentDefault, contentColor = colors.accentText),
        content = label,
    )
}
