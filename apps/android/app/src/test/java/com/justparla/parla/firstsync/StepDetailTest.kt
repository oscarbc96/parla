package com.justparla.parla.firstsync

import com.justparla.parla.core.SyncStepKind
import com.justparla.parla.core.SyncStepState
import com.justparla.parla.core.SyncStepView
import org.junit.Assert.assertEquals
import org.junit.Test

class StepDetailTest {
    private fun step(kind: SyncStepKind, state: SyncStepState, detail: String) =
        SyncStepView(kind, "label", detail, state, "state")

    @Test
    fun theOpenedStoreNamesTheKeystoreNotTheKeychain() {
        val done = step(SyncStepKind.STORE, SyncStepState.DONE, "SQLCipher, key in keychain")
        assertEquals("keystore", stepDetail(done, "keystore"))
    }

    @Test
    fun everyOtherRowKeepsTheCoresDetail() {
        assertEquals("Opening", stepDetail(step(SyncStepKind.STORE, SyncStepState.NOW, "Opening"), "keystore"))
        assertEquals("3", stepDetail(step(SyncStepKind.CHANNELS, SyncStepState.DONE, "3"), "keystore"))
    }
}
