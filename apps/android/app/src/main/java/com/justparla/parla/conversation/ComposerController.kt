package com.justparla.parla.conversation

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.justparla.parla.core.ComposerRequest
import com.justparla.parla.core.SendOutcome
import com.justparla.parla.core.SessionInterface
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/**
 * The composer of the open conversation (not a thread yet) over Home's session. The app
 * holds the text field and nothing else: the draft, the send rules and every text come from
 * the core. Bridge calls run on [background] one at a time; results are posted to the main
 * thread with [post]. No timers. After [leave] nothing happens.
 */
internal class ComposerController(
    private val session: SessionInterface,
    conversation: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
) {
    private val request = ComposerRequest(conversation, null)

    var text by mutableStateOf("")
        private set
    var placeholder by mutableStateOf("")
        private set
    var canSend by mutableStateOf(false)
        private set

    /** The core's line for a send it refused; cleared by the next edit. */
    var rejection by mutableStateOf<String?>(null)
        private set

    private var started = false
    private var left = false
    private var typed = false
    private var generation = 0
    private var sending = false

    /** Opens the composer: the saved draft and the placeholder, off the main thread. */
    fun start() {
        if (left || started) return
        started = true
        submit {
            val view = try { session.composer(request) } catch (_: Throwable) { null } ?: return@submit
            post(Runnable {
                if (left) return@Runnable
                placeholder = view.placeholder
                // What the user typed while the draft loaded wins over the saved one.
                if (!typed) {
                    text = view.draft
                    canSend = view.canSend
                }
            })
        }
    }

    fun onTextChange(value: String) {
        if (left || value == text) return
        text = value
        typed = true
        rejection = null
        val mine = ++generation
        submit {
            val state = try { session.setDraft(request, value) } catch (_: Throwable) { null } ?: return@submit
            post(Runnable {
                if (!left && mine == generation) canSend = state.canSend
            })
        }
    }

    /** Sends the field's text. [onSent] runs on the main thread once the core took it. */
    fun send(onSent: () -> Unit) {
        val sentText = text
        if (left || sending || sentText.isBlank()) return
        sending = true
        submit {
            val outcome = try { session.send(request, sentText, false) } catch (_: Throwable) { null }
            post(Runnable {
                sending = false
                if (left || outcome == null) return@Runnable
                when (outcome) {
                    is SendOutcome.Sent -> {
                        // Keep anything typed after the tap.
                        if (text == sentText) {
                            generation++
                            text = ""
                            canSend = false
                        }
                        rejection = null
                        onSent()
                    }
                    is SendOutcome.Rejected -> rejection = outcome.text
                }
            })
        }
    }

    fun retrySend(clientId: String) {
        if (left) return
        submit { guarded { session.retrySend(clientId) } }
    }

    fun discardSend(clientId: String) {
        if (left) return
        submit { guarded { session.discardSend(clientId) } }
    }

    /** The app goes to the background: the core saves the draft. */
    fun pause() {
        if (left) return
        submit { guarded { session.leaveComposer(request) } }
    }

    /** Leaving the conversation: the core saves the draft, and nothing after. */
    fun leave() {
        if (left) return
        left = true
        submit { guarded { session.leaveComposer(request) } }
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
        }
    }
}
