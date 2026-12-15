package com.justparla.parla.signin

import androidx.compose.ui.text.input.KeyboardType
import com.justparla.parla.core.SignInFieldKind
import org.junit.Assert.assertEquals
import org.junit.Test

class KeyboardForTest {
    @Test
    fun eachKindPicksItsKeyboard() {
        assertEquals(KeyboardType.Text, keyboardFor(SignInFieldKind.TEXT))
        assertEquals(KeyboardType.Uri, keyboardFor(SignInFieldKind.URL))
        assertEquals(KeyboardType.Email, keyboardFor(SignInFieldKind.EMAIL))
        assertEquals(KeyboardType.Password, keyboardFor(SignInFieldKind.SECRET))
    }
}
