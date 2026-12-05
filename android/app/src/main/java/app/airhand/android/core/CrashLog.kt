package app.airhand.android.core

import android.app.ActivityManager
import android.app.ActivityManager.RunningAppProcessInfo
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import android.os.Process
import android.util.Log
import androidx.annotation.RequiresApi
import app.airhand.android.BuildConfig
import app.airhand.android.data.JsonFile
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.concurrent.thread
import kotlin.math.abs
import kotlin.system.exitProcess

object CrashLog {
    data class Summary(val count: Int = 0, val latest: Long = 0)

    private const val TAG = "airhand"
    private const val DIR = "crashes"
    private const val STATE = "state.json"
    const val MAX_RECORDS = 10

    private const val MAX_TRACE = 32 * 1024

    private const val MAX_ANR = 24 * 1024

    private const val MAX_TOMBSTONE = 4 * 1024 * 1024

    const val MAX_EXPORT = 60_000

    private const val SAME_CRASH_MS = 60_000L

    private val lock = Any()

    @Volatile
    private var dir: File? = null

    private val _summary = MutableStateFlow(Summary())
    val summary: StateFlow<Summary> = _summary.asStateFlow()

    private val _unseen = MutableStateFlow(false)

    val unseen: StateFlow<Boolean> = _unseen.asStateFlow()

    fun install(context: Context) {
        val d = File(context.filesDir, DIR)
        dir = d
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { t, e ->
            try {
                writeJava(d, t, e)
            } catch (_: Throwable) {
            }
            if (previous != null) {
                previous.uncaughtException(t, e)
            } else {
                Process.killProcess(Process.myPid())
                exitProcess(10)
            }
        }
        val app = context.applicationContext
        thread(name = "airhand-crashlog", isDaemon = true) { scan(app) }
    }

    fun markSeen() {
        synchronized(lock) {
            val d = dir ?: return
            State.load(File(d, STATE)).copy(notified = _summary.value.latest).save(d)
            _unseen.value = false
        }
    }

    fun export(): String {
        synchronized(lock) {
            val d = dir ?: return ""
            val texts = records(d).mapNotNull { r -> runCatching { r.file.readText() }.getOrNull()?.takeIf { it.isNotBlank() } }
            return joinRecords(texts, MAX_EXPORT)
        }
    }

    fun clear() {
        synchronized(lock) {
            val d = dir ?: return
            records(d).forEach { it.file.delete() }
            refresh(d, notified = Long.MAX_VALUE)
        }
    }

    private class Record(val file: File, val at: Long, val kind: String, val pid: Int)

    private val NAME = Regex("""(\d{1,18})-([a-z]+)-(\d{1,9})\.txt""")

    private fun records(d: File): List<Record> = d.listFiles().orEmpty().mapNotNull { f ->
        val m = NAME.matchEntire(f.name) ?: return@mapNotNull null
        Record(f, m.groupValues[1].toLong(), m.groupValues[2], m.groupValues[3].toInt())
    }.sortedByDescending { it.at }

    private fun write(d: File, at: Long, kind: String, pid: Int, text: String) {
        d.mkdirs()
        File(d, "$at-$kind-$pid.txt").writeText(text)
    }

    private fun writeJava(d: File, t: Thread, e: Throwable) {
        val now = System.currentTimeMillis()
        val text = buildString {
            header(this, "Java crash", now, currentVersion())
            appendLine("Thread: ${t.name}")
            append(e.stackTraceToString().let { if (it.length > MAX_TRACE) it.take(MAX_TRACE) + "\n\t…" else it })
        }
        write(d, now, KIND_JAVA, Process.myPid(), text)
    }

    private fun header(out: StringBuilder, kind: String, at: Long, version: String) {
        out.appendLine("==== $kind · ${time(at)} ====")
        out.appendLine("Airhand $version · ${device()}")
    }

    private fun currentVersion() = "${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})" + if (BuildConfig.DEBUG) " debug" else ""

    private fun device(): String {
        val abi = Build.SUPPORTED_ABIS.firstOrNull() ?: "?"
        val bits = if (Process.is64Bit()) "64-bit" else "32-bit"
        return "${Build.MANUFACTURER} ${Build.MODEL} · Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}) · " +
            "${Build.DISPLAY} · $abi, $bits"
    }

    private fun time(ms: Long): String = SimpleDateFormat("yyyy-MM-dd HH:mm:ss.SSS Z", Locale.US).format(Date(ms))

    private data class State(val exitSeen: Long = 0, val notified: Long = 0, val version: String? = null) {
        fun save(d: File) {
            d.mkdirs()
            val o = JSONObject().put("exitSeen", exitSeen).put("notified", notified).put("version", version ?: JSONObject.NULL)
            JsonFile.write(File(d, STATE), o.toString())
        }

        companion object {
            fun load(f: File): State = JsonFile.read(f)?.let {
                runCatching {
                    val o = JSONObject(it)
                    State(o.optLong("exitSeen"), o.optLong("notified"), o.optStringOrNull("version"))
                }.getOrNull()
            } ?: State()
        }
    }

    private fun scan(context: Context) {
        synchronized(lock) {
            val d = dir ?: return
            try {
                val state = State.load(File(d, STATE))
                var exitSeen = state.exitSeen
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    exitSeen = try {
                        recordExits(context, d, state)
                    } catch (e: Exception) {
                        Log.w(TAG, "can't read the exit reasons: $e")
                        state.exitSeen
                    }
                }
                records(d).drop(MAX_RECORDS).forEach { it.file.delete() }
                state.copy(exitSeen = exitSeen, version = currentVersion()).save(d)
                refresh(d, state.notified)
            } catch (e: Exception) {
                Log.w(TAG, "crash log: $e")
            }
        }
    }

    private fun refresh(d: File, notified: Long) {
        val all = records(d)
        val latest = all.firstOrNull()?.at ?: 0
        _summary.value = Summary(all.size, latest)
        _unseen.value = latest > notified
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun recordExits(context: Context, d: File, state: State): Long {
        val am = context.getSystemService(ActivityManager::class.java) ?: return state.exitSeen
        val infos = am.getHistoricalProcessExitReasons(context.packageName, 0, 16)
        val version = state.version ?: "(a version before ${BuildConfig.VERSION_NAME})"
        var seen = state.exitSeen
        for (info in infos.sortedBy { it.timestamp }) {
            if (info.timestamp <= state.exitSeen) continue
            seen = maxOf(seen, info.timestamp)
            if (!worthRecording(info.reason, info.importance)) continue
            if (info.reason == ApplicationExitInfo.REASON_CRASH && records(d).any {
                    it.kind == KIND_JAVA && it.pid == info.pid && abs(it.at - info.timestamp) < SAME_CRASH_MS
                }
            ) continue
            val text = try {
                describe(info, version)
            } catch (e: Exception) {
                buildString {
                    header(this, kindName(info.reason, info.status), info.timestamp, version)
                    appendLine("(couldn't read the details: $e)")
                }
            }
            write(d, info.timestamp, fileKind(info.reason), info.pid, text)
        }
        return seen
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun describe(info: ApplicationExitInfo, version: String): String = buildString {
        header(this, kindName(info.reason, info.status), info.timestamp, version)
        append("Process: ${info.processName} · pid ${info.pid} · ${importanceName(info.importance)}")
        if (info.pss > 0) append(" · pss ${info.pss / 1024} MB")
        if (info.rss > 0) append(" · rss ${info.rss / 1024} MB")
        appendLine()
        info.description?.takeIf { it.isNotBlank() }?.let { appendLine("Description: $it") }
        when (info.reason) {
            ApplicationExitInfo.REASON_CRASH -> appendLine("(the stack trace wasn't recorded: this version didn't keep crash logs yet)")
            ApplicationExitInfo.REASON_CRASH_NATIVE -> {
                val bytes = runCatching { info.traceInputStream?.use { it.readAtMost(MAX_TOMBSTONE) } }.getOrNull()
                when {
                    bytes == null -> appendLine("(no tombstone from the system)")
                    else -> appendLine(Tombstone.summary(bytes) ?: "(the tombstone couldn't be read, ${bytes.size} bytes)")
                }
            }
            ApplicationExitInfo.REASON_ANR -> {
                val bytes = runCatching { info.traceInputStream?.use { it.readAtMost(MAX_ANR + 1) } }.getOrNull()
                if (bytes == null) {
                    appendLine("(no thread dump from the system)")
                } else {
                    appendLine()
                    append(String(bytes, 0, minOf(bytes.size, MAX_ANR), Charsets.UTF_8).trimEnd())
                    appendLine(if (bytes.size > MAX_ANR) "\n…" else "")
                }
            }
            else -> {}
        }
    }

    private fun InputStream.readAtMost(max: Int): ByteArray {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        while (out.size() < max) {
            val n = read(buf, 0, minOf(buf.size, max - out.size()))
            if (n < 0) break
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }

    private const val KIND_JAVA = "java"

    @RequiresApi(Build.VERSION_CODES.R)
    internal fun worthRecording(reason: Int, importance: Int): Boolean = when (reason) {
        ApplicationExitInfo.REASON_CRASH,
        ApplicationExitInfo.REASON_CRASH_NATIVE,
        ApplicationExitInfo.REASON_ANR,
        ApplicationExitInfo.REASON_INITIALIZATION_FAILURE,
        ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE,
        ApplicationExitInfo.REASON_DEPENDENCY_DIED,
        -> true
        ApplicationExitInfo.REASON_LOW_MEMORY,
        ApplicationExitInfo.REASON_SIGNALED,
        -> importance <= RunningAppProcessInfo.IMPORTANCE_VISIBLE
        else -> false
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun kindName(reason: Int, status: Int): String = when (reason) {
        ApplicationExitInfo.REASON_CRASH -> "Java crash"
        ApplicationExitInfo.REASON_CRASH_NATIVE -> "Native crash"
        ApplicationExitInfo.REASON_ANR -> "Not responding (ANR)"
        ApplicationExitInfo.REASON_INITIALIZATION_FAILURE -> "Failed to start"
        ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "Killed by the system: excessive resource use"
        ApplicationExitInfo.REASON_DEPENDENCY_DIED -> "Killed by the system: a dependency died"
        ApplicationExitInfo.REASON_LOW_MEMORY -> "Killed by the system: low memory"
        ApplicationExitInfo.REASON_SIGNALED -> "Killed by signal $status"
        else -> "Exited (reason $reason)"
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun fileKind(reason: Int): String = when (reason) {
        ApplicationExitInfo.REASON_CRASH -> "crash"
        ApplicationExitInfo.REASON_CRASH_NATIVE -> "native"
        ApplicationExitInfo.REASON_ANR -> "anr"
        else -> "exit"
    }

    private fun importanceName(importance: Int): String = when {
        importance <= RunningAppProcessInfo.IMPORTANCE_FOREGROUND -> "foreground"
        importance <= RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE -> "foreground service"
        importance <= RunningAppProcessInfo.IMPORTANCE_VISIBLE -> "visible"
        else -> "background"
    } + " ($importance)"

    internal fun joinRecords(records: List<String>, max: Int): String {
        val reserve = 64
        val limit = (max - reserve).coerceAtLeast(1)
        val out = StringBuilder()
        var used = 0
        for (r in records) {
            val text = r.trimEnd()
            val sep = if (out.isEmpty()) "" else "\n\n"
            if (out.length + sep.length + text.length > limit) {
                if (out.isEmpty()) {
                    out.append(text, 0, limit - 1).append('…')
                    used++
                }
                break
            }
            out.append(sep).append(text)
            used++
        }
        val left = records.size - used
        if (left > 0) out.append("\n\n(").append(left).append(if (left == 1) " older record" else " older records").append(" left out)")
        return out.toString()
    }
}
