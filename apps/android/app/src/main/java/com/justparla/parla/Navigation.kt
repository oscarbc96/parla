package com.justparla.parla

internal enum class Screen { WELCOME, SERVICE, SIGN_IN, FIRST_SYNC, HOME, WORKSPACES }

/** How the sign-in flow was opened: it decides where Back and a dead end return to. */
internal enum class Origin {
    /** First run, from Welcome. */
    START,
    /** "Sign in again" on an expired workspace, from Home. */
    HOME_EXPIRED,
    /** "Add a workspace", from the workspaces switcher. */
    ADD,
}

internal fun backFromService(origin: Origin): Screen = if (origin == Origin.ADD) Screen.WORKSPACES else Screen.WELCOME

internal fun backFromSignIn(origin: Origin): Screen = if (origin == Origin.HOME_EXPIRED) Screen.HOME else Screen.SERVICE

/** Where the first sync goes when every workspace failed or was skipped. */
internal fun afterNothingSynced(origin: Origin): Screen = if (origin == Origin.ADD) Screen.HOME else Screen.SERVICE

/**
 * Whether the first sync is over: every row is done and no failed row waits
 * for Try again (a failed row comes back until it is retried or skipped).
 */
internal fun firstSyncOver(finished: Boolean, currentFailed: Boolean): Boolean = finished && !currentFailed

/** Whether Home's session is on show or behind the screen, so the app pauses it in the background. */
internal fun homeSessionShown(screen: Screen, origin: Origin): Boolean =
    screen == Screen.HOME || screen == Screen.WORKSPACES ||
        (origin == Origin.ADD && (screen == Screen.SERVICE || screen == Screen.SIGN_IN))
