package com.justparla.parla

import com.justparla.parla.core.ParlaCore

/**
 * The shared mobile strings: every text comes from the core's Fluent catalog
 * (`crates/mobile/ffi/i18n`), so iOS and Android say the same thing.
 */
internal class Strings(private val core: ParlaCore) {
    operator fun invoke(id: String, args: Map<String, String> = emptyMap()): String =
        core.localize(id, args)
}
