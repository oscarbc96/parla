package com.justparla.parla.home

import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SidebarSectionKey
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

// The same holder with a queued bridge thread and a queued main thread: nothing runs until the test says so.
class HomeAsyncTest {
    private val port = FakePort()
    private val bg = QueueExecutor()
    private val main = QueueExecutor()
    private val scheduler = FakeScheduler()

    private fun controller() = HomeController(port, "demo/1", { main.execute(it) }, bg, scheduler) { 1_000_000L }

    private fun drain() {
        var guard = 0
        while ((bg.queue.isNotEmpty() || main.queue.isNotEmpty()) && guard++ < 100) {
            bg.runAll()
            main.runAll()
        }
    }

    @Test
    fun aPullThatArrivesBeforeTheBindRunsWhenBound() {
        port.duringOpen = { it.onReady() }
        val c = controller()
        c.start()
        drain()
        val s = port.sessions.getValue("demo/1")
        assertEquals(1, s.pulls.size)
        assertEquals(s.view, c.state.sidebar)
    }

    @Test
    fun endBeforeTheBindClosesTheLateSession() {
        val c = controller()
        c.start()
        bg.runAll() // open returns; the bind waits on the main thread
        c.end()
        drain()
        val s = port.sessions.getValue("demo/1")
        assertEquals(1, s.ends)
        assertEquals(1, s.closes)
        assertNull(c.state.sidebar)
    }

    @Test
    fun pauseBeforeTheBindPausesTheSessionOnceBound() {
        val c = controller()
        c.start()
        c.pause()
        drain()
        val s = port.sessions.getValue("demo/1")
        assertEquals(1, s.pauses)
        c.resume()
        drain()
        assertEquals(1, s.resumes)
    }

    @Test
    fun retryWhileTheOpenIsInFlightOpensOnce() {
        val c = controller()
        c.start()
        c.retry()
        c.retry()
        drain()
        assertEquals(1, port.opened.size)
    }

    @Test
    fun retryAfterAFailedOpenOpensAgain() {
        port.failOpen = true
        val c = controller()
        c.start()
        drain()
        assertNotNull(c.state.failure)
        port.failOpen = false
        c.retry()
        drain()
        assertEquals(1, port.opened.size)
        assertNull(c.state.failure)
    }

    @Test
    fun visibleForwardsTheWholeSetOnTheExecutor() {
        val c = controller()
        c.start()
        drain()
        val s = port.sessions.getValue("demo/1")
        c.visible(listOf("D1", "D2"))
        assertTrue(s.watched.isEmpty())
        bg.runAll()
        c.visible(emptyList())
        bg.runAll()
        assertEquals(listOf(listOf("D1", "D2"), emptyList<String>()), s.watched)
    }

    @Test
    fun nothingIsForwardedAfterEnd() {
        val c = controller()
        c.start()
        drain()
        val s = port.sessions.getValue("demo/1")
        c.end()
        c.visible(listOf("D1"))
        drain()
        assertTrue(s.watched.isEmpty())
    }

    @Test
    fun visibleOnAShutDownThreadIsSafe() {
        val c = controller()
        c.start()
        drain()
        bg.rejecting = true
        c.visible(listOf("D1"))
        assertTrue(port.sessions.getValue("demo/1").watched.isEmpty())
    }

    @Test
    fun aShutDownThreadNeverThrowsOutOfTheController() {
        val c = controller()
        c.start()
        drain()
        bg.rejecting = true
        c.pause()
        c.resume()
        c.toggleDms()
        c.select("C2")
        c.retry()
        c.end()
        assertTrue(c.state.request.dmsExpanded)
    }

    @Test
    fun aFoldToggledWhileSelectIsInFlightIsKept() {
        val c = controller()
        c.start()
        drain()
        port.listener!!.onReady()
        drain()
        c.select("C2")
        c.toggleSection(SidebarSectionKey.Channels)
        c.toggleDms()
        drain()
        assertEquals("C2", c.state.request.selected)
        assertEquals(listOf<SidebarSectionKey>(SidebarSectionKey.Channels), c.state.request.collapsed)
        assertTrue(c.state.request.dmsExpanded)
        assertEquals(listOf<SidebarSectionKey>(SidebarSectionKey.Channels), port.sessions.getValue("demo/1").pulls.last().collapsed)
    }

    @Test
    fun aFailureAfterTheSidebarLoadedIsABannerWithRetry() {
        val c = controller()
        c.start()
        drain()
        port.listener!!.onReady()
        drain()
        val s = port.sessions.getValue("demo/1")
        port.listener!!.onFailed(SessionFailure("lost", expired = false, canRetry = true))
        drain()
        assertEquals(HomeBody.SIDEBAR, homeBody(c.state, entryExpired = false))
        assertEquals("lost", c.state.banner()?.text)
        c.retry()
        drain()
        assertEquals(1, s.retries)
        assertNull(c.state.banner())
    }

    @Test
    fun bodyChoice() {
        val view = sidebar(row("C1"))
        val failure = SessionFailure("x", expired = false, canRetry = true)
        val expired = SessionFailure("x", expired = true, canRetry = false)
        assertEquals(HomeBody.LOADING, homeBody(null, false))
        assertEquals(HomeBody.LOADING, homeBody(HomeState(), false))
        assertEquals(HomeBody.EXPIRED, homeBody(null, true))
        assertEquals(HomeBody.EXPIRED, homeBody(HomeState(sidebar = view, failure = expired), false))
        assertEquals(HomeBody.SIDEBAR, homeBody(HomeState(sidebar = view), false))
        assertEquals(HomeBody.SIDEBAR, homeBody(HomeState(sidebar = view, failure = failure), false))
        assertEquals(HomeBody.FAILURE, homeBody(HomeState(failure = failure), false))
        assertNull(HomeState(failure = failure).banner())
        assertNull(HomeState(sidebar = view, failure = expired).banner())
        assertNull(HomeState(sidebar = view).banner())
    }
}
