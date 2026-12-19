package com.justparla.parla.firstsync

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class OnceOrFailTest {
    @Test
    fun aFailedInitIsRememberedAndNeverRerun() {
        var calls = 0
        val once = OnceOrFail<String> { calls++; error("no native library") }
        assertNull(once.get())
        assertNull(once.get())
        assertEquals(1, calls)
        assertNull(once.created)
    }

    @Test
    fun aSuccessIsKept() {
        var calls = 0
        val once = OnceOrFail { calls++; "ok" }
        assertNull(once.created)
        assertEquals("ok", once.get())
        assertEquals("ok", once.get())
        assertEquals("ok", once.created)
        assertEquals(1, calls)
    }
}
