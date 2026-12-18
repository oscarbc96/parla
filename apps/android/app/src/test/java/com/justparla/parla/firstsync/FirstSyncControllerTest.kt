package com.justparla.parla.firstsync

import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.SessionListener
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
    private fun view(percent: Int, failedText: String? = null) = FirstSyncView(
        "Setting up Acme", "body", percent.toUByte(), "$percent%",
        listOf(SyncStepView(SyncStepKind.CHANNELS, "Channels", "", SyncStepState.NOW)),
        false, failedText,
    )

    private class FakeSession : SessionInterface {
        var retries = 0
        var pauses = 0
        var resumes = 0
        var ends = 0
        override fun key() = "demo/1"
        override fun firstSync(): FirstSyncView = error("unused")
        override fun retry() { retries++ }
        override fun pause() { pauses++ }
        override fun resume() { resumes++ }
        override fun end() { ends++ }
    }

    private class FakePort(val session: FakeSession = FakeSession(), val fail: Boolean = false) : SessionPort {
        var opened = 0
        var listener: SessionListener? = null
        override fun open(key: String, listener: SessionListener): SessionInterface {
            opened++
            if (fail) throw ParlaException.Io("down")
            this.listener = listener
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
        assertEquals(SyncPhase.SYNCING, c.state.phase)
        port.listener!!.onFirstSync(view(40))
        assertEquals(SyncPhase.SYNCING, c.state.phase) // posted, not yet on main
        drain()
        assertEquals(40.toUByte(), c.state.view!!.percent)
    }

    @Test
    fun failedRetryableThenRetryReturnsToSyncing() {
        val port = FakePort()
        val c = controller(port)
        port.listener!!.onFailed(SessionFailure("Offline", expired = false, canRetry = true))
        drain()
        assertEquals(SyncPhase.FAILED, c.state.phase)
        assertEquals("Offline", c.state.failure!!.text)
        c.retry()
        assertEquals(1, port.session.retries)
        assertEquals(SyncPhase.SYNCING, c.state.phase)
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
    fun readyIsTerminal() {
        val port = FakePort()
        val c = controller(port)
        port.listener!!.onReady()
        port.listener!!.onFirstSync(view(10))
        drain()
        assertEquals(SyncPhase.READY, c.state.phase)
        assertNull(c.state.view?.takeIf { it.percent == 10.toUByte() })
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
        assertEquals(SyncPhase.SYNCING, c.state.phase)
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
        port.listener!!.onChanged(listOf(ChangeKind.MEMBERS))
        drain()
        assertEquals(SyncPhase.SYNCING, c.state.phase)
    }

    @Test
    fun openFailureIsRetryable() {
        val port = FakePort(fail = true)
        val c = controller(port)
        assertEquals(SyncPhase.FAILED, c.state.phase)
        assertEquals("Could not open", c.state.failure!!.text)
        assertTrue(c.state.failure!!.canRetry)
        c.retry()
        drain()
        assertEquals(2, port.opened)
    }

    @Test
    fun endBeforeOpenFinishesEndsTheLateSession() {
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
