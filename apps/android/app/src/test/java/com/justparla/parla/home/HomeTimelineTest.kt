package com.justparla.parla.home

import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.TapAction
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

    private fun tapped(action: TapAction): Pair<HomeController, MutableList<String>> {
        val (c, _) = opened()
        c.openTimeline("C1", "general")
        drain()
        port.tapResult = { action }
        val urls = mutableListOf<String>()
        c.timeline!!.tap(RunTarget.Link("https://example.com")) { urls += it }
        drain()
        return c to urls
    }

    @Test
    fun aTapAsksTheCoreWithTheWorkspaceKey() {
        tapped(TapAction.None)
        assertEquals(listOf("demo/1" to RunTarget.Link("https://example.com")), port.taps)
    }

    @Test
    fun openUrlHandsTheUrlToTheOpener() {
        val (_, urls) = tapped(TapAction.OpenUrl("https://example.com"))
        assertEquals(listOf("https://example.com"), urls)
    }

    @Test
    fun openConversationInThisWorkspaceOpensItAndFocusesTheMessage() {
        val (c, urls) = tapped(TapAction.OpenConversation("demo/1", "C2", "1.5"))
        val s = port.sessions.getValue("demo/1")
        assertEquals("C2", c.timeline?.conversation)
        assertTrue(s.opens.contains("C2"))
        assertEquals(listOf("C2" to "1.5"), s.focusedMessages)
        assertTrue(urls.isEmpty())
    }

    @Test
    fun openConversationWithoutAMessageOnlyOpens() {
        val (c, _) = tapped(TapAction.OpenConversation("demo/1", "C2", null))
        assertEquals("C2", c.timeline?.conversation)
        assertTrue(port.sessions.getValue("demo/1").focusedMessages.isEmpty())
    }

    @Test
    fun openConversationAlreadyOpenOnlyFocusesTheMessage() {
        val (c, _) = tapped(TapAction.OpenConversation("demo/1", "C1", "2.0"))
        val s = port.sessions.getValue("demo/1")
        assertEquals(1, s.opens.count { it == "C1" })
        assertEquals("C1", c.timeline?.conversation)
        assertEquals(listOf("C1" to "2.0"), s.focusedMessages)
    }

    @Test
    fun openThreadOpensTheConversationAtItsRoot() {
        val (c, _) = tapped(TapAction.OpenThread("demo/1", "C2", "3.0", null))
        assertEquals("C2", c.timeline?.conversation)
        assertEquals(listOf("C2" to "3.0"), port.sessions.getValue("demo/1").focusedMessages)
    }

    @Test
    fun anotherWorkspaceShowPersonAndNoneDoNothing() {
        for (action in listOf(
            TapAction.OpenConversation("other/9", "C2", "1.5"),
            TapAction.ShowPerson("demo/1", "U1"),
            TapAction.None,
        )) {
            val (c, urls) = tapped(action)
            assertEquals("C1", c.timeline?.conversation)
            assertTrue(urls.isEmpty())
            assertTrue(port.sessions.getValue("demo/1").focusedMessages.isEmpty())
            c.end()
            drain()
            port.sessions.clear()
            port.opened.clear()
            port.taps.clear()
        }
    }

    @Test
    fun aTapAfterEndIsIgnored() {
        val (c, _) = opened()
        c.openTimeline("C1", "general")
        drain()
        val t = c.timeline!!
        port.tapResult = { TapAction.OpenUrl("https://example.com") }
        c.end()
        val urls = mutableListOf<String>()
        t.tap(RunTarget.Link("https://example.com")) { urls += it }
        drain()
        assertTrue(port.taps.isEmpty())
        assertTrue(urls.isEmpty())
    }

    @Test
    fun aResultThatArrivesAfterEndIsDropped() {
        val (c, _) = opened()
        c.openTimeline("C1", "general")
        drain()
        port.tapResult = { TapAction.OpenUrl("https://example.com") }
        val urls = mutableListOf<String>()
        c.timeline!!.tap(RunTarget.Link("https://example.com")) { urls += it }
        bg.runAll()
        c.end()
        drain()
        assertTrue(urls.isEmpty())
    }

    @Test
    fun aResultThatArrivesAfterLeavingTheConversationIsDropped() {
        val (c, _) = opened()
        c.openTimeline("C1", "general")
        drain()
        port.tapResult = { TapAction.OpenConversation("demo/1", "C2", null) }
        c.timeline!!.tap(RunTarget.Link("https://example.com")) {}
        bg.runAll()
        c.closeTimeline()
        drain()
        assertNull(c.timeline)
        assertTrue(!port.sessions.getValue("demo/1").opens.contains("C2"))
    }
}
