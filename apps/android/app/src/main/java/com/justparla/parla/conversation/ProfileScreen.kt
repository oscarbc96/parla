package com.justparla.parla.conversation

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import com.justparla.parla.Strings
import com.justparla.parla.core.PresenceKind
import com.justparla.parla.core.ProfileTop
import com.justparla.parla.core.ProfileView
import com.justparla.parla.core.RunTarget
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens

// The two button labels live here, in one place. They come from the core's view once the
// shared bridge carries them (`ProfileTop::Failed.retry_label`, `ProfileView.message_label`);
// until then they use ids that already exist.
private fun retryLabel(strings: Strings): String = strings("mobile-signin-retry")

private fun messageLabel(strings: Strings, view: ProfileView): String =
    strings("mobile-timeline-action-conversation", mapOf("name" to view.name))

/**
 * A person's profile, over the conversation or thread it was opened from: a header with Back,
 * then everything the core gives (names, presence, status, local time, fields) and a Message
 * button when the core offers one. Every text came from the core.
 */
@Composable
internal fun ProfileScreen(strings: Strings, controller: ProfileController, onBack: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            // Swallows every touch in every state: taps and drags never reach the layers under.
            .pointerInput(Unit) {}
            .safeDrawingPadding(),
    ) {
        val view = controller.view
        Header(strings, view?.name.orEmpty(), onBack)
        when {
            view == null -> Loading(strings)
            view.top is ProfileTop.Failed -> Failed(strings, (view.top as ProfileTop.Failed).line, controller::retry)
            view.top == ProfileTop.Loading -> Loading(strings)
            else -> ProfileBody(strings, controller, view)
        }
    }
}

@Composable
private fun Loading(strings: Strings) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Spinner(strings("mobile-home-loading"))
    }
}

@Composable
private fun Failed(strings: Strings, line: String, onRetry: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(ParlaTokens.mobileCardMargin)
            .semantics { liveRegion = LiveRegionMode.Polite },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4, Alignment.CenterVertically),
    ) {
        Text(line, color = colors.textDefault, fontSize = ParlaTokens.mobileFontBody)
        ActionButton(retryLabel(strings), onRetry)
    }
}

@Composable
private fun ProfileBody(strings: Strings, controller: ProfileController, view: ProfileView) {
    val colors = ParlaThemeTokens.colors
    val context = LocalContext.current
    val onTap = remember(controller, context) {
        { target: RunTarget -> controller.tap(target) { url -> openInBrowser(context, url) } }
    }
    CompositionLocalProvider(LocalRunTap provides onTap) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(ParlaTokens.mobileCardMargin),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
        ) {
            Identity(view)
            view.localTimeLabel?.let { Line(it) }
            view.inLiveCallLabel?.let { Line(it) }
            view.deactivatedLabel?.let { Text(it, color = colors.statusDanger, fontSize = ParlaTokens.fontSizeMd, fontWeight = FontWeight.SemiBold) }
            view.fields.forEach { field ->
                Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space1)) {
                    Text(field.label, color = colors.textMuted, fontSize = ParlaTokens.fontSizeSm, fontWeight = FontWeight.SemiBold)
                    RunsText(field.value, colors.textDefault)
                }
            }
            if (view.canMessage) {
                if (controller.messaging) {
                    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                        Spinner(strings("mobile-home-loading"))
                    }
                } else {
                    ActionButton(messageLabel(strings, view), controller::message)
                }
            }
            // The core's error for the last Message, or its refusal text; not while a Message is under way.
            (if (controller.messaging) null else controller.rejected ?: view.messageError)?.let {
                Text(
                    it,
                    color = colors.statusDanger,
                    fontSize = ParlaTokens.fontSizeMd,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }
}

/**
 * Avatar initials, names, title, pronouns, presence and status text: one node for a screen
 * reader, read as the core's `accessibilityLabel`. The status end ("until ...") and the custom
 * fields are their own nodes outside it.
 */
@Composable
private fun Identity(view: ProfileView) {
    val colors = ParlaThemeTokens.colors
    Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space1)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .semantics(mergeDescendants = true) { contentDescription = view.accessibilityLabel },
            horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(ParlaTokens.space12)
                    .background(colors.accentSoft, RoundedCornerShape(ParlaTokens.radiusAvatar)),
                contentAlignment = Alignment.Center,
            ) {
                Text(view.avatar, color = colors.accentSoftText, fontSize = ParlaTokens.fontSize2xl, fontWeight = FontWeight.SemiBold)
            }
            Column(verticalArrangement = Arrangement.spacedBy(ParlaTokens.space1)) {
                Text(view.name, color = colors.textDefault, fontSize = ParlaTokens.fontSize2xl, fontWeight = FontWeight.SemiBold)
                view.secondaryName?.let { Line(it) }
                view.title?.let { Line(it) }
                view.pronouns?.let { Line(it) }
                Row(horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space3), verticalAlignment = Alignment.CenterVertically) {
                    PresenceShape(view.presence.kind)
                    Text(view.presence.label, color = colors.textDefault, fontSize = ParlaTokens.fontSizeMd)
                }
                view.status?.let { status ->
                    val line = listOfNotNull(status.emoji, status.text.ifBlank { null }).joinToString(" ")
                    if (line.isNotEmpty()) Line(line)
                }
            }
        }
        // Outside the merged block, as its own node.
        view.status?.untilLabel?.takeIf { it.isNotEmpty() }?.let { Line(it) }
    }
}

@Composable
private fun Line(text: String) {
    Text(text, color = ParlaThemeTokens.colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
}

/** Presence as a shape, so colour is never the only cue: filled dot, ring, square, dash. */
@Composable
private fun PresenceShape(kind: PresenceKind) {
    val colors = ParlaThemeTokens.colors
    val base = Modifier.size(ParlaTokens.space4)
    when (kind) {
        PresenceKind.ACTIVE -> Box(base.background(colors.presenceActive, CircleShape))
        PresenceKind.AWAY -> Box(base.border(ParlaTokens.mobileCardRing, colors.presenceAway, CircleShape))
        PresenceKind.DND -> Box(base.background(colors.presenceDnd, RoundedCornerShape(ParlaTokens.radiusXs)))
        PresenceKind.OFFLINE -> Box(base.border(ParlaTokens.mobileCardRing, colors.textSubtle, RoundedCornerShape(ParlaTokens.radiusXs)))
        PresenceKind.UNKNOWN -> Box(Modifier.size(width = ParlaTokens.space4, height = ParlaTokens.space1).background(colors.textSubtle))
    }
}

@Composable
private fun ActionButton(label: String, onClick: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Button(
        onClick = onClick,
        modifier = Modifier.heightIn(min = ParlaTokens.mobileTapTarget),
        shape = RoundedCornerShape(ParlaTokens.mobileButtonRadius),
        colors = ButtonDefaults.buttonColors(containerColor = colors.accentDefault, contentColor = colors.accentText),
    ) {
        Text(label, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.SemiBold)
    }
}
