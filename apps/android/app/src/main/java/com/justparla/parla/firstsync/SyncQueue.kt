package com.justparla.parla.firstsync

import com.justparla.parla.core.CandidateView

/**
 * The workspaces waiting for their first sync, in order, and the names of the
 * ones that finished. [awaiting] is the key of a workspace whose sign-in
 * expired: the user went to sign in again and the queue waits for it.
 */
internal data class SyncQueue(
    val pending: List<CandidateView> = emptyList(),
    val readyNames: List<String> = emptyList(),
    val awaiting: String? = null,
) {
    val head: CandidateView? get() = pending.firstOrNull()
    val finished: Boolean get() = pending.isEmpty()

    /** The head finished its sync. */
    fun ready(): SyncQueue {
        val first = head ?: return this
        return copy(pending = pending.drop(1), readyNames = readyNames + first.name)
    }

    /** The head failed or the user moved on: next one, not counted as ready. */
    fun skip(): SyncQueue = copy(pending = pending.drop(1))

    /** The head's sign-in expired: keep the queue while the user signs in again. */
    fun awaitSignIn(): SyncQueue = copy(awaiting = head?.key)

    /**
     * A sign-in finished with [added] and [refreshed] workspaces. The queue
     * continues when the awaited workspace was refreshed or something new was
     * added (the new ones go to the end, the rest is kept); null otherwise.
     */
    fun afterSignIn(added: List<CandidateView>, refreshed: List<String>): SyncQueue? {
        val resumed = awaiting != null && awaiting in refreshed
        val fresh = added.filter { a -> pending.none { it.key == a.key } }
        if (!resumed && fresh.isEmpty()) return null
        return copy(pending = pending + fresh, awaiting = null)
    }
}

/** Runs [create] at most once; a failure is remembered, never retried. */
internal class OnceOrFail<T : Any>(private val create: () -> T) {
    private var value: T? = null
    private var tried = false

    /** The value if it was made already; never creates. */
    @get:Synchronized
    val created: T? get() = value

    @Synchronized
    fun get(): T? {
        if (!tried) {
            tried = true
            value = try {
                create()
            } catch (_: Throwable) {
                null
            }
        }
        return value
    }
}
