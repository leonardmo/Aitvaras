package app.aitvaras.android.session

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener

/** Settings travel as JSON; these read and write the kinds a phone shows. */
object SettingValues {
    fun string(json: String): String? = parse(json) as? String

    fun bool(json: String): Boolean? = parse(json) as? Boolean

    /** A list of texts; empty when it is anything else. */
    fun strings(json: String): List<String> = (parse(json) as? JSONArray)?.let { list -> (0 until list.length()).mapNotNull { list.opt(it) as? String } }.orEmpty()

    fun quoted(value: String): String = JSONObject.quote(value)

    fun array(values: List<String>): String = JSONArray(values).toString()

    /** How a choice reads. */
    fun title(choice: String) = when (choice) {
        "claude" -> "Claude Code"
        "pi" -> "Local models"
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
