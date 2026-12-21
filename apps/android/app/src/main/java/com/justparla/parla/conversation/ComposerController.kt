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
 * The composer of the open conversation, or of one of its threads ([thread] is the root's ts), over Home's session. The app
 * holds the text field and nothing else: the draft, the send rules and every text come from
 * the core. Bridge calls run on [background] one at a time; results are posted to the main
 * thread with [post]. No timers. After [leave] nothing happens.
 */
internal class ComposerController(
    private val session: SessionInterface,
    conversation: String,
    private val post: (Runnable) -> Unit,
    private val background: Executor,
    thread: String? = null,
) {
    private val request = ComposerRequest(conversation, thread)

    var text by mutableStateOf("")
        private set
    var placeholder by mutableStateOf("")
        private set
    var canSend by mutableStateOf(false)
        private set

    /** The label of the "also send to the conversation" choice: the core gives one only for a thread. */
    var alsoSendLabel by mutableStateOf<String?>(null)
        private set

    /** The core's line for a send it refused; cleared by the next edit. */
    var rejection by mutableStateOf<String?>(null)
        private set

    /** The send threw: the screen shows its own "could not send" line, since the core gave none. */
    var sendFailed by mutableStateOf(false)
        private set

    /** False until the saved draft has been read; the field is read-only until then. */
    var ready by mutableStateOf(false)
        private set

    private var started = false
    private var left = false
    private var generation = 0
    private var sending = false

    /** Opens the composer: the saved draft and the placeholder, off the main thread. */
    fun start() {
        if (left || started) return
        started = true
        submit {
            val view = try { session.composer(request) } catch (_: Throwable) { null }
            post(Runnable {
                if (left) return@Runnable
                if (view != null) {
                    placeholder = view.placeholder
                    text = view.draft
                    canSend = view.canSend
                    alsoSendLabel = view.alsoSendLabel
                }
                // A failed load opens an empty field rather than a locked one.
                ready = true
            })
        }
    }

    fun onTextChange(value: String) {
        if (left || !ready || value == text) return
        text = value
        rejection = null
        sendFailed = false
        val mine = ++generation
        submit {
            val state = try { session.setDraft(request, value) } catch (_: Throwable) { null } ?: return@submit
            post(Runnable {
                if (!left && mine == generation) canSend = state.canSend
            })
        }
    }

    /**
     * Sends the field's text; [broadcast] also sends a thread reply to the conversation.
     * [onSent] runs on the main thread once the core took it.
     */
    fun send(broadcast: Boolean = false, onSent: () -> Unit) {
        val sentText = text
        // The core's canSend is the only gate; its send refuses a blank text itself.
        if (left || sending || !canSend) return
        sending = true
        rejection = null
        sendFailed = false
        submit {
            val outcome = try { session.send(request, sentText, broadcast) } catch (_: Throwable) { null }
            post(Runnable {
                sending = false
                if (left) return@Runnable
                if (outcome == null) {
                    sendFailed = true
                    return@Runnable
                }
                when (outcome) {
                    is SendOutcome.Sent -> {
                        // Keep anything typed after the tap.
                        if (text == sentText) {
                            generation++
                            text = ""
                            canSend = false
                            // The core's pending text must not save the sent text later.
                            submit { guarded { session.setDraft(request, "") } }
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
