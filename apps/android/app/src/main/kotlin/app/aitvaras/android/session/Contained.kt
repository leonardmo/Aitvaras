package app.aitvaras.android.session

import android.util.Log
import kotlinx.coroutines.CoroutineExceptionHandler

/** What the core says of an error of its own (launch-and-notices.md). */
const val SOMETHING_WENT_WRONG = "Something went wrong inside Aitvaras, so this wasn't finished."

/** The kind of an error and where in Aitvaras it happened. Never its text, which may quote a chat. */
fun Throwable.place(): String {
    val own = stackTrace.firstOrNull { it.className.startsWith("app.aitvaras.") }
    return javaClass.name + if (own == null) "" else " at ${own.fileName}:${own.lineNumber}"
}

/**
 * Keeps an error in the app's own background work from ending the app. One
 * that says the process itself is broken (no memory, say) still does.
 */
fun contained(tell: (String) -> Unit) = CoroutineExceptionHandler { _, error ->
    if (error !is Exception) throw error
    Log.e("Aitvaras", "contained: ${error.place()}")
    tell(SOMETHING_WENT_WRONG)
}
