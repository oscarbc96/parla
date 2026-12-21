package com.justparla.parla.conversation

import com.justparla.parla.core.ComposerRequest
import com.justparla.parla.core.ComposerView
import com.justparla.parla.core.SendOutcome
import com.justparla.parla.home.FakeSession
import com.justparla.parla.home.QueueExecutor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ComposerControllerTest {
    private val session = FakeSession()
    private val bg = QueueExecutor()
    private val main = QueueExecutor()
    private val req = ComposerRequest("C1", null)

    private fun controller() = ComposerController(session, "C1", { main.execute(it) }, bg)

    private fun drain() {
        var guard = 0
        while ((bg.queue.isNotEmpty() || main.queue.isNotEmpty()) && guard++ < 100) {
            bg.runAll()
            main.runAll()
        }
    }

    @Test
    fun openLoadsDraftAndPlaceholder() {
        session.composerView = ComposerView("hello", "Message #general", true, null)
        val c = controller()
        c.start()
        drain()
        assertEquals(listOf(req), session.composerRequests)
        assertEquals("hello", c.text)
        assertEquals("Message #general", c.placeholder)
        assertTrue(c.canSend)
    }

    @Test
    fun typingSetsTheDraftAndCanSend() {
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        assertEquals("hi", c.text)
        drain()
        assertEquals(listOf(req to "hi"), session.drafts)
        assertTrue(c.canSend)
        c.onTextChange("  ")
        drain()
        assertFalse(c.canSend)
    }

    @Test
    fun sentClearsTheField() {
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        drain()
        var sent = 0
        c.send { sent++ }
        drain()
        assertEquals(listOf(Triple(req, "hi", false)), session.sends)
        assertEquals("", c.text)
        assertFalse(c.canSend)
        assertNull(c.rejection)
        assertEquals(1, sent)
    }

    @Test
    fun rejectedKeepsTheTextAndShowsTheLine() {
        session.sendOutcome = SendOutcome.Rejected("Not connected yet")
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        drain()
        c.send {}
        drain()
        assertEquals("hi", c.text)
        assertEquals("Not connected yet", c.rejection)
        c.onTextChange("hi!")
        assertNull(c.rejection)
    }

    @Test
    fun aBlankTextIsNotSent() {
        val c = controller()
        c.start()
        drain()
        c.send {}
        drain()
        assertTrue(session.sends.isEmpty())
    }

    @Test
    fun theCoresCanSendAloneGatesASend() {
        // No Kotlin blank rule: the core said canSend, so the core's send decides.
        session.composerView = ComposerView("  ", "Message", true, null)
        val c = controller()
        c.start()
        drain()
        c.send {}
        drain()
        assertEquals(listOf(Triple(req, "  ", false)), session.sends)
    }

    @Test
    fun aTextTheCoreWillNotSendIsNotSent() {
        session.composerView = ComposerView("hi", "Message", false, null)
        val c = controller()
        c.start()
        drain()
        c.send {}
        drain()
        assertTrue(session.sends.isEmpty())
    }

    @Test
    fun leaveSavesTheDraftOnce() {
        val c = controller()
        c.start()
        drain()
        c.leave()
        c.leave()
        drain()
        assertEquals(listOf(req), session.leftComposers)
    }

    @Test
    fun pauseSavesTheDraftWithoutEnding() {
        val c = controller()
        c.start()
        drain()
        c.pause()
        drain()
        assertEquals(listOf(req), session.leftComposers)
        c.onTextChange("x")
        drain()
        assertEquals(1, session.drafts.size)
    }

    @Test
    fun retryAndDiscardCallThrough() {
        val c = controller()
        c.retrySend("k1")
        c.discardSend("k2")
        drain()
        assertEquals(listOf("k1"), session.retriedSends)
        assertEquals(listOf("k2"), session.discardedSends)
    }

    @Test
    fun callsAfterTheEndAreIgnored() {
        val c = controller()
        c.start()
        drain()
        c.leave()
        drain()
        c.onTextChange("late")
        c.send {}
        c.retrySend("k")
        c.discardSend("k")
        drain()
        assertTrue(session.drafts.isEmpty())
        assertTrue(session.sends.isEmpty())
        assertTrue(session.retriedSends.isEmpty())
        assertTrue(session.discardedSends.isEmpty())
        assertEquals("", c.text)
    }

    @Test
    fun aRejectingExecutorIsSwallowed() {
        val c = controller()
        bg.rejecting = true
        c.start()
        c.onTextChange("a")
        c.send {}
        c.leave()
        drain()
    }

    @Test
    fun sendClearsThePreviousRejection() {
        session.sendOutcome = SendOutcome.Rejected("Not connected yet")
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        drain()
        c.send {}
        drain()
        assertEquals("Not connected yet", c.rejection)
        session.sendOutcome = SendOutcome.Rejected("Not connected yet")
        c.send {}
        assertNull(c.rejection)
        drain()
        assertEquals("Not connected yet", c.rejection)
    }

    @Test
    fun theFieldIsNotReadyUntilTheDraftLoadedAndTypingBeforeIsIgnored() {
        session.composerView = ComposerView("saved", "Hint", true, null)
        val c = controller()
        assertFalse(c.ready)
        c.start()
        c.onTextChange("typed early")
        assertEquals("", c.text)
        drain()
        assertTrue(c.ready)
        assertEquals("saved", c.text)
        assertTrue(session.drafts.isEmpty())
    }

    @Test
    fun textTypedAfterTheTapIsKeptOnSent() {
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        drain()
        var sent = 0
        c.send { sent++ }
        c.onTextChange("hi again")
        drain()
        assertEquals("hi again", c.text)
        assertEquals(1, sent)
    }

    @Test
    fun clearingTheFieldOnSentAlsoClearsTheDraft() {
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        drain()
        c.send {}
        drain()
        assertEquals(req to "", session.drafts.last())
    }

    @Test
    fun aSecondSendIsIgnoredWhileSending() {
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        drain()
        c.send {}
        c.send {}
        drain()
        assertEquals(1, session.sends.size)
    }

    @Test
    fun aStaleDraftResultIsDropped() {
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hello")
        drain()
        assertTrue(c.canSend)
        c.onTextChange(" ")
        bg.runAll()
        // A newer edit lands before the blank's result is applied: that result is stale.
        c.onTextChange("again")
        main.runAll()
        assertTrue(c.canSend)
    }

    @Test
    fun aSendThatThrowsShowsTheFallbackLine() {
        session.sendThrows = true
        val c = controller()
        c.start()
        drain()
        c.onTextChange("hi")
        drain()
        c.send {}
        drain()
        assertTrue(c.sendFailed)
        assertEquals("hi", c.text)
        c.onTextChange("hi!")
        assertFalse(c.sendFailed)
    }
}
