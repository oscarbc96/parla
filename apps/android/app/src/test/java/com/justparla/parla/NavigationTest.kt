package com.justparla.parla

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NavigationTest {
    @Test
    fun backFromTheServicePickerReturnsWhereItWasOpened() {
        assertEquals(Screen.WELCOME, backFromService(Origin.START))
        assertEquals(Screen.WORKSPACES, backFromService(Origin.ADD))
    }

    @Test
    fun backFromSignInReturnsToHomeOnlyForAnExpiredWorkspace() {
        assertEquals(Screen.SERVICE, backFromSignIn(Origin.START))
        assertEquals(Screen.SERVICE, backFromSignIn(Origin.ADD))
        assertEquals(Screen.HOME, backFromSignIn(Origin.HOME_EXPIRED))
    }

    @Test
    fun aSignedInUserWithNothingNewSyncedStaysOnHome() {
        assertEquals(Screen.SERVICE, afterNothingSynced(Origin.START))
        assertEquals(Screen.HOME, afterNothingSynced(Origin.ADD))
    }

    @Test
    fun theFirstSyncEndsOnlyWithNoFailedRowWaitingForTryAgain() {
        assertTrue(firstSyncOver(finished = true, currentFailed = false))
        assertFalse(firstSyncOver(finished = true, currentFailed = true))
        assertFalse(firstSyncOver(finished = false, currentFailed = false))
    }

    @Test
    fun theHomeSessionFollowsTheAppWhileAddingAWorkspace() {
        assertTrue(homeSessionShown(Screen.HOME, Origin.START))
        assertTrue(homeSessionShown(Screen.WORKSPACES, Origin.START))
        assertTrue(homeSessionShown(Screen.SERVICE, Origin.ADD))
        assertTrue(homeSessionShown(Screen.SIGN_IN, Origin.ADD))
        assertFalse(homeSessionShown(Screen.SERVICE, Origin.START))
        assertFalse(homeSessionShown(Screen.FIRST_SYNC, Origin.ADD))
    }
}
