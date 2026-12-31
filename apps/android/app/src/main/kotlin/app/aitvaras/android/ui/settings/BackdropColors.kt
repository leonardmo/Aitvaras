package app.aitvaras.android.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import app.aitvaras.android.session.SettingValues
import app.aitvaras.android.ui.ListRow
import app.aitvaras.android.ui.Sheet
import app.aitvaras.android.ui.TypeRole
import app.aitvaras.tokens.AitvarasTokens as T
import uniffi.aitvaras_viewmodels.SettingRow

/** The custom backdrop's two colors. Android has no color picker of its own, so each opens three sliders. */
@Composable
internal fun BackdropColors(row: SettingRow, change: (String) -> Unit) {
    val hex = SettingValues.strings(row.valueJson).takeIf { it.size == 2 } ?: return
    var choosing by remember { mutableStateOf<Int?>(null) }
    for ((index, name) in listOf("From", "To").withIndex()) {
        ListRow(name, onClick = { choosing = index }) { Box(Modifier.size(T.Icon.frameMd).background(HexColor.of(hex[index]), CircleShape)) }
    }
    choosing?.let { index ->
        Sheet(if (index == 0) "From" else "To", { choosing = null }) {
            ColorSliders(HexColor.of(hex[index])) { color -> change(SettingValues.array(hex.toMutableList().also { it[index] = HexColor.text(color) })) }
        }
    }
}

/** The color changes under the finger; it is kept once the finger lifts. */
@Composable
internal fun ColorSliders(start: Color, done: (Color) -> Unit) {
    // Kept apart from the color: gray has no hue to come back to.
    var hsv by remember { mutableStateOf(HexColor.hsv(start)) }
    val color = Color.hsv(hsv[0], hsv[1], hsv[2])
    Column(Modifier.padding(horizontal = T.Space.sm)) {
        Box(Modifier.fillMaxWidth().height(T.Control.touch).background(color, RoundedCornerShape(T.Radius.lg)))
        listOf("Color" to 359f, "Strength" to 1f, "Brightness" to 1f).forEachIndexed { index, (name, most) ->
            Text(name, Modifier.padding(top = T.Space.lg), color = T.Color.Text.secondary(), style = TypeRole.Footnote.style())
            Slider(
                hsv[index], { value -> hsv = hsv.toMutableList().also { it[index] = value } }, Modifier.semantics { contentDescription = name }, valueRange = 0f..most,
                onValueChangeFinished = { done(Color.hsv(hsv[0], hsv[1], hsv[2])) },
                colors = SliderDefaults.colors(thumbColor = T.Color.Line.focus(), activeTrackColor = T.Color.Line.focus(), inactiveTrackColor = T.Color.Fill.secondary()),
            )
        }
    }
}

/** Colors as the core keeps them, "8296FF". */
internal object HexColor {
    fun of(text: String): Color {
        val value = text.toIntOrNull(16) ?: 0
        return Color(value shr 16 and 255, value shr 8 and 255, value and 255)
    }

    fun text(color: Color): String = "%02X%02X%02X".format(java.util.Locale.ROOT, channel(color.red), channel(color.green), channel(color.blue))

    fun hsv(color: Color): List<Float> = FloatArray(3).also { android.graphics.Color.RGBToHSV(channel(color.red), channel(color.green), channel(color.blue), it) }
        .let { listOf(it[0].coerceIn(0f, 359f), it[1], it[2]) }

    private fun channel(value: Float) = Math.round(value * 255)
}
