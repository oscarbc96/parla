package com.justparla.parla.conversation

import com.justparla.parla.core.ComposerRequest
import com.justparla.parla.core.ComposerView
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.ScrollTo
import com.justparla.parla.core.ThreadView
import com.justparla.parla.core.TopEdgeView
import com.justparla.parla.home.FakeScheduler
import com.justparla.parla.home.FakeSession
import com.justparla.parla.home.QueueExecutor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ThreadControllerTest {
    private val session = FakeSession()
    private val bg = QueueExecutor()
    private val main = QueueExecutor()
    private val scheduler = FakeScheduler()
    private val nowMillis = 1_000_000L

    private fun controller(reply: String? = null) = ThreadController(
        session, "C1", "1.0", reply, { main.execute(it) }, bg, scheduler, { nowMillis }, { "Europe/Madrid" },
    )

    private fun drain() {
        var guard = 0
        while ((bg.queue.isNotEmpty() || main.queue.isNotEmpty()) && guard++ < 100) {
            bg.runAll()
            main.runAll()
        }
    }

    private fun view(refreshAt: Long? = null) = ThreadView(null, TopEdgeView.None, emptyList(), null, "Thread in #general", refreshAt, true)

    @Test
    fun startOpensFocusesAtTheBottomAndPulls() {
        val c = controller(reply = "1.5")
        c.start()
        drain()
        assertEquals(listOf(Triple("C1", "1.0", "1.5" as String?)), session.openedThreads)
        assertEquals(listOf("openThread:C1:1.0:1.5", "focusThread:C1:1.0:false"), session.events)
        val r = session.threadRequests.single()
        assertEquals("C1", r.conversation)
        assertEquals("1.0", r.root)
        assertEquals(1_000L, r.now)
        assertEquals("Europe/Madrid", r.tz)
        assertNotNull(c.view)
    }

    @Test
    fun startTwiceOpensOnce() {
        val c = controller()
        c.start()
        c.start()
        drain()
        assertEquals(1, session.openedThreads.size)
    }

    @Test
    fun leaveClosesExactlyOnceEvenWhenStoppedTwice() {
        val c = controller()
        c.start()
        drain()
        c.leave()
        c.leave()
        drain()
        assertEquals(listOf("C1" to "1.0"), session.closedThreads)
        assertEquals(1, session.blurs)
        assertEquals(1, session.openedThreads.size)
    }

    @Test
    fun leaveWithoutStartClosesNothing() {
        val c = controller()
        c.leave()
        drain()
        assertTrue(session.closedThreads.isEmpty())
    }

    @Test
    fun leaveBeforeTheOpenRanKeepsThePairInOrder() {
        val c = controller()
        c.start()
        c.leave()
        drain()
        assertEquals(
            listOf("openThread:C1:1.0:null", "focusThread:C1:1.0:false", "closeThread:C1:1.0", "blur"),
            session.events,
        )
    }

    @Test
    fun nothingRunsAfterLeave() {
        session.threadView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        c.leave()
        assertTrue(scheduler.live.isEmpty())
        c.pull()
        c.retry()
        c.atBottom(false)
        c.pause()
        c.resume()
        drain()
        assertEquals(1, session.threadRequests.size)
        assertTrue(session.threadRetries.isEmpty())
        assertEquals(1, session.threadFocuses.size)
    }

    @Test
    fun aViewThatArrivesAfterLeaveIsDropped() {
        val c = controller()
        c.start()
        bg.runAll()
        c.leave()
        drain()
        assertNull(c.view)
        assertTrue(scheduler.tasks.isEmpty())
    }

    @Test
    fun aNewerPullWinsOverAnOlderOne() {
        val c = controller()
        c.start()
        bg.runAll()
        c.pull()
        drain()
        assertNotNull(c.view)
        assertEquals(2, session.threadRequests.size)
    }

    private fun loaded() = ThreadView(null, TopEdgeView.None, emptyList(), null, "T", null, true)

    @Test
    fun openSendsFocusFalseNeverTrue() {
        val c = controller()
        c.start()
        drain()
        assertEquals(listOf(Triple("C1", "1.0", false)), session.threadFocuses)
    }

    @Test
    fun aBottomReportWhileLoadingIsIgnored() {
        session.threadView = ThreadView(null, TopEdgeView.Loading("..."), emptyList(), null, "T", null, false)
        val c = controller()
        c.start()
        drain()
        c.atBottom(true)
        drain()
        assertEquals(listOf(Triple("C1", "1.0", false)), session.threadFocuses)
        assertFalse(c.reporting)
        session.threadView = loaded()
        c.pull()
        drain()
        assertTrue(c.reporting)
        c.atBottom(true)
        drain()
        assertEquals(Triple("C1", "1.0", true), session.threadFocuses.last())
    }

    @Test
    fun aBottomReportBeforeTheJumpHasScrolledIsIgnored() {
        session.threadView = ThreadView(null, TopEdgeView.None, emptyList(), ScrollTo("m/1", 1uL), "T", null, true)
        val c = controller(reply = "1.5")
        c.start()
        drain()
        assertFalse(c.reporting)
        c.atBottom(true)
        drain()
        assertEquals(1, session.threadFocuses.size)
        c.jumpDone()
        assertTrue(c.reporting)
        c.atBottom(true)
        drain()
        assertEquals(listOf(false, true), session.threadFocuses.map { it.third })
    }

    @Test
    fun aReplyThatNeverAppearsDoesNotWedgeReporting() {
        session.threadView = loaded()
        val c = controller(reply = "1.5")
        c.start()
        drain()
        assertTrue(c.reporting)
        c.atBottom(true)
        drain()
        assertEquals(Triple("C1", "1.0", true), session.threadFocuses.last())
    }

    @Test
    fun aFailedPageKeepsWaitingForTheReply() {
        session.threadView = ThreadView(null, TopEdgeView.Failed("t", "h", "r"), emptyList(), null, "T", null, false)
        val c = controller(reply = "1.5")
        c.start()
        drain()
        assertFalse(c.reporting)
        c.atBottom(true)
        drain()
        assertEquals(1, session.threadFocuses.size)
        session.threadView = ThreadView(null, TopEdgeView.None, emptyList(), ScrollTo("m/1", 1uL), "T", null, true)
        c.pull()
        drain()
        assertFalse(c.reporting)
        c.jumpDone()
        assertTrue(c.reporting)
    }

    @Test
    fun leavingWithoutBlurKeepsTheNewFocus() {
        val c = controller()
        c.start()
        drain()
        c.leave(blur = false)
        drain()
        assertEquals(0, session.blurs)
        assertEquals(listOf("C1" to "1.0"), session.closedThreads)
    }

    @Test
    fun theJumpAloneDoesNotStartReportingBeforeThePageLands() {
        session.threadView = ThreadView(null, TopEdgeView.Loading("..."), emptyList(), null, "T", null, false)
        val c = controller(reply = "1.5")
        c.start()
        drain()
        c.jumpDone()
        assertFalse(c.reporting)
    }

    @Test
    fun atBottomRefocusesOnlyWhenItChanges() {
        session.threadView = loaded()
        val c = controller()
        c.start()
        drain()
        c.atBottom(false)
        drain()
        assertEquals(1, session.threadFocuses.size)
        c.atBottom(true)
        c.atBottom(true)
        c.atBottom(false)
        c.atBottom(true)
        drain()
        assertEquals(listOf(false, true, false, true), session.threadFocuses.map { it.third })
    }

    @Test
    fun retryForwardsToTheThread() {
        val c = controller()
        c.start()
        drain()
        c.retry()
        drain()
        assertEquals(listOf("C1" to "1.0"), session.threadRetries)
    }

    @Test
    fun backgroundBlursAndForegroundFocusesAgainAndPullsOnce() {
        session.threadView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        assertEquals(1, scheduler.live.size)
        c.pause()
        drain()
        assertEquals(1, session.blurs)
        assertTrue(scheduler.live.isEmpty())
        c.pause()
        drain()
        assertEquals(1, session.blurs)
        c.atBottom(true)
        drain()
        val pulls = session.threadRequests.size
        c.resume()
        drain()
        assertEquals(pulls + 1, session.threadRequests.size)
        assertEquals(Triple("C1", "1.0", true), session.threadFocuses.last())
        assertEquals(1, scheduler.live.size)
        // A pause with the thread still open does not close it.
        assertTrue(session.closedThreads.isEmpty())
    }

    @Test
    fun oneRefreshTimerReplacedByEachView() {
        session.threadView = view(refreshAt = 1_005L)
        val c = controller()
        c.start()
        drain()
        assertEquals(5_000L, scheduler.live.single().delayMillis)
        c.pull()
        drain()
        assertEquals(2, scheduler.tasks.size)
        assertEquals(1, scheduler.live.size)
        scheduler.fire()
        drain()
        assertEquals(3, session.threadRequests.size)
    }

    @Test
    fun noRefreshAtMeansNoTimerAndAFailedPullKeepsTheOldOne() {
        val c = controller()
        c.start()
        drain()
        assertTrue(scheduler.tasks.isEmpty())
        session.threadView = view(refreshAt = 1_005L)
        c.pull()
        drain()
        val timer = scheduler.live.single()
        session.failThread = true
        c.pull()
        drain()
        assertEquals(listOf(timer), scheduler.live)
    }

    @Test
    fun scrollTargetIsEmittedOncePerSeq() {
        val c = controller()
        assertNull(c.scrollTarget(null))
        val first = ScrollTo("m/1", 1uL)
        assertEquals("m/1", c.scrollTarget(first))
        assertNull(c.scrollTarget(first))
        assertEquals("m/1", c.scrollTarget(ScrollTo("m/1", 2uL)))
    }

    @Test
    fun theComposerIsTheThreadsAndSendsWithBroadcast() {
        session.composerView = ComposerView("", "Reply", true, "Also send to #general")
        val c = controller()
        c.start()
        drain()
        assertEquals(listOf(ComposerRequest("C1", "1.0")), session.composerRequests)
        assertEquals("Also send to #general", c.composer.alsoSendLabel)
        c.composer.onTextChange("hi")
        c.chooseAlsoSend(true)
        drain()
        c.send()
        drain()
        assertEquals(listOf(Triple(ComposerRequest("C1", "1.0"), "hi", true)), session.sends)
        assertEquals(1, c.sendCount)
        // The choice does not carry over to the next reply.
        assertFalse(c.alsoSend)
        c.composer.onTextChange("again")
        drain()
        c.send()
        drain()
        assertEquals(false, session.sends.last().third)
    }

    @Test
    fun withoutALabelTheChoiceIsNotSent() {
        session.composerView = ComposerView("", "Reply", true, null)
        val c = controller()
        c.start()
        drain()
        c.chooseAlsoSend(true)
        c.composer.onTextChange("hi")
        drain()
        c.send()
        drain()
        assertEquals(false, session.sends.single().third)
    }

    @Test
    fun aSendAfterLeaveDoesNothing() {
        session.composerView = ComposerView("hi", "Reply", true, "Also send")
        val c = controller()
        c.start()
        drain()
        c.leave()
        c.send()
        drain()
        assertTrue(session.sends.isEmpty())
    }

    @Test
    fun tapsGoToTheHomeSeamUntilLeft() {
        val seen = mutableListOf<RunTarget>()
        val c = ThreadController(
            session, "C1", "1.0", null, { main.execute(it) }, bg, scheduler, { nowMillis }, { "UTC" },
            tap = { t, _ -> seen += t },
        )
        c.tap(RunTarget.Broadcast) {}
        c.leave()
        c.tap(RunTarget.Broadcast) {}
        assertEquals(listOf<RunTarget>(RunTarget.Broadcast), seen)
    }

    @Test
    fun aShutDownExecutorIsSafe() {
        val c = controller()
        c.start()
        drain()
        bg.rejecting = true
        c.pull()
        c.atBottom(false)
        c.retry()
        c.pause()
        c.resume()
        c.leave()
        assertEquals(1, session.threadRequests.size)
    }
}
