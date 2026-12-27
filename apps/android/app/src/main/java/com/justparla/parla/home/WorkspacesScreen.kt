package com.justparla.parla.home

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import com.justparla.parla.Strings
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspaceStatus
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens

/**
 * The workspaces switcher (board AndroidWorkspaces): name, initials, the
 * organisation and, for an expired one, the core's expired line with a warning
 * shape. The open one carries a tick and the selected state.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun WorkspacesScreen(
    strings: Strings,
    entries: List<WorkspaceEntry>,
    currentKey: String?,
    onBack: () -> Unit,
    onChoose: (WorkspaceEntry) -> Unit,
    onAdd: () -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    Column(modifier = Modifier.fillMaxSize().background(colors.bgApp).safeDrawingPadding()) {
        TopAppBar(
            title = {
                Text(
                    text = strings("mobile-home-workspaces"),
                    color = colors.textDefault,
                    fontSize = ParlaTokens.fontSize2xl,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.semantics { heading() },
                )
            },
            navigationIcon = {
                IconButton(onClick = onBack) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                        contentDescription = strings("onboarding-back"),
                        tint = colors.textDefault,
                    )
                }
            },
            colors = TopAppBarDefaults.topAppBarColors(containerColor = colors.bgApp),
        )
        LazyColumn(modifier = Modifier.fillMaxSize()) {
            items(entries, key = { it.key }) { entry ->
                val open = entry.key == currentKey
                val expired = entry.status == WorkspaceStatus.EXPIRED
                val status = if (expired) strings("signin-error-expired") else null
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = ParlaTokens.space12)
                        .background(if (open) colors.bgSelected else colors.bgApp)
                        .clickable(role = Role.Button) { onChoose(entry) }
                        .padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space4)
                        .semantics(mergeDescendants = true) {
                            contentDescription = listOfNotNull(entry.name, entry.org, status).joinToString(". ")
                            selected = open
                        },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
                ) {
                    WorkspaceTile(entry.name, entry.initials)
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = entry.name,
                            color = colors.textDefault,
                            fontSize = ParlaTokens.mobileFontBody,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        entry.org?.let {
                            Text(text = it, color = colors.textMuted, fontSize = ParlaTokens.fontSizeSm, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        if (status != null) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space2)) {
                                Icon(WarningGlyph, contentDescription = null, tint = colors.statusDangerText, modifier = Modifier.size(ParlaTokens.space6))
                                Text(text = status, color = colors.statusDangerText, fontSize = ParlaTokens.fontSizeSm)
                            }
                        }
                    }
                    if (open) {
                        Icon(Icons.Filled.Check, contentDescription = null, tint = colors.accentDefault, modifier = Modifier.size(ParlaTokens.space8))
                    }
                }
            }
            item(key = "add") {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = ParlaTokens.space12)
                        .clickable(role = Role.Button, onClick = onAdd)
                        .padding(horizontal = ParlaTokens.mobileCardMargin, vertical = ParlaTokens.space4),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(ParlaTokens.space5),
                ) {
                    Icon(Icons.Filled.Add, contentDescription = null, tint = colors.accentDefault, modifier = Modifier.size(ParlaTokens.space8))
                    Text(text = strings("mobile-workspaces-add"), color = colors.textLink, fontSize = ParlaTokens.mobileFontBody, fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}
