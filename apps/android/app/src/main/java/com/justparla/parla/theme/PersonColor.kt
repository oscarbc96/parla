package com.justparla.parla.theme

import androidx.compose.ui.graphics.Color
import com.justparla.parla.core.personColor

/**
 * The avatar fill behind [name]'s initials: the colour the desktop draws for that
 * name. Its text is `avatarText`. The app has no high contrast palette yet.
 */
internal fun personFill(name: String): Color = Color(personColor(name, false).toInt())
