package com.justparla.parla.home

import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SidebarSectionKey
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.Executor

// The Home state holder without the native library: everything runs inline.
class HomeControllerTest {
    private val now = 1_000_000L // millis
    private val port = FakePort()
    private val scheduler = FakeScheduler()
    private val inline = Executor { it.run() }

    private fun controller(key: String = "demo/1") =
        HomeController(port, key, { it.run() }, inline, scheduler) { now }

    private fun ready(c: HomeController): FakeSession {
        c.start()
        port.listener!!.onReady()
        return port.sessions.getValue("demo/1")
    }

    @Test
    fun readyPullsTheSidebar() {
        val c = controller()
        val s = ready(c)
        assertEquals(1, s.pulls.size)
        assertEquals(s.view, c.state.sidebar)
    }

    @Test
    fun repullsOnlyOnAffectedKinds() {
        val c = controller()
        val s = ready(c)
        port.listener!!.onChanged(listOf(ChangeKind.CONNECTION, ChangeKind.SESSION))
        assertEquals(1, s.pulls.size)
        port.listener!!.onChanged(listOf(ChangeKind.SIDEBAR))
        assertEquals(2, s.pulls.size)
    }

    @Test
    fun selectStoresTheReturnedRequestAndPullsWithIt() {
        val c = controller()
        val s = ready(c)
        s.selectResult = { r, id -> r.copy(selected = id, pinned = id) }
        c.select("C2")
        assertEquals("C2", c.state.request.selected)
        assertEquals("C2", c.state.request.pinned)
        assertEquals("C2", s.pulls.last().selected)
        assertEquals(null to "C2", s.selects.single().let { it.first.selected to it.second })
    }

    @Test
    fun foldingAndShowMoreChangeOnlyTheRequest() {
        val c = controller()
        val s = ready(c)
        c.toggleSection(SidebarSectionKey.Channels)
        assertEquals(listOf<SidebarSectionKey>(SidebarSectionKey.Channels), c.state.request.collapsed)
        assertEquals(listOf<SidebarSectionKey>(SidebarSectionKey.Channels), s.pulls.last().collapsed)
        c.toggleSection(SidebarSectionKey.Channels)
        assertTrue(c.state.request.collapsed.isEmpty())
        c.toggleDms()
        assertTrue(c.state.request.dmsExpanded)
    }

    @Test
    fun expiryRepullIsScheduledAtTheNearestEndAndCancelledByARepull() {
        val c = controller()
        val s = ready(c)
        s.view = sidebar(row("C1", withStatus = true), row("C2", withStatus = true), row("C3"), nextExpiry = 1_010)
        port.listener!!.onChanged(listOf(ChangeKind.SIDEBAR))
        // 1_010 s is 10 s after now (1_000 s).
        assertEquals(10_000L, scheduler.live.single().delayMillis)
        val before = s.pulls.size
        s.view = sidebar(row("C1", withStatus = true), nextExpiry = 1_030)
        port.listener!!.onChanged(listOf(ChangeKind.SIDEBAR))
        assertEquals(1, scheduler.live.size)
        assertEquals(1, scheduler.tasks.count { it.cancelled })
        assertEquals(30_000L, scheduler.live.single().delayMillis)
        scheduler.fire()
        assertEquals(before + 2, s.pulls.size)
    }

    @Test
    fun anExpiryAlreadyPastRepullsAtOnce() {
        val c = controller()
        val s = ready(c)
        // 990 s is before now (1_000 s): the status is gone, so the next pull is due now.
        s.view = sidebar(row("C1", withStatus = true), nextExpiry = 990)
        port.listener!!.onChanged(listOf(ChangeKind.SIDEBAR))
        assertEquals(0L, scheduler.live.single().delayMillis)
    }

    @Test
    fun noExpiryNoTimer() {
        val c = controller()
        ready(c)
        assertTrue(scheduler.tasks.isEmpty())
    }

    @Test
    fun pauseCancelsTheTimerAndResumeRepulls() {
        val c = controller()
        val s = ready(c)
        s.view = sidebar(row("C1", withStatus = true), nextExpiry = 1_010)
        port.listener!!.onChanged(listOf(ChangeKind.SIDEBAR))
        assertEquals(1, scheduler.live.size)
        c.pause()
        assertEquals(1, s.pauses)
        assertTrue(scheduler.live.isEmpty())
        val before = s.pulls.size
        c.resume()
        assertEquals(1, s.resumes)
        assertEquals(before + 1, s.pulls.size)
        assertEquals(1, scheduler.live.size)
    }

    @Test
    fun nothingHappensAfterEnd() {
        val c = controller()
        val s = ready(c)
        s.view = sidebar(row("C1", withStatus = true), nextExpiry = 1_010)
        port.listener!!.onChanged(listOf(ChangeKind.SIDEBAR))
        val before = c.state
        val pulls = s.pulls.size
        c.end()
        assertEquals(1, s.ends)
        assertEquals(1, s.closes)
        assertTrue(scheduler.live.isEmpty())
        port.listener!!.onChanged(listOf(ChangeKind.SIDEBAR))
        port.listener!!.onReady()
        port.listener!!.onFailed(SessionFailure("x", expired = true, canRetry = false))
        c.select("C2")
        c.pause()
        c.resume()
        c.end()
        assertEquals(pulls, s.pulls.size)
        assertEquals(before, c.state)
        assertEquals(1, s.ends)
        assertEquals(0, s.pauses)
        assertTrue(s.selects.isEmpty())
    }

    @Test
    fun failureShowsAndOpenFailureRetries() {
        val c = controller()
        port.failOpen = true
        c.start()
        assertEquals("failed", c.state.failure?.text)
        port.failOpen = false
        c.retry()
        assertNull(c.state.failure)
        assertEquals(1, port.opened.size)
        port.listener!!.onFailed(SessionFailure("gone", expired = true, canRetry = false))
        assertTrue(c.state.failure!!.expired)
        assertNotNull(c.state.failure)
    }
}
