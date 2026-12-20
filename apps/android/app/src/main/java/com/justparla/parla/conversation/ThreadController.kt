package com.justparla.parla.conversation

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.ScrollTo
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.ThreadRequest
import com.justparla.parla.core.ThreadView
import com.justparla.parla.core.TopEdgeView
import com.justparla.parla.home.Scheduler
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/**
 * One open thread over Home's session (it never opens another). Every [start] pairs with
 * one `close_thread` on [leave]. Bridge calls run on [background] one at a time; results
 * are posted to the main thread with [post]. The only timer is one one-shot re-pull at
 * `ThreadView.refreshAt`, replaced when a new view arrives and dropped by a pause.
 * After [leave] nothing happens.
 */
internal class ThreadController(
    private val session: SessionInterface,
    val conversation: String,
    /** The thread root's ts. */
    val root: String,
    /** A reply to scroll to once its row is shown, from a link. */
    private val reply: String?,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    private val scheduler: Scheduler,
    private val nowMillis: () -> Long,
    private val timeZone: () -> String,
    /** Home's tap seam: the core decides what a tap does; the second argument opens a url. */
    private val tap: (RunTarget, (String) -> Unit) -> Unit = { _, _ -> },
) {
    var view by mutableStateOf<ThreadView?>(null)
        private set

    /** The composer of this thread; it starts, pauses and ends with it. */
    val composer = ComposerController(session, conversation, post, background, thread = root)

    /** The "also send to the conversation" choice; only offered when the core gave a label. */
    var alsoSend by mutableStateOf(false)
        private set

    fun chooseAlsoSend(value: Boolean) {
        if (left) return
        alsoSend = value
    }

    /** Counts the user's sends: the screen scrolls to the newest reply on each. */
    var sendCount by mutableIntStateOf(0)
        private set

    /** Sends the composer's text (also to the conversation when chosen) and keeps the list at the bottom. */
    fun send() {
        val broadcast = alsoSend && composer.alsoSendLabel != null
        composer.send(broadcast) {
            alsoSend = false
            sendCount++
        }
    }

    /** A tap on a link or mention run: the core says what it does ([openUrl] runs on the main thread). */
    fun tap(target: RunTarget, openUrl: (String) -> Unit) {
        if (left) return
        tap.invoke(target, openUrl)
    }

    private var handledScroll: ULong? = null

    /** The row key to scroll to for [scrollTo], once per `seq`; null when there is nothing new. */
    fun scrollTarget(scrollTo: ScrollTo?): String? {
        if (scrollTo == null || scrollTo.seq == handledScroll) return null
        handledScroll = scrollTo.seq
        return scrollTo.key
    }

    /**
     * Whether position reports reach the core. The thread opens with focus `false`, so landing
     * the page marks nothing; reports count only once the first page has landed (a view whose
     * top edge is not loading) and a requested jump to a reply has been scrolled to.
     */
    var reporting by mutableStateOf(false)
        private set
    private var loaded = false
    private var jumpPending = reply != null

    /** The screen scrolled to the requested reply (or has no row for it). */
    fun jumpDone() {
        if (left || !jumpPending) return
        jumpPending = false
        reporting = loaded
    }

    private var started = false
    private var left = false
    private var paused = false
    /** The last value the core was told. */
    private var atBottom = false
    private var generation = 0
    private var cancelRefresh: (() -> Unit)? = null

    /** Enters the thread: open (with the reply to jump to), focus, then the first pull. */
    fun start() {
        if (left || started) return
        started = true
        val bottom = atBottom
        submit { guarded { session.openThread(conversation, root, reply); session.focusThread(conversation, root, bottom) } }
        pull()
        composer.start()
    }

    /** Asks the core for the thread again, off the main thread; a newer ask wins. */
    fun pull() {
        if (left) return
        val mine = ++generation
        val request = ThreadRequest(conversation, root, nowMillis() / 1000, timeZone())
        submit {
            val next = try { session.thread(request) } catch (_: Throwable) { null } ?: return@submit
            post(Runnable {
                if (left || mine != generation) return@Runnable
                view = next
                if (next.top !is TopEdgeView.Loading) {
                    loaded = true
                    // A reply that has no row to jump to (or no jump asked) must not hold reporting back;
                    // a failed page keeps waiting for the retry.
                    if (jumpPending && next.scrollTo == null && next.top !is TopEdgeView.Failed) jumpPending = false
                    reporting = !jumpPending
                }
                cancelTimer()
                scheduleRefresh(next)
            })
        }
    }

    private fun scheduleRefresh(next: ThreadView) {
        if (paused) return
        val at = next.refreshAt ?: return
        cancelRefresh = scheduler.schedule((at * 1000 - nowMillis()).coerceAtLeast(0), Runnable {
            cancelRefresh = null
            if (!left && !paused) pull()
        })
    }

    private fun cancelTimer() {
        cancelRefresh?.invoke()
        cancelRefresh = null
    }

    /** Whether the newest reply is on screen; the core hears it only when it changes. */
    fun atBottom(value: Boolean) {
        if (left || !reporting || value == atBottom) return
        atBottom = value
        // A profile over this thread owns the focus: the position is kept for [refocus].
        if (covered) return
        submit { guarded { session.focusThread(conversation, root, value) } }
    }

    private var covered = false

    /**
     * A profile is shown over this thread (it stays composed, hidden): the core is told it is not
     * at the bottom, it reports nothing meanwhile and a resume keeps it so, until `cover(false)`
     * and [refocus]. It never blurs.
     */
    fun cover(value: Boolean) {
        if (left) return
        covered = value
        if (value) submit { guarded { session.focusThread(conversation, root, false) } }
    }

    /** The profile over this thread went away: it is the focused one again, at its kept position. */
    fun refocus() {
        if (left) return
        val bottom = atBottom
        submit { guarded { session.focusThread(conversation, root, bottom) } }
    }

    /** After a failed first page. */
    fun retry() {
        if (left) return
        submit { guarded { session.retryThread(conversation, root) } }
    }

    /** The app goes to the background: the thread loses its focus, the timer and the draft are saved. */
    fun pause() {
        if (left || paused) return
        paused = true
        cancelTimer()
        composer.pause()
        submit { guarded { session.blur() } }
    }

    /** Foreground again: focus is given back and the texts may have moved, so it pulls once. */
    fun resume() {
        if (left || !paused) return
        paused = false
        val bottom = atBottom && !covered
        submit { guarded { session.focusThread(conversation, root, bottom) } }
        pull()
    }

    /**
     * Leaving the thread: close it (once) and blur, and nothing after. [blur] is false when
     * another thread took over, whose focus the blur would drop.
     */
    fun leave(blur: Boolean = true) {
        if (left) return
        left = true
        cancelTimer()
        composer.leave()
        if (started) submit { guarded { session.closeThread(conversation, root) }; if (blur) guarded { session.blur() } }
    }

    private fun submit(block: () -> Unit) {
        try {
            background.execute(block)
        } catch (_: RejectedExecutionException) {
        }
    }

    private inline fun guarded(block: () -> Unit) {
        try {
            block()
        } catch (_: Throwable) {
            // A bridge call never takes the worker thread down.
        }
    }
}
