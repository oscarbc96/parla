package com.justparla.parla.firstsync

import com.justparla.parla.core.ComposerRequest
import com.justparla.parla.core.MessageOutcome
import com.justparla.parla.core.ProfileRequest
import com.justparla.parla.core.ProfileView
import com.justparla.parla.core.ComposerState
import com.justparla.parla.core.ComposerView
import com.justparla.parla.core.FirstSyncPhase
import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SendOutcome
import com.justparla.parla.core.ConversationHeader
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.SessionListener
import com.justparla.parla.core.ThreadRequest
import com.justparla.parla.core.ThreadView
import com.justparla.parla.core.SidebarRequest
import com.justparla.parla.core.SidebarView
import com.justparla.parla.core.TimelineRequest
import com.justparla.parla.core.TimelineView
import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.SyncStepKind
import com.justparla.parla.core.SyncStepState
import com.justparla.parla.core.SyncStepView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.Executor

// Listener events to screen state, without the native library.
class FirstSyncControllerTest {
    private fun view(percent: Int, failedText: String? = null, phase: FirstSyncPhase = FirstSyncPhase.SYNCING) = FirstSyncView(
        "Setting up Acme", "body", percent.toUByte(), "$percent%",
        listOf(SyncStepView(SyncStepKind.CHANNELS, "Channels", "", SyncStepState.NOW, "In progress")),
        phase, phase == FirstSyncPhase.READY, failedText,
    )

    private class FakeSession : SessionInterface, AutoCloseable {
        var closes = 0
        var throwing = false
        var retries = 0
        var pauses = 0
        var resumes = 0
        var ends = 0
        override fun key() = "demo/1"
        override fun firstSync(): FirstSyncView = error("unused")
        override fun retry() { retries++; if (throwing) error("boom") }
        override fun pause() { pauses++ }
        override fun resume() { resumes++ }
        override fun end() { ends++; if (throwing) error("boom") }
        override fun close() { closes++ }
        override fun sidebar(request: SidebarRequest): SidebarView = error("unused")
        override fun select(request: SidebarRequest, id: String): SidebarRequest = error("unused")
        override fun watchVisible(conversationIds: List<String>) {}
        override fun open(conversation: String) {}
        override fun focus(conversation: String, atBottom: Boolean) {}
        override fun blur() {}
        override fun focusMessage(conversation: String, ts: String) {}
        override fun openThread(conversation: String, root: String, reply: String?) {}
        override fun closeThread(conversation: String, root: String) {}
        override fun focusThread(conversation: String, root: String, atBottom: Boolean) {}
        override fun retryThread(conversation: String, root: String) {}
        override fun openProfile(user: String) {}
        override fun closeProfile(user: String) {}
        override fun retryProfile(user: String) {}
        override fun profile(request: ProfileRequest): ProfileView = error("unused")
        override fun messagePerson(user: String): MessageOutcome = error("unused")
        override fun thread(request: ThreadRequest): ThreadView = error("unused")
        override fun loadOlder(conversation: String) {}
        override fun retryHistory(conversation: String) {}
        override fun composer(request: ComposerRequest): ComposerView = error("unused")
        override fun setDraft(request: ComposerRequest, text: String): ComposerState = error("unused")
        override fun leaveComposer(request: ComposerRequest) {}
        override fun send(request: ComposerRequest, text: String, broadcast: Boolean): SendOutcome = error("unused")
        override fun retrySend(clientId: String) {}
        override fun discardSend(clientId: String) {}
        override fun header(conversation: String): ConversationHeader? = null
        override fun timeline(request: TimelineRequest): TimelineView = error("unused")
        override fun nextUnread(request: SidebarRequest): String? = error("unused")
        override fun prevUnread(request: SidebarRequest): String? = error("unused")
        override fun adjacentConversation(request: SidebarRequest, forward: Boolean): String? = error("unused")
    }

    private class FakePort(
        val session: FakeSession = FakeSession(),
        val fail: Boolean = false,
        val readyDuringOpen: Boolean = false,
    ) : SessionPort {
        var opened = 0
        var listener: SessionListener? = null
        override fun open(key: String, listener: SessionListener): SessionInterface {
            opened++
            if (fail) throw ParlaException.Io("down")
            this.listener = listener
            if (readyDuringOpen) listener.onReady()
            return session
        }
        override fun errorText(error: Exception) = "Could not open"
    }

    private val queue = ArrayDeque<Runnable>()
    private val inline = Executor { it.run() }
    private fun drain() { while (queue.isNotEmpty()) queue.removeFirst().run() }

    private fun controller(port: SessionPort): FirstSyncController =
        FirstSyncController(port, "demo/1", { queue.addLast(it) }, inline).also { it.start(); drain() }

    @Test
    fun progressMapsToSyncing() {
        val port = FakePort()
        val c = controller(port)
        assertEquals(FirstSyncPhase.SYNCING, c.state.phase)
        port.listener!!.onFirstSync(view(40))
        assertEquals(FirstSyncPhase.SYNCING, c.state.phase) // posted, not yet on main
        drain()
        assertEquals(40.toUByte(), c.state.view!!.percent)
    }

    @Test
    fun failedRetryableThenRetryReturnsToSyncing() {
        val port = FakePort()
        val c = controller(port)
        port.listener!!.onFailed(SessionFailure("Offline", expired = false, canRetry = true))
        drain()
        assertEquals(FirstSyncPhase.FAILED, c.state.phase)
        assertEquals("Offline", c.state.failure!!.text)
        c.retry()
        assertEquals(1, port.session.retries)
        assertEquals(FirstSyncPhase.SYNCING, c.state.phase)
        assertNull(c.state.failure)
    }

    @Test
    fun failedExpiredKeepsTheFlag() {
        val port = FakePort()
        val c = controller(port)
        port.listener!!.onFailed(SessionFailure("Sign in again", expired = true, canRetry = false))
        drain()
        assertTrue(c.state.failure!!.expired)
    }

    @Test
    fun readyIsTerminalAndEndsAndClosesTheSession() {
        val port = FakePort()
        val c = controller(port)
        port.listener!!.onFirstSync(view(100, phase = FirstSyncPhase.READY))
        port.listener!!.onReady()
        port.listener!!.onFirstSync(view(10))
        drain()
        assertEquals(FirstSyncPhase.READY, c.state.phase)
        assertNull(c.state.view?.takeIf { it.percent == 10.toUByte() })
        assertEquals(1, port.session.ends)
        assertEquals(1, port.session.closes)
    }

    @Test
    fun readyBeforeTheSessionIsBoundStillEndsItOnce() {
        val port = FakePort(readyDuringOpen = true)
        val held = ArrayDeque<Runnable>()
        val c = FirstSyncController(port, "demo/1", { queue.addLast(it) }, { held.addLast(it) })
        c.start()
        while (held.isNotEmpty()) held.removeFirst().run()
        drain() // ready is handled first, then the bind
        while (held.isNotEmpty()) held.removeFirst().run()
        assertEquals(1, port.session.ends)
        assertEquals(1, port.session.closes)
    }

    @Test
    fun pauseBeforeTheSessionIsBoundIsAppliedAfterBinding() {
        val port = FakePort()
        val held = ArrayDeque<Runnable>()
        val c = FirstSyncController(port, "demo/1", { queue.addLast(it) }, { held.addLast(it) })
        c.start()
        c.pause()
        while (held.isNotEmpty()) held.removeFirst().run()
        drain()
        while (held.isNotEmpty()) held.removeFirst().run()
        assertEquals(1, port.session.pauses)
        c.resume()
        while (held.isNotEmpty()) held.removeFirst().run()
        assertEquals(1, port.session.resumes)
    }

    @Test
    fun aThrowingSessionCallNeverEscapes() {
        val port = FakePort()
        val c = controller(port)
        port.session.throwing = true
        c.retry()
        c.end()
        assertEquals(1, port.session.retries)
        assertEquals(1, port.session.ends)
    }

    @Test
    fun endClosesTheSession() {
        val port = FakePort()
        val c = controller(port)
        c.end()
        c.end()
        assertEquals(1, port.session.ends)
        assertEquals(1, port.session.closes)
    }

    @Test
    fun failedViewKeepsTheFailureOnScreen() {
        val failed = FirstSyncState().reduce(FirstSyncEvent.Failed(SessionFailure("Offline", false, true)))
        val next = failed.reduce(FirstSyncEvent.Progress(view(30, failedText = "Did not finish", phase = FirstSyncPhase.FAILED)))
        assertEquals(FirstSyncPhase.FAILED, next.phase)
        assertEquals("Offline", next.failure!!.text)
        assertEquals("Did not finish", next.view!!.failedText)
    }

    @Test
    fun progressAfterAResumeClearsTheFailure() {
        val failed = FirstSyncState().reduce(FirstSyncEvent.Failed(SessionFailure("Offline", false, true)))
        val next = failed.reduce(FirstSyncEvent.Progress(view(35)))
        assertEquals(FirstSyncPhase.SYNCING, next.phase)
        assertNull(next.failure)
    }

    @Test
    fun failedViewWithoutAFailureEventShowsFailedPhase() {
        val next = FirstSyncState().reduce(FirstSyncEvent.Progress(view(30, failedText = "Did not finish", phase = FirstSyncPhase.FAILED)))
        assertEquals(FirstSyncPhase.FAILED, next.phase)
        assertNull(next.failure)
    }

    @Test
    fun failedAfterReadyChangesNothing() {
        val ready = FirstSyncState().reduce(FirstSyncEvent.Progress(view(100, phase = FirstSyncPhase.READY)))
        assertEquals(ready, ready.reduce(FirstSyncEvent.Failed(SessionFailure("Offline", false, true))))
        assertEquals(ready, ready.reduce(FirstSyncEvent.Progress(view(20))))
    }

    @Test
    fun openedSessionIsTrackedAndKept() {
        val port = FakePort()
        val tracked = mutableListOf<SessionInterface>()
        val c = FirstSyncController(port, "demo/1", { queue.addLast(it) }, inline, { tracked += it })
        c.start()
        drain()
        assertEquals(listOf<SessionInterface>(port.session), tracked)
        c.end()
        assertEquals(1, port.session.ends)
    }

    @Test
    fun retriedOutsideFailedChangesNothing() {
        val syncing = FirstSyncState()
        assertEquals(syncing, syncing.reduce(FirstSyncEvent.Retried))
        val ready = syncing.reduce(FirstSyncEvent.Progress(view(100, phase = FirstSyncPhase.READY)))
        assertEquals(ready, ready.reduce(FirstSyncEvent.Retried))
    }

    @Test
    fun noEventsAfterEnd() {
        val port = FakePort()
        val c = controller(port)
        port.listener!!.onFirstSync(view(50)) // queued before end
        c.end()
        port.listener!!.onReady()
        drain()
        assertEquals(1, port.session.ends)
        assertEquals(FirstSyncPhase.SYNCING, c.state.phase)
        assertNull(c.state.view)
    }

    @Test
    fun pauseAndResumeOnlyAfterPause() {
        val port = FakePort()
        val c = controller(port)
        c.resume()
        assertEquals(0, port.session.resumes)
        c.pause()
        c.pause()
        assertEquals(1, port.session.pauses)
        c.resume()
        assertEquals(1, port.session.resumes)
    }

    @Test
    fun changesAreIgnored() {
        val port = FakePort()
        val c = controller(port)
        port.listener!!.onChanged(listOf(ChangeKind.Members))
        drain()
        assertEquals(FirstSyncPhase.SYNCING, c.state.phase)
    }

    @Test
    fun openFailureIsRetryable() {
        val port = FakePort(fail = true)
        val c = controller(port)
        assertEquals(FirstSyncPhase.FAILED, c.state.phase)
        assertEquals("Could not open", c.state.failure!!.text)
        assertTrue(c.state.failure!!.canRetry)
        c.retry()
        drain()
        assertEquals(2, port.opened)
    }

    @Test
    fun startAfterEndNeverOpens() {
        val port = FakePort()
        val c = FirstSyncController(port, "demo/1", { queue.addLast(it) }, inline)
        c.end()
        c.start()
        drain()
        assertEquals(0, port.opened)
    }

    @Test
    fun endedWhileOpeningEndsTheSession() {
        val port = FakePort()
        val held = ArrayDeque<Runnable>()
        val c = FirstSyncController(port, "demo/1", { queue.addLast(it) }, { held.addLast(it) })
        c.start()
        c.end()
        while (held.isNotEmpty()) held.removeFirst().run()
        drain()
        while (held.isNotEmpty()) held.removeFirst().run()
        assertEquals(1, port.session.ends)
    }
}
