package com.justparla.parla.conversation

/** What the list does for one new view. */
internal sealed interface ScrollAction {
    data object None : ScrollAction
    data object Newest : ScrollAction
    data class ToIndex(val index: Int) : ScrollAction
}

/**
 * The one scroll of a view update. The core's jump to a message ([jumpIndex], null when
 * there is none or its row is not shown) wins over following the newest message
 * ([follow]) and suppresses it for this update only, so following cannot undo the jump.
 */
internal fun scrollPlan(follow: Boolean, jumpIndex: Int?): ScrollAction = when {
    jumpIndex != null && jumpIndex >= 0 -> ScrollAction.ToIndex(jumpIndex)
    follow -> ScrollAction.Newest
    else -> ScrollAction.None
}
