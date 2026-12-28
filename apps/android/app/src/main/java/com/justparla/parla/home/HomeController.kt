package com.justparla.parla.home

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.ChangeKind
import com.justparla.parla.core.FirstSyncView
import com.justparla.parla.core.ParlaException
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.SessionFailure
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.SessionListener
import com.justparla.parla.core.SidebarRequest
import com.justparla.parla.core.SidebarSectionKey
import com.justparla.parla.core.SidebarView
import com.justparla.parla.core.TapAction
import com.justparla.parla.core.sidebarAffected as coreSidebarAffected
import com.justparla.parla.core.profileAffected as coreProfileAffected
import com.justparla.parla.core.threadAffected as coreThreadAffected
import com.justparla.parla.core.timelineAffected as coreTimelineAffected
import com.justparla.parla.conversation.ProfileController
import com.justparla.parla.conversation.ThreadController
import com.justparla.parla.conversation.TimelineController
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.WorkspacesInterface
import com.justparla.parla.firstsync.SessionPort
import com.justparla.parla.firstsync.WorkspacesPort
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/** What Home needs of the core: the first-sync seam plus the list and the free function. */
internal interface HomePort : SessionPort {
    /** Blocking (reads account files): call it off the main thread. */
    fun list(): List<WorkspaceEntry>

    /** The workspace to open at launch, or null without saved ones. Blocking (reads account files). */
    fun launchKey(): String?

    /** Keeps [key] as the workspace to open until it is open (the core's rule). Blocking (writes a file). */
    fun prefer(key: String)

    /** The user chose [key] over the others: a different preferred workspace is dropped. */
    fun chose(key: String)

    /** The core's rule for which change kinds can alter the sidebar. */
    fun sidebarAffected(kinds: List<ChangeKind>): Boolean

    /** The core's rule for whether a batch changed [conversation]'s timeline. */
    fun timelineAffected(kinds: List<ChangeKind>, conversation: String): Boolean

    /** The core's rule for whether a batch changed the thread under [root] of [conversation]. */
    fun threadAffected(kinds: List<ChangeKind>, conversation: String, root: String): Boolean

    /** The core's rule for whether a batch changed the profile of [user]. */
    fun profileAffected(kinds: List<ChangeKind>, user: String): Boolean

    /** What a tap on [target] does in the workspace [key]. Cheap, but call it off the main thread. */
    fun tap(key: String, target: RunTarget): TapAction

    /** The saved workspace [key] from the core's snapshot (memory only), or null when it holds none. */
    fun entry(key: String): WorkspaceEntry?
}

internal class WorkspacesHomePort(
    private val workspaces: () -> WorkspacesInterface?,
    fallback: () -> String,
) : HomePort, SessionPort by WorkspacesPort(workspaces, fallback) {
    override fun list(): List<WorkspaceEntry> =
        (workspaces() ?: throw ParlaException.Io("the session bridge did not start")).list()

    override fun launchKey(): String? =
        (workspaces() ?: throw ParlaException.Io("the session bridge did not start")).launchKey()

    override fun prefer(key: String) {
        workspaces()?.prefer(key)
    }

    override fun chose(key: String) {
        workspaces()?.chose(key)
    }

    override fun sidebarAffected(kinds: List<ChangeKind>): Boolean = coreSidebarAffected(kinds)

    override fun timelineAffected(kinds: List<ChangeKind>, conversation: String): Boolean =
        coreTimelineAffected(kinds, conversation)

    override fun threadAffected(kinds: List<ChangeKind>, conversation: String, root: String): Boolean =
        coreThreadAffected(kinds, conversation, root)

    override fun profileAffected(kinds: List<ChangeKind>, user: String): Boolean = coreProfileAffected(kinds, user)

    override fun tap(key: String, target: RunTarget): TapAction =
        (workspaces() ?: throw ParlaException.Io("the session bridge did not start")).tap(key, target)

    override fun entry(key: String): WorkspaceEntry? =
        (workspaces() ?: throw ParlaException.Io("the session bridge did not start")).entry(key)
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

/** What the Home body shows for a state; decided here so it is testable. */
internal enum class HomeBody { EXPIRED, SIDEBAR, FAILURE, SYNCING, LOADING }

internal fun homeBody(state: HomeState?, entryExpired: Boolean): HomeBody = when {
    entryExpired || state?.failure?.expired == true -> HomeBody.EXPIRED
    state?.sidebar != null -> HomeBody.SIDEBAR
    state?.failure != null -> HomeBody.FAILURE
    state?.syncing != null -> HomeBody.SYNCING
    else -> HomeBody.LOADING
}

/** A failure that is not an expiry, shown above a sidebar already loaded (with Try again). */
internal fun HomeState.banner(): SessionFailure? =
    if (sidebar != null && failure?.expired == false) failure else null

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
    /** A tap named another saved workspace: the coordinator switches to it and applies the action once it is ready. */
    private val crossWorkspace: (WorkspaceEntry, TapAction) -> Unit = { _, _ -> },
    /** The session is ready, bound and its first sidebar has landed: the coordinator applies its pending action. */
    private val sessionReady: (HomeController) -> Unit = {},
    /** The session failed (it could not open, or it reported a failure). */
    private val sessionFailed: (HomeController) -> Unit = {},
    /** The user selected or opened something here: the coordinator drops a pending action. */
    private val userActed: (HomeController) -> Unit = {},
    private val nowMillis: () -> Long,
) {
    var state by mutableStateOf(HomeState())
        private set

    private var session: SessionInterface? = null
    private var started = false
    private var opening = false
    private var ended = false
    private var paused = false
    private var pullWhenBound = false
    private var ready = false
    private var reported = false
    private var generation = 0
    private var cancelExpiry: (() -> Unit)? = null

    /** The conversation on screen, over this session; null on the sidebar. */
    var timeline by mutableStateOf<TimelineController?>(null)
        private set

    /** The thread on screen, over the conversation (or the sidebar); null when none is open. */
    var thread by mutableStateOf<ThreadController?>(null)
        private set

    /** The profile on screen, over the conversation or thread (or the sidebar); null when none is open. */
    var profile by mutableStateOf<ProfileController?>(null)
        private set

    /** The open profile's user, read by the listener on the bridge thread. */
    @Volatile
    private var openProfile: String? = null

    /** The open conversation's id, read by the listener on the bridge thread. */
    @Volatile
    private var openConversation: String? = null

    /** The open thread's conversation and root, read by the listener on the bridge thread. */
    @Volatile
    private var openThread: Pair<String, String>? = null

    fun start() {
        if (ended || started) return
        started = true
        open()
    }

    private fun open() {
        opening = true
        submit {
            try {
                val opened = port.open(key, Listener())
                post(Runnable {
                    opening = false
                    if (ended) {
                        submit { finish(opened) }
                    } else {
                        session = opened
                        if (paused) submit { guarded { opened.pause() } }
                        if (pullWhenBound) { pullWhenBound = false; pull() }
                    }
                })
            } catch (e: Throwable) {
                val text = try { port.errorText(e as? Exception ?: ParlaException.Io("")) } catch (_: Throwable) { "" }
                post(Runnable {
                    opening = false
                    if (!ended) {
                        state = state.copy(failure = SessionFailure(text, expired = false, canRetry = true))
                        sessionFailed(this)
                    }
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
        submit {
            val view = try { s.sidebar(request) } catch (_: Throwable) { null }
            if (view == null) {
                // A link still waiting for the first sidebar is dropped, not applied by a much later pull.
                post(Runnable { if (!ended && !reported) sessionFailed(this) })
                return@submit
            }
            post(Runnable {
                if (ended || mine != generation) return@Runnable
                state = state.copy(sidebar = view)
                scheduleExpiry(view)
                reportReady()
            })
        }
    }

    private fun scheduleExpiry(view: SidebarView) {
        if (paused) return
        val now = nowMillis()
        // The core's earliest end (unix seconds); one wait, replaced on every pull.
        // A deadline already past is due now: the core still reports it until the pull that drops it.
        val next = view.nextExpiry?.times(1000) ?: return
        cancelTimer()
        cancelExpiry = scheduler.schedule((next - now).coerceAtLeast(0), Runnable {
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
        userActed(this)
        val request = state.request
        submit {
            val next = try { s.select(request, id) } catch (_: Throwable) { null } ?: return@submit
            post(Runnable {
                if (ended) return@Runnable
                // The core's answer is the selection; the folds are whatever the user holds now.
                val now = state.request
                state = state.copy(request = next.copy(collapsed = now.collapsed, dmsExpanded = now.dmsExpanded))
                pull()
            })
        }
    }

    /**
     * Shows the conversation [id] ([title] is its row's label) over this session. The
     * rows only exist once the session is bound; before that nothing opens.
     */
    fun openTimeline(id: String, title: String) {
        val s = session
        if (ended || s == null) return
        userActed(this)
        closeThread(refocus = false)
        timeline?.leave()
        lateinit var next: TimelineController
        next = TimelineController(
            s, id, title, post, background, scheduler, nowMillis, { java.util.TimeZone.getDefault().id },
            tap = { target, openUrl -> tap(target, openUrl, next) },
            openThread = { root -> openThread(id, root, null) },
        )
        if (paused) next.pause()
        openConversation = id
        timeline = next
        next.start()
    }

    /**
     * Shows the thread under [root] of [conversation], over whatever is on screen; [reply] is a
     * reply to scroll to. A thread already open is left after the new one opens (so a link to the
     * open thread never drops its viewers to zero), without a blur that would drop the new focus;
     * every open pairs with one close.
     */
    fun openThread(conversation: String, root: String, reply: String?) {
        val s = session
        if (ended || s == null) return
        userActed(this)
        val old = thread
        lateinit var next: ThreadController
        next = ThreadController(
            s, conversation, root, reply, post, background, scheduler, nowMillis,
            { java.util.TimeZone.getDefault().id },
            tap = { target, openUrl -> tap(target, openUrl, next) },
        )
        if (paused) next.pause()
        openThread = conversation to root
        thread = next
        timeline?.cover(true)
        next.start()
        old?.leave(blur = false)
    }

    /** Back from the thread: it closes, and the conversation under it (if any) gets its focus back. */
    fun closeThread(refocus: Boolean = true) {
        openThread = null
        val t = thread ?: return
        thread = null
        t.leave()
        timeline?.cover(false)
        if (refocus) timeline?.refocus()
    }

    /**
     * Shows the profile of [user] over whatever is on screen. A profile already open is left after
     * the new one opens (so the same person never drops their viewers to zero); every open pairs
     * with one close.
     */
    fun openProfile(user: String) {
        val s = session
        if (ended || s == null) return
        userActed(this)
        val old = profile
        lateinit var next: ProfileController
        next = ProfileController(
            s, user, post, background, scheduler, nowMillis,
            { java.util.TimeZone.getDefault().id },
            tap = { target, openUrl -> tap(target, openUrl, next) },
            openConversation = { id -> showConversation(id) },
        )
        if (paused) next.pause()
        openProfile = user
        profile = next
        // The layers under are covered: they keep their place but mark nothing read (no blur).
        if (old == null) {
            timeline?.hide()
            thread?.cover(true)
        }
        next.start()
        old?.leave()
    }

    /**
     * Back from the profile: it closes and what is under it is focused again at its kept position.
     * [refocus] is false when the layers under are about to be left too: a refocus at the bottom
     * would reach the core first and mark unseen messages read.
     */
    fun closeProfile(refocus: Boolean = true) {
        openProfile = null
        val p = profile ?: return
        profile = null
        p.leave()
        if (thread == null) timeline?.cover(false)
        thread?.cover(false)
        if (refocus) {
            timeline?.refocus()
            thread?.refocus()
        }
    }

    /** The profile's "Message": leave the profile (and any thread) for the direct message. */
    private fun showConversation(conversation: String) {
        closeProfile(refocus = false)
        closeThread(refocus = false)
        show(key, conversation, null)
    }

    /**
     * A tap on a run: the core's answer, off the main thread, is carried out on the main
     * one. [openUrl] opens a url. A person opens their profile; another saved workspace is switched to by the coordinator, an unknown one and "nothing" do nothing.
     * After [end], or once the user has left or switched the conversation or thread,
     * nothing happens.
     */
    fun tap(target: RunTarget, openUrl: (String) -> Unit) = tap(target, openUrl, null)

    /** [from] is the layer that made the tap: one under another layer is covered, so its taps are dropped. */
    private fun tap(target: RunTarget, openUrl: (String) -> Unit, from: Any?) {
        if (ended) return
        // The conversation the tap was made in: a result for one the user has left is dropped.
        val origin: Any? = profile ?: thread ?: timeline
        if (from != null && from !== origin) return
        submit {
            val action = try { port.tap(key, target) } catch (_: Throwable) { null } ?: return@submit
            // Another saved workspace is looked up here, off the main thread; none saved means nothing happens.
            val other = other(action)
            val saved = if (other == null) null else try { port.entry(other) } catch (_: Throwable) { null }
            post(Runnable { if (!ended && (profile ?: thread ?: timeline) === origin) act(action, saved, openUrl) })
        }
    }

    /** Tells the coordinator once: ready, bound and the first sidebar shown, so a link's conversation has its title. */
    private fun reportReady() {
        if (reported || !ready || session == null || state.sidebar == null) return
        reported = true
        sessionReady(this)
    }

    /** Carries out a link's action in this workspace; used for the pending action once the session is ready. */
    fun apply(action: TapAction) {
        if (!ended && other(action) == null) act(action, null) {}
    }

    /** The workspace [action] names when it is not this one. */
    private fun other(action: TapAction): String? = action.namedWorkspace()?.takeIf { it != key }

    private fun act(action: TapAction, saved: WorkspaceEntry?, openUrl: (String) -> Unit) {
        if (other(action) != null) {
            if (saved != null) crossWorkspace(saved, action)
            return
        }
        when (action) {
            is TapAction.OpenUrl -> openUrl(action.url)
            is TapAction.OpenConversation -> {
                if (action.workspace == key) { closeProfile(refocus = false); closeThread(refocus = false) }
                show(action.workspace, action.conversation, action.message)
            }
            is TapAction.OpenThread -> {
                closeProfile(refocus = false)
                openThread(action.conversation, action.root, action.reply)
            }
            is TapAction.ShowPerson -> openProfile(action.user)
            TapAction.None -> Unit
        }
    }

    private fun show(workspace: String, conversation: String, message: String?) {
        val s = session
        if (s == null || workspace != key) return
        if (timeline?.conversation != conversation) {
            val title = state.sidebar?.sections?.flatMap { it.rows }?.firstOrNull { it.id == conversation }?.label.orEmpty()
            openTimeline(conversation, title)
        } else {
            // Still the conversation on screen: it was left unfocused under the layers just closed.
            timeline?.refocus()
        }
        if (message != null) submit { guarded { s.focusMessage(conversation, message) } }
    }

    /** Back to the sidebar: blurs the conversation. */
    fun closeTimeline() {
        closeProfile(refocus = false)
        closeThread(refocus = false)
        openConversation = null
        timeline?.leave()
        timeline = null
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
        val current = session
        if (current == null && opening) return
        state = state.copy(failure = null)
        if (current == null) open() else submit { guarded { current.retry() } }
    }

    fun pause() {
        if (ended || paused) return
        paused = true
        cancelTimer()
        profile?.pause()
        thread?.pause()
        timeline?.pause()
        val current = session ?: return
        submit { guarded { current.pause() } }
    }

    /** Foreground again: the state may have moved while the timer was off, so it pulls once. */
    fun resume() {
        if (ended || !paused) return
        paused = false
        profile?.resume()
        thread?.resume()
        timeline?.resume()
        val current = session
        if (current != null) {
            submit { guarded { current.resume() } }
            pull()
        }
    }

    /**
     * The conversation ids of the rows on screen, the whole set each time: the core debounces,
     * dedupes and turns them into the people whose presence to watch. Nothing after [end].
     */
    fun visible(ids: List<String>) {
        val s = session
        if (ended || s == null) return
        submit { guarded { s.watchVisible(ids) } }
    }

    /** Leaving: ends the session, then closes its handle. */
    fun end() {
        if (ended) return
        ended = true
        cancelTimer()
        closeTimeline()
        val current = session
        session = null
        if (current != null) submit { finish(current) }
    }

    /**
     * Runs [block] on the bridge thread. When that thread is already shut down
     * (the ViewModel is gone) the work has nothing left to do, so it is dropped.
     */
    private fun submit(block: () -> Unit) {
        try {
            background.execute(block)
        } catch (_: RejectedExecutionException) {
        }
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
            ready = true
            pull()
            reportReady()
        }
        override fun onFailed(failure: SessionFailure) = onMain {
            state = state.copy(failure = failure)
            ready = false
            reported = false
            sessionFailed(this@HomeController)
            // The notice and sign-in again live on the sidebar screen.
            closeTimeline()
        }
        override fun onChanged(kinds: List<ChangeKind>) {
            if (port.sidebarAffected(kinds)) onMain { pull() }
            val open = openConversation
            if (open != null && port.timelineAffected(kinds, open)) onMain { timeline?.takeIf { it.conversation == open }?.pull() }
            val person = openProfile
            if (person != null && port.profileAffected(kinds, person)) {
                onMain { profile?.takeIf { it.user == person }?.pull() }
            }
            val shown = openThread
            if (shown != null && port.threadAffected(kinds, shown.first, shown.second)) {
                onMain { thread?.takeIf { it.conversation == shown.first && it.root == shown.second }?.pull() }
            }
        }
    }
}

/** The workspace a link names, or null for an action that names none. */
private fun TapAction.namedWorkspace(): String? = when (this) {
    is TapAction.OpenConversation -> workspace
    is TapAction.OpenThread -> workspace
    is TapAction.ShowPerson -> workspace
    else -> null
}
