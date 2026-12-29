package com.justparla.parla.signin

import com.justparla.parla.core.CandidateView
import com.justparla.parla.core.HostConfirmView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SignInChoice
import com.justparla.parla.core.SignInForm
import com.justparla.parla.core.SignInFieldKind
import com.justparla.parla.core.SignInFormField
import com.justparla.parla.core.SignInListener
import com.justparla.parla.core.SignInSessionInterface
import com.justparla.parla.core.SignInWebView
import com.justparla.parla.core.CookiesResult
import com.justparla.parla.core.EvalResult
import com.justparla.parla.core.WebViewSetup
import com.justparla.parla.core.AddStateView
import com.justparla.parla.core.PickerListener
import com.justparla.parla.core.WorkspacePickerInterface
import com.justparla.parla.core.WorkspaceRowView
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
        val accepted = mutableListOf<String>()
        override fun acceptHost(host: String) { accepted += host }
        override fun cancel() { cancelled++ }
        var saved = emptyList<String>()
        /** Complete only after the cancel, like the core. */
        override fun takeRefreshed(): List<String> =
            if (cancelled > 0) saved.also { saved = emptyList() } else emptyList()
        override fun fieldStatus(fieldId: String, value: String): String? = null
        override fun form(): SignInForm = form
        override fun run(values: Map<String, String>, listener: SignInListener) {
            if (!runnable) spentRuns++
            ran = values
            runnable = false
            this.listener = listener
        }
        override fun webSetup(): WebViewSetup? = null
        override fun shouldLoad(url: String, isMainFrame: Boolean): Boolean = false
        override fun newWindow(url: String, userGesture: Boolean): Boolean = false
        var runnable = true
        var spentRuns = 0
        override fun canRun(): Boolean = runnable
        override fun pageLoaded(url: String) {}
        override fun scriptMessage(frameUrl: String, body: String) {}
        var webClosed = 0
        override fun webClosed() { webClosed++ }
    }

    private class FakeWeb : WebRun {
        var bound: SignInSessionInterface? = null
        var done = 0
        override val shown: Boolean = false
        override val view: android.view.View? = null
        override fun bind(session: SignInSessionInterface) { bound = session }
        override fun attach(activity: android.content.Context?) {}
        override fun load(url: String) {}
        override fun eval(script: String, done: EvalResult) {}
        override fun cookies(done: CookiesResult) {}
        override fun setVisible(visible: Boolean) {}
        override fun done() { done++ }
    }

    private inner class FakeService : SignInPort {
        val sessions = mutableListOf<FakeSession>()
        var startFails: Exception? = null
        var offered: List<SignInChoice> = choices
        val webStarts = mutableListOf<String>()
        override fun options(providerId: String) = offered
        override fun startWeb(providerId: String, optionId: String, web: SignInWebView): SignInSessionInterface {
            webStarts += optionId
            return FakeSession(formFor(optionId)).also { sessions += it }
        }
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

    private class Rig(service: SignInPort, direct: Boolean, val webs: MutableList<FakeWeb>? = null) {
        val bridge = Queue()
        val main = Queue()
        val refreshedCalls = mutableListOf<List<String>>()
        val controller = SignInController(
            service, "p",
            post = { if (direct) it.run() else main.execute(it) },
            background = if (direct) Executor { it.run() } else bridge,
            webRun = webs?.let { list -> { FakeWeb().also { list += it } } },
            onRefreshed = { refreshedCalls += it },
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

    private val otherHost = HostConfirmView("chat.example.org", "id.example.net")

    /** A run with a typed address that waits on another host. */
    private fun asked(service: FakeService): Rig {
        val rig = Rig(service, direct = true)
        rig.controller.start()
        rig.controller.edit("token", "chat.example.org")
        rig.controller.run()
        service.sessions[0].listener!!.onConfirmHost(otherHost)
        return rig
    }

    @Test
    fun anotherHostIsNamedAndNothingIsAcceptedByItself() {
        val service = FakeService()
        val rig = asked(service)
        assertEquals(Phase.CONFIRMING, rig.controller.state.phase)
        assertEquals(otherHost, rig.controller.state.hostConfirm)
        assertTrue(service.sessions[0].accepted.isEmpty())
        rig.controller.run() // the question is part of the run: no second one starts
        assertEquals(0, service.sessions[0].spentRuns)
    }

    @Test
    fun continueAcceptsTheNamedHostOnce() {
        val service = FakeService()
        val rig = asked(service)
        rig.controller.acceptHost()
        rig.controller.acceptHost()
        assertEquals(listOf("id.example.net"), service.sessions[0].accepted)
        assertEquals(Phase.RUNNING, rig.controller.state.phase)
        assertNull(rig.controller.state.hostConfirm)
    }

    @Test
    fun cancellingTheQuestionKeepsTheTypedAddress() {
        val service = FakeService()
        val rig = asked(service)
        rig.controller.cancel()
        rig.controller.acceptHost()
        assertEquals(1, service.sessions[0].cancelled)
        assertTrue(service.sessions[0].accepted.isEmpty())
        assertEquals(Phase.IDLE, rig.controller.state.phase)
        assertEquals("chat.example.org", rig.controller.state.values["token"])
    }

    @Test
    fun leavingTheScreenDuringTheQuestionCancels() {
        val service = FakeService()
        val rig = asked(service)
        rig.controller.dispose()
        rig.controller.acceptHost()
        assertEquals(1, service.sessions[0].cancelled)
        assertTrue(service.sessions[0].accepted.isEmpty())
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

    private val webChoices = listOf(SignInChoice("paste", "Paste"), SignInChoice("inapp", "In app", web = true))

    @Test
    fun aWebChoiceStartsThroughStartWebAndBindsTheSession() {
        val service = FakeService().apply { offered = webChoices }
        val webs = mutableListOf<FakeWeb>()
        val rig = Rig(service, direct = true, webs = webs)
        rig.controller.start()
        rig.controller.select("inapp")
        assertEquals(listOf("inapp"), service.webStarts)
        assertEquals(1, webs.size)
        assertTrue(webs[0].bound === service.sessions.last())
        assertTrue(rig.controller.web === webs[0])
    }

    @Test
    fun aPlainChoiceNeverStartsWeb() {
        val service = FakeService().apply { offered = webChoices }
        val rig = Rig(service, direct = true, webs = mutableListOf())
        rig.controller.start()
        assertTrue(service.webStarts.isEmpty())
        assertNull(rig.controller.web)
    }

    @Test
    fun aSessionThatCannotRunAgainIsReplacedByANewOneOnRetry() {
        val service = FakeService().apply { offered = listOf(SignInChoice("inapp", "In app", web = true)) }
        val rig = Rig(service, direct = true, webs = mutableListOf())
        rig.controller.start()
        rig.controller.run()
        service.sessions[0].listener!!.onFailed("closed")
        assertEquals(Phase.FAILED, rig.controller.state.phase)
        rig.controller.run()
        assertEquals(2, service.sessions.size)
        assertEquals(1, service.sessions[0].cancelled)
        assertTrue(service.sessions[1].ran != null)
        assertTrue(rig.controller.state.running)
    }

    @Test
    fun closeWebEndsTheRunThroughWebClosed() {
        val service = FakeService().apply { offered = listOf(SignInChoice("inapp", "In app", web = true)) }
        val rig = Rig(service, direct = true, webs = mutableListOf())
        rig.controller.start()
        rig.controller.run()
        rig.controller.closeWeb()
        assertEquals(1, service.sessions[0].webClosed)
    }

    @Test
    fun disposeEndsTheWebViewAndCancelsTheSession() {
        val service = FakeService().apply { offered = listOf(SignInChoice("inapp", "In app", web = true)) }
        val webs = mutableListOf<FakeWeb>()
        val rig = Rig(service, direct = true, webs = webs)
        rig.controller.start()
        rig.controller.dispose()
        assertEquals(1, webs[0].done)
        assertNull(rig.controller.web)
        assertEquals(1, service.sessions[0].cancelled)
    }

    @Test
    fun aSupersededWebOpenIsCancelledAndItsViewEnded() {
        val service = FakeService().apply { offered = listOf(SignInChoice("inapp", "In app", web = true)) }
        val webs = mutableListOf<FakeWeb>()
        val rig = Rig(service, direct = false, webs = webs)
        rig.controller.start()
        rig.bridge.drain() // the first open is now waiting on main
        rig.controller.start() // supersedes it
        rig.settle()
        assertEquals(2, service.sessions.size)
        assertEquals(1, service.sessions[0].cancelled)
        assertNull(webs[0].bound)
        assertEquals(1, webs[0].done)
        assertTrue(rig.controller.web === webs[1])
    }

    @Test
    fun theAutoRunRetryBindsAFreshHostAndEndsTheOldOne() {
        val service = FakeService().apply { offered = listOf(SignInChoice("inapp", "In app", web = true)) }
        val webs = mutableListOf<FakeWeb>()
        val rig = Rig(service, direct = true, webs = webs)
        rig.controller.start()
        rig.controller.run()
        service.sessions[0].listener!!.onFailed("closed")
        rig.controller.run()
        assertEquals(2, webs.size)
        assertTrue(webs[1].bound === service.sessions[1])
        assertEquals(1, webs[0].done)
        assertEquals(0, webs[1].done)
    }

    @Test
    fun runCancelRunQueuedQuicklyReopensInsteadOfRunningASpentSession() {
        val service = FakeService().apply { offered = listOf(SignInChoice("inapp", "In app", web = true)) }
        val rig = Rig(service, direct = false, webs = mutableListOf())
        rig.controller.start()
        rig.settle()
        rig.controller.run()
        rig.controller.cancel()
        rig.controller.run()
        rig.settle()
        assertEquals(0, service.sessions.sumOf { it.spentRuns })
        assertEquals(2, service.sessions.size)
        assertTrue(service.sessions.last().ran != null)
    }

    private fun row(id: String, state: AddStateView = AddStateView.WAITING) = WorkspaceRowView(
        id, "Name $id", "$id.example", "NA", emptyList(), null, false, false, true, state,
    )

    private class FakePicker(
        var rows: List<WorkspaceRowView> = listOf(),
        var confirm: String = "Add",
        var skippable: Boolean = false,
    ) :
        WorkspacePickerInterface {
        var started: PickerListener? = null
        var saved: List<String> = emptyList()
        val calls = mutableListOf<String>()
        override fun rows(): List<WorkspaceRowView> = rows
        override fun canConfirm(): Boolean = rows.isNotEmpty()
        override fun confirmLabel(): String = confirm
        override fun cancelLabel(): String = "Cancel"
        override fun skipLabel(): String = "Skip"
        override fun canSkip(): Boolean = skippable
        override fun refreshed(): List<String> = saved
        override fun start(listener: PickerListener) { calls += "start"; started = listener }
        override fun toggle(id: String) { calls += "toggle:$id" }
        override fun confirm() { calls += "confirm" }
        override fun skip() { calls += "skip" }
        override fun cancel() { calls += "cancel" }
    }

    private fun offered(picker: FakePicker, rows: List<WorkspaceRowView> = listOf(row("a"))): Triple<Rig, FakeService, FakePicker> {
        picker.rows = rows
        val service = FakeService()
        val rig = Rig(service, direct = true)
        rig.controller.start()
        rig.controller.run()
        (service.sessions[0].listener as SignInController.Listener).offer(picker)
        return Triple(rig, service, picker)
    }

    @Test
    fun aPickerMovesTheRunToPickingWithItsRowsAndStartsIt() {
        val (rig, _, picker) = offered(FakePicker())
        val state = rig.controller.state
        assertEquals(Phase.PICKING, state.phase)
        assertEquals(listOf(row("a")), state.pickerRows)
        assertTrue(state.canConfirm)
        assertEquals("Add", state.confirmLabel)
        assertEquals("Cancel", state.cancelLabel)
        assertEquals("Skip", state.skipLabel)
        assertEquals(listOf("start"), picker.calls)
    }

    @Test
    fun pickerRowUpdatesReplaceTheRowsAndRereadTheLabel() {
        val (rig, _, picker) = offered(FakePicker())
        picker.confirm = "Close"
        picker.started!!.onRows(listOf(row("a", AddStateView.DONE)), false)
        assertEquals(AddStateView.DONE, rig.controller.state.pickerRows[0].addState)
        assertFalse(rig.controller.state.canConfirm)
        assertEquals("Close", rig.controller.state.confirmLabel)
    }

    @Test
    fun tapsAreForwardedToThePicker() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.toggle("a")
        rig.controller.confirmPicker()
        rig.controller.skipPicker()
        assertEquals(listOf("start", "toggle:a", "confirm", "skip"), picker.calls)
    }

    @Test
    fun pickerDoneShowsTheAddedWorkspacesAndDropsThePicker() {
        val (rig, _, picker) = offered(FakePicker())
        picker.started!!.onDone(listOf(CandidateView("p/1", "Acme", true)), listOf("p/2"))
        assertEquals(Phase.DONE, rig.controller.state.phase)
        assertEquals("Acme", rig.controller.state.candidates[0].name)
        rig.controller.toggle("a")
        rig.controller.cancelPicker()
        assertEquals(listOf("start"), picker.calls)
    }

    @Test
    fun pickerFailedShowsTheText() {
        val (rig, _, picker) = offered(FakePicker())
        picker.started!!.onFailed("nothing added")
        assertEquals(Phase.FAILED, rig.controller.state.phase)
        assertEquals("nothing added", rig.controller.state.error)
    }

    @Test
    fun aStaleRunsPickerIsCancelledAndNeverStarted() {
        val service = FakeService()
        val rig = Rig(service, direct = false)
        rig.controller.start()
        rig.settle()
        rig.controller.run()
        rig.settle()
        val picker = FakePicker(listOf(row("a")))
        (service.sessions[0].listener as SignInController.Listener).offer(picker)
        rig.controller.dispose() // the screen leaves before the offer lands on main
        rig.settle()
        assertEquals(listOf("cancel"), picker.calls)
    }

    @Test
    fun cancellingThePickerShowsTheFormAndIgnoresLateRows() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.cancelPicker()
        assertEquals(Phase.IDLE, rig.controller.state.phase)
        assertTrue(rig.controller.state.form != null)
        picker.started!!.onRows(listOf(row("b")), true)
        assertEquals(Phase.IDLE, rig.controller.state.phase)
        assertEquals(listOf("start", "cancel"), picker.calls)
    }

    @Test
    fun aTerminalPostedBeforeTheCancelStillShowsTheAddedWorkspaces() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.cancelPicker()
        picker.started!!.onDone(listOf(CandidateView("p/1", "Acme", true)), listOf("p/2"))
        assertEquals(Phase.DONE, rig.controller.state.phase)
        assertEquals("Acme", rig.controller.state.candidates[0].name)
        assertEquals(listOf("p/2"), rig.controller.state.refreshed)
    }

    @Test
    fun aFailureAfterTheCancelStillShowsItsText() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.cancelPicker()
        picker.started!!.onFailed("nothing added")
        assertEquals(Phase.FAILED, rig.controller.state.phase)
        assertEquals("nothing added", rig.controller.state.error)
    }

    @Test
    fun aTerminalAfterCancelIsDeliveredOnlyOnce() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.cancelPicker()
        picker.started!!.onDone(listOf(CandidateView("p/1", "Acme", true)), emptyList())
        picker.started!!.onDone(listOf(CandidateView("p/2", "Other", true)), emptyList())
        assertEquals("Acme", rig.controller.state.candidates[0].name)
        assertEquals(1, rig.controller.state.candidates.size)
    }

    @Test
    fun aTerminalAfterANewOpenIsIgnored() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.cancelPicker()
        rig.controller.start()
        picker.started!!.onDone(listOf(CandidateView("p/1", "Acme", true)), emptyList())
        assertEquals(Phase.IDLE, rig.controller.state.phase)
        assertTrue(rig.controller.state.candidates.isEmpty())
    }

    @Test
    fun aTerminalAfterDisposeIsIgnored() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.cancelPicker()
        rig.controller.dispose()
        picker.started!!.onDone(listOf(CandidateView("p/1", "Acme", true)), emptyList())
        assertTrue(rig.controller.state.candidates.isEmpty())
        assertTrue(rig.controller.state.phase != Phase.DONE)
    }

    @Test
    fun disposeAndANewOpenCancelAnOpenPicker() {
        val (rig, _, picker) = offered(FakePicker())
        rig.controller.dispose()
        assertEquals(listOf("start", "cancel"), picker.calls)
    }

    @Test
    fun cancellingOrLeavingARunReportsTheWorkspacesItSaved() {
        val ends = listOf<(SignInController) -> Unit>({ it.cancel() }, { it.dispose() })
        for (end in ends) {
            val service = FakeService()
            val rig = Rig(service, direct = false)
            rig.controller.start()
            rig.settle()
            rig.controller.run()
            rig.settle()
            service.sessions[0].saved = listOf("p/1")
            end(rig.controller)
            rig.settle()
            assertEquals(listOf(listOf("p/1")), rig.refreshedCalls)
        }
    }

    @Test
    fun aRunThatEndedAsItWasCancelledReportsItsWorkspaces() {
        val service = FakeService()
        val rig = Rig(service, direct = false)
        rig.controller.start()
        rig.settle()
        rig.controller.run()
        rig.settle()
        // The core told the listener; the main thread cancels before it looks.
        service.sessions[0].listener!!.onDone(listOf(CandidateView("p/1", "One", true)))
        rig.controller.cancel()
        rig.settle()
        assertEquals(listOf(listOf("p/1")), rig.refreshedCalls)
    }

    @Test
    fun cancellingThePickerReportsTheWorkspacesItRefreshed() {
        val (rig, _, picker) = offered(FakePicker())
        picker.saved = listOf("p/2")
        rig.controller.cancelPicker()
        assertEquals(listOf(listOf("p/2")), rig.refreshedCalls)
    }

    @Test
    fun leavingSignInWithAnOpenPickerReportsTheWorkspacesItRefreshed() {
        val (rig, _, picker) = offered(FakePicker())
        picker.saved = listOf("p/2")
        rig.controller.dispose()
        assertEquals(listOf(listOf("p/2")), rig.refreshedCalls)
    }

    @Test
    fun aPickerThatEndsReportsTheWorkspacesItRefreshed() {
        val (rig, _, picker) = offered(FakePicker())
        picker.saved = listOf("p/2")
        picker.started!!.onFailed("nothing added")
        assertEquals(listOf(listOf("p/2")), rig.refreshedCalls)
        val (done, _, other) = offered(FakePicker())
        other.started!!.onDone(listOf(CandidateView("p/1", "Acme", true)), listOf("p/3"))
        assertEquals(listOf(listOf("p/3")), done.refreshedCalls)
    }

    @Test
    fun aPickerThatRefreshedNothingReportsNothing() {
        val (rig, _, _) = offered(FakePicker())
        rig.controller.cancelPicker()
        assertTrue(rig.refreshedCalls.isEmpty())
    }
}
