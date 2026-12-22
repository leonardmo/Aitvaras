package app.aitvaras.android.session

import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener

/** Settings travel as JSON; these read and write the kinds a phone shows. */
object SettingValues {
    fun string(json: String): String? = parse(json) as? String

    fun bool(json: String): Boolean? = parse(json) as? Boolean

    fun quoted(value: String): String = JSONObject.quote(value)

    /** How a choice reads. */
    fun title(choice: String) = when (choice) {
        "claude" -> "Claude Code"
        "fullAccess" -> "Full access"
        "system" -> "Match system"
        else -> choice.replaceFirstChar { it.uppercase() }
    }

    private fun parse(json: String): Any? = try {
        if (json.isEmpty()) null else JSONTokener(json).nextValue()
    } catch (_: JSONException) {
        null
    }
}
