package com.justparla.parla.signin

import com.justparla.parla.core.CandidateView
import com.justparla.parla.core.SignInChoice
import com.justparla.parla.core.SignInForm
import com.justparla.parla.core.SignInFieldKind
import com.justparla.parla.core.SignInFormField
import com.justparla.parla.core.AddStateView
import com.justparla.parla.core.WorkspaceRowView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

// Listener events to screen state. The native library cannot load on the JVM,
// so these cover the pure mapping; the flow itself is tested in the core.
class SignInStateTest {
    private val choices = listOf(SignInChoice("window", "Browser"), SignInChoice("paste", "Paste"))
    private val form = SignInForm(
        "paste", "Paste", listOf(SignInFormField("token", "Token", SignInFieldKind.SECRET)),
        "help", listOf("one", "two"), "careful", "https://guide.example", "snippet",
    )

    private fun loaded(notice: String? = null) =
        SignInState().reduce(SignInEvent.Loaded(choices, "paste", form, notice))

    private fun running() = loaded().reduce(SignInEvent.RunStarted)

    @Test
    fun aChoiceIsNotAWebOptionUnlessSaid() {
        assertFalse(choices[0].web)
        assertTrue(SignInChoice("window", "Window", true).web)
    }

    @Test
    fun startsLoadingUntilTheFormArrives() {
        assertTrue(SignInState().loading)
        val state = loaded()
        assertEquals(false, state.loading)
        assertEquals(Phase.IDLE, state.phase)
        assertEquals("paste", state.selectedId)
        assertEquals(form, state.form)
    }

    @Test
    fun aFailedLoadShowsTheTextAndCanBeRetried() {
        val state = SignInState().reduce(SignInEvent.LoadFailed("interrupted"))
        assertEquals(Phase.FAILED, state.phase)
        assertEquals("interrupted", state.error)
        assertEquals(false, state.loading)
    }

    @Test
    fun editingKeepsTheValueAndClearsItsStaleStatus() {
        var state = loaded().reduce(SignInEvent.Edited("token", "xo"))
        state = state.reduce(SignInEvent.Status("token", "xo", "Looks right"))
        assertEquals("Looks right", state.statuses["token"])
        state = state.reduce(SignInEvent.Edited("token", "xox"))
        assertEquals("xox", state.values["token"])
        assertNull(state.statuses["token"])
    }

    @Test
    fun aStatusForOldTextIsIgnoredAndAnEmptyOneRemovesTheLine() {
        var state = loaded().reduce(SignInEvent.Edited("token", "xox"))
        assertEquals(state, state.reduce(SignInEvent.Status("token", "xo", "old")))
        state = state.reduce(SignInEvent.Status("token", "xox", "ok"))
        state = state.reduce(SignInEvent.Status("token", "xox", null))
        assertNull(state.statuses["token"])
    }

    @Test
    fun runningShowsProgressAndIgnoresEdits() {
        var state = running()
        assertTrue(state.running)
        state = state.reduce(SignInEvent.Progress("Opening the browser"))
        assertEquals("Opening the browser", state.progress)
        assertEquals(state, state.reduce(SignInEvent.Edited("token", "x")))
    }

    @Test
    fun doneKeepsTheCandidates() {
        val found = listOf(CandidateView("slack/T1", "Northwind", true))
        val state = running().reduce(SignInEvent.Progress("x")).reduce(SignInEvent.Done(found))
        assertEquals(Phase.DONE, state.phase)
        assertEquals(found, state.candidates)
        assertNull(state.progress)
    }

    @Test
    fun failureShowsTheTextAndAllowsRunningAgain() {
        var state = running().reduce(SignInEvent.Failed("Not a token"))
        assertEquals(Phase.FAILED, state.phase)
        assertEquals("Not a token", state.error)
        state = state.reduce(SignInEvent.RunStarted)
        assertTrue(state.running)
        assertNull(state.error)
    }

    @Test
    fun lateEventsAfterATerminalOrCancelChangeNothing() {
        val failed = running().reduce(SignInEvent.Failed("no"))
        assertEquals(failed, failed.reduce(SignInEvent.Progress("late")))
        assertEquals(failed, failed.reduce(SignInEvent.Done(emptyList())))
        val cancelled = running().reduce(SignInEvent.Cancelled)
        assertEquals(Phase.IDLE, cancelled.phase)
        assertEquals(cancelled, cancelled.reduce(SignInEvent.Failed("late")))
    }

    @Test
    fun aSwitchShowsTheReasonOnTheNewOptionUntilTheNextRun() {
        val switched = running().reduce(
            SignInEvent.Loaded(choices, "window", form.copy(optionId = "window", fields = emptyList()), "Refused"),
        )
        assertEquals("Refused", switched.notice)
        assertEquals(Phase.IDLE, switched.phase)
        assertTrue(switched.values.isEmpty())
        assertNull(switched.reduce(SignInEvent.RunStarted).notice)
    }

    private fun row(id: String, selected: Boolean = false, enabled: Boolean = true) = WorkspaceRowView(
        id, "Name $id", "$id.example", "NA", listOf("SSO"), null, false, selected, enabled, AddStateView.WAITING,
    )

    private fun picking(rows: List<WorkspaceRowView> = listOf(row("a"))) =
        running().reduce(SignInEvent.Picking(rows, false, "Add", "Cancel", "Skip"))

    @Test
    fun aPickerShowsTheCoresRowsAndTexts() {
        val state = picking()
        assertEquals(Phase.PICKING, state.phase)
        assertEquals(listOf(row("a")), state.pickerRows)
        assertEquals("Add", state.confirmLabel)
        assertEquals("Cancel", state.cancelLabel)
        assertEquals("Skip", state.skipLabel)
        assertFalse(state.canConfirm)
    }

    @Test
    fun canSkipFlowsFromTheCoreThroughPickingAndRows() {
        var state = running().reduce(SignInEvent.Picking(listOf(row("a")), false, "Add", "Cancel", "Skip", true))
        assertTrue(state.canSkip)
        state = state.reduce(SignInEvent.PickerRows(listOf(row("a")), false, null, false))
        assertFalse(state.canSkip)
        assertFalse(picking().canSkip)
    }

    @Test
    fun pickerRowsReplaceTheListAndKeepTheLabelUnlessGiven() {
        var state = picking().reduce(SignInEvent.PickerRows(listOf(row("a", selected = true)), true))
        assertTrue(state.canConfirm)
        assertTrue(state.pickerRows[0].selected)
        assertEquals("Add", state.confirmLabel)
        state = state.reduce(SignInEvent.PickerRows(listOf(row("a")), true, "Close"))
        assertEquals("Close", state.confirmLabel)
    }

    @Test
    fun pickerDoneEndsWithTheAddedWorkspacesAndRefreshedKeys() {
        val added = listOf(CandidateView("p/1", "Acme", true))
        val state = picking().reduce(SignInEvent.PickerDone(added, listOf("p/2")))
        assertEquals(Phase.DONE, state.phase)
        assertEquals(added, state.candidates)
        assertEquals(listOf("p/2"), state.refreshed)
    }

    @Test
    fun pickerFailedShowsTheText() {
        val state = picking().reduce(SignInEvent.PickerFailed("nothing added"))
        assertEquals(Phase.FAILED, state.phase)
        assertEquals("nothing added", state.error)
    }

    @Test
    fun pickerEventsCountOnlyWhilePicking() {
        val idle = loaded()
        assertEquals(idle, idle.reduce(SignInEvent.PickerRows(listOf(row("a")), true)))
        assertEquals(idle, idle.reduce(SignInEvent.PickerDone(emptyList(), emptyList())))
        assertEquals(idle, idle.reduce(SignInEvent.PickerFailed("late")))
        assertEquals(idle, idle.reduce(SignInEvent.PickerCancelled))
        val done = picking().reduce(SignInEvent.PickerDone(emptyList(), emptyList()))
        assertEquals(done, done.reduce(SignInEvent.PickerRows(listOf(row("b")), true)))
        assertEquals(done, done.reduce(SignInEvent.PickerFailed("late")))
        // Picking itself needs a run.
        assertEquals(idle, idle.reduce(SignInEvent.Picking(listOf(row("a")), false, "Add", "Cancel", "Skip")))
    }

    @Test
    fun lateTerminalsApplyOnlyOnTheIdleForm() {
        val idle = loaded()
        val done = idle.reduce(SignInEvent.PickerLateDone(emptyList(), listOf("p/2")))
        assertEquals(Phase.DONE, done.phase)
        assertEquals(listOf("p/2"), done.refreshed)
        assertEquals(Phase.FAILED, idle.reduce(SignInEvent.PickerLateFailed("x")).phase)
        val running = idle.reduce(SignInEvent.RunStarted)
        assertEquals(running, running.reduce(SignInEvent.PickerLateDone(emptyList(), emptyList())))
        val loading = idle.reduce(SignInEvent.Loading)
        assertEquals(loading, loading.reduce(SignInEvent.PickerLateFailed("x")))
    }

    @Test
    fun cancellingThePickerShowsTheFormAgain() {
        val state = picking().reduce(SignInEvent.PickerCancelled)
        assertEquals(Phase.IDLE, state.phase)
        assertTrue(state.pickerRows.isEmpty())
        assertEquals(form, state.form)
    }
}
