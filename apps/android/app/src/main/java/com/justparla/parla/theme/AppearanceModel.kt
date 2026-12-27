package com.justparla.parla.theme

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.ParlaCore
import com.justparla.parla.core.ThemeChoices
import com.justparla.parla.core.ThemeImport

/** The theme files of the core: stored, checked and resolved in the bridge. */
internal interface ThemePort {
    fun choices(): ThemeChoices
    fun import(bytes: ByteArray): ThemeImport
    fun select(dark: Boolean, name: String)
    fun remove(dark: Boolean, name: String)
    fun colors(dark: Boolean): Map<String, UInt>
}

internal class CoreThemes(private val core: ParlaCore) : ThemePort {
    override fun choices() = core.themeChoices()
    override fun import(bytes: ByteArray) = core.importTheme(bytes)
    override fun select(dark: Boolean, name: String) = core.selectTheme(dark, name)
    override fun remove(dark: Boolean, name: String) = core.removeTheme(dark, name)
    override fun colors(dark: Boolean) = core.themeColors(dark)
}

/** The Appearance screen's state; every change applies the picked colours. */
internal class AppearanceModel(private val port: ThemePort) {
    var choices by mutableStateOf(port.choices())
        private set

    /** Why the last action failed, to show; null after one that worked. */
    var message by mutableStateOf<String?>(null)
        private set

    init {
        apply()
    }

    /** [bytes] is null when the picked file could not be read; [failed] says so. */
    fun import(bytes: ByteArray?, failed: String) {
        message = if (bytes == null) failed else (port.import(bytes) as? ThemeImport.Rejected)?.message
        apply()
    }

    fun select(dark: Boolean, name: String, failed: String) = change(failed) { port.select(dark, name) }

    fun remove(dark: Boolean, name: String, failed: String) = change(failed) { port.remove(dark, name) }

    private fun change(failed: String, block: () -> Unit) {
        message = try {
            block()
            null
        } catch (_: Exception) {
            failed
        }
        apply()
    }

    private fun apply() {
        choices = port.choices()
        ThemeOverrides.light = port.colors(false)
        ThemeOverrides.dark = port.colors(true)
    }

    companion object {
        /** One byte over the bridge's limit, so it refuses a larger file without reading it all. */
        const val READ_LIMIT = 256 * 1024 + 1
    }
}
