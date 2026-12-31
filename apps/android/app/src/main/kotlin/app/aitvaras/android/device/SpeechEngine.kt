package app.aitvaras.android.device

import java.io.File
import java.io.IOException

/** The program that turns speech into text (voice-and-meetings.md, "Dictation"). */
object SpeechEngine {
    /** What `scripts/dictate-build.sh` builds it for (armv8.2-a+dotprod+fp16), in the words of Linux. Keep them in step. */
    private val NEEDS = setOf("atomics", "asimdrdm", "fphp", "asimdhp", "asimddp")

    /** In the folder Android unpacked [libraries] to. Null on a phone whose processor can't run it: there is no mic then, and no download for nothing. */
    fun of(libraries: String, processor: String = thisProcessor()): File? =
        // Android lets an app run only what came with it as a native library, so it is named like one.
        File(libraries, "libaitvaras-dictate.so").takeIf { runsOn(processor) }

    private fun thisProcessor() = try {
        File("/proc/cpuinfo").readText()
    } catch (_: IOException) {
        ""
    }

    /** By what every core can do. A processor that doesn't say so is tried. */
    internal fun runsOn(processor: String): Boolean {
        val cores = processor.lines().filter { it.startsWith("Features") }.map { it.substringAfter(':').trim().split(' ') }
        return cores.all { it.containsAll(NEEDS) }
    }
}
