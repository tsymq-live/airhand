package app.airhand.android.controller

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import android.view.PixelCopy
import android.view.Surface
import androidx.core.graphics.createBitmap
import app.airhand.android.core.Codec
import app.airhand.android.core.DecoderStats
import java.nio.ByteBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * 会话线程借给 JNI 填充，解码线程用完再还。按需分配，合计不超过 1 MiB；
 * 音画同步积压、单帧过大时回退到精确长度的数组，不阻塞收包或扩大缓存。
 */
internal class VideoBuffers {
    private val free = ArrayDeque<ByteArray>()
    private var allocated = 0

    @Synchronized
    fun borrow(): ByteArray? {
        free.removeLastOrNull()?.let { return it }
        if (allocated >= 16) return null
        allocated++
        return ByteArray(64 * 1024)
    }

    @Synchronized
    fun recycle(data: ByteArray) {
        free.addLast(data)
    }
}

class VideoPacket internal constructor(
    private val header: Media.Video,
    val data: ByteArray,
    size: Int,
    private var owner: VideoBuffers?,
    private var acknowledge: ((Int, Int) -> Unit)?,
) {
    val key get() = header.key
    val codec get() = header.codec
    val width get() = header.width
    val height get() = header.height
    val ptsUs get() = header.captureUs
    val offset = Media.payload(data, size)
    val length = size - offset
    var decodeDeadlineNs = 0L

    fun ack() {
        val send = acknowledge ?: return
        acknowledge = null
        send(header.stream, header.seq)
    }

    /** 音画同步时入队就 ACK，但直到复制进 MediaCodec 或丢弃这一帧才能复用数组。 */
    fun finish(confirm: Boolean = true) {
        owner?.recycle(data)
        owner = null
        if (confirm) ack() else acknowledge = null
    }
}

/** 只管理尚未送进解码器的帧。丢了增量帧就不能再接着解，必须从关键帧恢复。 */
internal class VideoQueue(private val maxBytes: Int = 32 * 1024 * 1024) {
    private val frames = ArrayDeque<VideoPacket>()
    private var bytes = 0L
    val size get() = frames.size
    var needKey = true
        private set

    fun first() = frames.first()

    fun removeFirst() = frames.removeFirst().also { bytes -= it.length }

    fun clear(confirm: Boolean = true) {
        while (frames.isNotEmpty()) removeFirst().finish(confirm)
        needKey = true
    }

    /** false：已确认并丢弃，需补关键帧。保留原解码器及其已经收到的帧。 */
    fun offer(p: VideoPacket, synced: Boolean): Boolean {
        if (needKey && !p.key) {
            p.finish()
            return false
        }
        val limit = if (synced) MAX_SYNC_PENDING else MAX_PENDING
        fun full() = frames.size >= limit || bytes + p.length > maxBytes
        if (needKey || full()) {
            // 积压中已有更新的关键帧时，直接跳到那里，保留其后的完整参考链。
            val skip = if (p.key) frames.size else frames.indexOfLast { it.key }
            if (skip > 0) repeat(skip) { removeFirst().finish() }
            if (full()) {
                // 旧队列仍可解（可能连第一帧都还没送进去），等输入槽时不要把它一起扔掉。
                // ACK 是累积的；先按序确认这些帧，数组仍留到送入或丢弃时再还。
                frames.forEach { it.ack() }
                needKey = true
                p.finish()
                return false
            }
        }
        needKey = false
        frames.addLast(p)
        bytes += p.length
        if (synced) p.ack()
        return true
    }

    private companion object {
        const val MAX_PENDING = 12
        const val MAX_SYNC_PENDING = 120
    }
}

/** PTS 只用来估算耗时。硬解可能跳帧或改写时间戳，没匹配上的记录淘汰即可，不能占住输入槽。 */
internal class DecodeTimes : LinkedHashMap<Long, Long>() {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Long, Long>?) = size > 32
}

class VideoDecoder(
    private val sync: AvSync,
    private val requestKeyframe: () -> Unit,
    private val onError: (Codec, String) -> Unit,
    private val rejected: (Codec) -> Boolean = { false },
    private val onTooLarge: (Codec, Int, Int) -> Unit = { _, _, _ -> },
    private val onStats: (DecoderStats?) -> Unit = {},
) {
    private val thread = HandlerThread("airhand-decode").apply { start() }
    private val handler = Handler(thread.looper)

    private var surface: Surface? = null
    private var codec: MediaCodec? = null
    private var config: Triple<Codec, Int, Int>? = null
    private var currentCodec: Codec? = null
    private var decodedForCodec = 0
    private var usingLowLatency = false
    private val skipLowLatency = HashSet<Codec>()

    /** 已交给 Surface 的帧数。只在解码线程递增，电视按需读取，不逐帧通知界面。 */
    @Volatile internal var surfaceFrames = 0L
        private set

    /** 现在用的解码器（[onStats] 报的）和上次报的时刻（elapsedRealtime） */
    private var active: DecoderStats? = null
    private var statsAt = 0L
    private val pending = VideoQueue()
    private val freeInputs = ArrayDeque<Int>()
    private var lastKeyRequest = 0L
    private var released = false
    private var decodeAvgNs = 0L
    private val decoding = DecodeTimes()
    private var feedAtNs = Long.MAX_VALUE
    private val feedTask = Runnable {
        feedAtNs = Long.MAX_VALUE
        feed()
    }
    private val watchdog = DecodeWatchdog()
    private var watching = false
    private var waitForRender = false
    private var startup: Av1StartupCheck? = null
    private var samplePending = false
    private val sampleTask = Runnable { sampleSurface() }
    private val retryTask = object : Runnable {
        override fun run() {
            if (released || surface?.isValid != true || !pending.needKey) return
            askKeyframe()
            handler.postDelayed(this, DecodeWatchdog.PROBE_MS)
        }
    }
    private val watchTask = object : Runnable {
        override fun run() {
            watching = false
            if (released || codec == null || surface?.isValid != true) return
            when (watchdog.check(SystemClock.elapsedRealtime(), queued = pending.size > 0)) {
                DecodeWatchdog.Action.STOP -> return
                DecodeWatchdog.Action.PROBE -> askKeyframe(force = true)
                DecodeWatchdog.Action.FAIL -> {
                    fail("no video output")
                    return
                }
                DecodeWatchdog.Action.WAIT -> Unit
            }
            watching = handler.postDelayed(this, 500)
        }
    }

    fun refreshTiming() {
        handler.post { feed() }
    }

    fun setSurface(s: Surface?) {
        val wait = s == null && Thread.currentThread() !== thread
        val latch = if (wait) CountDownLatch(1) else null
        val posted = handler.post {
            try {
                if (released || surface === s) return@post
                surface = s
                releaseCodec()
                if (s != null) askKeyframe(force = true)
            } finally {
                latch?.countDown()
            }
        }
        if (posted && latch != null) {
            runCatching { latch.await(1500, TimeUnit.MILLISECONDS) }
        }
    }

    fun submit(p: VideoPacket) {
        if (!handler.post { onPacket(p) }) p.finish(confirm = false)
    }

    fun resetStream() {
        handler.post {
            releaseCodec(confirm = false)
        }
    }

    fun release() {
        handler.post {
            released = true
            releaseCodec()
            thread.quitSafely()
        }
    }

    private fun askKeyframe(force: Boolean = false) {
        val now = SystemClock.elapsedRealtime()
        if (force || now - lastKeyRequest > 500) {
            lastKeyRequest = now
            requestKeyframe()
        }
    }

    /** 滑动结束后手机可能停发画面，不能只靠下一个增量帧触发重试。 */
    private fun retryKeyframe() {
        handler.removeCallbacks(retryTask)
        handler.postDelayed(retryTask, 750)
    }

    private fun onPacket(p: VideoPacket) {
        if (released || surface?.isValid != true || rejected(p.codec)) {
            p.finish()
            return
        }
        val c = config
        val changed = c == null || codec == null || c.first != p.codec || (p.key && (c.second != p.width || c.third != p.height))
        if (changed) {
            if (!p.key) {
                pending.clear()
                p.finish()
                askKeyframe()
                return
            }
            if (!fits(p.codec, p.width, p.height)) {
                Log.w(TAG, "${p.codec.label} ${p.width}x${p.height} is beyond what ${decoderInfo(p.codec)?.name} supports")
                onTooLarge(p.codec, p.width, p.height)
            }
            if (!configure(p)) {
                p.finish()
                return
            }
        }
        val arrivalNs = System.nanoTime()
        val synced = sync.enabled
        val waiting = pending.needKey
        if (!pending.offer(p, synced)) {
            if (!waiting) {
                Log.w(TAG, "decoder is behind (${pending.size} frames queued), resuming at a keyframe")
                retryKeyframe()
            }
            askKeyframe()
            return
        }
        if (waiting) handler.removeCallbacks(retryTask)
        if (synced) sync.onVideo(p.ptsUs, arrivalNs, decodeAvgNs)
        p.decodeDeadlineNs = arrivalNs + 500_000_000L
        startup?.input(p.length)
        // 连一个空闲输入槽都不给的解码器，不能等到 queueInputBuffer 后才开始计时。
        if (watchdog.input(SystemClock.elapsedRealtime()) && !watching) {
            watching = handler.postDelayed(watchTask, DecodeWatchdog.PROBE_MS)
        }
        feed()
    }

    private fun feed() {
        val mc = codec ?: return
        while (pending.size > 0 && freeInputs.isNotEmpty()) {
            if (sync.enabled && waitForAudio(pending.first())) return
            val p = pending.removeFirst()
            val idx = freeInputs.removeFirst()
            try {
                val buf: ByteBuffer = mc.getInputBuffer(idx) ?: throw IllegalStateException("no input buffer")
                buf.clear()
                if (buf.capacity() < p.length) {
                    throw IllegalStateException("frame of ${p.length} bytes doesn't fit the ${buf.capacity()} byte input buffer")
                }
                buf.put(p.data, p.offset, p.length)
                decoding[p.ptsUs] = System.nanoTime()
                mc.queueInputBuffer(idx, 0, p.length, p.ptsUs, if (p.key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
            } catch (e: Exception) {
                Log.w(TAG, "can't queue a frame: $e")
                p.finish()
                fail("queue: $e")
                return
            }
            p.finish()
        }
    }

    /** 播放时钟可能变化，最多等 20 ms 就重看。已有更早的唤醒时不反复扫描 Handler 队列重排任务。 */
    private fun waitForAudio(p: VideoPacket): Boolean {
        val now = System.nanoTime()
        val due = minOf(p.decodeDeadlineNs, sync.decodeTimeNs(p.ptsUs, now, decodeAvgNs))
        if (due - now <= 1_000_000) return false
        val delayMs = ((due - now) / 1_000_000).coerceAtMost(20)
        val at = now + delayMs * 1_000_000
        if (at < feedAtNs) {
            if (feedAtNs != Long.MAX_VALUE) handler.removeCallbacks(feedTask)
            feedAtNs = at
            handler.postDelayed(feedTask, delayMs)
        }
        return true
    }

    private fun fail(why: String) {
        val failed = currentCodec ?: config?.first ?: return
        val preFirst = decodedForCodec == 0
        val wasLowLatency = usingLowLatency
        releaseCodec()
        if (preFirst && wasLowLatency && skipLowLatency.add(failed)) {
            Log.w(TAG, "${failed.label} decoder failed in low-latency mode ($why), retrying standard mode")
            retryKeyframe()
            askKeyframe(force = true)
            return
        }
        decoderFailed(failed, why)
    }

    private fun decoderFailed(failed: Codec, why: String) {
        if (released || surface?.isValid != true) return
        onError(failed, why)
        // 回退时设置先于关键帧请求；H.264 没有下一档，限制坏流的重试频率。
        if (failed != Codec.H264) askKeyframe(force = true)
        retryKeyframe()
    }

    /** 只在 AV1 启动时取极小的缩略图，不存储、不上传。PixelCopy 不可用时只依赖解码进度。 */
    private fun sampleSurface() {
        val check = startup ?: return
        val target = surface?.takeIf { it.isValid } ?: return
        val bitmap = createBitmap(48, 32)
        try {
            PixelCopy.request(target, bitmap, { result ->
                try {
                    if (check !== startup || surface !== target || !target.isValid) return@request
                    if (result != PixelCopy.SUCCESS) {
                        startup = null
                        return@request
                    }
                    val pixels = IntArray(bitmap.width * bitmap.height)
                    bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
                    when (check.sample(pixels)) {
                        Av1StartupCheck.Action.DONE -> startup = null
                        Av1StartupCheck.Action.PROBE -> {
                            askKeyframe()
                            handler.postDelayed(sampleTask, 1200)
                        }
                        Av1StartupCheck.Action.RETEST -> handler.postDelayed(sampleTask, 1200)
                        Av1StartupCheck.Action.FAIL -> fail("AV1 surface stayed black after refresh")
                    }
                } finally {
                    bitmap.recycle()
                }
            }, handler)
        } catch (_: RuntimeException) {
            bitmap.recycle()
            startup = null
        }
    }

    private fun configure(p: VideoPacket): Boolean {
        if (currentCodec != p.codec) {
            currentCodec = p.codec
            decodedForCodec = 0
        }
        releaseCodec()
        val s = surface ?: return false
        val parameterSets = csd(p)
        fun basic(withColor: Boolean = true) = MediaFormat.createVideoFormat(p.codec.mime, p.width, p.height).apply {
            setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, (p.width * p.height * 3 / 2).coerceAtLeast(p.length * 2))
            if (withColor) {
                setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
                setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
                setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
            }
            parameterSets.forEachIndexed { i, b -> setByteBuffer("csd-$i", ByteBuffer.wrap(b)) }
        }
        val format = basic()
        val plain = basic(withColor = false)
        val lowLatency = basic().apply {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            setInteger("vendor.qti-ext-dec-low-latency.enable", 1)
            setInteger("vendor.qti-ext-dec-picture-order.enable", 1)
            setInteger("vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req", 1)
            setInteger("vendor.rtc-ext-dec-low-latency.enable", 1)
            setInteger("vendor.low-latency.enable", 1)
        }
        val candidates = if (skipLowLatency.contains(p.codec)) listOf(format, plain) else listOf(lowLatency, format, plain)
        val name = decoderInfo(p.codec)?.name
        for (f in candidates) {
            val mc = try {
                name?.let { runCatching { MediaCodec.createByCodecName(it) }.getOrNull() }
                    ?: MediaCodec.createDecoderByType(p.codec.mime)
            } catch (e: Exception) {
                Log.w(TAG, "no ${p.codec.mime} decoder: $e")
                usingLowLatency = false
                decoderFailed(p.codec, "no ${p.codec.label} decoder")
                return false
            }
            try {
                mc.setCallback(Callback(mc), handler)
                mc.configure(f, s, null, 0)
                // 部分 AV1 实现正常出队却没有送到 Surface。先等真正的显示通知；
                // 不支持监听的实现仍检查输出缓冲区。旧实例的延迟回调不能喂活新实例。
                waitForRender = p.codec == Codec.AV1 && runCatching {
                    mc.setOnFrameRenderedListener({ source, _, _ ->
                        if (source === codec) watchdog.progress()
                    }, handler)
                }.isSuccess
                mc.start()
                val stats = DecoderStats(p.codec, mc.name, runCatching { isHardware(mc.codecInfo) }.getOrDefault(false), null)
                codec = mc
                if (p.codec == Codec.AV1) startup = Av1StartupCheck()
                config = Triple(p.codec, p.width, p.height)
                usingLowLatency = f === lowLatency
                freeInputs.clear()
                active = stats
                statsAt = 0L
                onStats(active)
                Log.i(TAG, "decoder ${mc.name} started: ${p.codec.label} ${p.width}x${p.height}${if (f === lowLatency) " (low latency)" else ""}")
                return true
            } catch (e: Exception) {
                Log.w(TAG, "can't start ${mc.name}: $e")
                runCatching { mc.release() }
            }
        }
        usingLowLatency = false
        decoderFailed(p.codec, "can't start the ${p.codec.label} decoder")
        return false
    }

    private fun releaseCodec(confirm: Boolean = true) {
        pending.clear(confirm)
        handler.removeCallbacks(feedTask)
        feedAtNs = Long.MAX_VALUE
        handler.removeCallbacks(watchTask)
        handler.removeCallbacks(retryTask)
        handler.removeCallbacks(sampleTask)
        startup = null
        samplePending = false
        watching = false
        watchdog.reset()
        decoding.clear()
        decodeAvgNs = 0
        if (active != null) {
            active = null
            onStats(null)
        }
        val mc = codec ?: return
        codec = null
        config = null
        freeInputs.clear()
        runCatching { mc.stop() }
        runCatching { mc.release() }
    }

    private inner class Callback(private val mc: MediaCodec) : MediaCodec.Callback() {
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {
            if (codec !== this@VideoDecoder.codec) return
            freeInputs.addLast(index)
            feed()
        }

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            if (codec !== this@VideoDecoder.codec) return
            try {
                val now = System.nanoTime()
                decoding.remove(info.presentationTimeUs)?.let { sent ->
                    val elapsed = (now - sent).coerceIn(0, 500_000_000)
                    decodeAvgNs = if (decodeAvgNs == 0L) elapsed else decodeAvgNs + (elapsed - decodeAvgNs) / 10
                    val a = active
                    val at = SystemClock.elapsedRealtime()
                    if (a != null && at - statsAt >= STATS_EVERY_MS) {
                        statsAt = at
                        onStats(a.copy(decodeMs = decodeAvgNs / 1_000_000f))
                    }
                }
                val render = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0 &&
                    (info.size > 0 || (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) == 0)
                if (info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) decodedForCodec++
                if (render && sync.enabled) codec.releaseOutputBuffer(index, sync.renderTimeNs(info.presentationTimeUs, now))
                else codec.releaseOutputBuffer(index, render)
                if (render) surfaceFrames++
                if (render && !waitForRender) watchdog.progress()
                if (render && startup != null && !samplePending) {
                    samplePending = handler.postDelayed(sampleTask, 800)
                }
                feed()
            } catch (e: Exception) {
                Log.w(TAG, "releaseOutputBuffer: $e")
                fail("render: $e")
            }
        }

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) {
            if (codec !== this@VideoDecoder.codec) return
            Log.w(TAG, "decoder error: ${e.diagnosticInfo}")
            fail("decoder error ${e.diagnosticInfo}")
        }

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {}
    }

    companion object {
        private const val TAG = "airhand"

        private const val STATS_EVERY_MS = 500L

        fun csd(p: VideoPacket): List<ByteArray> {
            if (p.codec == Codec.AV1) return emptyList() // OBU，不是 Annex-B
            val nals = AnnexB.split(p.data, p.offset, p.length)
            val start = byteArrayOf(0, 0, 0, 1)
            fun nal(r: IntRange) = start + p.data.copyOfRange(r.first, r.last + 1)
            return when (p.codec) {
                Codec.H264 -> {
                    val sps = nals.firstOrNull { (p.data[it.first].toInt() and 0x1f) == 7 }
                    val pps = nals.firstOrNull { (p.data[it.first].toInt() and 0x1f) == 8 }
                    if (sps != null && pps != null) listOf(nal(sps), nal(pps)) else emptyList()
                }
                Codec.H265 -> {
                    val vps = nals.firstOrNull { ((p.data[it.first].toInt() shr 1) and 0x3f) == 32 }
                    val sps = nals.firstOrNull { ((p.data[it.first].toInt() shr 1) and 0x3f) == 33 }
                    val pps = nals.firstOrNull { ((p.data[it.first].toInt() shr 1) and 0x3f) == 34 }
                    if (vps != null && sps != null && pps != null) listOf(nal(vps) + nal(sps) + nal(pps)) else emptyList()
                }
                Codec.AV1, Codec.AV1_HIGH, Codec.RIV -> emptyList()
            }
        }

        private val infos: List<MediaCodecInfo> by lazy {
            runCatching { MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.toList() }.getOrDefault(emptyList())
        }

        private class Decoder(val info: MediaCodecInfo, val caps: MediaCodecInfo.VideoCapabilities?)

        private val decoders: Map<Codec, Decoder?> by lazy {
            Codec.PRIORITY.associateWith { c ->
                val all = infos.mapNotNull { i ->
                    if (i.isEncoder) return@mapNotNull null
                    val type = i.supportedTypes.firstOrNull { it.equals(c.mime, ignoreCase = true) } ?: return@mapNotNull null
                    runCatching {
                        val caps = i.getCapabilitiesForType(type)
                        if (caps.isFeatureRequired(MediaCodecInfo.CodecCapabilities.FEATURE_SecurePlayback) ||
                            caps.isFeatureRequired(MediaCodecInfo.CodecCapabilities.FEATURE_TunneledPlayback)
                        ) null else Decoder(i, caps.videoCapabilities)
                    }.getOrNull()
                }
                all.firstOrNull { isHardware(it.info) } ?: all.firstOrNull()
            }
        }

        fun decoderInfo(c: Codec): MediaCodecInfo? = decoders[c]?.info

        fun fits(c: Codec, w: Int, h: Int): Boolean {
            // 放大/转屏时 fitMaxShort 可能连续试几百个尺寸，复用枚举解码器时拿到的能力表。
            val caps = decoders[c]?.caps ?: return true
            fun ok(a: Int, b: Int) = runCatching { caps.isSizeSupported(a, b) }.getOrDefault(false)
            return ok(w, h) || ok((w + 15) / 16 * 16, (h + 15) / 16 * 16)
        }

        fun fitMaxShort(c: Codec, w: Int, h: Int, maxShort: Int): Int = VideoFit.maxShort(w, h, maxShort) { a, b -> fits(c, a, b) }

        val decodable: List<Codec> by lazy {
            Codec.PRIORITY.filter { c ->
                decoderInfo(c)?.let { c == Codec.H264 || isHardware(it) } == true
            }.ifEmpty { listOf(Codec.H264) }
        }

        fun isHardware(i: MediaCodecInfo): Boolean =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) i.isHardwareAccelerated
            else !i.name.startsWith("OMX.google.") && !i.name.startsWith("c2.android.")
    }
}

object AnnexB {
    fun split(data: ByteArray, offset: Int, length: Int): List<IntRange> {
        if (offset < 0 || length <= 0 || offset > data.size - length) return emptyList()
        val out = ArrayList<IntRange>()
        val end = offset + length
        var start = -1
        var i = offset
        while (i + 2 < end) {
            if (data[i].toInt() == 0 && data[i + 1].toInt() == 0 && data[i + 2].toInt() == 1) {
                if (start >= 0) {
                    var e = i
                    while (e > start && data[e - 1].toInt() == 0) e--
                    if (e > start) out += start until e
                }
                i += 3
                start = i
            } else {
                i++
            }
        }
        if (start in offset until end) out += start until end
        return out
    }
}
