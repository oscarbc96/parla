package com.justparla.parla.conversation

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.ScrollTo
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.core.TimelineRequest
import com.justparla.parla.core.TimelineView
import com.justparla.parla.home.Scheduler
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/**
 * One open conversation over Home's session (it never opens another). Bridge calls
 * run on [background] one at a time; results are posted to the main thread with
 * [post]. The only timer is one one-shot re-pull at `TimelineView.refreshAt`,
 * replaced when a new view arrives (a failed pull keeps it) and dropped by a pause. After [leave] nothing happens.
 */
internal class TimelineController(
    private val session: SessionInterface,
    val conversation: String,
    /** The sidebar row's label, for the header. */
    val title: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    private val scheduler: Scheduler,
    private val nowMillis: () -> Long,
    private val timeZone: () -> String,
    /** Home's tap seam: the core decides what a tap does; the second argument opens a url. */
    private val tap: (RunTarget, (String) -> Unit) -> Unit = { _, _ -> },
    /** Home's seam to open the thread under a root ts (a tap on its "N replies" row). */
    private val openThread: (String) -> Unit = {},
) {
    var view by mutableStateOf<TimelineView?>(null)
        private set

    /** The composer of this conversation; it starts, pauses and ends with it. */
    val composer = ComposerController(session, conversation, post, background)

    /** Counts the user's sends: the screen scrolls to the newest message on each. */
    var sendCount by mutableIntStateOf(0)
        private set

    /** Sends the composer's text and keeps the timeline pinned to the bottom. */
    fun send() = composer.send { sendCount++ }

    /** A tap on a link or mention run: the core says what it does ([openUrl] runs on the main thread). */
    fun tap(target: RunTarget, openUrl: (String) -> Unit) {
        if (left) return
        tap.invoke(target, openUrl)
    }

    /** A tap on a message's "N replies" row. */
    fun openThread(root: String) {
        if (left) return
        openThread.invoke(root)
    }

    private var handledScroll: ULong? = null

    /** The row key to scroll to for [scrollTo], once per `seq`; null when there is nothing new. */
    fun scrollTarget(scrollTo: ScrollTo?): String? {
        if (scrollTo == null || scrollTo.seq == handledScroll) return null
        handledScroll = scrollTo.seq
        return scrollTo.key
    }

    private var started = false
    private var left = false
    private var paused = false
    private var atBottom = true
    private var generation = 0
    private var cancelRefresh: (() -> Unit)? = null

    /** Enters the conversation: open, focus at the bottom, then the first pull. */
    fun start() {
        if (left || started) return
        started = true
        val bottom = atBottom
        submit { guarded { session.open(conversation); session.focus(conversation, bottom) } }
        pull()
        composer.start()
    }

    /** Asks the core for the timeline again, off the main thread; a newer ask wins. */
    fun pull() {
        if (left) return
        val mine = ++generation
        val request = TimelineRequest(conversation, nowMillis() / 1000, timeZone())
        submit {
            val next = try { session.timeline(request) } catch (_: Throwable) { null } ?: return@submit
            post(Runnable {
                if (left || mine != generation) return@Runnable
                view = next
                cancelTimer()
                scheduleRefresh(next)
            })
        }
    }

    private fun scheduleRefresh(next: TimelineView) {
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

    /** Whether the newest message is on screen; the core hears it only when it changes. */
    fun atBottom(value: Boolean) {
        if (left || value == atBottom) return
        atBottom = value
        // A thread over this conversation owns the focus: the position is kept for [refocus].
        if (covered) return
        submit { guarded { session.focus(conversation, value) } }
    }

    private var covered = false

    /** A thread is shown over this conversation (it stays composed, hidden): it reports nothing meanwhile. */
    fun cover(value: Boolean) {
        covered = value
    }

    private var unfocused = false

    /**
     * A profile is shown over this conversation: it is told it is not at the bottom (so nothing is
     * marked read under the cover) and stays so across a resume, until [refocus]. It never blurs.
     */
    fun hide() {
        if (left) return
        covered = true
        unfocused = true
        submit { guarded { session.focus(conversation, false) } }
    }

    /** A layer over this conversation went away: it is the focused one again, at its kept position. */
    fun refocus() {
        if (left) return
        unfocused = false
        val bottom = atBottom
        submit { guarded { session.focus(conversation, bottom) } }
    }

    fun loadOlder() {
        if (left) return
        submit { guarded { session.loadOlder(conversation) } }
    }

    /** After a failed first page. */
    fun retry() {
        if (left) return
        submit { guarded { session.retryHistory(conversation) } }
    }

    fun pause() {
        if (left || paused) return
        paused = true
        cancelTimer()
        composer.pause()
    }

    /** Foreground again: texts may have moved while the timer was off, so it pulls once. */
    fun resume() {
        if (left || !paused) return
        paused = false
        if (unfocused) submit { guarded { session.focus(conversation, false) } }
        pull()
    }

    /** Leaving the conversation: blur, and nothing after. */
    fun leave() {
        if (left) return
        left = true
        cancelTimer()
        composer.leave()
        submit { guarded { session.blur() } }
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
