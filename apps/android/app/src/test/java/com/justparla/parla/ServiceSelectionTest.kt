package com.justparla.parla

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ServiceSelectionTest {
    private fun card(id: String, available: Boolean) =
        ServiceCard(id, id.uppercase(), id.take(2), "about $id", available, emptyList())

    private val available = listOf(card("a", true), card("b", true))
    private val planned = listOf(card("p", false))

    @Test
    fun startsOnTheDefaultTheCoreNames() {
        val selection = ServiceSelection(available, planned, "a")
        assertEquals("a", selection.selected?.id)
        assertTrue(selection.isSelected(available[0]))
    }

    @Test
    fun pickingAnAvailableServiceMovesTheSelection() {
        val selection = ServiceSelection(available, planned, "a").select("b")
        assertEquals("b", selection.selected?.id)
    }

    @Test
    fun aPlannedOrUnknownIdChangesNothing() {
        val selection = ServiceSelection(available, planned, "a")
        assertEquals("a", selection.select("p").selected?.id)
        assertEquals("a", selection.select("zzz").selected?.id)
    }

    @Test
    fun nothingWiredMeansNothingSelected() {
        val selection = ServiceSelection(emptyList(), planned, null)
        assertNull(selection.selected)
        assertNull(selection.select("p").selected)
    }

    @Test
    fun aDefaultThatIsNotAvailableSelectsNothing() {
        assertNull(ServiceSelection(available, planned, "p").selected)
    }

    @Test
    fun iconIdsMapToDistinctGlyphsAndUnknownFallsBack() {
        assertEquals(WelcomeGlyph.BOLT, WelcomeGlyph.forIcon("battery"))
        assertEquals(WelcomeGlyph.SHIELD, WelcomeGlyph.forIcon("encrypted"))
        assertEquals(WelcomeGlyph.GRID, WelcomeGlyph.forIcon("workspaces"))
        assertEquals(WelcomeGlyph.GRID, WelcomeGlyph.forIcon("something-new"))
    }
}
