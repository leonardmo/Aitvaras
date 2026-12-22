package app.aitvaras.android.device

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import kotlinx.coroutines.CompletableDeferred

/**
 * Android 17 lets an app reach devices on the local network only with the
 * user's permission. Without it every packet to them fails, and they look
 * offline. Older versions need nothing.
 */
fun Context.localNetworkAllowed(): Boolean =
    Build.VERSION.SDK_INT < Build.VERSION_CODES.CINNAMON_BUN ||
        checkSelfPermission(Manifest.permission.ACCESS_LOCAL_NETWORK) == PackageManager.PERMISSION_GRANTED

/** Asks for the local network when it isn't allowed yet. True when it is allowed afterwards. */
suspend fun ComponentActivity.askForLocalNetwork(): Boolean {
    if (localNetworkAllowed()) return true
    val answer = CompletableDeferred<Boolean>()
    val launcher = activityResultRegistry.register("local-network", ActivityResultContracts.RequestPermission()) { answer.complete(it) }
    try {
        launcher.launch(Manifest.permission.ACCESS_LOCAL_NETWORK)
        return answer.await()
    } finally {
        launcher.unregister()
    }
}

/** Android asks only so often; after that the switch is in the app's system settings. */
suspend fun ComponentActivity.allowLocalNetworkOrOpenSettings() {
    if (askForLocalNetwork() || shouldShowRequestPermissionRationale(Manifest.permission.ACCESS_LOCAL_NETWORK)) return
    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
}
