package com.justparla.parla.signin

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.CandidateView
import com.justparla.parla.core.HostConfirmView
import com.justparla.parla.core.SignInListener
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SignInChoice
import com.justparla.parla.core.SignInServiceInterface
import com.justparla.parla.core.SignInSessionInterface
import com.justparla.parla.core.SignInWebView
import com.justparla.parla.core.PickerListener
import com.justparla.parla.core.WorkspacePicker
import com.justparla.parla.core.WorkspacePickerInterface
import com.justparla.parla.core.WorkspaceRowView
import java.util.concurrent.Executor

/** What the controller needs of the core's service; a seam so the JVM can fake it. */
internal interface SignInPort {
    fun options(providerId: String): List<SignInChoice>
    fun start(providerId: String, optionId: String): SignInSessionInterface
    fun startWeb(providerId: String, optionId: String, web: SignInWebView): SignInSessionInterface

    /** The core's localized line for a failed call; never a raw error. */
    fun errorText(error: Exception): String
}

internal class ServicePort(private val service: SignInServiceInterface) : SignInPort {
    override fun options(providerId: String) = service.options(providerId)
    override fun start(providerId: String, optionId: String): SignInSessionInterface =
        service.start(providerId, optionId)

    override fun startWeb(providerId: String, optionId: String, web: SignInWebView): SignInSessionInterface =
        service.startWeb(providerId, optionId, web)

    override fun errorText(error: Exception): String =
        if (error is ParlaException) service.errorText(error) else service.errorText(ParlaException.Io(error.message.orEmpty()))
}

/**
 * The app's web view for one web sign-in: the core drives it as a [SignInWebView]
 * and the screen shows [view] while [visible]. [bind] runs on the main thread
 * once the core returned the session, and builds the view from its setup.
 */
internal interface WebRun : SignInWebView {
    val shown: Boolean
    val view: android.view.View?
    fun bind(session: SignInSessionInterface)

    /** Gives the view an Activity context while it is on screen; null takes it back. */
    fun attach(activity: android.content.Context?)
}

/**
 * Holds one provider's sign-in session and forwards input to it. The flow
 * (validation, URLs, tokens, retry) lives in the core; this maps the core's
 * answers to [SignInState]. Bridge calls run on [background], results and
 * listener callbacks are posted to the main thread with [post].
 */
internal class SignInController(
    private val service: SignInPort,
    private val providerId: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    /** Builds the web view of a web run; null when this device cannot host one. */
    private val webRun: (() -> WebRun)? = null,
    /** Keys of workspaces a picker or a cancelled run saved; called on the main thread. */
    private val onRefreshed: (List<String>) -> Unit = {},
) {
    var state by mutableStateOf(SignInState())
        private set

    /** The web view of the open web session, if the selected option is one. */
    var web by mutableStateOf<WebRun?>(null)
        private set

    private var session: SignInSessionInterface? = null

    /** The open workspace picker; the session and [web] stay alive until it ends. */
    private var picker: WorkspacePickerInterface? = null

    /** The picker the user backed out of; its terminal callback is still delivered once. */
    private var cancelledPicker: WorkspacePickerInterface? = null

    /** Bumped by every run, cancel and new session; older callbacks are dropped. */
    private var generation = 0

    fun start() = open(state.selectedId, notice = null)

    /** Another option of the same provider. */
    fun select(optionId: String) {
        if (state.loading || state.running || state.picking || optionId == state.selectedId) return
        open(optionId, notice = null)
    }

    fun edit(fieldId: String, value: String) {
        if (state.loading || state.running || state.picking) return
        dispatch(SignInEvent.Edited(fieldId, value))
        val current = session ?: return
        background.execute {
            val text = current.fieldStatus(fieldId, value)
            post(Runnable { if (session === current) dispatch(SignInEvent.Status(fieldId, value, text)) })
        }
    }

    /** The action button; also the retry after a failure. */
    fun run() {
        if (state.loading || state.running || state.picking) return
        val current = session
        if (current == null) {
            start()
            return
        }
        val form = state.form ?: return
        val web = selectedIsWeb()
        val optionId = state.selectedId
        val values = HashMap<String, String>()
        form.fields.forEach { values[it.id] = state.values[it.id].orEmpty() }
        val mine = ++generation
        dispatch(SignInEvent.RunStarted)
        background.execute {
            // The core owns the spent rule; asking here, on the thread that runs,
            // sees every earlier queued run.
            if (web && !current.canRun()) {
                post(Runnable { if (mine == generation) open(optionId, notice = null, autoRun = true) })
            } else {
                current.run(values, Listener(mine))
            }
        }
    }

    /** The user closed the web view: the core ends the run with the provider's text. */
    fun closeWeb() {
        if (web != null) session?.webClosed()
    }

    private fun selectedIsWeb() = state.choices.firstOrNull { it.id == state.selectedId }?.web == true

    fun toggle(id: String) {
        val current = picker ?: return
        background.execute { current.toggle(id) }
    }

    fun confirmPicker() {
        val current = picker ?: return
        background.execute { current.confirm() }
    }

    fun skipPicker() {
        val current = picker ?: return
        background.execute { current.skip() }
    }

    /** Backs out of the picker: no callback follows, the form is shown again. */
    fun cancelPicker() {
        if (!state.picking) return
        generation++
        cancelledPicker = picker
        dropPicker()
        dispatch(SignInEvent.PickerCancelled)
    }

    /** Cancels and forgets an open picker (the core's cancel is idempotent). */
    private fun dropPicker() {
        val current = picker ?: return
        picker = null
        background.execute {
            current.cancel()
            // No callback follows a cancel: the picker is asked what it saved.
            report(current.refreshed())
        }
    }

    /** From any thread; [onRefreshed] runs on the main thread. */
    private fun report(keys: List<String>) {
        if (keys.isNotEmpty()) post(Runnable { onRefreshed(keys) })
    }

    /** The user continues to the host on screen; the core opens the browser only for that one. */
    fun acceptHost() {
        val confirm = state.hostConfirm ?: return
        val current = session ?: return
        dispatch(SignInEvent.HostAccepted)
        background.execute { current.acceptHost(confirm.host) }
    }

    fun cancel() {
        // Only a run can be cancelled; a load is dropped by a newer open or dispose.
        if (!state.running) return
        generation++
        val current = session
        dispatch(SignInEvent.Cancelled)
        if (current != null) background.execute { end(current) }
    }

    /** The screen left: silence the run. */
    fun dispose() {
        generation++
        cancelledPicker = null
        dropPicker()
        val current = session
        session = null
        // Destroy the view now (idempotent with the core's own done()).
        web?.done()
        web = null
        if (current != null) background.execute { end(current) }
    }

    /** Cancels a session. No callback follows: it is asked what it had saved. */
    private fun end(ended: SignInSessionInterface) {
        ended.cancel()
        report(ended.takeRefreshed())
    }

    private fun open(optionId: String?, notice: String?, autoRun: Boolean = false) {
        val mine = ++generation
        cancelledPicker = null
        dropPicker()
        val previous = session
        session = null
        // The old view is over: a retry or switch binds a fresh host (done() is idempotent).
        web?.done()
        web = null
        dispatch(SignInEvent.Loading)
        background.execute {
            previous?.let(::end)
            try {
                val choices = service.options(providerId)
                val id = choices.firstOrNull { it.id == optionId }?.id ?: choices.firstOrNull()?.id
                if (id == null) {
                    val text = service.errorText(ParlaException.InvalidInput(""))
                    post(Runnable { if (mine == generation) dispatch(SignInEvent.LoadFailed(text)) })
                    return@execute
                }
                val isWeb = choices.first { it.id == id }.web
                val hosted = if (isWeb) webRun?.invoke() else null
                val opened = if (hosted != null) service.startWeb(providerId, id, hosted) else service.start(providerId, id)
                val form = opened.form()
                post(Runnable {
                    if (mine != generation) {
                        // Superseded or disposed while it opened: do not leave it running.
                        background.execute { opened.cancel() }
                        hosted?.done()
                        return@Runnable
                    }
                    session = opened
                    web = hosted
                    hosted?.bind(opened)
                    dispatch(SignInEvent.Loaded(choices, id, form, notice))
                    if (autoRun) run()
                })
            } catch (e: Exception) {
                val text = service.errorText(e)
                post(Runnable { if (mine == generation) dispatch(SignInEvent.LoadFailed(text)) })
            }
        }
    }

    private fun dispatch(event: SignInEvent) {
        state = state.reduce(event)
    }

    /** One run's callbacks, on a bridge thread. */
    internal inner class Listener(private val mine: Int) : SignInListener {
        private fun onMain(block: () -> Unit) = post(Runnable { if (mine == generation) block() })

        override fun onProgress(text: String) = onMain { dispatch(SignInEvent.Progress(text)) }
        override fun onConfirmHost(confirm: HostConfirmView) = onMain { dispatch(SignInEvent.ConfirmHost(confirm)) }
        override fun onDone(candidates: List<CandidateView>) = post(Runnable {
            if (mine == generation) {
                dispatch(SignInEvent.Done(candidates))
            } else {
                // Cancelled just after the run ended: what it saved still counts.
                report(candidates.filter { it.ready }.map { it.key })
            }
        })
        override fun onFailed(text: String) = onMain { dispatch(SignInEvent.Failed(text)) }
        override fun onSwitch(optionId: String, reason: String) = onMain { open(optionId, reason) }

        override fun onPick(picker: WorkspacePicker) = offer(picker)

        /** Reads the picker's state on the bridge thread, then shows it on main. */
        internal fun offer(offered: WorkspacePickerInterface) {
            val rows = offered.rows()
            val canConfirm = offered.canConfirm()
            val confirm = offered.confirmLabel()
            val cancel = offered.cancelLabel()
            val skip = offered.skipLabel()
            val canSkip = offered.canSkip()
            post(Runnable {
                if (mine != generation) {
                    // Superseded while it was offered: end it, never start it.
                    background.execute { offered.cancel() }
                    return@Runnable
                }
                picker = offered
                dispatch(SignInEvent.Picking(rows, canConfirm, confirm, cancel, skip, canSkip))
                background.execute { offered.start(PickerEvents(mine, offered)) }
            })
        }
    }

    /** One picker's callbacks, on a bridge thread. */
    private inner class PickerEvents(
        private val mine: Int,
        private val owner: WorkspacePickerInterface,
    ) : PickerListener {
        private fun onMain(block: () -> Unit) = post(Runnable { if (mine == generation) block() })

        override fun onRows(rows: List<WorkspaceRowView>, canConfirm: Boolean) {
            // The confirm label changes after a partial add ("Close"): read it with the rows.
            val label = owner.confirmLabel()
            val canSkip = owner.canSkip()
            onMain { dispatch(SignInEvent.PickerRows(rows, canConfirm, label, canSkip)) }
        }

        /** Terminals also arrive from a picker the user cancelled; open() and dispose() end that. */
        private fun terminal(block: (late: Boolean) -> Unit) = post(Runnable {
            if (mine == generation) {
                block(false)
            } else if (owner === cancelledPicker) {
                cancelledPicker = null
                block(true)
            }
        })

        override fun onDone(added: List<CandidateView>, refreshed: List<String>) {
            report(refreshed)
            terminal { late ->
                picker = null
                dispatch(if (late) SignInEvent.PickerLateDone(added, refreshed) else SignInEvent.PickerDone(added, refreshed))
            }
        }

        override fun onFailed(text: String) {
            report(owner.refreshed())
            terminal { late ->
                picker = null
                dispatch(if (late) SignInEvent.PickerLateFailed(text) else SignInEvent.PickerFailed(text))
            }
        }
    }
}
