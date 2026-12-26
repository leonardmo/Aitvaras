package app.aitvaras.android.ui

import android.content.Context
import android.database.ContentObserver
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.MotionDurationScale
import app.aitvaras.android.session.SettingValues
import uniffi.aitvaras_viewmodels.SettingRow

/**
 * How long the app's animations take: what Android says, except that "Always play animations" brings back those it
 * takes out (motion/README.md, "Reduce Motion"). Compose reads it on every frame, so both take effect at once.
 */
class MotionScale(context: Context, settings: () -> List<SettingRow>) : MotionDurationScale {
    private val resolver = context.contentResolver
    private var system by mutableFloatStateOf(read())
    private val always by derivedStateOf { settings().firstOrNull { it.id == SETTING }?.let { SettingValues.bool(it.valueJson) } == true }

    override val scaleFactor: Float get() = if (system == 0f && always) 1f else system

    init {
        resolver.registerContentObserver(Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE), false, object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                system = read()
            }
        })
    }

    private fun read() = Settings.Global.getFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)

    companion object {
        const val SETTING = "appearance.alwaysAnimate"
    }
}
