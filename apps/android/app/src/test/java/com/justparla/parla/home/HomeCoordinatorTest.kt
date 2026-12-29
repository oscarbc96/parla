package com.justparla.parla.home

import com.justparla.parla.core.TapAction
import com.justparla.parla.core.WorkspaceStatus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.Executor

class HomeCoordinatorTest {
    private val port = FakePort()
    private val inline = Executor { it.run() }
    private fun coordinator() = HomeCoordinator(port, { it.run() }, inline, FakeScheduler()) { 0L }

    @Test
    fun noSavedWorkspaceGoesToWelcome() {
        var got: Launch? = null
        coordinator().launch { got = it }
        assertEquals(Launch.Welcome, got)
        assertTrue(port.opened.isEmpty())
    }

    @Test
    fun aReadyWorkspaceOpensHomeAndItsSession() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        val c = coordinator()
        var got: Launch? = null
        c.launch { got = it }
        assertEquals(Launch.Home("demo/1"), got)
        assertEquals(listOf("demo/1"), port.opened)
        assertEquals("demo/1", c.current?.key)
    }

    @Test
    fun theCoordinatorOpensWhateverKeyTheCoreLaunchKeyReturns() {
        port.entries = listOf(entry("demo/1"), entry("demo/2", WorkspaceStatus.EXPIRED), entry("demo/3"))
        port.launch = "demo/2"
        val c = coordinator()
        var got: Launch? = null
        c.launch { got = it }
        assertEquals(Launch.Home("demo/2"), got)
        assertEquals("demo/2", c.current?.key)
        // The expired one opens no session: Home offers sign-in.
        assertTrue(port.opened.isEmpty())
        port.launch = "demo/3"
        c.launch { got = it }
        assertEquals(Launch.Home("demo/3"), got)
        assertEquals(listOf("demo/3"), port.opened)
    }

    @Test
    fun aLaunchKeyOfNullGoesToWelcomeEvenWithEntries() {
        port.entries = listOf(entry("demo/1"))
        port.launch = null
        var got: Launch? = null
        coordinator().launch { got = it }
        assertEquals(Launch.Welcome, got)
        assertTrue(port.opened.isEmpty())
    }

    @Test
    fun aFailedLaunchKeyShowsTheErrorState() {
        port.entries = listOf(entry("demo/1"))
        port.failLaunch = true
        val c = coordinator()
        var got: Launch? = null
        c.launch { got = it }
        assertEquals(Launch.Failed, got)
        assertTrue(c.listFailed)
    }

    @Test
    fun anExpiredCurrentWorkspaceOpensNoSession() {
        port.entries = listOf(entry("demo/1", WorkspaceStatus.EXPIRED))
        val c = coordinator()
        c.launch { }
        assertEquals("demo/1", c.current?.key)
        assertNull(c.controller)
        assertTrue(port.opened.isEmpty())
    }

    @Test
    fun switchingEndsTheOldSessionAndOpensTheOther() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        val c = coordinator()
        c.launch { }
        val first = port.sessions.getValue("demo/1")
        c.switchTo("demo/2")
        assertEquals(1, first.ends)
        assertEquals(1, first.closes)
        assertEquals(listOf("demo/1", "demo/2"), port.opened)
        assertEquals("demo/2", c.current?.key)
        // Choosing the open one again changes nothing.
        c.switchTo("demo/2")
        assertEquals(2, port.opened.size)
    }

    @Test
    fun switchingToAnExpiredWorkspaceEndsTheOldOneOnly() {
        port.entries = listOf(entry("demo/1"), entry("demo/2", WorkspaceStatus.EXPIRED))
        val c = coordinator()
        c.launch { }
        c.switchTo("demo/2")
        assertEquals(1, port.sessions.getValue("demo/1").ends)
        assertNull(c.controller)
        assertEquals(1, port.opened.size)
    }

    @Test
    fun openingWithAPreferredKeyBeatsTheOneReadyLast() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        port.launch = "demo/1"
        val c = coordinator()
        var got: Launch? = null
        c.launch(preferred = "demo/2") { got = it }
        assertEquals(Launch.Home("demo/2"), got)
        assertEquals("demo/2", c.current?.key)
        assertEquals(listOf("demo/2"), port.opened)
    }

    @Test
    fun aPreferredKeyNoLongerSavedFallsBackToTheCoreLaunchKey() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        port.launch = "demo/2"
        val c = coordinator()
        var got: Launch? = null
        c.launch(preferred = "demo/9") { got = it }
        assertEquals(Launch.Home("demo/2"), got)
        assertEquals("demo/2", c.current?.key)
    }

    @Test
    fun tryAgainAfterTheNewWorkspaceFailedToOpenOpensTheNewOne() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        port.launch = "demo/1"
        port.failList = true
        val c = coordinator()
        var got: Launch? = null
        c.launch(preferred = "demo/2") { got = it }
        assertEquals(Launch.Failed, got)
        // Try again names no workspace.
        port.failList = false
        c.launch { got = it }
        assertEquals(Launch.Home("demo/2"), got)
    }

    @Test
    fun theNextStartOpensTheWorkspaceAddedBeforeTheProcessDied() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        port.launch = "demo/1"
        coordinator().added("demo/2")
        var got: Launch? = null
        coordinator().launch { got = it }
        assertEquals(Launch.Home("demo/2"), got)
    }

    @Test
    fun theNextStartOpensTheWorkspaceSwitchedToNotTheOneAdded() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        // demo/1 is the one that became ready last.
        port.launch = "demo/1"
        val c = coordinator()
        c.added("demo/2")
        c.launch {}
        c.switchTo("demo/1")
        var got: Launch? = null
        coordinator().launch { got = it }
        assertEquals(Launch.Home("demo/1"), got)
    }

    @Test
    fun followingALinkToAnotherWorkspaceDropsTheAddedOne() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        port.launch = "demo/1"
        val c = coordinator()
        c.added("demo/2")
        c.launch {}
        c.follow(entry("demo/1"), TapAction.None)
        var got: Launch? = null
        coordinator().launch { got = it }
        assertEquals(Launch.Home("demo/1"), got)
    }

    @Test
    fun theFirstRunWithOneWorkspaceOpensItWithOrWithoutAPreferredKey() {
        port.entries = listOf(entry("demo/1"))
        val c = coordinator()
        var got: Launch? = null
        c.launch(preferred = "demo/1") { got = it }
        assertEquals(Launch.Home("demo/1"), got)
        c.end()
        c.launch { got = it }
        assertEquals(Launch.Home("demo/1"), got)
    }

    @Test
    fun aTapOnAWorkspaceIsNotOverriddenByARunningLaunch() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        val bg = QueueExecutor()
        val posts = QueueExecutor()
        val c = HomeCoordinator(port, { posts.execute(it) }, bg, FakeScheduler()) { 0L }
        c.launch { }
        bg.runAll()
        posts.runAll()
        // Home ended (Add a workspace), launching again while the list is still shown.
        c.end()
        var got: Launch? = null
        c.launch { got = it }
        c.switchTo("demo/2")
        bg.runAll()
        posts.runAll()
        assertNull(got)
        assertEquals("demo/2", c.current?.key)
        assertEquals(false, c.loading)
    }

    @Test
    fun endEndsTheSessionAndIgnoresALaterLaunchResult() {
        port.entries = listOf(entry("demo/1"))
        val c = coordinator()
        c.launch { }
        c.end()
        assertEquals(1, port.sessions.getValue("demo/1").ends)
        assertNull(c.controller)
        // A launch still in flight when the app ends it delivers nothing.
        val bg = QueueExecutor()
        val posts = QueueExecutor()
        val q = HomeCoordinator(port, { posts.execute(it) }, bg, FakeScheduler()) { 0L }
        var got: Launch? = null
        q.launch { got = it }
        assertTrue(q.loading)
        q.end()
        bg.runAll()
        posts.runAll()
        assertNull(got)
        assertNull(q.current)
        assertNull(q.controller)
        assertEquals(1, port.opened.size)
    }

    @Test
    fun homeIsLoadingBetweenLaunchAndTheAnswer() {
        port.entries = listOf(entry("demo/1"))
        val bg = QueueExecutor()
        val posts = QueueExecutor()
        val c = HomeCoordinator(port, { posts.execute(it) }, bg, FakeScheduler()) { 0L }
        c.launch { }
        // Neither a blank Home nor a failure: the screen shows loading.
        assertTrue(c.loading)
        assertNull(c.current)
        assertEquals(false, c.listFailed)
        bg.runAll()
        posts.runAll()
        assertEquals(false, c.loading)
        assertEquals("demo/1", c.current?.key)
    }

    @Test
    fun aFailedListIsAnErrorNotNoWorkspaces() {
        port.failList = true
        val c = coordinator()
        var got: Launch? = null
        c.launch { got = it }
        assertEquals(Launch.Failed, got)
        assertTrue(c.listFailed)
        assertEquals(false, c.loading)
        assertNull(c.current)
        assertTrue(Launch.Failed.opensHome)
        // Try again.
        port.failList = false
        port.entries = listOf(entry("demo/1"))
        c.launch { got = it }
        assertEquals(Launch.Home("demo/1"), got)
        assertEquals(false, c.listFailed)
    }

    @Test
    fun backFromSignInReopensHomeOnTheSavedWorkspaces() {
        port.entries = listOf(entry("demo/1", WorkspaceStatus.EXPIRED), entry("demo/2"))
        port.launch = "demo/2"
        val c = coordinator()
        c.launch { }
        // "Sign in again" ends Home's session; Back launches again.
        c.end()
        assertNull(c.current)
        var got: Launch? = null
        c.launch { got = it }
        assertEquals(Launch.Home("demo/2"), got)
        assertEquals("demo/2", c.current?.key)
        assertEquals(2, c.entries.size)
    }

    @Test
    fun aLaunchThatCompletesWhileStoppedPausesTheController() {
        port.entries = listOf(entry("demo/1"))
        val c = coordinator()
        c.foreground = false
        c.launch { }
        assertEquals(1, port.sessions.getValue("demo/1").pauses)
        c.foreground = true
        c.controller!!.resume()
        assertEquals(1, port.sessions.getValue("demo/1").resumes)
    }

    @Test
    fun aShutDownExecutorDropsLaunchAndReloadQuietly() {
        port.entries = listOf(entry("demo/1"))
        val bg = QueueExecutor().also { it.rejecting = true }
        val c = HomeCoordinator(port, { it.run() }, bg, FakeScheduler()) { 0L }
        var got: Launch? = null
        c.launch { got = it }
        c.reload()
        assertNull(got)
        assertTrue(port.opened.isEmpty())
    }

    @Test
    fun aRefreshedOpenWorkspaceReopensItsSession() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        val c = coordinator()
        c.launch { }
        val first = c.controller
        c.refreshed(listOf("demo/1"))
        assertEquals(1, port.sessions.getValue("demo/1").ends)
        assertEquals(listOf("demo/1", "demo/1"), port.opened)
        assertEquals("demo/1", c.current?.key)
        assertTrue(c.controller !== first)
    }

    @Test
    fun aWorkspaceThatWasNotRefreshedKeepsItsSession() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        val c = coordinator()
        c.launch { }
        val first = c.controller
        c.refreshed(listOf("demo/2"))
        assertEquals(0, port.sessions.getValue("demo/1").ends)
        assertEquals(listOf("demo/1"), port.opened)
        assertTrue(c.controller === first)
    }

    @Test
    fun aRefreshLeavesTheOpenComposerSoItsDraftIsKept() {
        port.entries = listOf(entry("demo/1"))
        val c = coordinator()
        c.launch { }
        c.controller!!.openTimeline("C1", "general")
        c.refreshed(listOf("demo/1"))
        assertEquals(1, port.sessions.getValue("demo/1").leftComposers.size)
        assertEquals(2, port.opened.size)
    }

    @Test
    fun aRefreshedExpiredWorkspaceOpensAgain() {
        // The core's list may still say expired: the refresh just verified the new sign-in.
        port.entries = listOf(entry("demo/1", WorkspaceStatus.EXPIRED))
        val c = coordinator()
        c.launch { }
        c.refreshed(listOf("demo/1"))
        assertEquals(listOf("demo/1"), port.opened)
        assertEquals(WorkspaceStatus.READY, c.current?.status)
    }

    @Test
    fun aRefreshDuringALaunchAppliesToTheWorkspaceItOpens() {
        port.entries = listOf(entry("demo/1"))
        val bg = QueueExecutor()
        val posts = QueueExecutor()
        val c = HomeCoordinator(port, { posts.execute(it) }, bg, FakeScheduler()) { 0L }
        c.launch { }
        c.refreshed(listOf("demo/1"))
        bg.runAll()
        posts.runAll()
        bg.runAll()
        posts.runAll()
        assertEquals(listOf("demo/1", "demo/1"), port.opened)
        assertEquals("demo/1", c.current?.key)
    }

    @Test
    fun switchingDoesNotDropAReloadOfTheList() {
        port.entries = listOf(entry("demo/1"), entry("demo/2"))
        val bg = QueueExecutor()
        val posts = QueueExecutor()
        val c = HomeCoordinator(port, { posts.execute(it) }, bg, FakeScheduler()) { 0L }
        c.launch { }
        bg.runAll()
        posts.runAll()
        port.entries = port.entries + entry("demo/3")
        c.reload()
        c.switchTo("demo/2")
        bg.runAll()
        posts.runAll()
        assertEquals(listOf("demo/1", "demo/2", "demo/3"), c.entries.map { it.key })
    }
}
