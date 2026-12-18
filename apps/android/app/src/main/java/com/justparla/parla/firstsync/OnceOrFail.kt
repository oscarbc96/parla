package com.justparla.parla.firstsync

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
