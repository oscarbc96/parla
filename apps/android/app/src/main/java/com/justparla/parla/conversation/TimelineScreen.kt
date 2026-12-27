package com.justparla.parla.conversation

import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import com.justparla.parla.Strings
import com.justparla.parla.core.Delivery
import com.justparla.parla.core.MessageRow
import com.justparla.parla.core.RunBlock
import com.justparla.parla.core.RunBlockKind
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.TextRun
import com.justparla.parla.core.ThreadSummaryView
import com.justparla.parla.core.TimelineItem
import com.justparla.parla.core.TimelineItemKind
import com.justparla.parla.core.TimelineView
import com.justparla.parla.core.TopEdgeView
import com.justparla.parla.theme.ParlaColors
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens
import com.justparla.parla.theme.personFill
import kotlinx.coroutines.flow.distinctUntilChanged

/** A tap on a run with a target; provided by the open conversation, so no row threads it. */
internal val LocalRunTap = staticCompositionLocalOf<(RunTarget) -> Unit> { {} }

/** A tap on a message's "N replies" row (given its thread root); null where the row is not a link, as in a thread. */
internal val LocalThreadOpen = staticCompositionLocalOf<((String) -> Unit)?> { null }

internal fun openInBrowser(context: android.content.Context, url: String) {
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
    } catch (_: ActivityNotFoundException) {
        // No app handles it: nothing to show.
    } catch (_: SecurityException) {
        // The system refused it: nothing to show.
    }
}

/** One line of the list, newest first (the list is drawn reversed, newest at the bottom). */
private sealed interface Entry {
    val key: String
    data class Top(val edge: TopEdgeView) : Entry { override val key = "top" }
    data class Item(val item: TimelineItem) : Entry { override val key = item.key }
}

/**
 * The conversation: a header with Back, the core's timeline exactly as given, newest at the
 * bottom, and the composer. Every text came from the core.
 */
@Composable
internal fun TimelineScreen(strings: Strings, controller: TimelineController, onBack: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            .safeDrawingPadding(),
    ) {
        val view = controller.view
        // A conversation with no sidebar row has no title yet: the core's, once the view has it.
        val title = controller.title.ifBlank { (view?.top as? TopEdgeView.Intro)?.title.orEmpty() }
        Header(strings, title, onBack)
        if (view == null) {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                Spinner(strings("mobile-home-loading"))
            }
        } else {
            Box(Modifier.weight(1f).fillMaxWidth()) { Body(strings, controller, view) }
        }
        Composer(strings, controller.composer, controller::send)
    }
}

@Composable
internal fun Header(strings: Strings, title: String, onBack: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.space11)
            .padding(end = ParlaTokens.mobileCardMargin),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = onBack) {
            Icon(
                imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                contentDescription = strings("onboarding-back"),
                tint = colors.textDefault,
            )
        }
        Text(
            text = title,
            color = colors.textDefault,
            fontSize = ParlaTokens.fontSizeXl,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).then(if (title.isBlank()) Modifier.clearAndSetSemantics {} else Modifier.semantics { heading() }),
        )
    }
}

@Composable
private fun Body(strings: Strings, controller: TimelineController, view: TimelineView) {
    if (view.items.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            TopEdge(strings, view.top, controller::retry, controller::loadOlder, auto = false)
        }
        return
    }
    val entries = remember(view) {
        view.items.asReversed().map<TimelineItem, Entry> { Entry.Item(it) } + Entry.Top(view.top)
    }
    val listState = rememberLazyListState()
    val shownController = rememberUpdatedState(controller)
    val tracker = remember { BottomTracker() }
    val context = LocalContext.current
    val onTap = remember(controller, context) {
        { target: RunTarget -> controller.tap(target) { url -> openInBrowser(context, url) } }
    }
    val onThread = remember(controller) { { root: String -> controller.openThread(root) } }
    // Read while composing, before the insert shifts the list: was the user at the bottom?
    val follow = remember(view) { tracker.onView() }
    // Index 0 is the newest message (reverse layout): the bottom is where it is fully in view.
    LaunchedEffect(listState) {
        snapshotFlow { listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0 }
            .distinctUntilChanged()
            .collect { at -> tracker.report(at)?.let { shownController.value.atBottom(it) } }
    }
    // One scroll per update: the core's jump to a message (once per seq, the row's key is the
    // core's) wins; otherwise a new message at index 0 stays in view when the user was at the bottom.
    LaunchedEffect(view) {
        val key = controller.scrollTarget(view.scrollTo)
        val jump = key?.let { k -> entries.indexOfFirst { it.key == k } }
        try {
            listState.perform(scrollPlan(follow, jump))
        } finally {
            tracker.settled()
        }
    }
    // The user's own send: show it, even when they had scrolled up.
    LaunchedEffect(controller.sendCount) {
        if (controller.sendCount > 0) listState.scrollToItem(0)
    }
    // The automatic load asks once per page of rows, so a failing page is not asked again in a loop.
    var requestedAt by remember { mutableIntStateOf(-1) }
    CompositionLocalProvider(LocalRunTap provides onTap, LocalThreadOpen provides onThread) {
        LazyColumn(state = listState, reverseLayout = true, modifier = Modifier.fillMaxSize()) {
            items(entries, key = { it.key }, contentType = { it::class }) { entry ->
                when (entry) {
                    is Entry.Top -> TopEdge(
                        strings, entry.edge, controller::retry, controller::loadOlder,
                        auto = requestedAt != view.items.size,
                        onAuto = { requestedAt = view.items.size },
                    )
                    is Entry.Item -> when (val kind = entry.item.kind) {
                        is TimelineItemKind.Day -> DayDivider(kind.label)
                        is TimelineItemKind.New -> NewMarker(kind.text)
                        is TimelineItemKind.Message -> MessageItem(strings, kind.row, controller.composer)
                    }
                }
            }
        }
    }
}

@Composable
internal fun Spinner(label: String) {
    CircularProgressIndicator(
        color = ParlaThemeTokens.colors.accentDefault,
        modifier = Modifier.semantics {
            contentDescription = label
            liveRegion = LiveRegionMode.Polite
        },
    )
}

/** One composable per case of the core's top edge. */
@Composable
internal fun TopEdge(
    strings: Strings,
    edge: TopEdgeView,
    onRetry: () -> Unit,
    onLoadOlder: () -> Unit,
    auto: Boolean,
    onAuto: () -> Unit = {},
) {
    val colors = ParlaThemeTokens.colors
    when (edge) {
        TopEdgeView.None -> Unit
        is TopEdgeView.Loading -> Column(
            modifier = Modifier.fillMaxWidth().padding(ParlaTokens.mobileCardMargin),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
        ) {
            // The spinner is decoration; the text below is the one announcement.
            CircularProgressIndicator(color = colors.accentDefault)
            Text(
                edge.text,
                color = colors.textMuted,
                fontSize = ParlaTokens.fontSizeMd,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        is TopEdgeView.Failed -> Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(ParlaTokens.mobileCardMargin)
                .semantics { liveRegion = LiveRegionMode.Polite },
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
        ) {
            Text(edge.title, color = colors.textDefault, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.SemiBold)
            Text(edge.hint, color = colors.textMuted, fontSize = ParlaTokens.fontSizeMd)
            if (edge.retry.isNotEmpty()) {
                Button(
                    onClick = onRetry,
                    modifier = Modifier.heightIn(min = ParlaTokens.mobileTapTarget),
                    shape = RoundedCornerShape(ParlaTokens.mobileButtonRadius),
                    colors = ButtonDefaults.buttonColors(containerColor = colors.accentDefault, contentColor = colors.accentText),
                ) {
                    Text(edge.retry, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.SemiBold)
                }
            }
        }
        is TopEdgeView.Empty -> Text(
            text = edge.text,
            color = colors.textMuted,
            fontSize = ParlaTokens.mobileFontBody,
            modifier = Modifier.padding(ParlaTokens.mobileCardMargin),
        )
        TopEdgeView.LoadOlder -> {
            // Seen on screen: ask for the older page (once per page), and keep a button for TalkBack.
            if (auto) LaunchedEffect(Unit) { onAuto(); onLoadOlder() }
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                TextButton(
                    onClick = onLoadOlder,
                    modifier = Modifier.heightIn(min = ParlaTokens.mobileTapTarget),
                ) {
                    Text(strings("mobile-timeline-load-older"), color = colors.textLink, fontSize = ParlaTokens.fontSizeMd)
                }
            }
        }
        TopEdgeView.LoadingOlder -> Box(
            Modifier.fillMaxWidth().heightIn(min = ParlaTokens.mobileTapTarget),
            contentAlignment = Alignment.Center,
        ) { Spinner(strings("mobile-home-loading")) }
        is TopEdgeView.Intro -> Column(
            Modifier.fillMaxWidth().padding(ParlaTokens.mobileCardMargin),
            verticalArrangement = Arrangement.spacedBy(ParlaTokens.space2),
        ) {
            Text(edge.title, color = colors.textDefault, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.Bold, modifier = Modifier.semantics { heading() })
            Text(edge.line, color = colors.textMuted, fontSize = ParlaTokens.fontSizeSm)
        }
    }
}

@Composable
internal fun DayDivider(label: String) {
    val colors = ParlaThemeTokens.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space4)
            .semantics(mergeDescendants = true) { heading() },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
    ) {
        HorizontalDivider(Modifier.weight(1f), color = colors.borderDefault)
        Text(label, color = colors.textMuted, fontSize = ParlaTokens.fontSizeXs, fontWeight = FontWeight.SemiBold)
        HorizontalDivider(Modifier.weight(1f), color = colors.borderDefault)
    }
}

@Composable
internal fun NewMarker(text: String) {
    val colors = ParlaThemeTokens.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space4)
            .clearAndSetSemantics { contentDescription = text },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
    ) {
        HorizontalDivider(Modifier.weight(1f), color = colors.signalDefault)
        Text(text, color = colors.signalText, fontSize = ParlaTokens.fontSizeXs, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
internal fun MessageItem(strings: Strings, row: MessageRow, composer: ComposerController) {
    Column {
        MessageBody(strings, row)
        val id = row.clientId
        if (id != null && row.delivery is Delivery.Failed) FailedActions(strings, id, composer)
    }
}

/** Retry and Discard for a send that failed; outside the row's merged description so TalkBack reaches them. */
@Composable
private fun FailedActions(strings: Strings, clientId: String, composer: ComposerController) {
    val colors = ParlaThemeTokens.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = ParlaTokens.mobileCardMargin + ParlaTokens.mobileTimelineAvatar + ParlaTokens.space5),
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space4),
    ) {
        TextButton(
            onClick = { composer.retrySend(clientId) },
            modifier = Modifier.heightIn(min = ParlaTokens.mobileTapTarget).testTag("mobile-composer-retry"),
        ) { Text(strings("mobile-composer-retry"), color = colors.textLink, fontSize = ParlaTokens.fontSizeMd) }
        TextButton(
            onClick = { composer.discardSend(clientId) },
            modifier = Modifier.heightIn(min = ParlaTokens.mobileTapTarget).testTag("mobile-composer-discard"),
        ) { Text(strings("mobile-composer-discard"), color = colors.statusDanger, fontSize = ParlaTokens.fontSizeMd) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MessageBody(strings: Strings, row: MessageRow) {
    val colors = ParlaThemeTokens.colors
    val tap = LocalRunTap.current
    val openThread = LocalThreadOpen.current
    val actions = remember(row.blocks, row.thread, tap, openThread) {
        val runs = row.blocks.flatMap { blockRuns(it.kind) }.mapNotNull { run ->
            val label = run.actionLabel
            val target = run.target
            if (label == null || target == null) null
            else CustomAccessibilityAction(label) { tap(target); true }
        }
        // The "N replies" row opens the thread; the core's text names the action.
        val summary = row.thread
        if (summary != null && openThread != null) runs + CustomAccessibilityAction(summary.text) { openThread(summary.rootTs); true }
        else runs
    }
    val ground = when {
        row.mentionsMe -> colors.mentionRow
        row.broadcast -> colors.bgBroadcast
        else -> Color.Transparent
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(ground)
            .padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space2)
            // The core's phrase is the whole description; the parts below are decoration.
            // Each tappable run is an action named by the core's text.
            .clearAndSetSemantics {
                contentDescription = row.a11yName
                if (actions.isNotEmpty()) customActions = actions
            },
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        if (row.grouped) Spacer(Modifier.width(ParlaTokens.mobileTimelineAvatar)) else Avatar(row.author, row.initials)
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(ParlaTokens.space1)) {
            if (!row.grouped) {
                Row(horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space4), verticalAlignment = Alignment.Bottom) {
                    Text(row.author, color = colors.textDefault, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f, fill = false))
                    Text(row.timeText, color = colors.textSubtle, fontSize = ParlaTokens.fontSizeXs)
                }
            }
            row.broadcastContext?.let { Text(it.text, color = colors.textMuted, fontSize = ParlaTokens.fontSizeSm) }
            row.blocks.forEach { Block(it, muted = row.notice) }
            row.ephemeralText?.let { Text(it, color = colors.textMuted, fontSize = ParlaTokens.fontSizeSm, fontStyle = FontStyle.Italic) }
            DeliveryLine(strings, row.delivery)
            if (row.files.isNotEmpty() || row.reactions.isNotEmpty()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space3),
                    verticalArrangement = Arrangement.spacedBy(ParlaTokens.space3),
                ) {
                    // Each chip's spoken text is in the row's merged a11y_name (core).
                    row.files.forEach { f -> Chip(if (f.removed) f.kindLabel else f.a11yLabel) }
                    row.reactions.forEach { r -> Chip("${r.emoji} ${r.count}", selected = r.mine) }
                }
            }
            row.thread?.let { ThreadSummary(it, openThread) }
        }
    }
}

/** The "N replies" row: a tap target that opens the thread where the screen allows it. */
@Composable
private fun ThreadSummary(summary: ThreadSummaryView, open: ((String) -> Unit)?) {
    val colors = ParlaThemeTokens.colors
    Box(
        modifier = Modifier
            .then(if (open != null) Modifier.heightIn(min = ParlaTokens.mobileTapTarget).clickable { open(summary.rootTs) } else Modifier),
        contentAlignment = Alignment.CenterStart,
    ) {
        Text(summary.text, color = colors.textLink, fontSize = ParlaTokens.fontSizeSm, fontWeight = FontWeight.SemiBold)
    }
}

/**
 * The text field and the send button; the text, the hint and the rejection line are the core's.
 * [aboveField] is the thread's "also send" choice.
 */
@Composable
internal fun Composer(
    strings: Strings,
    composer: ComposerController,
    onSend: () -> Unit,
    aboveField: @Composable () -> Unit = {},
) {
    val colors = ParlaThemeTokens.colors
    val send = { if (composer.canSend) onSend() }
    Column(Modifier.fillMaxWidth().background(colors.bgSurface)) {
        HorizontalDivider(color = colors.borderDefault)
        aboveField()
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = ParlaTokens.space4, vertical = ParlaTokens.space2),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space2),
        ) {
            TextField(
                value = composer.text,
                onValueChange = composer::onTextChange,
                modifier = Modifier.weight(1f).testTag("mobile-composer-field"),
                placeholder = { Text(composer.placeholder, color = colors.textSubtle, fontSize = ParlaTokens.mobileFontBody) },
                textStyle = TextStyle(fontSize = ParlaTokens.mobileFontBody),
                maxLines = COMPOSER_MAX_LINES,
                shape = RoundedCornerShape(ParlaTokens.radiusXl),
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                readOnly = !composer.ready,
                colors = TextFieldDefaults.colors(
                    focusedTextColor = colors.textDefault,
                    unfocusedTextColor = colors.textDefault,
                    focusedContainerColor = colors.bgSunken,
                    unfocusedContainerColor = colors.bgSunken,
                    cursorColor = colors.accentDefault,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                ),
            )
            IconButton(
                onClick = { send() },
                enabled = composer.canSend,
                modifier = Modifier.size(ParlaTokens.mobileTapTarget).testTag("mobile-composer-send"),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.Send,
                    contentDescription = strings("mobile-composer-send"),
                    tint = if (composer.canSend) colors.accentDefault else colors.textSubtle,
                )
            }
        }
        // Always composed, so a repeated line is announced again; no height while empty.
        val line = composer.rejection ?: if (composer.sendFailed) strings("mobile-composer-send-failed") else ""
        Text(
            line,
            color = colors.statusDanger,
            fontSize = ParlaTokens.fontSizeSm,
            modifier = Modifier
                .then(
                    if (line.isEmpty()) Modifier
                    else Modifier.padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space2),
                )
                .semantics { liveRegion = LiveRegionMode.Assertive },
        )
    }
}

private const val COMPOSER_MAX_LINES = 5

@Composable
private fun Avatar(name: String, initials: String) {
    val colors = ParlaThemeTokens.colors
    Box(
        modifier = Modifier
            .size(ParlaTokens.mobileTimelineAvatar)
            .background(personFill(name), RoundedCornerShape(ParlaTokens.radiusAvatar)),
        contentAlignment = Alignment.Center,
    ) {
        Text(initials, color = colors.avatarText, fontSize = ParlaTokens.fontSizeMd, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun DeliveryLine(strings: Strings, delivery: Delivery) {
    val colors = ParlaThemeTokens.colors
    when (delivery) {
        Delivery.Sent -> Unit
        Delivery.Sending -> Text(strings("mobile-timeline-sending"), color = colors.textSubtle, fontSize = ParlaTokens.fontSizeXs)
        is Delivery.Failed -> Column {
            Text(delivery.text, color = colors.statusDanger, fontSize = ParlaTokens.fontSizeSm, fontWeight = FontWeight.SemiBold)
            delivery.note?.let { Text(it, color = colors.statusDanger, fontSize = ParlaTokens.fontSizeXs) }
        }
    }
}

@Composable
private fun Chip(text: String, selected: Boolean = false) {
    val colors = ParlaThemeTokens.colors
    Box(
        modifier = Modifier
            .heightIn(min = ParlaTokens.mobileChipHeight)
            .background(if (selected) colors.accentSoft else colors.bgSunken, RoundedCornerShape(ParlaTokens.radiusFull))
            .padding(horizontal = ParlaTokens.space4),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = if (selected) colors.accentSoftText else colors.textMuted, fontSize = ParlaTokens.fontSizeXs)
    }
}

/** One body block with the quotes and cards around it. */
@Composable
private fun Block(block: RunBlock, muted: Boolean) {
    val colors = ParlaThemeTokens.colors
    val quotes = block.quote.toInt()
    val cards = block.card.toInt()
    val bar = colors.borderStrong
    val barWidth = ParlaTokens.space2
    var modifier = Modifier.fillMaxWidth()
    if (cards > 0) modifier = modifier.background(colors.bgSunken, RoundedCornerShape(ParlaTokens.radiusMd)).padding(ParlaTokens.space4)
    if (quotes > 0) {
        modifier = modifier
            .drawBehind {
                repeat(quotes) { i ->
                    val x = (barWidth.toPx() * 2) * i + barWidth.toPx() / 2
                    drawLine(bar, Offset(x, 0f), Offset(x, size.height), strokeWidth = barWidth.toPx() / 2)
                }
            }
            .padding(start = barWidth * 2 * quotes)
    }
    Column(modifier) { BlockBody(block.kind, muted) }
}

@Composable
private fun BlockBody(kind: RunBlockKind, muted: Boolean) {
    val colors = ParlaThemeTokens.colors
    val base = if (muted) colors.textMuted else colors.textDefault
    when (kind) {
        is RunBlockKind.Text -> RunsText(kind.runs, base)
        is RunBlockKind.Heading -> RunsText(kind.runs, base, size = ParlaTokens.fontSizeXl, weight = FontWeight.Bold)
        is RunBlockKind.CardTitle -> RunsText(kind.runs, base, weight = FontWeight.SemiBold)
        is RunBlockKind.Context -> RunsText(kind.runs, colors.textMuted, size = ParlaTokens.fontSizeSm)
        is RunBlockKind.ListItem -> Row(Modifier.padding(start = ParlaTokens.space6 * kind.indent.toInt()), horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space3)) {
            Text(kind.marker, color = colors.textMuted, fontSize = ParlaTokens.mobileFontBody)
            RunsText(kind.runs, base)
        }
        is RunBlockKind.CheckItem -> Row(Modifier.padding(start = ParlaTokens.space6 * kind.indent.toInt()), horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space3)) {
            Text(if (kind.checked) "\u2611" else "\u2610", color = colors.textMuted, fontSize = ParlaTokens.mobileFontBody)
            RunsText(kind.runs, base)
        }
        is RunBlockKind.Code -> Text(
            text = kind.text,
            color = colors.codeText,
            fontFamily = FontFamily.Monospace,
            fontSize = ParlaTokens.fontSizeSm,
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.codeBg, RoundedCornerShape(ParlaTokens.radiusSm))
                .padding(ParlaTokens.space4),
        )
        RunBlockKind.Divider -> HorizontalDivider(color = colors.borderDefault)
        is RunBlockKind.Field -> Column {
            RunsText(kind.label, colors.textMuted, size = ParlaTokens.fontSizeSm, weight = FontWeight.SemiBold)
            RunsText(kind.value, base)
        }
        is RunBlockKind.TableRow -> Row(horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5)) {
            kind.cells.forEach { cell ->
                Box(Modifier.weight(1f)) { RunsText(cell, base, weight = if (kind.header) FontWeight.Bold else FontWeight.Normal) }
            }
        }
        is RunBlockKind.Image -> Chip(kind.label)
        is RunBlockKind.Call -> Chip(kind.label)
        is RunBlockKind.Fallback -> Text(kind.text, color = colors.textMuted, fontSize = ParlaTokens.mobileFontBody)
    }
}

@Composable
internal fun RunsText(
    runs: List<TextRun>,
    color: Color,
    size: androidx.compose.ui.unit.TextUnit = ParlaTokens.mobileFontBody,
    weight: FontWeight = FontWeight.Normal,
) {
    val colors = ParlaThemeTokens.colors
    val tap = LocalRunTap.current
    Text(
        text = remember(runs, colors, tap) { annotated(runs, colors, tap) },
        color = color,
        fontSize = size,
        fontWeight = weight,
    )
}

/** The runs as one string, each with the style flags the core gave it; a run with a target is a link that calls [onTap]. */
internal fun annotated(
    runs: List<TextRun>,
    colors: ParlaColors,
    onTap: (RunTarget) -> Unit = {},
): AnnotatedString = buildAnnotatedString {
    for (run in runs) {
        val target = run.target
        if (target == null) {
            withStyle(runStyle(run, colors)) { append(run.text) }
        } else {
            withLink(LinkAnnotation.Clickable(tag = run.actionLabel.orEmpty(), styles = null) { onTap(target) }) {
                withStyle(runStyle(run, colors)) { append(run.text) }
            }
        }
    }
}

/** Every run of a block, for the row's accessibility actions. */
internal fun blockRuns(kind: RunBlockKind): List<TextRun> = when (kind) {
    is RunBlockKind.Text -> kind.runs
    is RunBlockKind.Heading -> kind.runs
    is RunBlockKind.CardTitle -> kind.runs
    is RunBlockKind.Context -> kind.runs
    is RunBlockKind.ListItem -> kind.runs
    is RunBlockKind.CheckItem -> kind.runs
    is RunBlockKind.Field -> kind.label + kind.value
    is RunBlockKind.TableRow -> kind.cells.flatten()
    else -> emptyList()
}

internal fun runStyle(run: TextRun, colors: ParlaColors): SpanStyle {
    var style = SpanStyle(
        fontWeight = if (run.bold) FontWeight.Bold else null,
        fontStyle = if (run.italic) FontStyle.Italic else null,
    )
    val decorations = buildList {
        if (run.strike) add(TextDecoration.LineThrough)
        if (run.underline) add(TextDecoration.Underline)
    }
    if (decorations.isNotEmpty()) style = style.copy(textDecoration = TextDecoration.combine(decorations))
    if (run.subtle) style = style.copy(color = colors.textSubtle)
    if (run.code) style = style.copy(fontFamily = FontFamily.Monospace, background = colors.codeBg, color = colors.codeText)
    return when (val target = run.target) {
        null -> style
        is RunTarget.Link -> style.copy(
            color = colors.textLink,
            textDecoration = TextDecoration.Underline,
        )
        is RunTarget.User -> mention(style, colors, target.me)
        is RunTarget.Group -> mention(style, colors, target.me)
        RunTarget.Broadcast, is RunTarget.Conversation -> mention(style, colors, false)
    }
}

private fun mention(style: SpanStyle, colors: ParlaColors, me: Boolean): SpanStyle = style.copy(
    color = colors.mentionText,
    fontWeight = FontWeight.SemiBold,
    background = if (me) colors.mentionBg else Color.Unspecified,
)

/** Runs [action] on the list: the newest message is index 0 (the list is drawn reversed). */
internal suspend fun androidx.compose.foundation.lazy.LazyListState.perform(action: ScrollAction) {
    when (action) {
        ScrollAction.None -> Unit
        ScrollAction.Newest -> scrollToItem(0)
        is ScrollAction.ToIndex -> scrollToItem(action.index)
    }
}
