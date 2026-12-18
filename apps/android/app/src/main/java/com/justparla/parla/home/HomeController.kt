package com.justparla.parla.home

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.SessionListener
import com.justparla.parla.core.SidebarRequest
import com.justparla.parla.core.SidebarSectionKey
import com.justparla.parla.core.SidebarView
import com.justparla.parla.core.sidebarAffected as coreSidebarAffected
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspacesInterface
import com.justparla.parla.firstsync.SessionPort
import com.justparla.parla.firstsync.WorkspacesPort
import java.util.concurrent.Executor

/** What Home needs of the core: the first-sync seam plus the list and the free function. */
internal interface HomePort : SessionPort {
    /** Blocking (reads account files): call it off the main thread. */
    fun list(): List<WorkspaceEntry>

    /** The core's rule for which change kinds can alter the sidebar. */
    fun sidebarAffected(kinds: List<ChangeKind>): Boolean
}

internal class WorkspacesHomePort(
    private val workspaces: () -> WorkspacesInterface?,
    fallback: () -> String,
) : HomePort, SessionPort by WorkspacesPort(workspaces, fallback) {
    override fun list(): List<WorkspaceEntry> =
        (workspaces() ?: throw ParlaException.Io("the session bridge did not start")).list()

    override fun sidebarAffected(kinds: List<ChangeKind>): Boolean = coreSidebarAffected(kinds)
}

/** One delayed task on the main thread; the result cancels it. */
internal interface Scheduler {
    fun schedule(delayMillis: Long, task: Runnable): () -> Unit
}

/** What Home shows. The sidebar and every text in it came from the core. */
internal data class HomeState(
    /** The five view choices; the core's `select` rewrites them. */
    val request: SidebarRequest = SidebarRequest(),
    val sidebar: SidebarView? = null,
    /** The session's setup progress until it is ready. */
    val syncing: FirstSyncView? = null,
    val failure: SessionFailure? = null,
)

/**
 * The open session of one workspace and its sidebar. Callbacks arrive on the
 * bridge thread and are posted to the main thread with [post]; bridge calls run
 * on [background], one at a time. The only timer is one re-pull at the nearest
 * status end; it is cancelled by a pause and by every re-pull. After [end]
 * nothing changes the state.
 */
internal class HomeController(
    private val port: HomePort,
    val key: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    private val scheduler: Scheduler,
    private val nowMillis: () -> Long,
) {
    var state by mutableStateOf(HomeState())
        private set

    private var session: SessionInterface? = null
    private var started = false
    private var ended = false
    private var paused = false
    private var pullWhenBound = false
    private var generation = 0
    private var cancelExpiry: (() -> Unit)? = null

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
                        if (paused) background.execute { guarded { opened.pause() } }
                        if (pullWhenBound) { pullWhenBound = false; pull() }
                    }
                })
            } catch (e: Throwable) {
                val text = try { port.errorText(e as? Exception ?: ParlaException.Io("")) } catch (_: Throwable) { "" }
                post(Runnable {
                    if (!ended) state = state.copy(failure = SessionFailure(text, expired = false, canRetry = true))
                })
            }
        }
    }

    /** Asks the core for the sidebar again, off the main thread; a newer ask wins. */
    private fun pull() {
        val s = session
        if (s == null) {
            pullWhenBound = true
            return
        }
        cancelTimer()
        val mine = ++generation
        val request = state.request
        background.execute {
            val view = try { s.sidebar(request) } catch (_: Throwable) { null } ?: return@execute
            post(Runnable {
                if (ended || mine != generation) return@Runnable
                state = state.copy(sidebar = view)
                scheduleExpiry(view)
            })
        }
    }

    private fun scheduleExpiry(view: SidebarView) {
        if (paused) return
        val now = nowMillis()
        val next = nextExpiryMillis(view, now) ?: return
        cancelTimer()
        cancelExpiry = scheduler.schedule(next - now, Runnable {
            cancelExpiry = null
            if (!ended && !paused) pull()
        })
    }

    private fun cancelTimer() {
        cancelExpiry?.invoke()
        cancelExpiry = null
    }

    /** The user opened [id]: the core says what the request becomes. */
    fun select(id: String) {
        val s = session
        if (ended || s == null) return
        val request = state.request
        background.execute {
            val next = try { s.select(request, id) } catch (_: Throwable) { null } ?: return@execute
            post(Runnable {
                if (ended) return@Runnable
                state = state.copy(request = next)
                pull()
            })
        }
    }

    /** Folds or unfolds a section: a view choice the app keeps. */
    fun toggleSection(section: SidebarSectionKey) {
        if (ended) return
        val folded = state.request.collapsed
        val next = if (section in folded) folded - section else folded + section
        change(state.request.copy(collapsed = next))
    }

    /** "Show more" or "Show fewer" in the direct messages. */
    fun toggleDms() {
        if (ended) return
        change(state.request.copy(dmsExpanded = !state.request.dmsExpanded))
    }

    private fun change(request: SidebarRequest) {
        state = state.copy(request = request)
        pull()
    }

    fun retry() {
        if (ended) return
        state = state.copy(failure = null)
        val current = session
        if (current == null) open() else background.execute { guarded { current.retry() } }
    }

    fun pause() {
        if (ended || paused) return
        paused = true
        cancelTimer()
        val current = session ?: return
        background.execute { guarded { current.pause() } }
    }

    /** Foreground again: the state may have moved while the timer was off, so it pulls once. */
    fun resume() {
        if (ended || !paused) return
        paused = false
        val current = session
        if (current != null) {
            background.execute { guarded { current.resume() } }
            pull()
        }
    }

    /** Leaving: ends the session, then closes its handle. */
    fun end() {
        if (ended) return
        ended = true
        cancelTimer()
        val current = session
        session = null
        if (current != null) background.execute { finish(current) }
    }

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

    private inner class Listener : SessionListener {
        private fun onMain(change: () -> Unit) = post(Runnable { if (!ended) change() })

        override fun onFirstSync(view: FirstSyncView) = onMain { state = state.copy(syncing = view) }
        override fun onReady() = onMain {
            state = state.copy(syncing = null, failure = null)
            pull()
        }
        override fun onFailed(failure: SessionFailure) = onMain { state = state.copy(failure = failure) }
        override fun onChanged(kinds: List<ChangeKind>) {
            if (port.sidebarAffected(kinds)) onMain { pull() }
        }
    }
}

/**
 * The nearest instant (in millis) a row's status ends after [now], from the
 * `expires` the core put on each status, or null when none is due. The core
 * has already dropped a status that ended, so this is only a wake-up time.
 */
internal fun nextExpiryMillis(view: SidebarView, now: Long): Long? =
    view.sections.asSequence()
        .flatMap { it.rows.asSequence() }
        .mapNotNull { it.status?.expires?.times(1000) }
        .filter { it > now }
        .minOrNull()
