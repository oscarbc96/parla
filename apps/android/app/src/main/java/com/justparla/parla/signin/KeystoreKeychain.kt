package com.justparla.parla.signin

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.UserNotAuthenticatedException
import com.justparla.parla.core.KeychainEntry
import com.justparla.parla.core.KeychainFailure
import com.justparla.parla.core.PlatformKeychain
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Seals and opens one keychain entry. An entry this key can never open (corrupt, or
 * sealed with a lost key) throws [AEADBadTagException], any other failure another
 * [GeneralSecurityException].
 */
internal interface EntryCipher {
    fun seal(plain: ByteArray): ByteArray
    fun open(sealed: ByteArray): ByteArray
}

/** AES-GCM with a fresh random IV per entry, kept in front of the ciphertext. */
internal class AesGcmCipher(private val key: () -> SecretKey) : EntryCipher {
    override fun seal(plain: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        val iv = cipher.iv
        return byteArrayOf(iv.size.toByte()) + iv + cipher.doFinal(plain)
    }

    override fun open(sealed: ByteArray): ByteArray {
        if (sealed.isEmpty()) throw AEADBadTagException("empty entry")
        val ivSize = sealed[0].toInt()
        if (ivSize != IV_BYTES || sealed.size <= 1 + ivSize) throw AEADBadTagException("broken entry")
        val cipher = Cipher.getInstance(TRANSFORM)
        cipher.init(
            Cipher.DECRYPT_MODE,
            key(),
            GCMParameterSpec(TAG_BITS, sealed, 1, ivSize),
        )
        return cipher.doFinal(sealed, 1 + ivSize, sealed.size - 1 - ivSize)
    }

    companion object {
        private const val TRANSFORM = "AES/GCM/NoPadding"
        private const val TAG_BITS = 128

        /** The IV size every GCM provider picks. */
        private const val IV_BYTES = 12

        /** The app's key, created on first use and never leaving the Android Keystore. */
        fun androidKeystore(alias: String = "parla_signin_v1"): AesGcmCipher = AesGcmCipher {
            val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            (store.getKey(alias, null) as? SecretKey) ?: KeyGenerator
                .getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
                .apply {
                    init(
                        KeyGenParameterSpec.Builder(
                            alias,
                            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                        )
                            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                            .setKeySize(256)
                            .build(),
                    )
                }
                .generateKey()
        }
    }
}

/**
 * The [PlatformKeychain] the core signs in through: one sealed file per url in
 * app-private storage, holding the account and the secret. Calls are
 * synchronous and answer inline; they run on a bridge thread.
 */
internal class KeystoreKeychain(
    private val dir: File,
    private val cipher: EntryCipher,
) : PlatformKeychain {
    override fun read(url: String): KeychainEntry? = guarded {
        val file = fileFor(url)
        if (!file.isFile) return@guarded null
        val sealed = file.readBytes()
        val plain = try {
            cipher.open(sealed)
        } catch (e: AEADBadTagException) {
            throw KeychainFailure.Damaged()
        }
        try {
            DataInputStream(plain.inputStream()).use { input ->
                val account = ByteArray(input.readInt()).also { input.readFully(it) }
                val secret = ByteArray(input.readInt()).also { input.readFully(it) }
                KeychainEntry(account.toString(Charsets.UTF_8), secret)
            }
        } finally {
            plain.fill(0)
        }
    }

    override fun write(url: String, account: String, secret: ByteArray) = guarded {
        val accountBytes = account.toByteArray(Charsets.UTF_8)
        val plain = ByteArrayOutputStream().also { out ->
            DataOutputStream(out).use {
                it.writeInt(accountBytes.size)
                it.write(accountBytes)
                it.writeInt(secret.size)
                it.write(secret)
            }
        }.toByteArray()
        dir.mkdirs()
        val target = fileFor(url)
        // Write beside the entry and rename: an upsert never leaves half a file.
        val temp = File(dir, target.name + ".tmp")
        try {
            temp.writeBytes(cipher.seal(plain))
            if (!temp.renameTo(target)) throw IOException("could not replace the entry")
        } finally {
            plain.fill(0)
            temp.delete()
        }
    }

    override fun delete(url: String) = guarded {
        val file = fileFor(url)
        // A missing entry is already deleted.
        if (file.exists() && !file.delete()) throw IOException("could not delete the entry")
    }

    private fun fileFor(url: String): File {
        val digest = MessageDigest.getInstance("SHA-256").digest(url.toByteArray(Charsets.UTF_8))
        return File(dir, digest.joinToString("") { "%02x".format(it) } + ".entry")
    }

    /** Maps platform failures to the contract's; the detail never carries a secret. */
    private inline fun <T> guarded(block: () -> T): T = try {
        block()
    } catch (e: KeychainFailure) {
        throw e
    } catch (e: UserNotAuthenticatedException) {
        throw KeychainFailure.Locked()
    } catch (e: KeyPermanentlyInvalidatedException) {
        throw KeychainFailure.Denied()
    } catch (e: GeneralSecurityException) {
        throw KeychainFailure.Failed(e.javaClass.simpleName)
    } catch (e: IOException) {
        throw KeychainFailure.Failed(e.javaClass.simpleName)
    }
}
