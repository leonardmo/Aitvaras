package app.aitvaras.android.device

import android.content.pm.PackageManager
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async

/**
 * Like [ask], also when this screen goes away under the question, as when the phone's language changes: then it says what
 * holds now instead of waiting for an answer that never comes.
 */
suspend fun ComponentActivity.askWhileShown(permission: String): Boolean {
    val question = lifecycleScope.async { ask(permission) }
    question.join()
    return checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
}

/** Asks for one permission when it isn't granted yet. True when it is afterwards. */
suspend fun ComponentActivity.ask(permission: String): Boolean {
    if (checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED) return true
    val answer = CompletableDeferred<Boolean>()
    val launcher = activityResultRegistry.register("ask $permission", ActivityResultContracts.RequestPermission()) { answer.complete(it) }
    try {
        launcher.launch(permission)
        return answer.await()
    } finally {
        launcher.unregister()
    }
}
