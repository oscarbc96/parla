package com.justparla.parla.signin

import com.justparla.parla.core.CandidateView
import com.justparla.parla.core.SignInChoice
import com.justparla.parla.core.SignInForm

internal enum class Phase { IDLE, RUNNING, FAILED, DONE }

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
    val error: String? = null,
    /** Why the core moved the user to another option, shown on the new one. */
    val notice: String? = null,
    val candidates: List<CandidateView> = emptyList(),
    /** True until the first form arrives (or fails to). */
    val loading: Boolean = true,
) {
    val running: Boolean get() = phase == Phase.RUNNING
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
    data class Done(val candidates: List<CandidateView>) : SignInEvent
    data class Failed(val text: String) : SignInEvent
    data object Cancelled : SignInEvent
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
    is SignInEvent.Done -> if (running) copy(phase = Phase.DONE, candidates = event.candidates, progress = null, values = emptyMap()) else this
    is SignInEvent.Failed -> if (running) copy(phase = Phase.FAILED, error = event.text, progress = null) else this
    SignInEvent.Cancelled -> if (running) copy(phase = Phase.IDLE, progress = null) else this
}
