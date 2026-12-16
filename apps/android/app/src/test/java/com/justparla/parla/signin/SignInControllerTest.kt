package com.justparla.parla.signin

import com.justparla.parla.core.CandidateView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SignInChoice
import com.justparla.parla.core.SignInForm
import com.justparla.parla.core.SignInFieldKind
import com.justparla.parla.core.SignInFormField
import com.justparla.parla.core.SignInListener
import com.justparla.parla.core.SignInSessionInterface
import com.justparla.parla.core.WebViewSetup
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.Executor

// The controller against a fake core: the bridge thread is a queue the test
// drains by hand, so every ordering of load, run and callback is reachable.
class SignInControllerTest {
    private val choices = listOf(SignInChoice("window", "Browser"), SignInChoice("paste", "Paste"))

    private fun formFor(id: String) = SignInForm(
        id, id, listOf(SignInFormField("token", "Token", SignInFieldKind.SECRET)), null, emptyList(), null, null, null,
    )

    private class FakeSession(val form: SignInForm) : SignInSessionInterface {
        var cancelled = 0
        var listener: SignInListener? = null
        var ran: Map<String, String>? = null
        override fun cancel() { cancelled++ }
        override fun fieldStatus(fieldId: String, value: String): String? = null
        override fun form(): SignInForm = form
        override fun run(values: Map<String, String>, listener: SignInListener) {
            ran = values
            this.listener = listener
        }
        override fun webSetup(): WebViewSetup? = null
        override fun shouldLoad(url: String): Boolean = false
        override fun newWindow(url: String): Boolean = false
        override fun pageLoaded(url: String) {}
        override fun scriptMessage(frameUrl: String, body: String) {}
        override fun webClosed() {}
    }

    private inner class FakeService : SignInPort {
        val sessions = mutableListOf<FakeSession>()
        var startFails: Exception? = null
        override fun options(providerId: String) = choices
        override fun start(providerId: String, optionId: String): SignInSessionInterface {
            startFails?.let { throw it }
            return FakeSession(formFor(optionId)).also { sessions += it }
        }
        override fun errorText(error: Exception): String = "core text for ${error.javaClass.simpleName}"
    }

    private class Queue : Executor {
        val tasks = ArrayDeque<Runnable>()
        override fun execute(command: Runnable) { tasks += command }
        fun drain() { while (tasks.isNotEmpty()) tasks.removeFirst().run() }
    }

    private class Rig(service: SignInPort, direct: Boolean) {
        val bridge = Queue()
        val main = Queue()
        val controller = SignInController(
            service, "p",
            post = { if (direct) it.run() else main.execute(it) },
            background = if (direct) Executor { it.run() } else bridge,
        )
        fun settle() { do { bridge.drain(); main.drain() } while (bridge.tasks.isNotEmpty() || main.tasks.isNotEmpty()) }
    }

    @Test
    fun directExecutorsLoadTheFirstOption() {
        val rig = Rig(FakeService(), direct = true)
        rig.controller.start()
        assertFalse(rig.controller.state.loading)
        assertEquals("window", rig.controller.state.selectedId)
    }

    @Test
    fun openingClearsTheFormAndShowsLoading() {
        val rig = Rig(FakeService(), direct = false)
        rig.controller.start()
        rig.settle()
        rig.controller.edit("token", "x")
        rig.controller.select("paste")
        assertTrue(rig.controller.state.loading)
        assertNull(rig.controller.state.form)
        assertTrue(rig.controller.state.values.isEmpty())
    }

    @Test
    fun aStaleLoadIsDroppedAndItsSessionCancelled() {
        val service = FakeService()
        val rig = Rig(service, direct = false)
        rig.controller.start()
        rig.settle()
        rig.controller.select("paste")
        rig.bridge.drain() // first select opened a session, result still queued
        rig.controller.dispose() // the screen leaves before the result lands
        rig.settle()
        assertTrue(rig.controller.state.loading)
        assertEquals(1, service.sessions.last().cancelled)
    }

    @Test
    fun aSecondOpenSupersedesTheFirst() {
        val service = FakeService()
        val rig = Rig(service, direct = false)
        rig.controller.start()
        rig.bridge.drain()
        // start() result is queued on main; a newer open overtakes it.
        rig.controller.start()
        rig.settle()
        assertFalse(rig.controller.state.loading)
        assertEquals(2, service.sessions.size)
        assertEquals(1, service.sessions[0].cancelled)
        assertEquals(0, service.sessions[1].cancelled)
    }

    @Test
    fun noLoadedAfterDispose() {
        val rig = Rig(FakeService(), direct = false)
        rig.controller.start()
        rig.bridge.drain()
        rig.controller.dispose()
        rig.settle()
        assertTrue(rig.controller.state.loading)
        assertNull(rig.controller.state.form)
    }

    @Test
    fun runEditAndSelectAreBlockedWhileLoading() {
        val service = FakeService()
        val rig = Rig(service, direct = false)
        rig.controller.start()
        rig.controller.run()
        rig.controller.edit("token", "x")
        rig.controller.select("paste")
        assertTrue(rig.controller.state.values.isEmpty())
        rig.settle()
        assertEquals(1, service.sessions.size)
        assertNull(service.sessions[0].ran)
        assertEquals("window", rig.controller.state.selectedId)
    }

    @Test
    fun callbacksAfterCancelAreDropped() {
        val service = FakeService()
        val rig = Rig(service, direct = true)
        rig.controller.start()
        rig.controller.edit("token", "x")
        rig.controller.run()
        val session = service.sessions[0]
        assertTrue(rig.controller.state.running)
        rig.controller.cancel()
        session.listener!!.onDone(listOf(CandidateView("p/1", "Acme", true)))
        assertEquals(Phase.IDLE, rig.controller.state.phase)
        assertTrue(rig.controller.state.candidates.isEmpty())
        assertEquals(1, session.cancelled)
    }

    @Test
    fun callbacksAfterDisposeAreDropped() {
        val service = FakeService()
        val rig = Rig(service, direct = false)
        rig.controller.start()
        rig.settle()
        rig.controller.run()
        rig.settle()
        val listener = service.sessions[0].listener!!
        rig.controller.dispose()
        listener.onProgress("late")
        listener.onFailed("late")
        rig.settle()
        assertNull(rig.controller.state.progress)
        assertNull(rig.controller.state.error)
        assertEquals(1, service.sessions[0].cancelled)
    }

    @Test
    fun aSwitchOpensTheOtherOptionWithItsNotice() {
        val service = FakeService()
        val rig = Rig(service, direct = true)
        rig.controller.start()
        rig.controller.run()
        service.sessions[0].listener!!.onSwitch("paste", "why")
        assertEquals("paste", rig.controller.state.selectedId)
        assertEquals("why", rig.controller.state.notice)
        assertEquals(1, service.sessions[0].cancelled)
    }

    @Test
    fun aFailedStartShowsTheCoresErrorText() {
        val service = FakeService()
        service.startFails = ParlaException.InvalidInput("no such option")
        val rig = Rig(service, direct = true)
        rig.controller.start()
        assertFalse(rig.controller.state.loading)
        assertEquals(Phase.FAILED, rig.controller.state.phase)
        assertEquals("core text for InvalidInput", rig.controller.state.error)
    }
}
