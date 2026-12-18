package com.justparla.parla.home

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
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
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import com.justparla.parla.Strings
import com.justparla.parla.core.SidebarKind
import com.justparla.parla.core.SidebarPresence
import com.justparla.parla.core.SidebarRowView
import com.justparla.parla.core.SidebarSectionKey
import com.justparla.parla.core.SidebarSectionView
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspaceStatus
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens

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
 * Home (boards AndroidHome, AndroidList): the workspace header and the core's
 * sidebar exactly as given. State is told by shape and text as well as colour.
 */
@Composable
internal fun HomeScreen(
    strings: Strings,
    coordinator: HomeCoordinator,
    onOpenSwitcher: () -> Unit,
    onSignInAgain: (WorkspaceEntry) -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    val current = coordinator.current
    val controller = coordinator.controller
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            .safeDrawingPadding(),
    ) {
        if (current != null) WorkspaceHeader(strings, current, onOpenSwitcher)
        val state = controller?.state
        val expired = current?.status == WorkspaceStatus.EXPIRED || state?.failure?.expired == true
        when {
            current != null && expired -> Notice(
                text = state?.failure?.text ?: strings("signin-error-expired"),
                action = strings("sign-in-title", mapOf("provider" to current.name)),
                onAction = { onSignInAgain(current) },
            )
            state?.sidebar != null -> {
                val sidebar = state.sidebar
                val items = lines(sidebar.sections)
                LazyColumn(modifier = Modifier.fillMaxSize()) {
                    items(items, key = { it.key }) { line ->
                        when (line) {
                            is Line.Header -> SectionHeader(line.section) { controller.toggleSection(line.section.key) }
                            is Line.Row -> SidebarRow(line.row, line.row.id == state.request.selected) { controller.select(line.row.id) }
                            is Line.More -> ShowMore(line.section.more!!.label) { controller.toggleDms() }
                        }
                    }
                }
            }
            state?.failure != null -> Notice(
                text = state.failure.text,
                action = if (state.failure.canRetry) strings("mobile-signin-retry") else null,
                onAction = { controller.retry() },
            )
            state?.syncing != null -> Text(
                text = "${state.syncing.title} ${state.syncing.percentText}",
                color = colors.textMuted,
                fontSize = ParlaTokens.mobileFontBody,
                modifier = Modifier
                    .padding(ParlaTokens.mobileCardMargin)
                    .semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}

@Composable
internal fun WorkspaceTile(initials: String, size: androidx.compose.ui.unit.Dp = ParlaTokens.mobileProviderTile) {
    val colors = ParlaThemeTokens.colors
    Box(
        modifier = Modifier
            .size(size)
            .background(colors.accentSoft, RoundedCornerShape(ParlaTokens.radiusTile))
            .clearAndSetSemantics { },
        contentAlignment = Alignment.Center,
    ) {
        Text(text = initials, color = colors.accentSoftText, fontSize = ParlaTokens.fontSizeLg, fontWeight = FontWeight.SemiBold)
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
                contentDescription = "${current.name}. ${strings("onboarding-value-workspaces-title")}"
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        WorkspaceTile(current.initials)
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
private fun SectionHeader(section: SidebarSectionView, onToggle: () -> Unit) {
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
    // The core's phrase is the whole description; the parts below are decoration.
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = ParlaTokens.space11)
            .background(if (selected) colors.bgSelected else colors.bgApp)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = ParlaTokens.mobileCardMargin)
            .semantics(mergeDescendants = true) {
                contentDescription = row.accessibilityLabel
                this.selected = selected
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
    Box(modifier = Modifier.size(ParlaTokens.space8), contentAlignment = Alignment.Center) {
        when (row.kind) {
            SidebarKind.CHANNEL -> Text("#", color = colors.textMuted, fontSize = ParlaTokens.fontSizeXl, fontWeight = FontWeight.SemiBold)
            SidebarKind.PRIVATE_CHANNEL -> Glyph(LockGlyph)
            SidebarKind.DIRECT -> Glyph(PersonGlyph)
            SidebarKind.GROUP -> Glyph(GroupGlyph)
        }
        when (row.presence) {
            SidebarPresence.ACTIVE -> Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .size(ParlaTokens.space4)
                    .background(colors.presenceActive, CircleShape),
            )
            SidebarPresence.AWAY -> Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .size(ParlaTokens.space4)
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

@Composable
internal fun Notice(text: String, action: String?, onAction: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(ParlaTokens.mobileCardMargin)
            .background(colors.statusDangerSoft, RoundedCornerShape(ParlaTokens.radiusXl))
            .padding(ParlaTokens.mobileCardPadding)
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space4), verticalAlignment = Alignment.CenterVertically) {
            Icon(WarningGlyph, contentDescription = null, tint = colors.statusDangerText, modifier = Modifier.size(ParlaTokens.space7))
            Text(text = text, color = colors.statusDangerText, fontSize = ParlaTokens.mobileFontBody)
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
