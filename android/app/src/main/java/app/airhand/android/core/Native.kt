package app.airhand.android.core

import java.nio.ByteBuffer

object Native {
    init {
        System.loadLibrary("airhand_android")
    }

    /** 仅限独占的解码线程。pixels 只读，只能在下一次 decode/reset 前同步上传。 */
    @JvmStatic external fun rivDecode(
        data: ByteArray, offset: Int, len: Int, key: Boolean,
        width: Int, height: Int, mask: Int, update: IntArray,
    ): Boolean
    @JvmStatic external fun rivPixels(): ByteBuffer?
    @JvmStatic external fun rivReset()

    @JvmStatic external fun hostRivScreen(
        handle: Long, pixels: ByteBuffer, width: Int, height: Int, captureUs: Long, key: Boolean, onlyCore: Boolean,
    ): Boolean

    @JvmStatic external fun init(logFilter: String)
    @JvmStatic external fun protocolVersion(): Int

    @JvmStatic external fun accountCall(reqJson: String): String

    @JvmStatic external fun ctlStart(configJson: String): Long
    @JvmStatic external fun ctlStop(handle: Long)
    @JvmStatic external fun ctlPollEvent(handle: Long, timeoutMs: Int): String?
    /** `connect` 与 `deviceAction` 会阻塞到有结果，请在后台线程调用。 */
    @JvmStatic external fun ctlCall(handle: Long, json: String): String
    /** 返回值与 video 是同一个数组时，是写入其中的视频包，实际长度在 videoSize[0]；否则按返回数组的长度读取。 */
    @JvmStatic external fun ctlPollSession(
        handle: Long, sid: Int, timeoutMs: Int, video: ByteArray? = null, videoSize: IntArray? = null,
    ): ByteArray?
    @JvmStatic external fun ctlAckStream(handle: Long, sid: Int, stream: Int, seq: Int)
    @JvmStatic external fun ctlOfferFiles(handle: Long, sid: Int, metaJson: String, fds: IntArray): String

    /** 本机麦克风的一个 Opus 包（48 kHz 单声道，20 ms），Rust 补上声音包头。 */
    @JvmStatic external fun ctlMic(
        handle: Long, sid: Int, buf: ByteBuffer, offset: Int, len: Int, seq: Int, start: Boolean, captureUs: Long,
    )

    @JvmStatic external fun screenCreate(cols: Int, rows: Int): Long
    @JvmStatic external fun screenRelease(id: Long)
    @JvmStatic external fun screenAction(id: Long, json: String): String?
    @JvmStatic external fun screenFrame(id: Long, full: Boolean): ByteArray?

    @JvmStatic external fun hostStart(configJson: String): Long
    @JvmStatic external fun hostStop(handle: Long)
    @JvmStatic external fun hostPollEvent(handle: Long, timeoutMs: Int): String?
    @JvmStatic external fun hostCall(handle: Long, json: String)
    @JvmStatic external fun hostOfferFiles(handle: Long, metaJson: String, fds: IntArray)
    @JvmStatic external fun hostTick(handle: Long): String?
    @JvmStatic external fun hostWaitWindow(handle: Long, timeoutMs: Int): Boolean

    @JvmStatic external fun hostVideo(
        handle: Long, buf: ByteBuffer, offset: Int, len: Int, flags: Int,
        captureUs: Long, codec: Int, width: Int, height: Int,
    )

    @JvmStatic external fun hostAudio(handle: Long, buf: ByteBuffer, offset: Int, len: Int, captureUs: Long)

    @JvmStatic external fun filesList(key: Long, path: String, recursive: Boolean): String
    @JvmStatic external fun filesOpen(key: Long, path: String, size: Long, mtime: Long): Long
    @JvmStatic external fun filesRead(file: Long, offset: Long, buf: ByteArray, len: Int): Int
    @JvmStatic external fun filesClose(file: Long)
    @JvmStatic external fun filesReady(key: Long)
}
