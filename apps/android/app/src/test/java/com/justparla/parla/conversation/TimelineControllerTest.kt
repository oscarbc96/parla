package com.justparla.parla.conversation

import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.ScrollTo
import com.justparla.parla.core.TimelineView
import com.justparla.parla.core.TopEdgeView
import com.justparla.parla.home.FakeScheduler
import com.justparla.parla.home.FakeSession
import com.justparla.parla.home.QueueExecutor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TimelineControllerTest {
    private val session = FakeSession()
    private val bg = QueueExecutor()
    private val main = QueueExecutor()
    private val scheduler = FakeScheduler()
    private var nowMillis = 1_000_000L

    private fun controller() = TimelineController(
        session, "C1", "general", { main.execute(it) }, bg, scheduler, { nowMillis }, { "Europe/Madrid" },
    )

    private fun drain() {
        var guard = 0
        while ((bg.queue.isNotEmpty() || main.queue.isNotEmpty()) && guard++ < 100) {
            bg.runAll()
            main.runAll()
        }
    }

    private fun view(refreshAt: Long? = null) = TimelineView("C1", TopEdgeView.None, emptyList(), true, refreshAt, null)

    @Test
    fun enterOpensFocusesAndPulls() {
        val c = controller()
        c.start()
        drain()
        assertEquals(listOf("C1"), session.opens)
        assertEquals(listOf("C1" to true), session.focuses)
        assertEquals(1, session.timelineRequests.size)
        val r = session.timelineRequests.single()
        assertEquals("C1", r.conversation)
        assertEquals(1_000L, r.now)
        assertEquals("Europe/Madrid", r.tz)
        assertNotNull(c.view)
    }

    @Test
    fun startTwiceEntersOnce() {
        val c = controller()
        c.start()
        c.start()
        drain()
        assertEquals(1, session.opens.size)
    }

    @Test
    fun refreshAtSchedulesOneTimerAndEachPullReplacesIt() {
        session.timelineView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        assertEquals(1, scheduler.live.size)
        assertEquals(5_000L, scheduler.live.single().delayMillis)
        c.pull()
        drain()
        assertEquals(2, scheduler.tasks.size)
        assertEquals(1, scheduler.live.size)
        scheduler.fire()
        drain()
        assertEquals(3, session.timelineRequests.size)
    }

    @Test
    fun aFailedPullKeepsTheOldTimer() {
        session.timelineView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        val timer = scheduler.live.single()
        session.failTimeline = true
        c.pull()
        drain()
        assertEquals(listOf(timer), scheduler.live)
        assertEquals(false, timer.cancelled)
    }

    @Test
    fun aNewViewReplacesTheTimerAndOneWithoutRefreshDropsIt() {
        session.timelineView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        val first = scheduler.live.single()
        session.timelineView = view(refreshAt = null)
        c.pull()
        drain()
        assertTrue(first.cancelled)
        assertTrue(scheduler.live.isEmpty())
    }

    @Test
    fun noRefreshAtMeansNoTimer() {
        val c = controller()
        c.start()
        drain()
        assertTrue(scheduler.tasks.isEmpty())
    }

    @Test
    fun atBottomRefocusesOnlyWhenItChanges() {
        val c = controller()
        c.start()
        drain()
        c.atBottom(true)
        drain()
        assertEquals(1, session.focuses.size)
        c.atBottom(false)
        c.atBottom(false)
        c.atBottom(true)
        drain()
        assertEquals(listOf("C1" to true, "C1" to false, "C1" to true), session.focuses)
    }

    @Test
    fun loadOlderAndRetryForward() {
        val c = controller()
        c.start()
        drain()
        c.loadOlder()
        c.retry()
        drain()
        assertEquals(listOf("C1"), session.olders)
        assertEquals(listOf("C1"), session.historyRetries)
    }

    @Test
    fun leaveBlursAndNothingRunsAfterIt() {
        session.timelineView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        c.leave()
        assertTrue(scheduler.live.isEmpty())
        c.loadOlder()
        c.retry()
        c.atBottom(false)
        c.pull()
        drain()
        assertEquals(1, session.blurs)
        assertTrue(session.olders.isEmpty())
        assertTrue(session.historyRetries.isEmpty())
        assertEquals(1, session.focuses.size)
        assertEquals(1, session.timelineRequests.size)
        c.leave()
        drain()
        assertEquals(1, session.blurs)
    }

    @Test
    fun leaveBeforeThePullLandsDropsTheView() {
        val c = controller()
        c.start()
        bg.runAll()
        c.leave()
        drain()
        assertNull(c.view)
        assertTrue(scheduler.tasks.isEmpty())
    }

    @Test
    fun pauseDropsTheTimerAndResumePullsOnce() {
        session.timelineView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        c.pause()
        assertTrue(scheduler.live.isEmpty())
        c.pull()
        drain()
        assertTrue(scheduler.live.isEmpty())
        val before = session.timelineRequests.size
        c.resume()
        drain()
        assertEquals(before + 1, session.timelineRequests.size)
        assertEquals(1, scheduler.live.size)
    }

    @Test
    fun aShutDownExecutorIsSafe() {
        val c = controller()
        c.start()
        drain()
        bg.rejecting = true
        c.pull()
        c.atBottom(false)
        c.loadOlder()
        c.retry()
        c.pause()
        c.resume()
        c.leave()
        assertEquals(1, session.timelineRequests.size)
    }

    @Test
    fun pauseAndLeaveReachTheComposer() {
        val c = controller()
        c.start()
        drain()
        c.pause()
        drain()
        assertEquals(1, session.leftComposers.size)
        c.leave()
        drain()
        assertEquals(2, session.leftComposers.size)
    }

    @Test
    fun sendBumpsTheSendCount() {
        val c = controller()
        c.start()
        drain()
        c.composer.onTextChange("hi")
        drain()
        assertEquals(0, c.sendCount)
        c.send()
        drain()
        assertEquals(1, c.sendCount)
    }

    @Test
    fun scrollTargetIsEmittedOncePerSeq() {
        val c = controller()
        assertNull(c.scrollTarget(null))
        val first = ScrollTo("m/1", 1uL)
        assertEquals("m/1", c.scrollTarget(first))
        assertNull(c.scrollTarget(first))
        assertEquals("m/1", c.scrollTarget(ScrollTo("m/1", 2uL)))
        assertNull(c.scrollTarget(ScrollTo("m/1", 2uL)))
        assertNull(c.scrollTarget(null))
    }

    @Test
    fun tapsGoToTheHomeSeamUntilLeft() {
        val seen = mutableListOf<RunTarget>()
        val c = TimelineController(
            session, "C1", "general", { main.execute(it) }, bg, scheduler, { nowMillis }, { "UTC" },
            tap = { t, _ -> seen += t },
        )
        c.tap(RunTarget.Broadcast) {}
        c.leave()
        c.tap(RunTarget.Broadcast) {}
        assertEquals(listOf<RunTarget>(RunTarget.Broadcast), seen)
    }
}
