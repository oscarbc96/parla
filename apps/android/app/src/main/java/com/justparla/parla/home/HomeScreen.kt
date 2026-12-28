package com.justparla.parla.home

import com.justparla.parla.theme.AppearanceScreen
import com.justparla.parla.theme.AppearanceModel
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.material3.IconButton
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.activity.compose.BackHandler
import com.justparla.parla.Strings
import com.justparla.parla.conversation.ProfileScreen
import com.justparla.parla.conversation.ThreadScreen
import com.justparla.parla.conversation.TimelineScreen
import com.justparla.parla.core.SidebarKind
import com.justparla.parla.core.SidebarPresence
import com.justparla.parla.core.SidebarRowView
import com.justparla.parla.core.SidebarSectionKey
import com.justparla.parla.core.SidebarSectionView
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspaceStatus
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens
import com.justparla.parla.theme.personFill

/** A stable id for a section, for list keys. */
internal fun sectionId(key: SidebarSectionKey): String = when (key) {
    SidebarSectionKey.Starred -> "starred"
    SidebarSectionKey.Unreads -> "unreads"
    is SidebarSectionKey.Custom -> "custom:${key.id}"
    SidebarSectionKey.Channels -> "channels"
    SidebarSectionKey.DirectMessages -> "dms"
}

private sealed interface Line {
    val key: String
    data class Header(val section: SidebarSectionView) : Line { override val key = "h:${sectionId(section.key)}" }
    data class Row(val row: SidebarRowView) : Line { override val key = row.key }
    data class More(val section: SidebarSectionView) : Line { override val key = "m:${sectionId(section.key)}" }
}

private fun lines(sections: List<SidebarSectionView>): List<Line> = buildList {
    for (s in sections) {
        add(Line.Header(s))
        s.rows.forEach { add(Line.Row(it)) }
        if (s.more != null) add(Line.More(s))
    }
}

/**
 * Home (board AndroidHome): the workspace header and the core's
 * sidebar exactly as given. State is told by shape and text as well as colour.
 */
@Composable
internal fun HomeScreen(
    strings: Strings,
    coordinator: HomeCoordinator,
    onOpenSwitcher: () -> Unit,
    onSignInAgain: (WorkspaceEntry) -> Unit,
    onRetryList: () -> Unit,
    appearance: AppearanceModel? = null,
    /** Opens on the Appearance screen (the `appearance` screenshot route). */
    startsOnAppearance: Boolean = false,
) {
    val colors = ParlaThemeTokens.colors
    val current = coordinator.current
    val controller = coordinator.controller
    // Hoisted above the early return so Back finds the sidebar where it was left.
    val listState = rememberLazyListState()
    // An open conversation takes the screen; Back (system or header) returns to the sidebar and blurs.
    val timeline = controller?.timeline
    val thread = controller?.thread
    val profile = controller?.profile
    if (controller != null && (timeline != null || thread != null || profile != null)) {
        BackHandler {
            when {
                profile != null -> controller.closeProfile()
                thread != null -> controller.closeThread()
                else -> controller.closeTimeline()
            }
        }
        // One call site for every layer, so the timeline keeps its scroll state (its LazyListState)
        // whatever is opened over it. What is under stays composed, hidden from accessibility and
        // covered by the layer above, which reports nothing for it.
        Box(Modifier.fillMaxSize()) {
            if (timeline != null) {
                Box(Modifier.fillMaxSize().then(if (thread != null || profile != null) Modifier.clearAndSetSemantics {} else Modifier)) {
                    TimelineScreen(strings, timeline) { controller.closeTimeline() }
                }
            }
            if (thread != null) {
                Box(Modifier.fillMaxSize().then(if (profile != null) Modifier.clearAndSetSemantics {} else Modifier)) {
                    ThreadScreen(strings, thread) { controller.closeThread() }
                }
            }
            if (profile != null) ProfileScreen(strings, profile) { controller.closeProfile() }
        }
        return
    }
    var choosingTheme by rememberSaveable { mutableStateOf(startsOnAppearance) }
    if (appearance != null && choosingTheme) {
        AppearanceScreen(strings, appearance) { choosingTheme = false }
        return
    }
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            .safeDrawingPadding(),
    ) {
        if (current != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { WorkspaceHeader(strings, current, onOpenSwitcher) }
                if (appearance != null) {
                    IconButton(onClick = { choosingTheme = true }) {
                        Icon(PaletteGlyph, contentDescription = strings("mobile-appearance"), tint = colors.textMuted)
                    }
                }
            }
        }
        val state = controller?.state
        if (current == null) {
            if (coordinator.listFailed) {
                Notice(
                    tone = noticeTone(expired = false),
                    text = strings("mobile-home-load-failed"),
                    action = strings("mobile-signin-retry"),
                    onAction = onRetryList,
                )
            } else {
                Loading(strings("mobile-home-loading"))
            }
            return@Column
        }
        when (homeBody(state, current.status == WorkspaceStatus.EXPIRED)) {
            HomeBody.EXPIRED -> Notice(
                tone = noticeTone(expired = true),
                text = state?.failure?.text ?: strings("signin-error-expired"),
                action = strings("mobile-session-sign-in-again"),
                onAction = { onSignInAgain(current) },
            )
            HomeBody.SIDEBAR -> {
                val sidebar = state!!.sidebar!!
                val banner = state.banner()
                if (banner != null) {
                    Notice(
                        tone = noticeTone(banner.expired),
                        text = banner.text,
                        action = if (banner.canRetry) strings("mobile-signin-retry") else null,
                        onAction = { controller?.retry() },
                    )
                }
                val items = lines(sidebar.sections)
                val shown by rememberUpdatedState(items)
                LaunchedEffect(listState, controller) {
                    snapshotFlow {
                        listState.layoutInfo.visibleItemsInfo.mapNotNull { (shown.getOrNull(it.index) as? Line.Row)?.row?.id }.distinct()
                    }.distinctUntilChanged().collect { controller?.visible(it) }
                }
                LazyColumn(state = listState, modifier = Modifier.fillMaxWidth().weight(1f)) {
                    items(items, key = { it.key }) { line ->
                        when (line) {
                            is Line.Header -> SectionHeader(strings, line.section) { controller?.toggleSection(line.section.key) }
                            is Line.Row -> SidebarRow(line.row, line.row.id == state.request.selected) {
                                controller?.select(line.row.id)
                                controller?.openTimeline(line.row.id, line.row.label)
                            }
                            is Line.More -> ShowMore(line.section.more!!.label) { controller?.toggleDms() }
                        }
                    }
                }
            }
            HomeBody.FAILURE -> Notice(
                tone = noticeTone(state!!.failure!!.expired),
                text = state!!.failure!!.text,
                action = if (state.failure.canRetry) strings("mobile-signin-retry") else null,
                onAction = { controller?.retry() },
            )
            HomeBody.SYNCING -> Text(
                text = "${state!!.syncing!!.title} ${state.syncing.percentText}",
                color = colors.textMuted,
                fontSize = ParlaTokens.mobileFontBody,
                modifier = Modifier
                    .padding(ParlaTokens.mobileCardMargin)
                    .semantics { liveRegion = LiveRegionMode.Polite },
            )
            HomeBody.LOADING -> Loading(strings("mobile-home-loading"))
        }
    }
}

@Composable
private fun Loading(label: String) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(
            color = ParlaThemeTokens.colors.accentDefault,
            modifier = Modifier.semantics {
                contentDescription = label
                liveRegion = LiveRegionMode.Polite
            },
        )
    }
}

@Composable
internal fun WorkspaceTile(name: String, initials: String, size: androidx.compose.ui.unit.Dp = ParlaTokens.mobileProviderTile) {
    val colors = ParlaThemeTokens.colors
    Box(
        modifier = Modifier
            .size(size)
            .background(personFill(name), RoundedCornerShape(ParlaTokens.radiusTile))
            .clearAndSetSemantics { },
        contentAlignment = Alignment.Center,
    ) {
        Text(text = initials, color = colors.avatarText, fontSize = ParlaTokens.fontSizeLg, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun WorkspaceHeader(strings: Strings, current: WorkspaceEntry, onOpen: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.space11)
            .clickable(role = Role.Button, onClick = onOpen)
            .padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space4)
            .semantics(mergeDescendants = true) {
                contentDescription = "${current.name}. ${strings("mobile-home-workspaces")}"
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        WorkspaceTile(current.name, current.initials)
        Text(
            text = current.name,
            color = colors.textDefault,
            fontSize = ParlaTokens.fontSizeXl,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).semantics { heading() },
        )
        Icon(ChevronDownGlyph, contentDescription = null, tint = colors.textMuted, modifier = Modifier.size(ParlaTokens.space8))
    }
}

@Composable
private fun SectionHeader(strings: Strings, section: SidebarSectionView, onToggle: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    val base = Modifier
        .fillMaxWidth()
        .heightIn(min = ParlaTokens.space11)
    Row(
        modifier = (if (section.collapsible) base.clickable(role = Role.Button, onClick = onToggle) else base)
            .padding(horizontal = ParlaTokens.mobileCardMargin)
            .semantics(mergeDescendants = true) {
                contentDescription = section.title
                heading()
                if (section.collapsible) {
                    stateDescription = strings(if (section.collapsed) "mobile-sidebar-collapsed" else "mobile-sidebar-expanded")
                }
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space3),
    ) {
        if (section.collapsible) {
            Icon(
                imageVector = if (section.collapsed) ChevronRightGlyph else ChevronDownGlyph,
                contentDescription = null,
                tint = colors.textMuted,
                modifier = Modifier.size(ParlaTokens.space7),
            )
        }
        Text(
            text = section.title,
            color = colors.textMuted,
            fontSize = ParlaTokens.fontSizeSm,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun ShowMore(label: String, onClick: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.space11)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = ParlaTokens.mobileCardMargin),
        contentAlignment = Alignment.CenterStart,
    ) {
        Text(text = label, color = colors.textLink, fontSize = ParlaTokens.fontSizeMd)
    }
}

@Composable
private fun SidebarRow(row: SidebarRowView, selected: Boolean, onClick: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    val bar = ParlaTokens.space2
    // The core's phrase is the whole description; the parts below are decoration.
    // The selected row is shown by a leading bar as well as the background.
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.space11)
            .background(if (selected) colors.bgSelected else colors.bgApp)
            .drawBehind {
                if (selected) drawRect(colors.accentDefault, size = Size(bar.toPx(), size.height))
            }
            .selectable(selected = selected, role = Role.Button, onClick = onClick)
            .padding(horizontal = ParlaTokens.mobileCardMargin)
            .semantics(mergeDescendants = true) {
                contentDescription = row.accessibilityLabel
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        KindGlyph(row)
        Text(
            text = row.label,
            color = if (row.muted) colors.textSubtle else colors.textDefault,
            fontSize = ParlaTokens.mobileFontBody,
            // Unread reads as weight, not colour.
            fontWeight = if (row.unread) FontWeight.Bold else FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        row.status?.let { Text(text = it.glyph, fontSize = ParlaTokens.fontSizeMd) }
        row.liveCall?.let {
            Icon(PhoneGlyph, contentDescription = null, tint = colors.statusSuccess, modifier = Modifier.size(ParlaTokens.space7))
        }
        if (row.muted) {
            Icon(MutedGlyph, contentDescription = null, tint = colors.textSubtle, modifier = Modifier.size(ParlaTokens.space7))
        }
        if (row.mentions > 0) {
            Badge(row.mentions.toString(), colors.mentionBg, colors.mentionText)
        } else if (row.unread) {
            Box(Modifier.size(ParlaTokens.space4).background(colors.accentDefault, CircleShape))
        }
    }
}

@Composable
private fun Badge(text: String, background: androidx.compose.ui.graphics.Color, content: androidx.compose.ui.graphics.Color) {
    Box(
        modifier = Modifier
            .heightIn(min = ParlaTokens.mobileChipHeight)
            .background(background, RoundedCornerShape(ParlaTokens.radiusFull))
            .padding(horizontal = ParlaTokens.space4),
        contentAlignment = Alignment.Center,
    ) {
        Text(text = text, color = content, fontSize = ParlaTokens.fontSizeXs, fontWeight = FontWeight.SemiBold)
    }
}

/** The kind as a shape, with the peer's presence as a filled (active) or hollow (away) dot. */
@Composable
private fun KindGlyph(row: SidebarRowView) {
    val colors = ParlaThemeTokens.colors
    val avatar = row.kind == SidebarKind.DIRECT && row.initials.isNotEmpty()
    val dot = if (avatar) ParlaTokens.mobileSidebarPresenceDot else ParlaTokens.space4
    Box(modifier = Modifier.size(ParlaTokens.space8), contentAlignment = Alignment.Center) {
        when (row.kind) {
            SidebarKind.CHANNEL -> Text("#", color = colors.textMuted, fontSize = ParlaTokens.fontSizeXl, fontWeight = FontWeight.SemiBold)
            SidebarKind.PRIVATE_CHANNEL -> Glyph(LockGlyph)
            SidebarKind.DIRECT -> if (avatar) {
                Box(
                    Modifier.fillMaxSize().background(personFill(row.label), RoundedCornerShape(ParlaTokens.radiusAvatar)),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(row.initials, color = colors.avatarText, fontSize = ParlaTokens.fontSizeXs, fontWeight = FontWeight.SemiBold)
                }
            } else {
                Glyph(PersonGlyph)
            }
            SidebarKind.GROUP -> Glyph(GroupGlyph)
        }
        when (row.presence) {
            SidebarPresence.ACTIVE -> Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .size(dot)
                    .background(colors.presenceActive, CircleShape),
            )
            SidebarPresence.AWAY -> Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .size(dot)
                    .background(colors.bgApp, CircleShape)
                    .border(ParlaTokens.mobileCardRing, colors.presenceAway, CircleShape),
            )
            null -> Unit
        }
    }
}

@Composable
private fun Glyph(vector: ImageVector) {
    Icon(vector, contentDescription = null, tint = ParlaThemeTokens.colors.textMuted, modifier = Modifier.size(ParlaTokens.space7))
}

/** Only an expired sign-in is an error; an offline or failed load is a warning. */
internal enum class NoticeTone { WARNING, DANGER }

internal fun noticeTone(expired: Boolean): NoticeTone = if (expired) NoticeTone.DANGER else NoticeTone.WARNING

@Composable
internal fun Notice(tone: NoticeTone, text: String, action: String?, onAction: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    val danger = tone == NoticeTone.DANGER
    val ground = if (danger) colors.statusDangerSoft else colors.statusWarningSoft
    val ink = if (danger) colors.statusDangerText else colors.textDefault
    val mark = if (danger) colors.statusDangerText else colors.statusWarning
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(ParlaTokens.mobileCardMargin)
            .background(ground, RoundedCornerShape(ParlaTokens.radiusXl))
            .padding(ParlaTokens.mobileCardPadding)
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space4), verticalAlignment = Alignment.CenterVertically) {
            Icon(WarningGlyph, contentDescription = null, tint = mark, modifier = Modifier.size(ParlaTokens.space7))
            Text(text = text, color = ink, fontSize = ParlaTokens.mobileFontBody)
        }
        if (action != null) {
            Button(
                onClick = onAction,
                modifier = Modifier.fillMaxWidth().heightIn(min = ParlaTokens.mobileButtonHeight),
                shape = RoundedCornerShape(ParlaTokens.mobileButtonRadius),
                colors = ButtonDefaults.buttonColors(containerColor = colors.accentDefault, contentColor = colors.accentText),
            ) {
                Text(text = action, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.SemiBold)
            }
        }
    }
}
