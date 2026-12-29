package com.justparla.parla.home

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.TapAction
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspaceStatus
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/** Where the app opens. */
internal sealed interface Launch {
    data object Welcome : Launch
    data class Home(val key: String) : Launch
    /** The saved workspaces could not be read: that is not "none saved". Home shows the error. */
    data object Failed : Launch
}

/** Home opens for these routes; [Launch.Failed] shows its error and Try again there. */
internal val Launch.opensHome: Boolean get() = this is Launch.Home || this is Launch.Failed

/**
 * Owns Home's one open session: the saved workspaces, the current one and its
 * [HomeController]. Switching ends the session before the other opens. Lives in
 * the ViewModel, so a rotation keeps the request and the sidebar.
 */
internal class HomeCoordinator(
    private val port: HomePort,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    private val scheduler: Scheduler,
    private val nowMillis: () -> Long,
) {
    var entries by mutableStateOf<List<WorkspaceEntry>>(emptyList())
        private set
    var current by mutableStateOf<WorkspaceEntry?>(null)
        private set
    var controller by mutableStateOf<HomeController?>(null)
        private set

    /** True from [launch] until the saved workspaces are read; Home shows its loading state. */
    var loading by mutableStateOf(false)
        private set

    /** The last [launch] could not read the saved workspaces. */
    var listFailed by mutableStateOf(false)
        private set

    /**
     * False while the app is stopped. A controller made then starts paused, so
     * a launch that finishes in the background keeps no timer and no live session.
     */
    var foreground = true

    private var epoch = 0

    /**
     * The one link action waiting for the workspace being opened to report ready. A newer
     * link replaces it; a switch elsewhere, a failure or [end] drops it. No timer.
     */
    private var pending: TapAction? = null

    /** Runs [block] on the bridge thread; once that thread is shut down (the ViewModel is gone) there is nothing left to do. */
    private fun submit(block: () -> Unit) {
        try {
            background.execute(block)
        } catch (_: RejectedExecutionException) {
        }
    }

    /**
     * Reads the saved workspaces off the main thread, opens Home on one, then tells [done].
     * [preferred] wins while it is still saved; without it the core picks. The core keeps
     * it until it is open, so Try again (and the next start) still name it.
     */
    fun launch(preferred: String? = null, done: (Launch) -> Unit) {
        val mine = ++epoch
        loading = true
        listFailed = false
        submit {
            if (preferred != null) keep(preferred)
            val list = try { port.list() } catch (_: Throwable) { null }
            val key = when {
                list == null -> null
                preferred != null && list.any { it.key == preferred } -> preferred
                // The core picks: the one used last, else the first saved.
                else -> try { port.launchKey() } catch (_: Throwable) { FAILED }
            }
            post(Runnable {
                if (mine != epoch) return@Runnable
                loading = false
                if (list == null || key == FAILED || (key != null && list.none { it.key == key })) {
                    listFailed = true
                    done(Launch.Failed)
                    return@Runnable
                }
                if (key == null) {
                    done(Launch.Welcome)
                    return@Runnable
                }
                entries = list
                enter(list.first { it.key == key })
                done(Launch.Home(key))
            })
        }
    }

    /** A sign-in just added [key]: it is the one to open, even after the process dies. */
    fun added(key: String) {
        submit { keep(key) }
    }

    /** A write that fails only loses the preference. */
    private fun keep(key: String) {
        try { port.prefer(key) } catch (_: Throwable) { }
    }

    /** The user went to [key]: the workspace kept by [keep], if another, no longer wins. */
    private fun choose(key: String) {
        submit { try { port.chose(key) } catch (_: Throwable) { } }
    }

    /** Reads the list again (for the switcher), off the main thread. */
    fun reload() {
        val mine = epoch
        submit {
            val list = try { port.list() } catch (_: Throwable) { return@submit }
            post(Runnable { if (mine == epoch) entries = list })
        }
    }

    /**
     * A sign-in refreshed the stored credentials of [keys]: the open one, if among them,
     * opens again so its session uses them. The list is read first, off the main thread
     * and after a launch already queued. The composers are left, so drafts are kept.
     */
    fun refreshed(keys: List<String>) {
        if (keys.isEmpty()) return
        val mine = epoch
        submit {
            val list = try { port.list() } catch (_: Throwable) { null }
            post(Runnable {
                if (mine != epoch) return@Runnable
                if (list != null) entries = list
                val open = current?.takeIf { it.key in keys } ?: return@Runnable
                val fresh = entries.firstOrNull { it.key == open.key } ?: open
                // The sign-in was just verified, so an expiry the core remembers is over.
                enter(fresh.copy(status = WorkspaceStatus.READY), pending)
            })
        }
    }

    /**
     * Ends the open session and opens [key]'s; the one already open stays. A [launch]
     * still running is dropped, so it cannot override the choice; a [reload] is not.
     */
    fun switchTo(key: String) {
        if (current?.key == key && controller != null) return
        val target = entries.firstOrNull { it.key == key } ?: return
        if (loading) epoch++
        loading = false
        choose(key)
        enter(target)
    }

    /**
     * A link to another saved workspace: switches to [target] the way the picker does and
     * applies [action] once its session is ready and its sidebar has loaded. An expired
     * workspace lands on Home's expired notice (Sign in again) and the action is dropped.
     */
    fun follow(target: WorkspaceEntry, action: TapAction) {
        if (entries.none { it.key == target.key }) entries = entries + target
        choose(target.key)
        enter(target, action)
    }

    private fun enter(target: WorkspaceEntry, action: TapAction? = null) {
        controller?.end()
        controller = null
        current = target
        pending = null
        if (target.status == WorkspaceStatus.READY) {
            pending = action
            controller = HomeController(
                port, target.key, post, background, scheduler,
                crossWorkspace = ::follow,
                sessionReady = { c -> takePending(c.key)?.let { c.apply(it) } },
                sessionFailed = { c -> if (c.key == current?.key) pending = null },
                userActed = { c -> if (c.key == current?.key) pending = null },
                nowMillis = nowMillis,
            ).also {
                it.start()
                if (!foreground) it.pause()
            }
        }
    }

    private fun takePending(key: String): TapAction? =
        if (current?.key == key) pending.also { pending = null } else null

    /** Home shows its error and Try again, as when the saved workspaces cannot be read. */
    fun fail() {
        loading = false
        listFailed = true
    }

    /** Ends the open session; a later [launch] starts over. */
    fun end() {
        epoch++
        loading = false
        pending = null
        controller?.end()
        controller = null
        current = null
    }
}

/** Marks a launch key the core could not give; no real key looks like this. */
private const val FAILED = "\u0000failed"
