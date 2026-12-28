package com.justparla.parla

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The screenshot routes of debug builds (`--es ParlaStartRoute <value>`). */
class StartRouteTest {
    @Test
    fun parsesEveryRoute() {
        assertEquals(StartRoute.Service, StartRoute.parse("service"))
        assertEquals(StartRoute.SignIn("native"), StartRoute.parse("signin:native"))
        assertEquals(StartRoute.Sidebar, StartRoute.parse("sidebar"))
        assertEquals(StartRoute.Channel, StartRoute.parse("channel"))
        assertEquals(StartRoute.Thread, StartRoute.parse("thread"))
        assertEquals(StartRoute.Profile, StartRoute.parse("profile"))
        assertEquals(StartRoute.Appearance, StartRoute.parse("appearance"))
    }

    @Test
    fun anythingElseIsNoRoute() {
        assertNull(StartRoute.parse(null))
        assertNull(StartRoute.parse(""))
        assertNull(StartRoute.parse("signin:"))
        assertNull(StartRoute.parse("nope"))
    }

    @Test
    fun onlyTheDemoRoutesUseTheFixture() {
        assertEquals(false, StartRoute.Service.demo)
        assertEquals(false, StartRoute.SignIn("native").demo)
        for (route in listOf(StartRoute.Sidebar, StartRoute.Channel, StartRoute.Thread, StartRoute.Profile, StartRoute.Appearance)) {
            assertEquals(true, route.demo)
        }
    }

    @Test
    fun eachRouteStartsOnItsScreen() {
        assertEquals(Screen.SERVICE, StartRoute.Service.screen)
        assertEquals(Screen.SIGN_IN, StartRoute.SignIn("native").screen)
        assertNull(StartRoute.Channel.screen)
    }
}
