package app.aitvaras.android

import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.fragment.app.FragmentActivity
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.Root

// A FragmentActivity, because the system's user check (biometric) needs one.
class MainActivity : FragmentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val app = application as AitvarasApp
        setContent {
            AitvarasTheme { Root(app.session, app.problem) }
        }
    }
}
