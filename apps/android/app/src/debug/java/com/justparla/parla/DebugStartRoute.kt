package com.justparla.parla

import android.content.Intent
import com.justparla.parla.core.ParlaCore
import com.justparla.parla.core.Workspaces

/** Debug builds read the screenshot route from the launch intent. */
internal fun startRoute(intent: Intent?): StartRoute? = StartRoute.parse(intent?.getStringExtra("ParlaStartRoute"))

/** The core's demo workspace; debug builds link a core with the `fixture` feature. */
internal fun demoWorkspaces(core: ParlaCore): Workspaces = core.fixtureWorkspaces()
