package com.justparla.parla.signin

import com.justparla.parla.core.KeychainFailure
import java.io.File
import java.security.GeneralSecurityException
import javax.crypto.KeyGenerator
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

// The contract the core relies on: write is an upsert, deleting a missing
// entry is fine, a missing entry reads as null, failures are KeychainFailure.
// A plain JVM key stands in for the Android Keystore key.
class KeystoreKeychainTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
    private fun keychain(cipher: EntryCipher = AesGcmCipher { key }) =
        KeystoreKeychain(File(folder.root, "keys"), cipher)

    @Test
    fun readOfAMissingEntryIsNull() {
        assertNull(keychain().read("https://a.example"))
    }

    @Test
    fun writeThenReadRoundTripsAccountAndSecret() {
        val chain = keychain()
        chain.write("https://a.example", "marta", byteArrayOf(1, 2, 3, 0, 255.toByte()))
        val entry = chain.read("https://a.example")!!
        assertEquals("marta", entry.account)
        assertArrayEquals(byteArrayOf(1, 2, 3, 0, 255.toByte()), entry.secret)
    }

    @Test
    fun writeIsAnUpsertAndKeepsOneFile() {
        val chain = keychain()
        chain.write("u", "first", byteArrayOf(1))
        chain.write("u", "second", byteArrayOf(2, 2))
        val entry = chain.read("u")!!
        assertEquals("second", entry.account)
        assertArrayEquals(byteArrayOf(2, 2), entry.secret)
        assertEquals(1, File(folder.root, "keys").listFiles()!!.size)
    }

    @Test
    fun entriesAreKeyedByUrl() {
        val chain = keychain()
        chain.write("a", "one", byteArrayOf(1))
        chain.write("b", "two", byteArrayOf(2))
        assertEquals("one", chain.read("a")!!.account)
        assertEquals("two", chain.read("b")!!.account)
    }

    @Test
    fun deleteRemovesTheEntryAndAMissingOneIsOk() {
        val chain = keychain()
        chain.delete("never-written")
        chain.write("u", "x", byteArrayOf(9))
        chain.delete("u")
        assertNull(chain.read("u"))
        chain.delete("u")
    }

    @Test
    fun storedBytesHoldNeitherAccountNorSecret() {
        val chain = keychain()
        chain.write("u", "marta-account", "s3cr3t-value".toByteArray())
        val raw = File(folder.root, "keys").listFiles()!!.single().readBytes().toString(Charsets.ISO_8859_1)
        assertFalse(raw.contains("marta-account"))
        assertFalse(raw.contains("s3cr3t-value"))
    }

    private fun assertDamaged(chain: KeystoreKeychain) {
        try {
            chain.read("u")
            fail("expected a failure")
        } catch (e: KeychainFailure.Damaged) {
            assertFalse(e.toString().contains("marta-account"))
        }
    }

    @Test
    fun aCorruptEntryIsDamagedAndCanBeReplacedOrDeleted() {
        val chain = keychain()
        chain.write("u", "marta-account", byteArrayOf(1))
        val file = File(folder.root, "keys").listFiles()!!.single()
        val good = file.readBytes()
        val flipped = good.copyOf().also { it[it.size - 1] = (it[it.size - 1].toInt() xor 1).toByte() }
        val badIvSize = good.copyOf().also { it[0] = 5 }
        for (bytes in listOf(flipped, badIvSize, good.copyOf(3), ByteArray(0))) {
            file.writeBytes(bytes)
            assertDamaged(chain)
        }
        chain.write("u", "marta", byteArrayOf(2))
        assertEquals("marta", chain.read("u")!!.account)
        file.writeBytes(flipped)
        chain.delete("u")
        assertNull(chain.read("u"))
    }

    // A lost Keystore key is replaced by a new one, which cannot open old entries.
    @Test
    fun anEntryOfALostKeyIsDamaged() {
        keychain().write("u", "marta-account", byteArrayOf(1))
        val other = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        assertDamaged(keychain(AesGcmCipher { other }))
    }

    @Test
    fun aKeystoreThatFailsToOpenIsNotDamaged() {
        keychain().write("u", "x", byteArrayOf(1))
        val broken = AesGcmCipher { throw GeneralSecurityException("keystore unavailable") }
        try {
            keychain(broken).read("u")
            fail("expected a failure")
        } catch (e: KeychainFailure.Failed) {
            assertEquals("GeneralSecurityException", e.detail)
        }
    }

    @Test
    fun aCipherFailureOnWriteIsFailedAndLeavesNothingBehind() {
        val broken = object : EntryCipher {
            override fun seal(plain: ByteArray): ByteArray = throw GeneralSecurityException("no key")
            override fun open(sealed: ByteArray): ByteArray = throw GeneralSecurityException("no key")
        }
        try {
            keychain(broken).write("u", "x", byteArrayOf(1))
            fail("expected a failure")
        } catch (e: KeychainFailure.Failed) {
            assertEquals("GeneralSecurityException", e.detail)
        }
        assertEquals(0, File(folder.root, "keys").listFiles()!!.size)
    }
}
