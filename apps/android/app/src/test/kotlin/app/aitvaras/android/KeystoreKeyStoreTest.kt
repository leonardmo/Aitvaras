package app.aitvaras.android

import app.aitvaras.android.device.KeystoreKeyStore
import app.aitvaras.android.device.SecretBox
import java.io.File
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.aitvaras_viewmodels.KeyStoreException

class KeystoreKeyStoreTest {
    @get:Rule val folder = TemporaryFolder()
    private lateinit var file: File

    /** Stands in for the Android Keystore, which only exists on a device. */
    private class FakeBox(var refuses: Boolean = false) : SecretBox {
        override fun seal(plain: ByteArray): ByteArray {
            check(!refuses) { "refused" }
            return plain.map { (it.toInt() xor 0x5A).toByte() }.toByteArray()
        }

        override fun open(sealed: ByteArray): ByteArray = seal(sealed)
    }

    @Before
    fun setUp() {
        file = File(folder.root, "keys")
    }

    @Test
    fun aStoredKeyComesBackAfterARestart() {
        val store = KeystoreKeyStore(file, FakeBox())
        assertNull(store.load("device"))
        store.store("device", byteArrayOf(1, 2, 3))
        store.store("mcp/one/token", byteArrayOf(9))
        val again = KeystoreKeyStore(file, FakeBox())
        assertArrayEquals(byteArrayOf(1, 2, 3), again.load("device"))
        assertArrayEquals(byteArrayOf(9), again.load("mcp/one/token"))
    }

    @Test
    fun theFileNeverHoldsTheKeyInTheClear() {
        KeystoreKeyStore(file, FakeBox()).store("device", "plain-secret".toByteArray())
        assertFalse(String(file.readBytes(), Charsets.ISO_8859_1).contains("plain-secret"))
    }

    // Taking an unreadable key for a missing one would make a new device key,
    // and every paired device would lose this phone.
    @Test
    fun aKeyThatCannotBeReadIsAnErrorAndNeverMissing() {
        KeystoreKeyStore(file, FakeBox()).store("device", byteArrayOf(1))
        assertThrows(KeyStoreException.Unavailable::class.java) { KeystoreKeyStore(file, FakeBox(refuses = true)).load("device") }
        file.writeBytes(byteArrayOf(0, 1))
        assertThrows(KeyStoreException.Unavailable::class.java) { KeystoreKeyStore(file, FakeBox()).load("device") }
    }

    @Test
    fun aFailedWriteKeepsTheOldFileAndTheOldValues() {
        val box = FakeBox()
        val store = KeystoreKeyStore(file, box)
        store.store("device", byteArrayOf(1))
        val before = file.readBytes()
        box.refuses = true
        assertThrows(KeyStoreException.Unavailable::class.java) { store.store("device", byteArrayOf(2)) }
        assertArrayEquals(before, file.readBytes())
        assertArrayEquals(byteArrayOf(1), store.load("device"))
        assertTrue(file.exists())
    }
}
