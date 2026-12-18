package com.justparla.parla.firstsync

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.SessionListener
import com.justparla.parla.core.WorkspacesInterface
import java.util.concurrent.Executor

internal enum class SyncPhase { SYNCING, FAILED, READY }

/** What the first-sync screen shows. Every text in it came from the core. */
internal data class FirstSyncState(
    val phase: SyncPhase = SyncPhase.SYNCING,
    val view: FirstSyncView? = null,
    val failure: SessionFailure? = null,
)

internal sealed interface FirstSyncEvent {
    data class Progress(val view: FirstSyncView) : FirstSyncEvent
    data object Ready : FirstSyncEvent
    data class Failed(val failure: SessionFailure) : FirstSyncEvent
    data object Retried : FirstSyncEvent
}

/** The only transitions; ready is terminal. */
internal fun FirstSyncState.reduce(event: FirstSyncEvent): FirstSyncState = when (event) {
    is FirstSyncEvent.Progress -> when {
        phase == SyncPhase.READY -> this
        // The failed view of a stopped sync keeps the failure on screen.
        phase == SyncPhase.FAILED && event.view.failedText != null -> copy(view = event.view)
        else -> copy(phase = SyncPhase.SYNCING, view = event.view, failure = null)
    }
    FirstSyncEvent.Ready -> copy(phase = SyncPhase.READY, failure = null)
    is FirstSyncEvent.Failed -> if (phase == SyncPhase.READY) this else copy(phase = SyncPhase.FAILED, failure = event.failure)
    FirstSyncEvent.Retried -> if (phase == SyncPhase.FAILED) copy(phase = SyncPhase.SYNCING, failure = null) else this
}

/** What the controller needs of the core's workspaces; a seam so the JVM can fake it. */
internal interface SessionPort {
    /** Blocking: call it off the main thread. */
    fun open(key: String, listener: SessionListener): SessionInterface

    /** The core's localized line for a failed call; never a raw error. */
    fun errorText(error: Exception): String
}

internal class WorkspacesPort(private val workspaces: () -> WorkspacesInterface) : SessionPort {
    override fun open(key: String, listener: SessionListener): SessionInterface = workspaces().open(key, listener)

    override fun errorText(error: Exception): String {
        val e = error as? ParlaException ?: ParlaException.Io(error.message.orEmpty())
        return workspaces().errorText(e)
    }
}

/**
 * One workspace's session and its first-sync state. Listener callbacks arrive
 * on the bridge thread and are posted to the main thread with [post]; bridge
 * calls run on [background]. Progress comes only from callbacks. After [end]
 * nothing changes the state.
 */
internal class FirstSyncController(
    private val port: SessionPort,
    val key: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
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
                    if (ended) background.execute { opened.end() } else session = opened
                })
            } catch (e: Exception) {
                val text = port.errorText(e)
                post(Runnable {
                    if (!ended) dispatch(FirstSyncEvent.Failed(SessionFailure(text, expired = false, canRetry = true)))
                })
            }
        }
    }

    /** Tries again: the session's own retry, or a new open when none was made. */
    fun retry() {
        if (ended) return
        dispatch(FirstSyncEvent.Retried)
        val current = session
        if (current == null) open() else background.execute { current.retry() }
    }

    /** The app went to the background. */
    fun pause() {
        val current = session
        if (ended || paused || current == null) return
        paused = true
        background.execute { current.pause() }
    }

    /** Back in the foreground; only after a pause. */
    fun resume() {
        val current = session
        if (ended || !paused || current == null) return
        paused = false
        background.execute { current.resume() }
    }

    /** The screen is over: end the session and ignore what is still in flight. */
    fun end() {
        if (ended) return
        ended = true
        val current = session
        session = null
        if (current != null) background.execute { current.end() }
    }

    private fun dispatch(event: FirstSyncEvent) {
        state = state.reduce(event)
    }

    /** The session's callbacks, on the bridge thread. */
    private inner class Listener : SessionListener {
        private fun onMain(event: FirstSyncEvent) = post(Runnable { if (!ended) dispatch(event) })

        override fun onFirstSync(view: FirstSyncView) = onMain(FirstSyncEvent.Progress(view))
        override fun onReady() = onMain(FirstSyncEvent.Ready)
        override fun onFailed(failure: SessionFailure) = onMain(FirstSyncEvent.Failed(failure))
        override fun onChanged(kinds: List<ChangeKind>) {}
    }
}
