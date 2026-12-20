package com.justparla.parla.conversation

import com.justparla.parla.core.MessageOutcome
import com.justparla.parla.core.PresenceKind
import com.justparla.parla.core.PresenceView
import com.justparla.parla.core.ProfileTop
import com.justparla.parla.core.ProfileView
import com.justparla.parla.home.FakeScheduler
import com.justparla.parla.home.FakeSession
import com.justparla.parla.home.QueueExecutor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ProfileControllerTest {
    private val session = FakeSession()
    private val bg = QueueExecutor()
    private val main = QueueExecutor()
    private val scheduler = FakeScheduler()
    private val nowMillis = 1_000_000L
    private val shown = mutableListOf<String>()

    private fun controller(user: String = "U1") = ProfileController(
        session, user, { main.execute(it) }, bg, scheduler, { nowMillis }, { "Europe/Madrid" },
        openConversation = { shown += it },
    )

    private fun drain() {
        var guard = 0
        while ((bg.queue.isNotEmpty() || main.queue.isNotEmpty()) && guard++ < 100) {
            bg.runAll()
            main.runAll()
        }
    }

    private fun view(
        refreshAt: Long? = null,
        top: ProfileTop = ProfileTop.Loaded,
        dm: String? = null,
        error: String? = null,
        pending: Boolean = false,
    ) = ProfileView(
        top, "Ana", null, null, null, "A", PresenceView(PresenceKind.ACTIVE, "Active"), null, null, null,
        emptyList(), false, true, "Message", null, error, pending, "Opening the conversation", dm, "Ana, Active", refreshAt,
    )

    @Test
    fun startOpensOnceAndPullsWithTheRequest() {
        session.profileView = view()
        val c = controller()
        c.start()
        c.start()
        drain()
        assertEquals(listOf("U1"), session.openedProfiles)
        val r = session.profileRequests.single()
        assertEquals("U1", r.user)
        assertEquals(1_000L, r.now)
        assertEquals("Europe/Madrid", r.tz)
        assertNotNull(c.view)
    }

    @Test
    fun leaveClosesExactlyOnce() {
        session.profileView = view()
        val c = controller()
        c.start()
        drain()
        c.leave()
        c.leave()
        drain()
        assertEquals(listOf("U1"), session.closedProfiles)
    }

    @Test
    fun leaveWithoutStartClosesNothing() {
        val c = controller()
        c.leave()
        drain()
        assertTrue(session.closedProfiles.isEmpty())
    }

    @Test
    fun nothingHappensAfterLeave() {
        session.profileView = view()
        val c = controller()
        c.start()
        c.leave()
        drain()
        c.pull()
        c.retry()
        c.message()
        drain()
        assertNull(c.view)
        assertTrue(session.profileRetries.isEmpty())
        assertTrue(session.messaged.isEmpty())
    }

    @Test
    fun reopenSamePersonOpensTheNewBeforeClosingTheOld() {
        session.profileView = view()
        val old = controller()
        old.start()
        drain()
        val next = controller()
        next.start()
        old.leave()
        drain()
        assertEquals(listOf("U1", "U1"), session.openedProfiles)
        assertEquals(listOf("U1"), session.closedProfiles)
        next.leave()
        drain()
        assertEquals(2, session.closedProfiles.size)
    }

    @Test
    fun refreshIsOneOneShotAtRefreshAtAndReplacedByEachView() {
        session.profileView = view(refreshAt = 1_060)
        val c = controller()
        c.start()
        drain()
        assertEquals(60_000L, scheduler.live.single().delayMillis)
        scheduler.fire()
        drain()
        assertEquals(2, session.profileRequests.size)
        assertEquals(1, scheduler.live.size)
    }

    @Test
    fun noRefreshAtMeansNoTimerAndPauseDropsIt() {
        session.profileView = view()
        val c = controller()
        c.start()
        drain()
        assertTrue(scheduler.live.isEmpty())
        session.profileView = view(refreshAt = 2_000)
        c.pull()
        drain()
        assertEquals(1, scheduler.live.size)
        c.pause()
        assertTrue(scheduler.live.isEmpty())
        c.resume()
        drain()
        assertEquals(3, session.profileRequests.size)
    }

    @Test
    fun retryAsksTheCore() {
        session.profileView = view(top = ProfileTop.Failed("no", "Try again"))
        val c = controller()
        c.start()
        drain()
        c.retry()
        drain()
        assertEquals(listOf("U1"), session.profileRetries)
    }

    @Test
    fun messageOpenGoesToTheConversation() {
        session.profileView = view()
        session.messageOutcome = MessageOutcome.Open("D1")
        val c = controller()
        c.start()
        drain()
        c.message()
        drain()
        assertEquals(listOf("U1"), session.messaged)
        assertEquals(listOf("D1"), shown)
        assertFalse(c.asking)
    }

    @Test
    fun messagePendingWaitsThenGoesToTheDirectMessage() {
        session.profileView = view()
        session.messageOutcome = MessageOutcome.Pending
        val c = controller()
        c.start()
        drain()
        c.message()
        drain()
        assertFalse(c.asking)
        assertTrue(shown.isEmpty())
        session.profileView = view(pending = true)
        c.pull()
        drain()
        assertTrue(c.view!!.messagePending)
        assertTrue(shown.isEmpty())
        session.profileView = view(dm = "D2")
        c.pull()
        drain()
        assertEquals(listOf("D2"), shown)
        assertFalse(c.asking)
    }

    @Test
    fun messagePendingEndsWithTheCoresError() {
        session.profileView = view()
        session.messageOutcome = MessageOutcome.Pending
        val c = controller()
        c.start()
        drain()
        c.message()
        drain()
        session.profileView = view(error = "Could not open")
        c.pull()
        drain()
        assertFalse(c.asking)
        assertTrue(shown.isEmpty())
        assertEquals("Could not open", c.view?.messageError)
        session.profileView = view(dm = "D3")
        c.pull()
        drain()
        assertTrue(shown.isEmpty())
    }

    @Test
    fun messageRejectedShowsItsTextAndTheNextAskClearsIt() {
        session.profileView = view()
        session.messageOutcome = MessageOutcome.Rejected("Not yet")
        val c = controller()
        c.start()
        drain()
        c.message()
        drain()
        assertEquals("Not yet", c.rejected)
        session.messageOutcome = MessageOutcome.Open("D1")
        c.message()
        assertNull(c.rejected)
        drain()
        assertEquals(listOf("D1"), shown)
    }

    @Test
    fun aThrowingBridgeNeverBreaksTheController() {
        val c = controller() // no profile view set: the fake throws
        c.start()
        drain()
        assertNull(c.view)
        session.failMessage = true
        c.message()
        drain()
        assertFalse(c.asking)
    }

    @Test
    fun messageIsGuardedFromTheTapWhileMessaging() {
        session.profileView = view()
        session.messageOutcome = MessageOutcome.Pending
        val c = controller()
        c.start()
        drain()
        c.message()
        assertTrue(c.asking)
        c.message()
        drain()
        c.message()
        drain()
        assertEquals(listOf("U1"), session.messaged)
    }

    @Test
    fun messagingEndsWithARefusal() {
        session.profileView = view()
        session.messageOutcome = MessageOutcome.Rejected("Not yet")
        val c = controller()
        c.start()
        drain()
        c.message()
        drain()
        assertFalse(c.asking)
    }

    @Test
    fun aRefreshAlreadyDueFiresWithoutDelay() {
        session.profileView = view(refreshAt = 900)
        val c = controller()
        c.start()
        drain()
        assertEquals(0L, scheduler.live.single().delayMillis)
    }
}
