package app.aitvaras.android.device

import android.content.Context
import java.io.File
import java.io.IOException

/** The program that turns speech into text (voice-and-meetings.md, "Dictation"). */
object SpeechEngine {
    /** What `scripts/dictate-build.sh` builds it for (armv8.2-a+dotprod+fp16), in the words of Linux. Keep them in step. */
    private val NEEDS = setOf("atomics", "asimdrdm", "fphp", "asimdhp", "asimddp")

    /** Null on a phone whose processor can't run it: there is no mic then, and no download for nothing. */
    fun of(context: Context): File? {
        val processor = try {
            File("/proc/cpuinfo").readText()
        } catch (_: IOException) {
            ""
        }
        // Android lets an app run only what came with it as a native library, so it is named like one.
        return File(context.applicationInfo.nativeLibraryDir, "libaitvaras-dictate.so").takeIf { runsOn(processor) }
    }

    /** By what every core can do. A processor that doesn't say so is tried. */
    internal fun runsOn(processor: String): Boolean {
        val cores = processor.lines().filter { it.startsWith("Features") }.map { it.substringAfter(':').trim().split(' ') }
        return cores.all { it.containsAll(NEEDS) }
    }
}
