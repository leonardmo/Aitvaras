package app.aitvaras.android

import android.provider.Settings
import androidx.compose.runtime.mutableStateOf
import app.aitvaras.android.ui.MotionScale
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.shadows.ShadowLooper
import uniffi.aitvaras_viewmodels.SettingControl
import uniffi.aitvaras_viewmodels.SettingRow
import uniffi.aitvaras_viewmodels.SettingScope
import uniffi.aitvaras_viewmodels.SettingSensitivity
import uniffi.aitvaras_viewmodels.SettingsPage

@RunWith(RobolectricTestRunner::class)
class MotionScaleTest {
    private val app = RuntimeEnvironment.getApplication()

    private fun android(scale: Float) {
        val name = Settings.Global.ANIMATOR_DURATION_SCALE
        Settings.Global.putFloat(app.contentResolver, name, scale)
        app.contentResolver.notifyChange(Settings.Global.getUriFor(name), null)
        ShadowLooper.idleMainLooper()
    }

    private fun setting(json: String) = listOf(
        SettingRow(MotionScale.SETTING, "", "", SettingsPage.APPEARANCE, "", SettingScope.THIS_DEVICE, SettingSensitivity.NORMAL, SettingControl.Toggle, json, true),
    )

    @Test
    fun theSettingBringsBackOnlyWhatAndroidTakesOut() {
        val rows = mutableStateOf(emptyList<SettingRow>())
        val motion = MotionScale(app) { rows.value }
        android(0f)
        assertEquals("before the settings are read", 0f, motion.scaleFactor)
        rows.value = setting("true")
        assertEquals(1f, motion.scaleFactor)
        rows.value = setting("false")
        assertEquals(0f, motion.scaleFactor)
        rows.value = setting("garbage")
        assertEquals(0f, motion.scaleFactor)
        // A speed the user chose stays.
        rows.value = setting("true")
        android(0.5f)
        assertEquals(0.5f, motion.scaleFactor)
    }
}
