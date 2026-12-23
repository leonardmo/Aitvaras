package app.aitvaras.android.device

import android.content.pm.PackageManager
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import kotlinx.coroutines.CompletableDeferred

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
