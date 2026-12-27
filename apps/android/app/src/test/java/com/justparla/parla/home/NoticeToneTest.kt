package com.justparla.parla.home

import org.junit.Assert.assertEquals
import org.junit.Test

class NoticeToneTest {
    @Test
    fun onlyAnExpiredSignInReadsAsAnError() {
        assertEquals(NoticeTone.DANGER, noticeTone(expired = true))
        assertEquals(NoticeTone.WARNING, noticeTone(expired = false))
    }
}
