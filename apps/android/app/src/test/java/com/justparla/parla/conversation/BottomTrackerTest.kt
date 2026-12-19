package com.justparla.parla.conversation

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BottomTrackerTest {
    @Test
    fun followsANewViewWhenTheListWasAtTheBottom() {
        val t = BottomTracker()
        assertEquals(true, t.report(true))
        assertTrue(t.onView())
    }

    @Test
    fun theInsertShiftDoesNotReportNotAtBottom() {
        val t = BottomTracker()
        t.report(true)
        assertTrue(t.onView())
        // The new row at index 0 pushed the list before the scroll ran.
        assertNull(t.report(false))
        t.settled()
        assertEquals(true, t.report(true))
    }

    @Test
    fun doesNotFollowWhenTheUserScrolledUp() {
        val t = BottomTracker()
        t.report(true)
        t.report(false)
        assertFalse(t.onView())
        assertEquals(false, t.report(false))
    }

    @Test
    fun aRealScrollAwayAfterSettlingIsReported() {
        val t = BottomTracker()
        t.onView()
        t.settled()
        assertEquals(false, t.report(false))
    }
}
