package com.justparla.parla.signin

import com.justparla.parla.core.CandidateView
import com.justparla.parla.core.HostConfirmView
import com.justparla.parla.core.SignInChoice
import com.justparla.parla.core.SignInForm
import com.justparla.parla.core.WorkspaceRowView

/** CONFIRMING: the run waits, with no browser open, until the user accepts [SignInState.hostConfirm]. */
internal enum class Phase { IDLE, RUNNING, CONFIRMING, PICKING, FAILED, DONE }

/**
 * What the sign-in screen shows. Everything in it came from the core (the
 * form, the field statuses, the progress and failure texts); the screen only
 * maps listener events to this state.
 */
internal data class SignInState(
    val choices: List<SignInChoice> = emptyList(),
    val selectedId: String? = null,
    val form: SignInForm? = null,
    val values: Map<String, String> = emptyMap(),
    /** The core's "looks right" line per field, when it has one. */
    val statuses: Map<String, String> = emptyMap(),
    val phase: Phase = Phase.IDLE,
    val progress: String? = null,
    /** The other host the sign-in page is on, while the core waits for an answer. */
    val hostConfirm: HostConfirmView? = null,
    val error: String? = null,
    /** Why the core moved the user to another option, shown on the new one. */
    val notice: String? = null,
    val candidates: List<CandidateView> = emptyList(),
    /** True until the first form arrives (or fails to). */
    val loading: Boolean = true,
    /** The workspace picker's rows and the core's own button state and texts. */
    val pickerRows: List<WorkspaceRowView> = emptyList(),
    val canConfirm: Boolean = false,
    val confirmLabel: String = "",
    val cancelLabel: String = "",
    val skipLabel: String = "",
    /** The core says `skip()` does something now: the skip button shows only then. */
    val canSkip: Boolean = false,
    /** Keys of the saved workspaces the picker refreshed (from the terminal callback). */
    val refreshed: List<String> = emptyList(),
) {
    val running: Boolean get() = phase == Phase.RUNNING || phase == Phase.CONFIRMING
    val picking: Boolean get() = phase == Phase.PICKING
}

internal sealed interface SignInEvent {
    /** A session is being opened: the old form is gone until the new one arrives. */
    data object Loading : SignInEvent

    /** A session was opened and its form read. */
    data class Loaded(
        val choices: List<SignInChoice>,
        val selectedId: String,
        val form: SignInForm,
        val notice: String? = null,
    ) : SignInEvent

    /** No session could be opened; [text] is safe to show. */
    data class LoadFailed(val text: String) : SignInEvent
    data class Edited(val fieldId: String, val value: String) : SignInEvent
    data class Status(val fieldId: String, val value: String, val text: String?) : SignInEvent
    data object RunStarted : SignInEvent
    data class Progress(val text: String) : SignInEvent
    data class ConfirmHost(val confirm: HostConfirmView) : SignInEvent

    /** The user accepted the other host: the run goes on. */
    data object HostAccepted : SignInEvent
    data class Done(val candidates: List<CandidateView>) : SignInEvent
    data class Failed(val text: String) : SignInEvent
    data object Cancelled : SignInEvent

    /** The run ended in a workspace picker; the texts are the core's. */
    data class Picking(
        val rows: List<WorkspaceRowView>,
        val canConfirm: Boolean,
        val confirmLabel: String,
        val cancelLabel: String,
        val skipLabel: String,
        val canSkip: Boolean = false,
    ) : SignInEvent

    /** [confirmLabel] is re-read with the rows: it reads "Close" after a partial add. */
    data class PickerRows(
        val rows: List<WorkspaceRowView>,
        val canConfirm: Boolean,
        val confirmLabel: String? = null,
        val canSkip: Boolean = false,
    ) : SignInEvent

    data class PickerDone(val added: List<CandidateView>, val refreshed: List<String>) : SignInEvent
    data class PickerFailed(val text: String) : SignInEvent

    /** A terminal from a picker the user already backed out of: it still counts, once, on the form. */
    data class PickerLateDone(val added: List<CandidateView>, val refreshed: List<String>) : SignInEvent
    data class PickerLateFailed(val text: String) : SignInEvent

    /** The user backed out of the picker: the form is shown again. */
    data object PickerCancelled : SignInEvent
}

/**
 * The only transitions. A run's events count only while it runs, so a late
 * callback after a terminal one or a cancel changes nothing.
 */
internal fun SignInState.reduce(event: SignInEvent): SignInState = when (event) {
    is SignInEvent.Loaded -> copy(
        choices = event.choices,
        selectedId = event.selectedId,
        form = event.form,
        values = emptyMap(),
        statuses = emptyMap(),
        phase = Phase.IDLE,
        progress = null,
        error = null,
        notice = event.notice,
        loading = false,
    )
    SignInEvent.Loading -> copy(
        form = null,
        values = emptyMap(),
        statuses = emptyMap(),
        phase = Phase.IDLE,
        progress = null,
        hostConfirm = null,
        error = null,
        notice = null,
        loading = true,
    )
    is SignInEvent.LoadFailed -> copy(phase = Phase.FAILED, error = event.text, loading = false)
    is SignInEvent.Edited ->
        if (running) this
        else copy(values = values + (event.fieldId to event.value), statuses = statuses - event.fieldId)
    is SignInEvent.Status ->
        // Only the answer for what is still typed counts.
        if (values[event.fieldId] != event.value) this
        else copy(
            statuses = if (event.text.isNullOrEmpty()) statuses - event.fieldId
            else statuses + (event.fieldId to event.text),
        )
    SignInEvent.RunStarted -> copy(phase = Phase.RUNNING, progress = null, error = null, notice = null)
    is SignInEvent.Progress -> if (running) copy(progress = event.text) else this
    is SignInEvent.ConfirmHost -> if (running) copy(phase = Phase.CONFIRMING, hostConfirm = event.confirm) else this
    SignInEvent.HostAccepted ->
        if (phase == Phase.CONFIRMING) copy(phase = Phase.RUNNING, hostConfirm = null) else this
    is SignInEvent.Done -> if (running) copy(phase = Phase.DONE, candidates = event.candidates, progress = null, hostConfirm = null, values = emptyMap()) else this
    is SignInEvent.Failed -> if (running) copy(phase = Phase.FAILED, error = event.text, progress = null, hostConfirm = null) else this
    SignInEvent.Cancelled -> if (running) copy(phase = Phase.IDLE, progress = null, hostConfirm = null) else this
    is SignInEvent.Picking -> if (running) copy(
        phase = Phase.PICKING,
        hostConfirm = null,
        progress = null,
        error = null,
        pickerRows = event.rows,
        canConfirm = event.canConfirm,
        confirmLabel = event.confirmLabel,
        cancelLabel = event.cancelLabel,
        skipLabel = event.skipLabel,
        canSkip = event.canSkip,
        refreshed = emptyList(),
    ) else this
    is SignInEvent.PickerRows -> if (picking) copy(
        pickerRows = event.rows,
        canConfirm = event.canConfirm,
        confirmLabel = event.confirmLabel ?: confirmLabel,
        canSkip = event.canSkip,
    ) else this
    is SignInEvent.PickerDone -> if (picking) copy(
        phase = Phase.DONE,
        candidates = event.added,
        refreshed = event.refreshed,
        pickerRows = emptyList(),
        values = emptyMap(),
    ) else this
    is SignInEvent.PickerFailed -> if (picking) copy(phase = Phase.FAILED, error = event.text, pickerRows = emptyList()) else this
    is SignInEvent.PickerLateDone -> if (phase == Phase.IDLE && !loading) copy(
        phase = Phase.DONE,
        candidates = event.added,
        refreshed = event.refreshed,
        pickerRows = emptyList(),
        values = emptyMap(),
    ) else this
    is SignInEvent.PickerLateFailed -> if (phase == Phase.IDLE && !loading) copy(phase = Phase.FAILED, error = event.text, pickerRows = emptyList()) else this
    SignInEvent.PickerCancelled -> if (picking) copy(phase = Phase.IDLE, pickerRows = emptyList(), canConfirm = false) else this
}
