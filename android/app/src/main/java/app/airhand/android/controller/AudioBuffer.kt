package app.airhand.android.controller

import kotlin.math.floor
import kotlin.math.min
import kotlin.math.roundToInt

class AudioBuffer(private val rate: Int = 48_000) {
    data class Clock(val hostUs: Long, val appliedMs: Double)
    private data class Anchor(val pos: Long, val hostUs: Long)
    private val perMs = rate / 1000.0
    private val capacity = rate * 2
    private val samples = ShortArray(capacity * 2)
    private val anchors = ArrayDeque<Anchor>()
    private var written = 0L
    private var read = 0.0
    private var playing = false
    private var starved = false
    private var rebuffer = false
    private var target = 60 * perMs
    private var extra = 0.0
    private var average = 0.0
    private var low = Double.POSITIVE_INFINITY
    private var calm = 0.0
    private var windowLeft = rate * 2
    private var fade = 0
    private val fadeFrames = (rate * 0.003).roundToInt().coerceAtLeast(1)
    private var lateBase = Double.NaN
    private var lateAt = 0.0
    private var lateNow = 0.0
    private val lateWindows = DoubleArray(LATE_WINDOWS)
    private var lateIndex = 0

    val bufferedMs: Double get() = (written - read).coerceAtLeast(0.0) / perMs
    val targetMs: Double get() = target / perMs
    var underruns = 0
        private set
    var skips = 0
        private set
    private val goal: Double get() = target + extra

    fun setExtraDelay(ms: Int) {
        val next = ms.coerceIn(0, 300) * perMs
        if (playing && next - extra > 60 * perMs) rebuffer = true
        extra = next
    }

    fun push(pcm: ShortArray, count: Int, start: Boolean, hostUs: Long, arrivedMs: Double? = null) {
        if (count < 2) return
        if (starved) {
            starved = false
            if (!start) {
                target = min(MAX_TARGET_MS * perMs, target + 20 * perMs)
                underruns++
                calm = 0.0
            }
        }
        if (arrivedMs != null) measure(arrivedMs, hostUs / 1000.0)
        val offset = (count / 2 - (capacity - 2)).coerceAtLeast(0)
        val frames = count / 2 - offset
        if (written + frames - read > capacity - 2) {
            read = (written + frames - (capacity - 2)).toDouble()
            fade = 0
        }
        anchors.addLast(Anchor(written, hostUs + (offset * 1_000_000L / rate)))
        // 交错立体声整块写入，跨过环形缓冲末尾时才需要第二次复制。
        val dst = (written % capacity).toInt() * 2
        val first = min(frames * 2, samples.size - dst)
        pcm.copyInto(samples, dst, offset * 2, offset * 2 + first)
        if (first < frames * 2) pcm.copyInto(samples, 0, offset * 2 + first, (offset + frames) * 2)
        written += frames
        pruneAnchors()
    }

    fun pull(out: ShortArray, finishBurst: Boolean = false): Clock? {
        out.fill(0)
        if (!playing) {
            if (written <= read || (written - read < goal && !finishBurst)) return null
            playing = true
            fade = 0
            average = written - read
        }
        if (written - read > goal + 150 * perMs) {
            read = written - goal
            average = goal
            fade = 0
            skips++
        }
        pruneAnchors()
        val anchor = anchors.firstOrNull()?.takeIf { it.pos <= read }
        val clock = if (anchor != null && !rebuffer) Clock(
            anchor.hostUs + ((read - anchor.pos) * 1_000_000 / rate).toLong(),
            min(extra, (average - target).coerceAtLeast(0.0)) / perMs,
        ) else null
        low = min(low, written - read)
        average += (written - read - average) * 0.02
        val errorMs = (average - goal) / perMs
        val adjustment = when {
            errorMs > 10 -> min(0.02, (errorMs - 10) / 2000)
            errorMs < -10 -> -min(0.01, (-errorMs - 10) / 2000)
            else -> 0.0
        }
        val step = if (finishBurst) 1.0 else 1 + adjustment
        val frames = out.size / 2
        var i = 0
        // 正常速率且对齐到整数采样时不需要插值。非尾包和下面一样留一个采样给下一块。
        if (step == 1.0 && !rebuffer && fade >= fadeFrames && read == floor(read) &&
            written - read >= frames + (if (finishBurst) 0 else 1)
        ) {
            val src = (read.toLong() % capacity).toInt() * 2
            val first = min(frames * 2, samples.size - src)
            samples.copyInto(out, 0, src, src + first)
            if (first < frames * 2) samples.copyInto(out, first, 0, frames * 2 - first)
            read += frames
            i = frames
        }
        while (i < frames) {
            val pos = floor(read).toLong()
            if (pos >= written || (pos + 1 >= written && !finishBurst)) break
            val fraction = read - pos
            val a = (pos % capacity).toInt() * 2
            val b = if (pos + 1 >= written) a else if (a + 2 == samples.size) 0 else a + 2
            var gain = if (fade < fadeFrames) fade++.toDouble() / fadeFrames else 1.0
            if (rebuffer) gain *= 1 - i.toDouble() / frames
            for (channel in 0..1) {
                val value = samples[a + channel] + (samples[b + channel] - samples[a + channel]) * fraction
                out[i * 2 + channel] = (value * gain).roundToInt().coerceIn(-32768, 32767).toShort()
            }
            read = min(written.toDouble(), read + step)
            i++
        }
        if (i < frames) {
            playing = false
            starved = !rebuffer
        }
        if (rebuffer) {
            rebuffer = false
            playing = false
        }
        calm += i * step
        windowLeft -= frames
        if (windowLeft <= 0) {
            windowLeft = rate * 2
            val floor = (recentLate() + LATE_MARGIN_MS).coerceIn(MIN_TARGET_MS, MAX_TARGET_MS) * perMs
            lateWindows[lateIndex] = lateNow
            lateIndex = (lateIndex + 1) % LATE_WINDOWS
            lateNow = 0.0
            if (playing && calm >= rate * 20 && low > 25 * perMs + extra && target > floor) target = (target - 5 * perMs).coerceAtLeast(floor)
            low = Double.POSITIVE_INFINITY
        }
        return clock.takeIf { i > 0 }
    }

    private fun recentLate(): Double = lateWindows.fold(lateNow) { a, b -> maxOf(a, b) }

    private fun measure(nowMs: Double, hostMs: Double) {
        val delay = nowMs - hostMs
        if (!lateBase.isNaN()) lateBase += (nowMs - lateAt).coerceAtLeast(0.0) * BASE_LEAK_MS_PER_S / 1000
        lateAt = nowMs
        if (lateBase.isNaN() || delay < lateBase) {
            lateBase = delay
            return
        }
        val late = delay - lateBase
        if (late > MAX_LATE_MS) {
            lateBase = delay
            return
        }
        lateNow = maxOf(lateNow, late)
        target = maxOf(target, min(MAX_TARGET_MS, late + LATE_MARGIN_MS) * perMs)
    }

    private companion object {
        const val MIN_TARGET_MS = 40.0
        const val MAX_TARGET_MS = 400.0
        const val LATE_MARGIN_MS = 30.0
        const val MAX_LATE_MS = 250.0
        const val BASE_LEAK_MS_PER_S = 10.0
        const val LATE_WINDOWS = 30
    }

    private fun pruneAnchors() {
        while (anchors.size > 1 && (anchors[1].pos <= read || anchors.size > 256)) anchors.removeFirst()
    }
}

internal fun writeAudioFully(samples: ShortArray, active: () -> Boolean, write: (Int, Int) -> Int): Int {
    var offset = 0
    while (offset < samples.size && active()) {
        val n = write(offset, samples.size - offset)
        check(n >= 0) { "AudioTrack.write: $n" }
        check(n <= samples.size - offset && n % 2 == 0) { "invalid AudioTrack write size: $n" }
        if (n == 0) {
            Thread.sleep(1)
        } else {
            offset += n
        }
    }
    return offset / 2
}
