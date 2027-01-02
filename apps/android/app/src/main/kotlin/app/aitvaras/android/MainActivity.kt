package app.aitvaras.android

import android.content.Intent
import android.os.Bundle
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.createLifecycleAwareWindowRecomposer
import androidx.compose.runtime.snapshotFlow
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import app.aitvaras.android.device.PhoneNotifier
import app.aitvaras.android.session.SavedPick
import app.aitvaras.android.session.SavedPlace
import app.aitvaras.android.session.Session
import app.aitvaras.android.ui.AitvarasTheme
import app.aitvaras.android.ui.Root
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch

// A FragmentActivity, because the system's user check (biometric) needs one.
class MainActivity : FragmentActivity() {
    @OptIn(ExperimentalComposeUiApi::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val app = application as AitvarasApp
        setContent(window.decorView.createLifecycleAwareWindowRecomposer(app.motion, lifecycle)) {
            val dark = when (app.look) {
                Look.Light -> false
                Look.Dark -> true
                Look.System -> isSystemInDarkTheme()
            }
            // The system's own icons over the content follow the app's look, not the phone's.
            DisposableEffect(dark) {
                val clear = android.graphics.Color.TRANSPARENT
                enableEdgeToEdge(SystemBarStyle.auto(clear, clear) { dark }, SystemBarStyle.auto(clear, clear) { dark })
                onDispose {}
            }
            AitvarasTheme(dark) { Root(app.session, app.start, app.crashed, app::readCrash) }
        }
        // Android's question about an update, as soon as the app is in front to show it.
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                snapshotFlow { app.session?.updates?.question }.filterNotNull().collect { app.session?.updates?.takeQuestion()?.let(::startActivity) }
            }
        }
        // Not again after a rotation: the user may have left the chat since.
        if (savedInstanceState == null) openFrom(intent) else app.restore(savedInstanceState.place())
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        val session = (application as AitvarasApp).session ?: return
        val chat = session.chat
        outState.putString(PhoneNotifier.DEVICE, chat?.device?.id)
        outState.putString(PhoneNotifier.CHAT, chat?.id)
        outState.putStringArray(NEW_PICK, session.newPick?.values())
    }

    private fun Bundle.place() =
        SavedPlace(getString(PhoneNotifier.DEVICE), getString(PhoneNotifier.CHAT), SavedPick.of(getStringArray(NEW_PICK)))

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openFrom(intent)
    }

    /** Not for what is typed on the keyboard, which is another window: the fields say that (`typing`). */
    override fun onUserInteraction() {
        super.onUserInteraction()
        // Android also calls this on the way out, such as for the Home gesture.
        if (!inFront) return
        (application as AitvarasApp).session?.userIsHere()
    }

    private var inFront = false

    /** Next to another app only one of them is in front. */
    override fun onTopResumedActivityChanged(isTopResumedActivity: Boolean) {
        super.onTopResumedActivityChanged(isTopResumedActivity)
        inFront = isTopResumedActivity
        val session = (application as AitvarasApp).session ?: return
        if (isTopResumedActivity) seen(session) else session.userLeft()
    }

    private fun seen(session: Session) {
        session.userIsHere()
        // The user may just have allowed notifications.
        session.showNumber()
    }

    override fun onResume() {
        super.onResume()
        val app = application as AitvarasApp
        app.session?.updates?.returned()
        app.session?.dictation?.inFront = true
        // The data opens slower than the screen after a cold start: Android said all this before.
        app.whenOpened = {
            it.dictation.inFront = true
            if (inFront) seen(it)
        }
    }

    override fun onPause() {
        super.onPause()
        val app = application as AitvarasApp
        app.whenOpened = null
        app.session?.dictation?.inFront = false
    }

    /** Off the screen, or the screen is dark: nobody is recorded where they don't see it. */
    override fun onStop() {
        super.onStop()
        (application as AitvarasApp).session?.dictation?.stop()
    }

    private fun openFrom(intent: Intent) {
        if (intent.getBooleanExtra(PhoneNotifier.ACTIVITY, false)) return (application as AitvarasApp).openActivity()
        val device = intent.getStringExtra(PhoneNotifier.DEVICE) ?: return
        intent.getStringExtra(PhoneNotifier.FILE)?.let { return (application as AitvarasApp).openFile(device, it) }
        val chat = intent.getStringExtra(PhoneNotifier.CHAT) ?: return
        (application as AitvarasApp).open(device, chat)
    }

    private companion object {
        const val NEW_PICK = "newPick"
    }
}
