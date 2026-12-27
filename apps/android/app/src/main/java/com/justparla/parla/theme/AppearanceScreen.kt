package com.justparla.parla.theme

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import com.justparla.parla.Strings
import com.justparla.parla.core.ThemeChoice
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.InputStream

/** At most [limit] bytes of the stream. */
internal fun InputStream.readUpTo(limit: Int): ByteArray {
    val out = ByteArrayOutputStream()
    val buffer = ByteArray(8192)
    while (out.size() < limit) {
        val read = read(buffer, 0, minOf(buffer.size, limit - out.size()))
        if (read < 0) break
        out.write(buffer, 0, read)
    }
    return out.toByteArray()
}

/** Appearance: a Light and a Dark theme choice, and theme files to import or remove. */
@Composable
internal fun AppearanceScreen(strings: Strings, model: AppearanceModel, onDone: () -> Unit) {
    val colors = ParlaThemeTokens.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val failed = strings("mobile-theme-error-save")
    // The system's own picker: the app gets the one file the person chose.
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val bytes = withContext(Dispatchers.IO) {
                try {
                    context.contentResolver.openInputStream(uri)?.use { it.readUpTo(AppearanceModel.READ_LIMIT) }
                } catch (_: Exception) {
                    null
                }
            }
            model.import(bytes, failed)
        }
    }
    BackHandler(onBack = onDone)
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bgApp)
            .safeDrawingPadding()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = ParlaTokens.mobileCardMargin),
    ) {
        Row(Modifier.fillMaxWidth().heightIn(min = ParlaTokens.space11), verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = strings("mobile-appearance"),
                color = colors.textDefault,
                fontSize = ParlaTokens.fontSizeXl,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            TextButton(onClick = onDone) { Text(strings("first-sync-done"), color = colors.textLink) }
        }
        model.message?.let {
            Text(it, color = colors.statusDanger, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
        }
        ThemeSlot(strings, strings("mobile-theme-light"), model.choices.light,
            { model.select(false, it, failed) }, { model.remove(false, it, failed) })
        ThemeSlot(strings, strings("mobile-theme-dark"), model.choices.dark,
            { model.select(true, it, failed) }, { model.remove(true, it, failed) })
        TextButton(onClick = { picker.launch(arrayOf("*/*")) }) {
            Text(strings("mobile-theme-import"), color = colors.textLink)
        }
        Text(strings("mobile-appearance-follows-system"), color = colors.textMuted, fontSize = ParlaTokens.fontSizeSm)
    }
}

@Composable
private fun ThemeSlot(
    strings: Strings,
    title: String,
    choices: List<ThemeChoice>,
    onSelect: (String) -> Unit,
    onRemove: (String) -> Unit,
) {
    val colors = ParlaThemeTokens.colors
    Text(
        text = title,
        color = colors.textMuted,
        fontSize = ParlaTokens.fontSizeSm,
        modifier = Modifier.padding(top = ParlaTokens.space6).semantics { heading() },
    )
    Column(Modifier.selectableGroup()) {
        for (choice in choices) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = ParlaTokens.space11)
                        .selectable(choice.selected, role = Role.RadioButton) { onSelect(choice.name) },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    RadioButton(selected = choice.selected, onClick = null)
                    Text(choice.label, color = colors.textDefault, modifier = Modifier.padding(start = ParlaTokens.space5))
                }
                if (choice.removable) {
                    TextButton(onClick = { onRemove(choice.name) }) {
                        Text(strings("mobile-theme-remove"), color = colors.statusDanger)
                    }
                }
            }
        }
    }
}
