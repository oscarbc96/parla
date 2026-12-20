package com.justparla.parla.home

import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.TimelineView
import com.justparla.parla.core.TopEdgeView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

// Home's one session and listener also feed the open conversation.
class HomeTimelineTest {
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

    private fun opened(): Pair<HomeController, FakeSession> {
        val c = controller()
        c.start()
        drain()
        return c to port.sessions.getValue("demo/1")
    }

    @Test
    fun openingAConversationUsesTheSameSessionAndListener() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        drain()
        assertEquals(1, port.opened.size)
        assertEquals(listOf("C1"), s.opens)
        assertEquals("general", c.timeline?.title)
    }

    @Test
    fun theListenerPullsTheTimelineOnlyForItsConversation() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        drain()
        val base = s.timelineRequests.size
        port.listener!!.onChanged(listOf(ChangeKind.Timeline("C2")))
        drain()
        assertEquals(base, s.timelineRequests.size)
        port.listener!!.onChanged(listOf(ChangeKind.Timeline("C1")))
        drain()
        assertEquals(base + 1, s.timelineRequests.size)
    }

    @Test
    fun closingBlursAndStopsTheFanOut() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        drain()
        c.closeTimeline()
        drain()
        assertNull(c.timeline)
        assertEquals(1, s.blurs)
        val base = s.timelineRequests.size
        port.listener!!.onChanged(listOf(ChangeKind.Timeline("C1")))
        drain()
        assertEquals(base, s.timelineRequests.size)
    }

    @Test
    fun endBlursTheOpenConversationBeforeTheSessionEnds() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        drain()
        c.end()
        drain()
        assertEquals(1, s.blurs)
        assertEquals(1, s.ends)
        assertNull(c.timeline)
    }

    @Test
    fun pauseAndResumeReachTheTimeline() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        drain()
        c.pause()
        val base = s.timelineRequests.size
        c.resume()
        drain()
        assertTrue(s.timelineRequests.size > base)
        assertNotNull(c.timeline)
    }

    @Test
    fun openingBeforeTheSessionIsBoundDoesNothing() {
        val c = controller()
        c.start()
        c.openTimeline("C1", "general")
        assertNull(c.timeline)
    }

    private fun refreshing(at: Long = 1_005L) {
        port.sessions.getOrPut("demo/1") { FakeSession("demo/1") }.timelineView =
            TimelineView("C1", TopEdgeView.None, emptyList(), true, at, null)
    }

    @Test
    fun switchingConversationsBlursTheFirstBeforeOpeningTheSecond() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        c.openTimeline("C2", "random")
        drain()
        assertEquals(
            listOf("open:C1", "focus:C1:true", "blur", "open:C2", "focus:C2:true"),
            s.events,
        )
        assertEquals("C2", c.timeline?.conversation)
    }

    @Test
    fun openingWhilePausedHasNoTimerAndPullsOnResume() {
        val (c, s) = opened()
        refreshing()
        c.pause()
        c.openTimeline("C1", "general")
        drain()
        assertTrue(scheduler.live.isEmpty())
        val base = s.timelineRequests.size
        c.resume()
        drain()
        assertEquals(base + 1, s.timelineRequests.size)
        assertEquals(1, scheduler.live.size)
    }

    @Test
    fun homePauseDropsTheTimelineTimer() {
        val (c, _) = opened()
        refreshing()
        c.openTimeline("C1", "general")
        drain()
        assertEquals(1, scheduler.live.size)
        c.pause()
        assertTrue(scheduler.live.isEmpty())
    }

    @Test
    fun aMembersChangeFansOutToTheOpenTimeline() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        drain()
        val base = s.timelineRequests.size
        port.listener!!.onChanged(listOf(ChangeKind.Members))
        drain()
        assertEquals(base + 1, s.timelineRequests.size)
    }

    @Test
    fun aFailureClosesTheOpenTimeline() {
        for (expired in listOf(true, false)) {
            val (c, s) = opened()
            c.openTimeline("C1", "general")
            drain()
            port.listener!!.onFailed(SessionFailure("down", expired = expired, canRetry = !expired))
            drain()
            assertNull(c.timeline)
            assertEquals("down", c.state.failure?.text)
            assertTrue(s.events.last() == "blur")
        }
    }
}
