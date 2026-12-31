package app.aitvaras.android

import app.aitvaras.android.device.MicrophoneException
import app.aitvaras.android.device.MicrophoneProblem
import app.aitvaras.android.device.PhoneMicrophone
import app.aitvaras.android.device.SoundInput
import app.aitvaras.android.device.SpeechEngine
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Collections
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.math.PI
import kotlin.math.sin
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * What the phone's microphone makes of what Android gives it. Nothing records here: Android's part is [SoundInput].
 * The time is a real clock's, passed on by hand where a test waits.
 */
class MicrophoneTest {
    /** Gives out [sounds], a part with every read, then what [after] says. */
    private class Input(vararg sounds: ShortArray, private val after: Int = 0, val silence: Boolean = false) : SoundInput {
        private val parts = ArrayDeque(sounds.toList())
        @Volatile override var isSilenced = false
        @Volatile override var othersListen = false
        @Volatile var closed = 0
        override fun read(into: ShortArray): Int {
            val part = parts.removeFirstOrNull() ?: return if (silence) into.size.also { into.fill(0) } else after
            val count = minOf(part.size, into.size)
            part.copyInto(into, 0, 0, count)
            if (count < part.size) parts.addFirst(part.copyOfRange(count, part.size))
            return count
        }
        override fun close() { closed++ }
    }

    private val sound: MutableList<ByteArray> = Collections.synchronizedList(mutableListOf())
    private val levels: MutableList<Float> = Collections.synchronizedList(mutableListOf())
    private val problem = CompletableFuture<MicrophoneProblem>()

    /** A clock that runs far ahead, so that nothing here waits for seconds. */
    @Volatile private var ahead = 0L
    private val clock = { System.nanoTime() / 1_000_000 + ahead }

    private fun listen(vararg inputs: Input): PhoneMicrophone {
        val left = ArrayDeque(inputs.toList())
        val microphone = PhoneMicrophone(clock) { left.removeFirstOrNull() ?: throw MicrophoneException(MicrophoneProblem.Missing) }
        runBlocking { microphone.start({ bytes, loud -> sound += bytes; levels += loud }) { problem.complete(it) } }
        return microphone
    }

    private fun until(what: String, holds: () -> Boolean) {
        val end = System.nanoTime() + 5_000_000_000
        while (!holds() && System.nanoTime() < end) Thread.sleep(2)
        assertTrue(what, holds())
    }

    private fun ends() = problem.get(5, TimeUnit.SECONDS)
    private fun tone(count: Int, loud: Double = 0.5) = ShortArray(count) { (32767 * loud * sin(2 * PI * 440 * it / 16_000)).toInt().toShort() }

    @Test
    fun soundComesInWholeBarsAndItsEndIsNotLost() {
        val said = tone(2000)
        val input = Input(said.copyOf(300), said.copyOfRange(300, 2000))
        val microphone = listen(input)
        until("two bars") { sound.size == 2 }
        runBlocking { microphone.stop() }
        assertEquals(listOf(1600, 1600, 800), sound.map { it.size })
        val all = ByteBuffer.wrap(sound.reduce { a, b -> a + b }).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
        assertEquals(said.toList(), List(all.remaining()) { all.get(it) })
        assertEquals(3, levels.size)
        assertEquals(1, input.closed)
        assertFalse(problem.isDone)
    }

    /** What a headset does as it connects. */
    @Test
    fun zerosBeforeTheFirstSoundAreNotSound() {
        listen(Input(ShortArray(4000), tone(800)))
        until("one bar") { sound.size == 1 }
        assertTrue(levels.single() > 0.9f)
    }

    /** Muted by the phone's own switch, or broken: once more, then it says so. */
    @Test
    fun aMicrophoneWithoutSoundIsStartedOnceMore() {
        val first = Input(silence = true)
        val second = Input()
        listen(first, second)
        Thread.sleep(50)
        assertFalse("not at once", problem.isDone)
        ahead += 2_000
        until("the second start") { first.closed == 1 }
        Thread.sleep(50)
        assertFalse(problem.isDone)
        ahead += 2_000
        assertEquals(MicrophoneProblem.Silent, ends())
        until("both are closed") { second.closed == 1 }
        assertEquals(0, sound.size)
    }

    @Test
    fun aBrokenInputGoesOnWithANewOne() {
        listen(Input(tone(800), after = -6), Input(tone(1600)))
        until("both") { sound.size == 3 }
        assertFalse(problem.isDone)
    }

    /** The headset went, and there is no other microphone. */
    @Test
    fun anInputThatDoesNotComeBackIsSaid() {
        listen(Input(tone(800), after = -6))
        assertEquals(MicrophoneProblem.Missing, ends())
        assertEquals(1, sound.size)
    }

    /** A call is answered: Android gives this app silence from now on. */
    @Test
    fun aCallTakesTheMicrophone() {
        val input = Input(tone(800), silence = true)
        listen(input)
        until("one bar") { sound.isNotEmpty() }
        input.isSilenced = true
        ahead += 250
        assertEquals(MicrophoneProblem.Taken, ends())
    }

    /** Another app had it already. */
    @Test
    fun aMicrophoneAnotherAppHasIsBusy() {
        val input = Input(silence = true).apply {
            isSilenced = true
            othersListen = true
        }
        listen(input)
        assertEquals(MicrophoneProblem.Busy, ends())
    }

    /** The phone's own switch for the microphone silences it, and nobody else has it. */
    @Test
    fun aSwitchedOffMicrophoneIsSilentNotBusy() {
        val inputs = List(2) { Input(silence = true).apply { isSilenced = true } }
        listen(*inputs.toTypedArray())
        Thread.sleep(50)
        ahead += 2_000
        until("the second start") { inputs[0].closed == 1 }
        Thread.sleep(50)
        ahead += 2_000
        assertEquals(MicrophoneProblem.Silent, ends())
    }

    @Test
    fun noMicrophoneIsSaidAtOnce() {
        val microphone = PhoneMicrophone(clock) { throw MicrophoneException(MicrophoneProblem.Missing) }
        assertThrows(MicrophoneException::class.java) { runBlocking { microphone.start({ _, _ -> }) {} } }
        // It never started, and stopping it is nothing.
        runBlocking { microphone.stop() }
    }

    @Test
    fun theLevelIsWhatTheEarHears() {
        assertEquals(0f, PhoneMicrophone.level(ShortArray(800)))
        assertEquals(0f, PhoneMicrophone.level(ShortArray(0)))
        assertEquals(1f, PhoneMicrophone.level(tone(800, 1.0)))
        // A sine at a tenth is at -23 dB.
        assertEquals(0.675f, PhoneMicrophone.level(tone(800, 0.1)), 0.02f)
    }

    /** The engine would die at its first sum there, after a download of 669 MB. */
    @Test
    fun anOldProcessorHasNoEngine() {
        fun core(features: String) = "processor\t: 0\nFeatures\t: $features\nCPU part\t: 0xd05\n\n"
        val old = core("fp asimd evtstrm aes pmull sha1 sha2 crc32 cpuid")
        val new = core("fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm lrcpc dcpop asimddp")
        assertTrue(SpeechEngine.runsOn(new + new))
        assertFalse(SpeechEngine.runsOn(old))
        assertEquals("libaitvaras-dictate.so", SpeechEngine.of("/lib", new)?.name)
        assertNull(SpeechEngine.of("/lib", old))
        assertFalse("every core may run it", SpeechEngine.runsOn(new + old))
        assertTrue("it is tried", SpeechEngine.runsOn(""))
    }
}
