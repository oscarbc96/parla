package com.justparla.parla.conversation

/**
 * Whether the list follows the newest message. The list is drawn reversed, so a row
 * inserted at index 0 pushes the view off the bottom before the scroll that keeps it
 * there runs; that shift must not be reported as "scrolled away".
 */
internal class BottomTracker {
    private var atBottom = true
    private var settling = false

    /** A new view is shown: whether to scroll to the newest row (it was at the bottom before). */
    fun onView(): Boolean {
        settling = atBottom
        return settling
    }

    /** The scroll for the last view is done. */
    fun settled() {
        settling = false
    }

    /** A position report; the value to tell the core, or null while the insert settles. */
    fun report(value: Boolean): Boolean? {
        if (settling && !value) return null
        atBottom = value
        return value
    }
}
