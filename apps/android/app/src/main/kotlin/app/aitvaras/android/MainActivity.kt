package app.aitvaras.android

import android.content.Intent
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.fragment.app.FragmentActivity
import app.aitvaras.android.device.PhoneNotifier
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
        // Not again after a rotation: the user may have left the chat since.
        if (savedInstanceState == null) openFrom(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openFrom(intent)
    }

    private fun openFrom(intent: Intent) {
        val device = intent.getStringExtra(PhoneNotifier.DEVICE) ?: return
        val chat = intent.getStringExtra(PhoneNotifier.CHAT) ?: return
        (application as AitvarasApp).open(device, chat)
    }
}
