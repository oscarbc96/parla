package com.justparla.parla

import com.justparla.parla.core.SignInOption
import com.justparla.parla.core.SignInSections
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

// The rule "only an available id is selectable" lives in the core
// (`signInSelection`) and is tested there; the native library cannot load on
// the JVM, so these cover what the screen derives from a given selectedId.
class ServiceSelectionTest {
    private fun option(id: String, available: Boolean) =
        SignInOption(id, id.uppercase(), id.take(2), "about $id", available, emptyList())

    private val available = listOf(option("a", true), option("b", true))
    private val planned = listOf(option("p", false))

    private fun selection(selectedId: String?, available: List<SignInOption> = this.available) =
        ServiceSelection(SignInSections(available, planned, selectedId), selectedId)

    @Test
    fun startsOnTheDefaultTheCoreNames() {
        val selection = selection("a")
        assertEquals("a", selection.selected?.id)
        assertTrue(selection.isSelected(available[0]))
        assertFalse(selection.isSelected(available[1]))
    }

    @Test
    fun nothingWiredMeansNothingSelected() {
        assertNull(selection(null, emptyList()).selected)
    }

    @Test
    fun aDefaultThatIsNotAvailableSelectsNothing() {
        val selection = selection("p")
        assertNull(selection.selected)
        assertFalse(selection.isSelected(planned[0]))
    }

    @Test
    fun iconIdsMapToDistinctGlyphsAndUnknownFallsBack() {
        assertEquals(WelcomeGlyph.BOLT, WelcomeGlyph.forIcon("battery"))
        assertEquals(WelcomeGlyph.SHIELD, WelcomeGlyph.forIcon("encrypted"))
        assertEquals(WelcomeGlyph.GRID, WelcomeGlyph.forIcon("workspaces"))
        assertEquals(WelcomeGlyph.GRID, WelcomeGlyph.forIcon("something-new"))
    }
}
