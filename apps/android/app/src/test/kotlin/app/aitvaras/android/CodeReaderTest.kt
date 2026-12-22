package app.aitvaras.android

import app.aitvaras.android.ui.pairing.CodeReader
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CodeReaderTest {
    private val link = "aitvaras-pair:1:" + "Ab-_9".repeat(19)

    /** A picture of a code, with the padding at the end of each line that cameras add. */
    private fun picture(text: String, dark: Int = 20, light: Int = 230): ByteArray {
        val code = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, SIZE, SIZE)
        return ByteArray(STRIDE * SIZE) { i -> if (i % STRIDE < SIZE && code[i % STRIDE, i / STRIDE]) dark.toByte() else light.toByte() }
    }

    private fun read(picture: ByteArray) = CodeReader.link(picture, STRIDE, SIZE, SIZE)

    @Test
    fun readsAPairingLinkDarkOnLightAndLightOnDark() {
        assertEquals(link, read(picture(link)))
        assertEquals(link, read(picture(link, dark = 230, light = 20)))
    }

    @Test
    fun ignoresOtherCodesAndPicturesWithoutOne() {
        assertNull(read(picture("https://example.org/aitvaras-pair:1:abc")))
        assertNull(read(ByteArray(STRIDE * SIZE)))
        assertNull(read(ByteArray(STRIDE * SIZE) { (it * 31 % 251).toByte() }))
    }

    private companion object {
        const val SIZE = 400
        const val STRIDE = 448
    }
}
