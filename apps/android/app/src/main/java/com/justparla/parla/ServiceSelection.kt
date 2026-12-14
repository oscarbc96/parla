package com.justparla.parla

/** One service on "Choose where you chat", as the core describes it. */
internal data class ServiceCard(
    val id: String,
    val name: String,
    val initials: String,
    val description: String,
    val available: Boolean,
    val capabilities: List<String>,
)

/**
 * What can be picked and what is picked. The core splits the services and
 * names the default; this only holds the choice.
 */
internal data class ServiceSelection(
    val available: List<ServiceCard>,
    val planned: List<ServiceCard>,
    val selectedId: String?,
) {
    val selected: ServiceCard? get() = available.firstOrNull { it.id == selectedId }

    fun isSelected(card: ServiceCard): Boolean = card.available && card.id == selected?.id

    /** Picks a service. A planned or unknown id changes nothing. */
    fun select(id: String): ServiceSelection =
        if (available.any { it.id == id }) copy(selectedId = id) else this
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
