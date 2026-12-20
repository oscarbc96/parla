package com.justparla.parla.conversation

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import com.justparla.parla.Strings
import com.justparla.parla.core.MessageRow
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.ThreadView
import com.justparla.parla.core.TimelineItem
import com.justparla.parla.core.TimelineItemKind
import com.justparla.parla.core.TopEdgeView
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens
import kotlinx.coroutines.flow.distinctUntilChanged

/** One line of the thread, newest first (the list is drawn reversed). */
private sealed interface ThreadEntry {
    val key: String
    data class Root(val row: MessageRow) : ThreadEntry { override val key = "thread-root" }
    data class Top(val edge: TopEdgeView) : ThreadEntry { override val key = "thread-top" }
    data class Item(val item: TimelineItem) : ThreadEntry { override val key = item.key }
}

/**
 * A thread: a header with Back and the core's title, the root message, then the replies as
 * the core gives them, newest at the bottom, and the thread's composer. Every text came
 * from the core.
 */
@Composable
internal fun ThreadScreen(strings: Strings, controller: ThreadController, onBack: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            .safeDrawingPadding(),
    ) {
        val view = controller.view
        Header(strings, view?.title.orEmpty(), onBack)
        if (view == null) {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                Spinner(strings("mobile-home-loading"))
            }
        } else {
            Box(Modifier.weight(1f).fillMaxWidth()) { ThreadBody(strings, controller, view) }
        }
        Composer(strings, controller.composer, controller::send) { AlsoSend(controller) }
    }
}

@Composable
private fun ThreadBody(strings: Strings, controller: ThreadController, view: ThreadView) {
    val entries = remember(view) {
        buildList<ThreadEntry> {
            view.items.asReversed().forEach { add(ThreadEntry.Item(it)) }
            if (view.top != TopEdgeView.None) add(ThreadEntry.Top(view.top))
            view.root?.let { add(ThreadEntry.Root(it)) }
        }
    }
    val listState = rememberLazyListState()
    val shownController = rememberUpdatedState(controller)
    val tracker = remember { BottomTracker() }
    val context = LocalContext.current
    val onTap = remember(controller, context) {
        { target: RunTarget -> controller.tap(target) { url -> openInBrowser(context, url) } }
    }
    // Read while composing, before the insert shifts the list: was the user at the bottom?
    val follow = remember(view) { tracker.onView() }
    // Restarts when reports start counting, so the position then is told to the core.
    LaunchedEffect(listState, controller.reporting) {
        snapshotFlow { listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0 }
            .distinctUntilChanged()
            .collect { at -> tracker.report(at)?.let { shownController.value.atBottom(it) } }
    }
    // One scroll per update: the core's jump to a reply wins over following the newest one.
    LaunchedEffect(view) {
        val key = controller.scrollTarget(view.scrollTo)
        val jump = key?.let { k -> entries.indexOfFirst { it.key == k } }
        // A cancelled scroll still settles the tracker and releases the jump, or reporting would wedge.
        try {
            listState.perform(scrollPlan(follow, jump))
        } finally {
            tracker.settled()
            if (key != null) controller.jumpDone()
        }
    }
    // The user's own send: show it, even when they had scrolled up.
    LaunchedEffect(controller.sendCount) {
        if (controller.sendCount > 0) listState.scrollToItem(0)
    }
    CompositionLocalProvider(LocalRunTap provides onTap) {
        LazyColumn(state = listState, reverseLayout = true, modifier = Modifier.fillMaxSize()) {
            items(entries, key = { it.key }, contentType = { it::class }) { entry ->
                when (entry) {
                    is ThreadEntry.Root -> MessageItem(strings, entry.row, controller.composer)
                    is ThreadEntry.Top -> TopEdge(strings, entry.edge, controller::retry, {}, auto = false)
                    is ThreadEntry.Item -> when (val kind = entry.item.kind) {
                        is TimelineItemKind.Day -> DayDivider(kind.label)
                        is TimelineItemKind.New -> NewMarker(kind.text)
                        is TimelineItemKind.Message -> MessageItem(strings, kind.row, controller.composer)
                    }
                }
            }
        }
    }
}

/** "Also send to #channel": the core's label, shown only when it gives one; its value is the send's `broadcast`. */
@Composable
private fun AlsoSend(controller: ThreadController) {
    val label = controller.composer.alsoSendLabel ?: return
    val colors = ParlaThemeTokens.colors
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.mobileTapTarget)
            .toggleable(
                value = controller.alsoSend,
                role = Role.Checkbox,
                onValueChange = controller::chooseAlsoSend,
            )
            .padding(horizontal = ParlaTokens.space4)
            .testTag("mobile-thread-also-send"),
    ) {
        // The row is the control; the box is decoration.
        Checkbox(
            checked = controller.alsoSend,
            onCheckedChange = null,
            modifier = Modifier.clearAndSetSemantics {},
            colors = CheckboxDefaults.colors(
                checkedColor = colors.accentDefault,
                uncheckedColor = colors.borderStrong,
                checkmarkColor = colors.accentText,
            ),
        )
        Text(label, color = colors.textDefault, fontSize = ParlaTokens.fontSizeMd, modifier = Modifier.padding(start = ParlaTokens.space4))
    }
}
