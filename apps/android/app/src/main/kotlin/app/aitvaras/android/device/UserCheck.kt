package app.aitvaras.android.device

import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine

sealed interface UserCheckResult {
    data object Confirmed : UserCheckResult

    /** The user closed the question: nothing to explain. */
    data object Cancelled : UserCheckResult

    data class Failed(val why: String) : UserCheckResult
}

/**
 * The system's check that it's the user who says yes: fingerprint, face or
 * the screen lock. Asked before this phone pairs and before it lets a device
 * in (devices-and-sync.md, "Adding a device"); an earlier answer never counts.
 */
suspend fun FragmentActivity.confirmUser(title: String): UserCheckResult {
    val allowed = BIOMETRIC_STRONG or DEVICE_CREDENTIAL
    if (BiometricManager.from(this).canAuthenticate(allowed) != BiometricManager.BIOMETRIC_SUCCESS) {
        return UserCheckResult.Failed("Set a screen lock on this phone first. Aitvaras asks for it before it adds a device.")
    }
    return suspendCancellableCoroutine { continuation ->
        fun answer(result: UserCheckResult) {
            if (continuation.isActive) continuation.resume(result)
        }
        val prompt = BiometricPrompt(
            this,
            ContextCompat.getMainExecutor(this),
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) =
                    answer(UserCheckResult.Confirmed)

                override fun onAuthenticationError(code: Int, message: CharSequence) = answer(
                    when (code) {
                        BiometricPrompt.ERROR_USER_CANCELED, BiometricPrompt.ERROR_CANCELED,
                        BiometricPrompt.ERROR_NEGATIVE_BUTTON,
                        -> UserCheckResult.Cancelled
                        else -> UserCheckResult.Failed("That wasn't confirmed, so nothing changed. $message")
                    },
                )
            },
        )
        prompt.authenticate(BiometricPrompt.PromptInfo.Builder().setTitle(title).setAllowedAuthenticators(allowed).build())
        continuation.invokeOnCancellation { prompt.cancelAuthentication() }
    }
}
