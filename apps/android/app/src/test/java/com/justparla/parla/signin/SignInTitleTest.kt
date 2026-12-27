package com.justparla.parla.signin

import org.junit.Assert.assertEquals
import org.junit.Test

class SignInTitleTest {
    @Test
    fun thePickerHasItsOwnTitle() {
        assertEquals("signin-picker-title", signInTitleId(Phase.PICKING))
        assertEquals("sign-in-title", signInTitleId(Phase.RUNNING))
        assertEquals("sign-in-title", signInTitleId(Phase.FAILED))
    }
}
