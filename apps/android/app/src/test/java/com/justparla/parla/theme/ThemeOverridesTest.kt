package com.justparla.parla.theme

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class ThemeOverridesTest {
    @Test
    fun aPickedThemeReplacesOnlyItsColours() {
        val colors = ParlaLight.withOverrides(mapOf("bgApp" to 0x80102030u))
        assertEquals(Color(0x80102030), colors.bgApp)
        assertEquals(ParlaLight.textDefault, colors.textDefault)
        assertEquals(ParlaLight, ParlaLight.withOverrides(emptyMap()))
    }

    @Test
    fun aFileIsReadNoFurtherThanTheLimit() {
        assertArrayEquals(byteArrayOf(1, 2), byteArrayOf(1, 2, 3).inputStream().readUpTo(2))
        assertArrayEquals(byteArrayOf(1), byteArrayOf(1).inputStream().readUpTo(2))
    }
}
