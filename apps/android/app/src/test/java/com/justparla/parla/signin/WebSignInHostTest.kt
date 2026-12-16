package com.justparla.parla.signin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class WebSignInHostTest {
    @Test
    fun parsesACookieHeaderKeepingEqualsInValues() {
        val cookies = WebSignInHost.parseCookieHeader("a.example.com", "d=x%3D%3D; b = 2;  ;=orphan; c=")
        assertEquals(listOf("d", "b", "c"), cookies.map { it.name })
        assertEquals(listOf("x%3D%3D", "2", ""), cookies.map { it.value })
        assertTrue(cookies.all { it.domain == "a.example.com" })
    }

    @Test
    fun aValueWithEqualsKeepsEverythingAfterTheFirstOne() {
        val cookies = WebSignInHost.parseCookieHeader("h", "d=a=b")
        assertEquals(listOf("d"), cookies.map { it.name })
        assertEquals(listOf("a=b"), cookies.map { it.value })
    }

    @Test
    fun noHeaderIsNoCookies() {
        assertTrue(WebSignInHost.parseCookieHeader("h", null).isEmpty())
        assertTrue(WebSignInHost.parseCookieHeader("h", "").isEmpty())
    }
}
