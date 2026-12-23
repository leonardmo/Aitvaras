package app.aitvaras.android

import android.content.ClipDescription
import app.aitvaras.android.ui.pairing.CodeReader
import app.aitvaras.android.ui.pairing.PairingCode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class PairingCodeTest {
    private val link = "aitvaras-pair:1:" + "Ab-_9".repeat(19)

    @Test
    fun anotherPhoneReadsTheCodeThisOneShows() {
        val picture = PairingCode.picture(link)
        val scale = 6
        val side = picture.width * scale
        val light = ByteArray(side * side) { i ->
            (picture.getPixel(i % side / scale, i / side / scale) and 0xff).toByte()
        }
        assertEquals(link, CodeReader.link(light, side, side, side))
    }

    @Test
    fun theCopiedLinkIsMarkedAsASecret() {
        assertTrue(PairingCode.secret(link).description.extras.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE))
    }

    @Test
    fun countsDownToZero() {
        assertEquals("10:00 left", PairingCode.left(600_000, 0))
        assertEquals("0:01 left", PairingCode.left(600_000, 599_500))
        assertEquals("0:00 left", PairingCode.left(600_000, 700_000))
    }
}
