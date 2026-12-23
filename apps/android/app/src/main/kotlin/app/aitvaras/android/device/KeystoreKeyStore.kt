package app.aitvaras.android.device

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.FileOutputStream
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import uniffi.aitvaras_viewmodels.DeviceKeyStore
import uniffi.aitvaras_viewmodels.KeyStoreException

/** Encrypts what [KeystoreKeyStore] writes; tests use a fake. */
interface SecretBox {
    fun seal(plain: ByteArray): ByteArray

    fun open(sealed: ByteArray): ByteArray
}

/** The Keystore doesn't have the key any more, so what it encrypted is lost. */
class KeyGone : Exception()

/** AES-GCM with a key that never leaves the Android Keystore. */
class KeystoreBox(private val alias: String) : SecretBox {
    private val keystore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun existing(): SecretKey? = keystore.getKey(alias, null) as SecretKey?

    private fun create(): SecretKey =
        KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(
                KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
            generateKey()
        }

    override fun seal(plain: ByteArray): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, existing() ?: create())
        return byteArrayOf(cipher.iv.size.toByte()) + cipher.iv + cipher.doFinal(plain)
    }

    override fun open(sealed: ByteArray): ByteArray {
        val key = existing() ?: throw KeyGone()
        val ivSize = sealed[0].toInt()
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 1, ivSize))
        return cipher.doFinal(sealed, 1 + ivSize, sealed.size - 1 - ivSize)
    }

    private companion object {
        const val TRANSFORMATION = "AES/GCM/NoPadding"
    }
}

/**
 * The device key and the app's other secrets (D9, D13): one file, encrypted
 * with a key in the Android Keystore.
 *
 * A file that is there but can't be read throws and is never taken for
 * "nothing stored": the core would make a new device key, and every paired
 * device would lose this one.
 */
class KeystoreKeyStore(private val file: File, private val box: SecretBox) : DeviceKeyStore {
    private var cache: Map<String, ByteArray>? = null

    @Synchronized
    override fun load(name: String): ByteArray? = values()[name]

    @Synchronized
    override fun store(name: String, value: ByteArray) {
        val next = values() + (name to value)
        guarded {
            val sealed = box.seal(encode(next))
            val partial = File(file.path + ".new")
            FileOutputStream(partial).use {
                it.write(sealed)
                it.fd.sync()
            }
            check(partial.renameTo(file)) { "the key file couldn't be replaced" }
        }
        cache = next
    }

    private fun values(): Map<String, ByteArray> =
        cache ?: guarded { if (file.exists()) decode(box.open(file.readBytes())) else emptyMap() }.also { cache = it }

    private fun <T> guarded(work: () -> T): T =
        try {
            work()
        } catch (error: KeyGone) {
            throw KeyStoreException.Unavailable(
                "This phone lost its device key. Clear Aitvaras's storage in Android's settings, then pair the phone again. Your chats are on your other devices.",
            )
        } catch (error: Exception) {
            // Never the cause's text: it could name what was being read.
            throw KeyStoreException.Unavailable("This phone couldn't open its device key (${error.javaClass.simpleName}). Aitvaras tries again when you come back to it.")
        }

    private fun encode(values: Map<String, ByteArray>): ByteArray {
        val bytes = ByteArrayOutputStream()
        DataOutputStream(bytes).use { out ->
            out.writeInt(values.size)
            for ((name, value) in values) {
                out.writeUTF(name)
                out.writeInt(value.size)
                out.write(value)
            }
        }
        return bytes.toByteArray()
    }

    private fun decode(bytes: ByteArray): Map<String, ByteArray> =
        DataInputStream(ByteArrayInputStream(bytes)).use { input ->
            buildMap {
                repeat(input.readInt()) {
                    val name = input.readUTF()
                    put(name, ByteArray(input.readInt()).also(input::readFully))
                }
            }
        }
}
