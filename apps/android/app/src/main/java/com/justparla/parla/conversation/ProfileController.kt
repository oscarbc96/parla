package com.justparla.parla.conversation

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.MessageOutcome
import com.justparla.parla.core.ProfileRequest
import com.justparla.parla.core.ProfileView
import com.justparla.parla.core.RunTarget
import com.justparla.parla.core.SessionInterface
import com.justparla.parla.home.Scheduler
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/**
 * One open profile over Home's session. Every [start] pairs with one `close_profile` on
 * [leave]. Bridge calls run on [background] one at a time; results are posted to the main
 * thread with [post]. The only timer is one one-shot re-pull at `ProfileView.refreshAt`
 * (replaced by each new view, dropped by a pause). After [leave] nothing happens.
 */
internal class ProfileController(
    private val session: SessionInterface,
    val user: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    private val scheduler: Scheduler,
    private val nowMillis: () -> Long,
    private val timeZone: () -> String,
    /** Home's tap seam: the core decides what a tap does; the second argument opens a url. */
    private val tap: (RunTarget, (String) -> Unit) -> Unit = { _, _ -> },
    /** Shows the direct message [conversation] (and closes this profile); runs on the main thread. */
    private val openConversation: (String) -> Unit = {},
) {
    var view by mutableStateOf<ProfileView?>(null)
        private set

    /**
     * "Message" was tapped and the core has not answered yet: disables the button from the tap
     * itself. Once it answers `Pending` the view's `messagePending` carries the wait.
     */
    var asking by mutableStateOf(false)
        private set

    /** The core answered `Pending`: the first view with a direct message goes there. */
    private var awaitingDm = false

    /** The core's text when "Message" was rejected. */
    var rejected by mutableStateOf<String?>(null)
        private set

    private var started = false
    private var left = false
    private var paused = false
    private var generation = 0
    private var cancelRefresh: (() -> Unit)? = null

    /** Enters the profile: open, then the first pull. */
    fun start() {
        if (left || started) return
        started = true
        submit { guarded { session.openProfile(user) } }
        pull()
    }

    /** Asks the core for the profile again, off the main thread; a newer ask wins. */
    fun pull() {
        if (left) return
        val mine = ++generation
        val request = ProfileRequest(user, nowMillis() / 1000, timeZone())
        submit {
            val next = try { session.profile(request) } catch (_: Throwable) { null } ?: return@submit
            post(Runnable {
                if (left || mine != generation) return@Runnable
                view = next
                cancelTimer()
                scheduleRefresh(next)
                settleMessage(next)
            })
        }
    }

    /** A pending "Message" ends with the direct message (go there) or the core's error. */
    private fun settleMessage(next: ProfileView) {
        if (!awaitingDm) return
        val dm = next.dmConversation
        if (dm != null) {
            awaitingDm = false
            openConversation(dm)
        } else if (!next.messagePending) {
            // The core stopped waiting (its error is in the view).
            awaitingDm = false
        }
    }

    private fun scheduleRefresh(next: ProfileView) {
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

    /** A tap on a link or mention run: the core says what it does ([openUrl] runs on the main thread). */
    fun tap(target: RunTarget, openUrl: (String) -> Unit) {
        if (left) return
        tap.invoke(target, openUrl)
    }

    /** After a failed load. */
    fun retry() {
        if (left) return
        submit { guarded { session.retryProfile(user) } }
    }

    /** The "Message" button: the core answers with a conversation, a wait or a refusal. */
    fun message() {
        if (left || asking || awaitingDm || view?.messagePending == true) return
        rejected = null
        // Disabled from the tap itself, not after the core's answer.
        asking = true
        submit {
            val outcome = try { session.messagePerson(user) } catch (_: Throwable) { null }
            post(Runnable {
                if (left) return@Runnable
                asking = false
                when (outcome) {
                    is MessageOutcome.Open -> openConversation(outcome.conversation)
                    MessageOutcome.Pending -> awaitingDm = true
                    is MessageOutcome.Rejected -> rejected = outcome.text
                    null -> Unit
                }
            })
        }
    }

    /** The app goes to the background: the timer is dropped. */
    fun pause() {
        if (left || paused) return
        paused = true
        cancelTimer()
    }

    /** Foreground again: the texts may have moved, so it pulls once. */
    fun resume() {
        if (left || !paused) return
        paused = false
        pull()
    }

    /** Leaving the profile: close it (once), and nothing after. */
    fun leave() {
        if (left) return
        left = true
        cancelTimer()
        if (started) submit { guarded { session.closeProfile(user) } }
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
