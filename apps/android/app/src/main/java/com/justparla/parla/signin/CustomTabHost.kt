package com.justparla.parla.signin

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.browser.customtabs.CustomTabsIntent
import com.justparla.parla.core.PlatformHost

/** Opens the core's URLs in a Chrome Custom Tab. Fire and forget: it posts to the main thread. */
internal class CustomTabHost(
    private val context: Context,
    private val post: (Runnable) -> Unit,
) : PlatformHost {
    override fun openUrl(url: String) {
        post(Runnable {
            val tab = CustomTabsIntent.Builder().build()
            // Only a non-activity context (the application's) has no task of its own.
            if (context !is Activity) tab.intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            try {
                tab.launchUrl(context, Uri.parse(url))
            } catch (_: ActivityNotFoundException) {
                // No browser is installed; there is nothing to show the user.
            }
        })
    }
}
