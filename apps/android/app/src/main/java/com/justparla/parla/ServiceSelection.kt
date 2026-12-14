package com.justparla.parla

import com.justparla.parla.core.SignInOption
import com.justparla.parla.core.SignInSections
import com.justparla.parla.core.signInSelection

/**
 * What can be picked and what is picked. The core splits the services, names
 * the default and decides which id may be selected ([signInSelection]); this
 * only holds the choice.
 */
internal data class ServiceSelection(
    val sections: SignInSections,
    val selectedId: String?,
) {
    val available: List<SignInOption> get() = sections.available
    val planned: List<SignInOption> get() = sections.planned
    val selected: SignInOption? get() = available.firstOrNull { it.id == selectedId }

    fun isSelected(option: SignInOption): Boolean = option.available && option.id == selected?.id

    /** Picks a service; the core ignores a planned or unknown id. */
    fun select(id: String): ServiceSelection = copy(selectedId = signInSelection(sections, selectedId, id))
}

/** The glyph of a Welcome row; the core sends neutral icon ids. */
internal enum class WelcomeGlyph {
    BOLT,
    SHIELD,
    GRID,
    ;

    companion object {
        fun forIcon(icon: String): WelcomeGlyph = when (icon) {
            "battery" -> BOLT
            "encrypted" -> SHIELD
            else -> GRID
        }
    }
}
