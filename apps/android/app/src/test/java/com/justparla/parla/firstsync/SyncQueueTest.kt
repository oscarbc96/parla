package com.justparla.parla.firstsync

import com.justparla.parla.core.CandidateView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SyncQueueTest {
    private fun c(id: String) = CandidateView("demo/$id", "Name $id", true)
    private val a = c("a")
    private val b = c("b")
    private val d = c("d")

    @Test
    fun readyMovesTheHeadToTheReadyNames() {
        val q = SyncQueue(listOf(a, b)).ready()
        assertEquals(listOf(b), q.pending)
        assertEquals(listOf("Name a"), q.readyNames)
    }

    @Test
    fun skipDropsTheHeadWithoutCountingItReady() {
        val q = SyncQueue(listOf(a, b)).skip()
        assertEquals(b, q.head)
        assertTrue(q.readyNames.isEmpty())
    }

    @Test
    fun emptyQueueIsFinished() {
        assertTrue(SyncQueue(listOf(a)).skip().finished)
    }

    @Test
    fun aFreshSignInStartsAQueueFromWhatWasAdded() {
        val q = SyncQueue().afterSignIn(listOf(a, b), emptyList())!!
        assertEquals(listOf(a, b), q.pending)
    }

    @Test
    fun nothingAddedAndNothingAwaitedGivesNoQueue() {
        assertNull(SyncQueue().afterSignIn(emptyList(), listOf("demo/a")))
        assertNull(SyncQueue(listOf(a)).afterSignIn(emptyList(), listOf("demo/zzz")))
    }

    @Test
    fun anExpiredWorkspaceRefreshedContinuesWithTheRemainingQueue() {
        val awaiting = SyncQueue(listOf(a, b)).awaitSignIn()
        val q = awaiting.afterSignIn(emptyList(), listOf("demo/a"))!!
        assertEquals(listOf(a, b), q.pending)
        assertNull(q.awaiting)
    }

    @Test
    fun newlyAddedWorkspacesAreAppendedNotReplacing() {
        val awaiting = SyncQueue(listOf(a, b)).awaitSignIn()
        val q = awaiting.afterSignIn(listOf(d, b), listOf("demo/a"))!!
        assertEquals(listOf(a, b, d), q.pending)
    }

    @Test
    fun readyNamesSurviveTheSignInAgain() {
        val done = SyncQueue(listOf(a, b)).ready().awaitSignIn()
        val q = done.afterSignIn(emptyList(), listOf("demo/b"))!!
        assertEquals(listOf("Name a"), q.readyNames)
        assertEquals(listOf(b), q.pending)
    }
}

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
