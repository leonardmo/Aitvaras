package app.aitvaras.android.device

import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.SystemClock
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread
import kotlin.math.log10
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** Where dictation gets its sound. Tests bring their own: nothing in a test ever records. */
interface Microphone {
    /**
     * Returns once it listens. [sound] gets 16-bit little-endian samples, one channel, 16,000 a second, with how loud
     * each twentieth of a second was (0 to 1). [ended] is called at most once, when it stops by itself. Both on a
     * thread of the microphone's own. Throws [MicrophoneException].
     */
    suspend fun start(sound: (ByteArray, List<Float>) -> Unit, ended: (MicrophoneProblem) -> Unit)

    /** Once it returns, neither is called again. */
    suspend fun stop()
}

/** For a session without one, as in most tests. */
object NoMicrophone : Microphone {
    override suspend fun start(sound: (ByteArray, List<Float>) -> Unit, ended: (MicrophoneProblem) -> Unit) = throw MicrophoneException(MicrophoneProblem.Missing)
    override suspend fun stop() = Unit
}

enum class MicrophoneProblem {
    NotAllowed, Missing,

    /** It listens, but nothing comes. */
    Silent,

    /** Another app had it before anything was heard. */
    Busy,

    /** Something else took it meanwhile, such as a call. */
    Taken,
}

class MicrophoneException(val problem: MicrophoneProblem) : Exception(problem.name)

/** A phone's microphone as Android gives it out. */
interface SoundInput {
    /** The samples that are there, at most as many as fit; 0 when none are yet, less when it is broken. Never waits. */
    fun read(into: ShortArray): Int

    /** Android gives the sound to another app and only silence to this one. */
    val isSilenced: Boolean

    /** Another app records, or there is a call. */
    val othersListen: Boolean
    fun close()
}

/** What the phone hears, through [open], which throws [MicrophoneException]. */
class PhoneMicrophone(private val clock: () -> Long = SystemClock::elapsedRealtime, private val open: () -> SoundInput) : Microphone {
    constructor(context: Context) : this(open = { AndroidInput(context) })

    @Volatile private var listening: Listening? = null

    override suspend fun start(sound: (ByteArray, List<Float>) -> Unit, ended: (MicrophoneProblem) -> Unit) {
        listening = withContext(Dispatchers.IO) { Listening(open(), sound, ended) }
    }

    override suspend fun stop() {
        val ending = listening ?: return
        listening = null
        // The end of the last word is still on its way when the user stops.
        withContext(NonCancellable + Dispatchers.IO) {
            if (ending.runs) delay(TAIL_MS)
            ending.end()
        }
    }

    private inner class Listening(private var input: SoundInput, private val sound: (ByteArray, List<Float>) -> Unit, private val ended: (MicrophoneProblem) -> Unit) {
        @Volatile private var goesOn = true
        private val reader = thread(name = "aitvaras-microphone") { listen() }
        val runs get() = reader.isAlive

        fun end() {
            goesOn = false
            reader.join()
        }

        private fun listen() {
            val problem = try {
                hear()
            } catch (error: MicrophoneException) {
                error.problem
            } catch (_: Exception) {
                // Never the app's end: what was said is with the core.
                MicrophoneProblem.Missing
            } finally {
                input.close()
            }
            if (problem != null && goesOn) ended(problem)
        }

        /** Why it stopped by itself; null when the user stopped it. */
        private fun hear(): MicrophoneProblem? {
            val buffer = ShortArray(BAR)
            var filled = 0
            var heard = false
            var triedAgain = false
            var last = clock()
            var looked = 0L
            while (goesOn) {
                val now = clock()
                if (now - looked >= LOOKS_EVERY_MS) {
                    looked = now
                    if (input.isSilenced) {
                        if (heard) return MicrophoneProblem.Taken
                        if (input.othersListen) return MicrophoneProblem.Busy
                    }
                }
                val part = ShortArray(BAR - filled)
                val read = input.read(part)
                // A microphone that is switched off delivers exact zeros; a real one always hisses a little.
                if (read > 0 && (heard || (0 until read).any { part[it] != 0.toShort() })) {
                    heard = true
                    triedAgain = false
                    last = now
                    part.copyInto(buffer, filled, 0, read)
                    filled += read
                    if (filled == BAR) {
                        deliver(buffer, filled)
                        filled = 0
                    }
                } else if (read < 0 || now - last >= PATIENCE_MS) {
                    if (triedAgain) return MicrophoneProblem.Silent
                    // As when headphones came or went, or the phone's sound service began anew.
                    triedAgain = true
                    input.close()
                    input = open()
                    last = clock()
                } else if (read == 0) Thread.sleep(WAITS_MS)
            }
            if (filled > 0) deliver(buffer, filled)
            return null
        }

        private fun deliver(samples: ShortArray, count: Int) {
            val bytes = ByteBuffer.allocate(count * 2).order(ByteOrder.LITTLE_ENDIAN)
            for (at in 0 until count) bytes.putShort(samples[at])
            sound(bytes.array(), listOf(level(samples, count)))
        }
    }

    companion object {
        const val RATE = 16_000

        /** Samples a bar of the sound wave stands for. */
        const val BAR = 800

        /** With nothing by then it is started once more, then given up. */
        const val PATIENCE_MS = 2_000L
        private const val TAIL_MS = 150L
        private const val LOOKS_EVERY_MS = 250L
        private const val WAITS_MS = 10L

        /** How loud it is, on a scale the ear knows: 0 is a quiet room (-50 dB), 1 a loud voice (-10 dB). */
        fun level(samples: ShortArray, count: Int = samples.size): Float {
            if (count == 0) return 0f
            var sum = 0.0
            for (at in 0 until count) sum += (samples[at] / 32768.0).let { it * it }
            return ((10 * log10((sum / count).coerceAtLeast(1e-10)) + 50) / 40).coerceIn(0.0, 1.0).toFloat()
        }
    }
}

/** Android's recorder. It gives the rate the speech model wants on every phone, so nothing is converted here. */
private class AndroidInput(context: Context) : SoundInput {
    private val sounds = context.getSystemService(AudioManager::class.java)
    private val recorder: AudioRecord

    init {
        if (!context.packageManager.hasSystemFeature(PackageManager.FEATURE_MICROPHONE)) throw MicrophoneException(MicrophoneProblem.Missing)
        recorder = opened()
        try {
            recorder.startRecording()
        } catch (_: IllegalStateException) {
            // Said below.
        }
        if (recorder.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
            val problem = if (othersListen) MicrophoneProblem.Busy else MicrophoneProblem.Missing
            recorder.release()
            throw MicrophoneException(problem)
        }
    }

    // The user was asked just before; without the permission it throws, which is said.
    @SuppressLint("MissingPermission")
    private fun opened(): AudioRecord {
        val format = AudioFormat.Builder().setSampleRate(PhoneMicrophone.RATE).setChannelMask(AudioFormat.CHANNEL_IN_MONO).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()
        try {
            // Room for two seconds, should the phone be busy.
            return AudioRecord.Builder().setAudioSource(MediaRecorder.AudioSource.VOICE_RECOGNITION).setAudioFormat(format).setBufferSizeInBytes(4 * PhoneMicrophone.RATE).build()
        } catch (_: SecurityException) {
            throw MicrophoneException(MicrophoneProblem.NotAllowed)
        } catch (_: RuntimeException) {
            throw MicrophoneException(MicrophoneProblem.Missing)
        }
    }

    override fun read(into: ShortArray) = recorder.read(into, 0, into.size, AudioRecord.READ_NON_BLOCKING)

    override val isSilenced get() = recorder.activeRecordingConfiguration?.isClientSilenced == true

    override val othersListen
        get() = sounds.mode == AudioManager.MODE_IN_CALL || sounds.mode == AudioManager.MODE_IN_COMMUNICATION ||
            sounds.activeRecordingConfigurations.any { it.clientAudioSessionId != recorder.audioSessionId }

    override fun close() {
        try {
            recorder.stop()
        } catch (_: IllegalStateException) {
            // It never began.
        }
        recorder.release()
    }
}
