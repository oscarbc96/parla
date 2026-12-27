package com.justparla.parla

import android.content.Intent
import com.justparla.parla.core.ParlaCore
import com.justparla.parla.core.Workspaces

/** Release builds have no screenshot routes. */
internal fun startRoute(@Suppress("UNUSED_PARAMETER") intent: Intent?): StartRoute? = null

/** Never called: without a route there is no demo. */
internal fun demoWorkspaces(@Suppress("UNUSED_PARAMETER") core: ParlaCore): Workspaces = error("no demo workspace")
