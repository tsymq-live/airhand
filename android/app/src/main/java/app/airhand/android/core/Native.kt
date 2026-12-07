package app.airhand.android.core

import java.nio.ByteBuffer

object Native {
    init {
        System.loadLibrary("airhand_android")
    }

    @JvmStatic external fun init(logFilter: String)
    @JvmStatic external fun protocolVersion(): Int

    @JvmStatic external fun checkFingerprint(fp: String): String?

    @JvmStatic external fun accountCall(reqJson: String): String

    @JvmStatic external fun ctlStart(configJson: String): Long
    @JvmStatic external fun ctlStop(handle: Long)
    @JvmStatic external fun ctlPollEvent(handle: Long, timeoutMs: Int): String?
    @JvmStatic external fun ctlCall(handle: Long, json: String): String
    @JvmStatic external fun ctlPollSession(handle: Long, sid: Int, timeoutMs: Int): ByteArray?
    @JvmStatic external fun ctlAck(handle: Long, sid: Int, seq: Int)
    @JvmStatic external fun ctlAckStream(handle: Long, sid: Int, stream: Int, seq: Int)
    @JvmStatic external fun ctlMic(handle: Long, sid: Int, packet: ByteArray)
    @JvmStatic external fun ctlOfferFiles(handle: Long, sid: Int, metaJson: String, fds: IntArray): String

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
