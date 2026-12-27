package com.justparla.parla

/**
 * A debug-only way to start the app deeper than Welcome, for screenshots:
 * `adb shell am start ... --es ParlaStartRoute <value>`, the values iOS takes.
 * Release builds never read it (`demo.StartRoutes` in `src/release`).
 */
internal sealed interface StartRoute {
    data object Service : StartRoute
    data class SignIn(val providerId: String) : StartRoute
    data object Sidebar : StartRoute
    data object Channel : StartRoute
    data object Thread : StartRoute
    data object Profile : StartRoute
    data object Appearance : StartRoute

    /** Whether it shows the core's demo workspace in place of the saved ones. */
    val demo: Boolean get() = this != Service && this !is SignIn

    /** The first-run screen it starts on; null for the demo routes, which open Home. */
    val screen: Screen?
        get() = when (this) {
            Service -> Screen.SERVICE
            is SignIn -> Screen.SIGN_IN
            else -> null
        }

    companion object {
        fun parse(value: String?): StartRoute? = when (value) {
            "service" -> Service
            "sidebar" -> Sidebar
            "channel" -> Channel
            "thread" -> Thread
            "profile" -> Profile
            "appearance" -> Appearance
            else -> value?.removePrefix("signin:")?.takeIf { it != value && it.isNotEmpty() }?.let(::SignIn)
        }
    }
}

/** The demo's first conversation, its roadmap thread and its first person (as on iOS). */
internal const val DEMO_CHANNEL = "C1"
internal const val DEMO_THREAD_ROOT = "1741687500.000100"
internal const val DEMO_PERSON = "P0"
