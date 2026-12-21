package com.justparla.parla.home

import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.TapAction
import com.justparla.parla.core.TimelineView
import com.justparla.parla.core.TopEdgeView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
    fun openThreadOpensTheThreadWithTheReplyAndKeepsTheConversationUnderIt() {
        val (c, _) = tapped(TapAction.OpenThread("demo/1", "C2", "3.0", "3.5"))
        val s = port.sessions.getValue("demo/1")
        assertEquals("C1", c.timeline?.conversation)
        assertEquals("C2", c.thread?.conversation)
        assertEquals("3.0", c.thread?.root)
        assertEquals(listOf(Triple("C2", "3.0", "3.5" as String?)), s.openedThreads)
        assertTrue(s.focusedMessages.isEmpty())
    }

    @Test
    fun openThreadInAnotherWorkspaceDoesNothing() {
        val (c, _) = tapped(TapAction.OpenThread("other/9", "C2", "3.0", null))
        assertNull(c.thread)
        assertTrue(port.sessions.getValue("demo/1").openedThreads.isEmpty())
    }

    @Test
    fun theRepliesRowOpensTheThreadWithoutAReply() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        drain()
        c.timeline!!.openThread("2.0")
        drain()
        assertEquals("2.0", c.thread?.root)
        assertEquals(listOf(Triple("C1", "2.0", null as String?)), s.openedThreads)
    }

    @Test
    fun closingTheThreadClosesItOnceAndRefocusesTheConversation() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        c.timeline!!.atBottom(false)
        drain()
        c.openThread("C1", "2.0", null)
        drain()
        c.closeThread()
        c.closeThread()
        drain()
        assertNull(c.thread)
        assertEquals(listOf("C1" to "2.0"), s.closedThreads)
        assertEquals(listOf("C1" to true, "C1" to false, "C1" to false), s.focuses)
        assertNotNull(c.timeline)
    }

    @Test
    fun openingAnotherThreadClosesTheFirstSoOpensAndClosesPair() {
        val (c, s) = opened()
        c.openThread("C1", "2.0", null)
        c.openThread("C1", "3.0", "3.1")
        drain()
        assertEquals(listOf("C1" to "2.0"), s.closedThreads)
        c.end()
        drain()
        assertEquals(listOf("C1" to "2.0", "C1" to "3.0"), s.closedThreads)
        assertEquals(2, s.openedThreads.size)
    }

    @Test
    fun openingAnotherThreadKeepsTheThreadFocusedNotBlurred() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        c.openThread("C1", "2.0", null)
        drain()
        val blursBefore = s.blurs
        c.openThread("C1", "3.0", null)
        drain()
        assertEquals(blursBefore, s.blurs)
        assertEquals("openThread:C1:3.0:null", s.events.last { it.startsWith("openThread") })
        assertTrue(s.events.indexOf("closeThread:C1:2.0") > s.events.indexOf("openThread:C1:3.0:null"))
    }

    @Test
    fun theSameThreadNeverDropsToZeroViewers() {
        val (c, s) = opened()
        c.openThread("C1", "2.0", null)
        c.openThread("C1", "2.0", "2.5")
        drain()
        var viewers = 0
        var min = Int.MAX_VALUE
        for (e in s.events) {
            if (e.startsWith("openThread:C1:2.0")) viewers++
            if (e == "closeThread:C1:2.0") { viewers--; min = minOf(min, viewers) }
        }
        assertEquals(1, viewers)
        assertTrue(min >= 1)
        c.closeThread()
        drain()
        assertEquals(s.openedThreads.size, s.closedThreads.size)
    }

    @Test
    fun aCoveredConversationDoesNotReportItsBottomUntilTheThreadCloses() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        c.timeline!!.atBottom(true)
        drain()
        val before = s.focuses.size
        c.openThread("C1", "2.0", null)
        c.timeline!!.atBottom(false)
        drain()
        assertEquals(before, s.focuses.size)
        c.closeThread()
        drain()
        assertEquals("C1" to false, s.focuses.last())
    }

    @Test
    fun theListenerPullsTheThreadOnlyForItsThread() {
        val (c, s) = opened()
        c.openThread("C1", "2.0", null)
        drain()
        val base = s.threadRequests.size
        port.listener!!.onChanged(listOf(ChangeKind.Thread("C1", "9.0")))
        port.listener!!.onChanged(listOf(ChangeKind.Timeline("C1")))
        drain()
        assertEquals(base, s.threadRequests.size)
        port.listener!!.onChanged(listOf(ChangeKind.Thread("C1", "2.0")))
        drain()
        assertEquals(base + 1, s.threadRequests.size)
        port.listener!!.onChanged(listOf(ChangeKind.Members))
        drain()
        assertEquals(base + 2, s.threadRequests.size)
    }

    @Test
    fun leavingTheConversationOrFailingClosesTheThread() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        c.openThread("C1", "2.0", null)
        drain()
        port.listener!!.onFailed(SessionFailure("down", expired = false, canRetry = true))
        drain()
        assertNull(c.thread)
        assertEquals(listOf("C1" to "2.0"), s.closedThreads)
    }

    @Test
    fun aTapInTheThreadThatArrivesAfterItClosedIsDropped() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        c.openThread("C1", "2.0", null)
        drain()
        port.tapResult = { TapAction.OpenThread("demo/1", "C2", "5.0", null) }
        c.thread!!.tap(RunTarget.Link("https://example.com")) {}
        bg.runAll()
        c.closeThread()
        drain()
        assertNull(c.thread)
        assertTrue(s.openedThreads.none { it.second == "5.0" })
    }

    @Test
    fun aTapInTheThreadCanOpenAConversationAndLeavesTheThread() {
        val (c, s) = opened()
        c.openTimeline("C1", "general")
        c.openThread("C1", "2.0", null)
        drain()
        port.tapResult = { TapAction.OpenConversation("demo/1", "C2", null) }
        c.thread!!.tap(RunTarget.Link("https://example.com")) {}
        drain()
        assertNull(c.thread)
        assertEquals("C2", c.timeline?.conversation)
        assertEquals(listOf("C1" to "2.0"), s.closedThreads)
    }

    @Test
    fun pauseAndResumeReachTheThread() {
        val (c, s) = opened()
        c.openThread("C1", "2.0", null)
        drain()
        c.pause()
        drain()
        assertEquals(1, s.blurs)
        val base = s.threadRequests.size
        c.resume()
        drain()
        assertEquals(base + 1, s.threadRequests.size)
    }

    private fun profileView(dm: String? = null, pending: Boolean = false) = com.justparla.parla.core.ProfileView(
        com.justparla.parla.core.ProfileTop.Loaded, "Ana", null, null, null, "A",
        com.justparla.parla.core.PresenceView(com.justparla.parla.core.PresenceKind.ACTIVE, "Active"),
        null, null, null, emptyList(), false, true, "Message", null, null, pending, "Opening the conversation", dm, "Ana", null,
    )

    @Test
    fun showPersonOpensTheProfileOverTheConversationAndBackKeepsIt() {
        val (c, s) = opened()
        s.profileView = profileView()
        c.openTimeline("C1", "general")
        port.tapResult = { TapAction.ShowPerson("demo/1", "U1") }
        c.timeline!!.tap(RunTarget.User("U1", false)) {}
        drain()
        assertEquals("U1", c.profile?.user)
        assertEquals("C1", c.timeline?.conversation)
        assertEquals(listOf("U1"), s.openedProfiles)
        c.closeProfile()
        drain()
        assertNull(c.profile)
        assertEquals("C1", c.timeline?.conversation)
        assertEquals(listOf("U1"), s.closedProfiles)
    }

    @Test
    fun profileChangesPullOnlyTheOpenPerson() {
        val (c, s) = opened()
        s.profileView = profileView()
        c.openTimeline("C1", "general")
        c.openProfile("U1")
        drain()
        val base = s.profileRequests.size
        port.listener!!.onChanged(listOf(ChangeKind.Profile("U2")))
        port.listener!!.onChanged(listOf(ChangeKind.Timeline("C1")))
        drain()
        assertEquals(base, s.profileRequests.size)
        port.listener!!.onChanged(listOf(ChangeKind.Profile("U1")))
        drain()
        assertEquals(base + 1, s.profileRequests.size)
    }

    @Test
    fun reopeningTheSamePersonKeepsViewersBalanced() {
        val (c, s) = opened()
        s.profileView = profileView()
        c.openProfile("U1")
        drain()
        c.openProfile("U1")
        drain()
        assertEquals(listOf("U1", "U1"), s.openedProfiles)
        assertEquals(listOf("U1"), s.closedProfiles)
        c.end()
        drain()
        assertEquals(listOf("U1", "U1"), s.closedProfiles)
    }

    @Test
    fun messageFromTheProfileClosesItAndShowsTheConversation() {
        val (c, s) = opened()
        s.profileView = profileView()
        s.messageOutcome = com.justparla.parla.core.MessageOutcome.Open("D1")
        c.openTimeline("C1", "general")
        c.openThread("C1", "2.0", null)
        c.openProfile("U1")
        drain()
        c.profile!!.message()
        drain()
        assertNull(c.profile)
        assertNull(c.thread)
        assertEquals("D1", c.timeline?.conversation)
        assertEquals(listOf("U1"), s.closedProfiles)
    }

    @Test
    fun anotherWorkspaceShowPersonAndNoneDoNothing() {
        for (action in listOf(
            TapAction.OpenConversation("other/9", "C2", "1.5"),
            TapAction.ShowPerson("other/9", "U1"),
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

    private fun profileOver(dm: String? = null): Pair<HomeController, FakeSession> {
        val (c, s) = opened()
        s.profileView = profileView(dm)
        c.openTimeline("C1", "general")
        drain()
        return c to s
    }

    @Test
    fun pendingMessageThenAConversationsChangeOpensTheDirectMessage() {
        val (c, s) = profileOver()
        s.messageOutcome = com.justparla.parla.core.MessageOutcome.Pending
        c.openProfile("U1")
        drain()
        c.profile!!.message()
        drain()
        assertEquals(listOf("U1"), s.messaged)
        s.profileView = profileView(dm = "D1")
        port.listener!!.onChanged(listOf(ChangeKind.Conversations))
        drain()
        assertNull(c.profile)
        assertEquals("D1", c.timeline?.conversation)
        assertEquals(listOf("U1"), s.closedProfiles)
    }

    @Test
    fun aFailedSessionClosesTheProfile() {
        val (c, s) = profileOver()
        c.openProfile("U1")
        drain()
        port.listener!!.onFailed(SessionFailure("down", expired = false, canRetry = true))
        drain()
        assertNull(c.profile)
        assertNull(c.timeline)
        assertEquals(listOf("U1"), s.closedProfiles)
    }

    @Test
    fun closingTheTimelineWithAProfileOpenClosesTheProfileOnce() {
        val (c, s) = profileOver()
        c.openProfile("U1")
        drain()
        c.closeTimeline()
        drain()
        assertNull(c.profile)
        assertNull(c.timeline)
        assertEquals(listOf("U1"), s.closedProfiles)
        assertEquals(1, s.blurs)
    }

    @Test
    fun pauseAndResumeReachTheProfile() {
        val (c, s) = profileOver()
        c.openProfile("U1")
        drain()
        c.pause()
        drain()
        val base = s.profileRequests.size
        c.resume()
        drain()
        assertEquals(base + 1, s.profileRequests.size)
    }

    @Test
    fun aProfileReplacesTheOneOpenAndBackReturnsToTheConversation() {
        val (c, s) = profileOver()
        c.openProfile("U1")
        c.openProfile("U2")
        drain()
        assertEquals("U2", c.profile?.user)
        assertEquals(listOf("U1"), s.closedProfiles)
        c.closeProfile()
        drain()
        assertNull(c.profile)
        assertEquals("C1", c.timeline?.conversation)
        assertEquals(listOf("U1", "U2"), s.closedProfiles)
    }

    @Test
    fun aTapFromACoveredLayerIsDropped() {
        val (c, _) = profileOver()
        val covered = c.timeline!!
        c.openProfile("U1")
        drain()
        port.tapResult = { TapAction.OpenUrl("https://example.com") }
        val urls = mutableListOf<String>()
        covered.tap(RunTarget.Link("https://example.com")) { urls += it }
        drain()
        assertTrue(urls.isEmpty())
        assertTrue(port.taps.isEmpty())
        c.profile!!.tap(RunTarget.Link("https://example.com")) { urls += it }
        drain()
        assertEquals(listOf("https://example.com"), urls)
    }

    @Test
    fun openingAProfileUnfocusesTheLayersUnderAndClosingItRefocuses() {
        val (c, s) = profileOver()
        c.openThread("C1", "2.0", null)
        drain()
        s.events.clear()
        c.openProfile("U1")
        drain()
        assertTrue(s.events.contains("focus:C1:false"))
        assertTrue(s.events.contains("focusThread:C1:2.0:false"))
        assertFalse(s.events.contains("blur"))
        s.events.clear()
        c.closeProfile()
        drain()
        assertTrue(s.events.contains("focus:C1:true"))
        assertTrue(s.events.contains("focusThread:C1:2.0:false"))
        assertFalse(s.events.contains("blur"))
    }

    @Test
    fun resumeKeepsTheCoveredLayersUnfocused() {
        val (c, s) = profileOver()
        c.openThread("C1", "2.0", null)
        c.openProfile("U1")
        drain()
        c.pause()
        drain()
        s.events.clear()
        c.resume()
        drain()
        assertTrue(s.events.contains("focus:C1:false"))
        assertTrue(s.events.contains("focusThread:C1:2.0:false"))
    }

    @Test
    fun messageOpenFromAProfileNeverRefocusesTheLayersItLeaves() {
        val (c, s) = profileOver()
        s.messageOutcome = com.justparla.parla.core.MessageOutcome.Open("D1")
        c.openThread("C1", "2.0", null)
        c.openProfile("U1")
        drain()
        s.events.clear()
        c.profile!!.message()
        drain()
        assertEquals("D1", c.timeline?.conversation)
        assertFalse(s.events.contains("focus:C1:true"))
        assertFalse(s.events.any { it.startsWith("focusThread:") && it.endsWith(":true") })
        assertFalse(s.events.contains("focusThread:C1:2.0:false"))
    }

    @Test
    fun closingTheTimelineWithAProfileOpenNeverRefocusesIt() {
        val (c, s) = profileOver()
        c.openProfile("U1")
        drain()
        s.events.clear()
        c.closeTimeline()
        drain()
        assertFalse(s.events.contains("focus:C1:true"))
    }

    // Cross-workspace links: the coordinator switches, then applies the one pending action once ready.
    private fun coordinator(vararg e: com.justparla.parla.core.WorkspaceEntry): HomeCoordinator {
        port.entries = e.toList()
        val c = HomeCoordinator(port, { main.execute(it) }, bg, scheduler) { 1_000_000L }
        c.launch {}
        drain()
        return c
    }

    private fun tapIn(c: HomeCoordinator, action: TapAction) {
        val home = c.controller!!
        home.openTimeline("C1", "general")
        drain()
        port.tapResult = { action }
        home.timeline!!.tap(RunTarget.Link("https://example.com")) {}
        drain()
    }

    private fun ready() {
        port.listener!!.onReady()
        drain()
    }

    @Test
    fun crossWorkspaceOpenConversationSwitchesThenShowsAfterReady() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", "1.5"))
        assertEquals("demo/2", c.current?.key)
        assertEquals(listOf("demo/1", "demo/2"), port.opened)
        val s = port.sessions.getValue("demo/2")
        assertTrue(s.opens.isEmpty())
        ready()
        assertEquals("C9", c.controller?.timeline?.conversation)
        assertEquals(listOf("C9"), s.opens)
        assertEquals(listOf("C9" to "1.5"), s.focusedMessages)
    }

    @Test
    fun crossWorkspaceOpenThreadSwitchesThenOpensAfterReady() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.OpenThread("demo/2", "C9", "3.0", "3.5"))
        val s = port.sessions.getValue("demo/2")
        assertTrue(s.openedThreads.isEmpty())
        ready()
        assertEquals("3.0", c.controller?.thread?.root)
        assertEquals(listOf(Triple("C9", "3.0", "3.5" as String?)), s.openedThreads)
    }

    @Test
    fun crossWorkspaceShowPersonSwitchesThenOpensTheProfileAfterReady() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.ShowPerson("demo/2", "U7"))
        val s = port.sessions.getValue("demo/2")
        assertTrue(s.openedProfiles.isEmpty())
        ready()
        assertEquals("U7", c.controller?.profile?.user)
        assertEquals(listOf("U7"), s.openedProfiles)
    }

    @Test
    fun anUnknownWorkspaceDoesNothing() {
        val c = coordinator(entry("demo/1"))
        tapIn(c, TapAction.OpenConversation("nope/1", "C9", null))
        assertEquals("demo/1", c.current?.key)
        assertEquals(listOf("demo/1"), port.opened)
        assertEquals("C1", c.controller?.timeline?.conversation)
    }

    @Test
    fun aNewerLinkReplacesThePendingOne() {
        val c = coordinator(entry("demo/1"), entry("demo/2"), entry("demo/3"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C8", null))
        c.follow(entry("demo/3"), TapAction.OpenConversation("demo/3", "C9", null))
        drain()
        ready()
        assertEquals("demo/3", c.current?.key)
        assertEquals(listOf("C9"), port.sessions.getValue("demo/3").opens)
        assertTrue(port.sessions.getValue("demo/2").opens.isEmpty())
    }

    @Test
    fun theLinkedConversationHasItsTitleFromTheFirstSidebar() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        port.sessions["demo/2"] = FakeSession("demo/2").apply { view = sidebar(row("C9")) }
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        ready()
        assertEquals("C9", c.controller?.timeline?.title)
    }

    @Test
    fun openFailingThenRetryDoesNotApplyTheStaleAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        port.failOpen = true
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        assertNotNull(c.controller?.state?.failure)
        port.failOpen = false
        c.controller!!.retry()
        drain()
        ready()
        assertTrue(port.sessions.getValue("demo/2").opens.isEmpty())
        assertNull(c.controller?.timeline)
    }

    @Test
    fun aSidebarPullThatThrowsAfterReadyDropsThePendingAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        val s = FakeSession("demo/2").apply { failSidebar = true }
        port.sessions["demo/2"] = s
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        ready()
        assertTrue(s.opens.isEmpty())
        s.failSidebar = false
        port.listener!!.onChanged(listOf(ChangeKind.Sidebar))
        drain()
        assertNotNull(c.controller?.state?.sidebar)
        assertTrue(s.opens.isEmpty())
        assertNull(c.controller?.timeline)
    }

    @Test
    fun endDropsThePendingAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        val s = port.sessions.getValue("demo/2")
        c.end()
        drain()
        ready()
        assertTrue(s.opens.isEmpty())
        assertNull(c.controller)
    }

    @Test
    fun userActivityInTheNewWorkspaceBeforeReadyDropsThePendingAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        val s = port.sessions.getValue("demo/2")
        c.controller!!.openTimeline("C1", "general")
        drain()
        ready()
        assertEquals(listOf("C1"), s.opens)
        assertEquals("C1", c.controller?.timeline?.conversation)
    }

    @Test
    fun readyTwiceAppliesOnce() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", "1.5"))
        ready()
        c.controller!!.closeTimeline()
        ready()
        assertEquals(listOf("C9"), port.sessions.getValue("demo/2").opens)
        assertEquals(1, port.sessions.getValue("demo/2").focusedMessages.size)
        assertNull(c.controller?.timeline)
    }

    @Test
    fun aPausedSessionStillAppliesThePendingAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        c.controller!!.pause()
        drain()
        ready()
        assertEquals(listOf("C9"), port.sessions.getValue("demo/2").opens)
    }

    @Test
    fun aFailedSessionDropsThePendingAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        port.listener!!.onFailed(SessionFailure("down", expired = false, canRetry = true))
        drain()
        ready()
        assertTrue(port.sessions.getValue("demo/2").opens.isEmpty())
        assertNull(c.controller?.timeline)
    }

    @Test
    fun switchingElsewhereDropsThePendingAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2"), entry("demo/3"))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        c.switchTo("demo/3")
        drain()
        ready()
        assertEquals("demo/3", c.current?.key)
        assertTrue(port.sessions.getValue("demo/2").opens.isEmpty())
        assertTrue(port.sessions.getValue("demo/3").opens.isEmpty())
        c.switchTo("demo/2")
        drain()
        ready()
        assertTrue(port.sessions.getValue("demo/2").opens.isEmpty())
    }

    @Test
    fun anExpiredWorkspaceLandsOnTheExpiredNoticeAndDropsTheAction() {
        val c = coordinator(entry("demo/1"), entry("demo/2", com.justparla.parla.core.WorkspaceStatus.EXPIRED))
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        assertEquals("demo/2", c.current?.key)
        assertNull(c.controller)
        assertEquals(listOf("demo/1"), port.opened)
        // Later switch back to the first, then to the (now fresh) second one: nothing is applied.
        c.switchTo("demo/1")
        drain()
        ready()
        assertNull(c.controller?.timeline)
        assertTrue(port.sessions["demo/2"] == null || port.sessions.getValue("demo/2").opens.isEmpty())
    }

    @Test
    fun readyBeforeTheSessionIsBoundStillAppliesOnce() {
        val c = coordinator(entry("demo/1"), entry("demo/2"))
        port.duringOpen = { it.onReady() }
        tapIn(c, TapAction.OpenConversation("demo/2", "C9", null))
        assertEquals(listOf("C9"), port.sessions.getValue("demo/2").opens)
    }
}
