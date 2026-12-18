package com.justparla.parla.home

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspaceStatus
import java.util.concurrent.Executor

/** Where the app opens. */
internal sealed interface Launch {
    data object Welcome : Launch
    data class Home(val key: String) : Launch
    /** The saved workspaces could not be read: that is not "none saved". Home shows the error. */
    data object Failed : Launch
}

/** Home opens for these routes; [Launch.Failed] shows its error and Try again there. */
internal val Launch.opensHome: Boolean get() = this is Launch.Home || this is Launch.Failed

/** Saved workspaces open Home on a ready one, else on the first (it offers sign-in); none opens Welcome. */
internal fun launchRoute(entries: List<WorkspaceEntry>): Launch {
    val pick = entries.firstOrNull { it.status == WorkspaceStatus.READY } ?: entries.firstOrNull()
    return if (pick == null) Launch.Welcome else Launch.Home(pick.key)
}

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

    private var epoch = 0

    /** Reads the saved workspaces off the main thread, opens Home on one, then tells [done]. */
    fun launch(done: (Launch) -> Unit) {
        val mine = ++epoch
        loading = true
        listFailed = false
        background.execute {
            val list = try { port.list() } catch (_: Throwable) { null }
            post(Runnable {
                if (mine != epoch) return@Runnable
                loading = false
                if (list == null) {
                    listFailed = true
                    done(Launch.Failed)
                    return@Runnable
                }
                val route = launchRoute(list)
                if (route is Launch.Home) {
                    entries = list
                    enter(list.first { it.key == route.key })
                }
                done(route)
            })
        }
    }

    /** Reads the list again (for the switcher), off the main thread. */
    fun reload() {
        val mine = epoch
        background.execute {
            val list = try { port.list() } catch (_: Throwable) { return@execute }
            post(Runnable { if (mine == epoch) entries = list })
        }
    }

    /** Ends the open session and opens [key]'s; the one already open stays. */
    fun switchTo(key: String) {
        if (current?.key == key && controller != null) return
        val target = entries.firstOrNull { it.key == key } ?: return
        enter(target)
    }

    private fun enter(target: WorkspaceEntry) {
        controller?.end()
        controller = null
        current = target
        if (target.status == WorkspaceStatus.READY) {
            controller = HomeController(port, target.key, post, background, scheduler, nowMillis).also { it.start() }
        }
    }

    /** Ends the open session; a later [launch] starts over. */
    fun end() {
        epoch++
        loading = false
        controller?.end()
        controller = null
        current = null
    }
}
