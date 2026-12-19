package com.justparla.parla.firstsync

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.FirstSyncPhase
import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.SessionListener
import com.justparla.parla.core.WorkspacesInterface
import java.util.concurrent.Executor

/** What the first-sync screen shows. Every text in it came from the core. */
internal data class FirstSyncState(
    val phase: FirstSyncPhase = FirstSyncPhase.SYNCING,
    val view: FirstSyncView? = null,
    val failure: SessionFailure? = null,
)

internal sealed interface FirstSyncEvent {
    data class Progress(val view: FirstSyncView) : FirstSyncEvent
    data class Failed(val failure: SessionFailure) : FirstSyncEvent
    data object Retried : FirstSyncEvent
}

/** The only transitions; ready is terminal and comes only with a view. */
internal fun FirstSyncState.reduce(event: FirstSyncEvent): FirstSyncState = when (event) {
    is FirstSyncEvent.Progress -> when {
        phase == FirstSyncPhase.READY -> this
        // The failed view of a stopped sync keeps the failure on screen.
        else -> copy(
            phase = event.view.phase,
            view = event.view,
            failure = if (event.view.phase == FirstSyncPhase.FAILED) failure else null,
        )
    }
    is FirstSyncEvent.Failed -> if (phase == FirstSyncPhase.READY) this else copy(phase = FirstSyncPhase.FAILED, failure = event.failure)
    FirstSyncEvent.Retried -> if (phase == FirstSyncPhase.FAILED) copy(phase = FirstSyncPhase.SYNCING, failure = null) else this
}

/** What the controller needs of the core's workspaces; a seam so the JVM can fake it. */
internal interface SessionPort {
    /** Blocking: call it off the main thread. */
    fun open(key: String, listener: SessionListener): SessionInterface

    /** The core's localized line for a failed call; never a raw error. */
    fun errorText(error: Exception): String
}

internal class WorkspacesPort(
    private val workspaces: () -> WorkspacesInterface?,
    /** The generic failure line, used when the bridge itself could not start. */
    private val fallback: () -> String,
) : SessionPort {
    override fun open(key: String, listener: SessionListener): SessionInterface {
        val w = workspaces() ?: throw ParlaException.Io("the session bridge did not start")
        return w.open(key, listener)
    }

    override fun errorText(error: Exception): String = try {
        val w = workspaces()
        if (w == null) fallback() else w.errorText(error as? ParlaException ?: ParlaException.Io(error.message.orEmpty()))
    } catch (_: Throwable) {
        fallback()
    }
}

/**
 * One workspace's session and its first-sync state. It holds the session until
 * it ends it (the shared list does not keep it alive). Listener callbacks arrive
 * on the bridge thread and are posted to the main thread with [post]; bridge
 * calls run on [background]. Progress comes only from callbacks. After [end]
 * nothing changes the state.
 */
internal class FirstSyncController(
    private val port: SessionPort,
    val key: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    /** Called on [background] with each opened session, so the shared list follows it. */
    private val track: (SessionInterface) -> Unit = {},
) {
    var state by mutableStateOf(FirstSyncState())
        private set

    private var session: SessionInterface? = null
    private var started = false
    private var ended = false
    private var paused = false

    fun start() {
        if (ended || started) return
        started = true
        open()
    }

    private fun open() {
        background.execute {
            try {
                val opened = port.open(key, Listener())
                post(Runnable {
                    if (ended) {
                        background.execute { finish(opened) }
                    } else {
                        session = opened
                        background.execute { guarded { track(opened) } }
                        // A pause before the session was bound applies now.
                        if (paused) background.execute { guarded { opened.pause() } }
                    }
                })
            } catch (e: Throwable) {
                val text = try { port.errorText(e as? Exception ?: ParlaException.Io("")) } catch (_: Throwable) { "" }
                post(Runnable {
                    if (!ended) dispatch(FirstSyncEvent.Failed(SessionFailure(text, expired = false, canRetry = true)))
                })
            }
        }
    }

    /** Ends the session and frees its handle. */
    private fun finish(s: SessionInterface) {
        guarded { s.end() }
        guarded { (s as? AutoCloseable)?.close() }
    }

    private inline fun guarded(block: () -> Unit) {
        try {
            block()
        } catch (_: Throwable) {
            // A bridge call never takes the worker thread down.
        }
    }

    /** Tries again: the session's own retry, or a new open when none was made. */
    fun retry() {
        if (ended) return
        dispatch(FirstSyncEvent.Retried)
        val current = session
        if (current == null) open() else background.execute { guarded { current.retry() } }
    }

    /** The app went to the background; remembered if the session is not bound yet. */
    fun pause() {
        if (ended || paused) return
        paused = true
        val current = session ?: return
        background.execute { guarded { current.pause() } }
    }

    /** Back in the foreground; only after a pause. */
    fun resume() {
        if (ended || !paused) return
        paused = false
        val current = session ?: return
        background.execute { guarded { current.resume() } }
    }

    /** The screen is over: end the session and ignore what is still in flight. */
    fun end() {
        if (ended) return
        ended = true
        val current = session
        session = null
        if (current != null) background.execute { finish(current) }
    }

    private fun dispatch(event: FirstSyncEvent) {
        state = state.reduce(event)
    }

    /** The session's callbacks, on the bridge thread. */
    private inner class Listener : SessionListener {
        private fun onMain(event: FirstSyncEvent) = post(Runnable { if (!ended) dispatch(event) })

        override fun onFirstSync(view: FirstSyncView) = onMain(FirstSyncEvent.Progress(view))
        // Ready is terminal: the session is not needed after it. The ready
        // view came before, with its phase.
        override fun onReady() = post(Runnable { if (!ended) end() })
        override fun onFailed(failure: SessionFailure) = onMain(FirstSyncEvent.Failed(failure))
        override fun onChanged(kinds: List<ChangeKind>) {}
    }
}
