package app.aitvaras.android.ui.pairing

import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

/** Finds a pairing link in a camera picture. Any other code is ignored: it isn't for Aitvaras. */
object CodeReader {
    private val hints = mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE), DecodeHintType.TRY_HARDER to true)

    /** [light] is the picture's brightness plane, [stride] bytes per line. */
    fun link(light: ByteArray, stride: Int, width: Int, height: Int): String? {
        val picture = PlanarYUVLuminanceSource(light, stride, height, 0, 0, width, height, false)
        // The code on a dark screen can be light on dark.
        return listOf(picture, picture.invert()).firstNotNullOfOrNull { source ->
            try {
                QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)), hints).text.takeIf { it.startsWith(PREFIX) }
            } catch (_: ReaderException) {
                null
            }
        }
    }

    const val PREFIX = "aitvaras-pair:"
}
