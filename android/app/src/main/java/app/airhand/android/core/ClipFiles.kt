package app.airhand.android.core

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import androidx.core.app.NotificationCompat
import app.airhand.android.R
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.OutputStream
import java.util.concurrent.ConcurrentHashMap

object ClipFiles {
    private const val TAG = "ClipFiles"
    private const val CHANNEL = "clipfiles"
    private const val NOTIFICATION = 7301
    const val ACTION_SAVE = "app.airhandplus.android.SAVE_CLIP_FILES"
    const val EXTRA_KEY = "key"
    private const val CHUNK = 1 shl 20
    internal const val MAX_PATH_DEPTH = 64

    internal fun isValidSegment(seg: String): Boolean {
        if (seg.isEmpty() || seg == "." || seg == "..") return false
        for (ch in seg) {
            if (ch == '/' || ch == '\\' || ch == ':' || ch == '\u0000' || Character.isISOControl(ch)) return false
        }
        return true
    }

    internal fun isValidPath(path: List<String>): Boolean =
        path.isNotEmpty() && path.size <= MAX_PATH_DEPTH && path.all(::isValidSegment)

    internal fun sanitizeOfferName(raw: String?, used: MutableSet<String>): String {
        val sb = StringBuilder()
        for (ch in raw.orEmpty()) {
            sb.append(
                if (ch == '/' || ch == '\\' || ch == ':' || ch == '\u0000' || Character.isISOControl(ch)) '_' else ch,
            )
        }
        var clean = sb.toString().trim()
        if (clean.length > 200) clean = clean.take(200).trim()
        if (clean.isEmpty() || clean == "." || clean == "..") clean = "file"
        if (used.add(clean)) return clean
        val dot = clean.lastIndexOf('.')
        val stem = if (dot > 0) clean.substring(0, dot) else clean
        val ext = if (dot > 0) clean.substring(dot) else ""
        var n = 2
        while (true) {
            val cand = "$stem ($n)$ext"
            if (used.add(cand)) return cand
            n++
        }
    }

    class OfferedFiles(val metaJson: String, val fds: IntArray) {
        fun closeAll() {
            for (fd in fds) {
                if (fd > 2) runCatching { ParcelFileDescriptor.adoptFd(fd).close() }
            }
        }
    }

    data class Entry(val path: List<String>, val kind: String, val size: Long, val mtime: Long) {
        val name get() = path.lastOrNull() ?: ""

        companion object {
            fun parse(o: JSONObject): Entry {
                val p = o.optJSONArray("path") ?: JSONArray()
                return Entry(
                    (0 until p.length()).map { p.getString(it) },
                    o.optString("kind"),
                    o.optLong("size"),
                    if (o.isNull("mtime")) -1 else o.optLong("mtime", -1),
                )
            }
        }
    }

    private class Dest(val out: OutputStream, val commit: () -> Unit, val abort: () -> Unit)

    private val offers = ConcurrentHashMap<Long, List<Entry>>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    fun entry(key: Long, path: List<String>): Entry? = offers[key]?.find { it.path == path }

    fun authority(context: Context) = "${context.packageName}.clipfiles"

    fun uri(context: Context, key: Long, e: Entry): Uri =
        Uri.Builder().scheme("content").authority(authority(context)).appendPath(key.toString())
            .apply { for (p in e.path) appendPath(p) }.build()

    fun apply(context: Context, key: Long, items: JSONArray) {
        val entries = (0 until items.length())
            .mapNotNull { i -> items.optJSONObject(i)?.let { runCatching { Entry.parse(it) }.getOrNull() } }
            .filter { isValidPath(it.path) && it.size >= 0L }
        if (entries.isEmpty()) {
            offers.remove(key)
            Native.filesReady(key)
            return
        }
        offers[key] = entries
        while (offers.size > 8) offers.keys.minOrNull()?.let { offers.remove(it) }
        val files = entries.filter { it.kind == "file" }
        runCatching {
            if (files.isNotEmpty()) {
                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = ClipData.newUri(context.contentResolver, files[0].name, uri(context, key, files[0]))
                for (f in files.drop(1)) clip.addItem(ClipData.Item(uri(context, key, f)))
                cm.setPrimaryClip(clip)
            }
        }.onFailure { Log.w(TAG, "can't put the files on the clipboard", it) }
        Native.filesReady(key)
        notifyOffer(context, key, entries)
    }

    private fun notifyOffer(context: Context, key: Long, entries: List<Entry>) {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, context.getString(R.string.clip_files_channel), NotificationManager.IMPORTANCE_DEFAULT),
            )
        }
        val save = PendingIntent.getBroadcast(
            context,
            key.toInt(),
            Intent(context, SaveReceiver::class.java).setAction(ACTION_SAVE).putExtra(EXTRA_KEY, key),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val names = entries.take(3).joinToString("、") { it.name } + if (entries.size > 3) "…" else ""
        val n = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_airhand)
            .setContentTitle(context.getString(R.string.clip_files_title, entries.size))
            .setContentText(names)
            .setStyle(NotificationCompat.BigTextStyle().bigText(context.getString(R.string.clip_files_text, names)))
            .addAction(0, context.getString(R.string.clip_files_save), save)
            .setAutoCancel(true)
            .build()
        runCatching { nm.notify(NOTIFICATION, n) }
    }

    fun save(context: Context, key: Long) {
        val entries = offers[key] ?: return
        val app = context.applicationContext
        scope.launch {
            var failed: String? = null
            for (item in entries) {
                when (item.kind) {
                    "file" -> if (!isValidPath(item.path) || !saveFile(app, key, item, item.path)) failed = item.name
                    "dir" -> {
                        if (!isValidPath(item.path)) {
                            failed = item.name
                            continue
                        }
                        val r = JSONObject(Native.filesList(key, JSONArray(item.path).toString(), true))
                        val list = r.optJSONArray("entries")
                        if (list == null) {
                            failed = item.name
                            continue
                        }
                        for (i in 0 until list.length()) {
                            val obj = list.optJSONObject(i) ?: continue
                            val e = runCatching { Entry.parse(obj) }.getOrNull() ?: continue
                            if (e.kind != "file") continue
                            val full = item.path + e.path
                            if (!isValidPath(e.path) || !isValidPath(full) || e.size < 0L ||
                                !saveFile(app, key, e.copy(path = full), full)
                            ) {
                                failed = e.path.lastOrNull() ?: item.name
                            }
                        }
                    }
                }
            }
            val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val n = NotificationCompat.Builder(app, CHANNEL)
                .setSmallIcon(R.drawable.ic_stat_airhand)
                .setContentTitle(
                    when {
                        failed != null -> app.getString(R.string.clip_files_failed, failed)
                        Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q -> app.getString(R.string.clip_files_saved)
                        else -> app.getString(R.string.clip_files_saved_app, legacyDir(app).absolutePath)
                    },
                )
                .setAutoCancel(true)
                .build()
            runCatching { nm.notify(NOTIFICATION, n) }
        }
    }

    private fun saveFile(context: Context, key: Long, e: Entry, path: List<String>): Boolean {
        if (!isValidPath(path)) return false
        val dirs = path.dropLast(1)
        var dest: Dest? = null
        return runCatching {
            dest = open(context, dirs, e.name)
            dest!!.out.use { copy(key, path, e, it) }
            dest!!.commit()
            true
        }.getOrElse {
            dest?.abort()
            Log.w(TAG, "saving ${e.name} failed", it)
            false
        }
    }

    private fun open(context: Context, dirs: List<String>, name: String): Dest {
        if (!isValidSegment(name) || !dirs.all(::isValidSegment) || dirs.size + 1 > MAX_PATH_DEPTH) {
            error("invalid path")
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val rel = (listOf(Environment.DIRECTORY_DOWNLOADS, "Airhand Plus") + dirs).joinToString("/")
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, name)
                put(MediaStore.MediaColumns.RELATIVE_PATH, rel)
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: error("can't create $name")
            val out = try {
                resolver.openOutputStream(uri) ?: error("can't write $name")
            } catch (t: Throwable) {
                runCatching { resolver.delete(uri, null, null) }
                throw t
            }
            return Dest(
                out = out,
                commit = {
                    values.clear()
                    values.put(MediaStore.MediaColumns.IS_PENDING, 0)
                    resolver.update(uri, values, null, null)
                },
                abort = {
                    runCatching { resolver.delete(uri, null, null) }
                },
            )
        }
        val root = legacyDir(context).apply { mkdirs() }.canonicalFile
        val dir = File(root, dirs.joinToString(File.separator)).apply { mkdirs() }.canonicalFile
        if (dir != root && !dir.path.startsWith(root.path + File.separator)) {
            error("path outside download directory")
        }
        val target = File(dir, name).canonicalFile
        if (!target.path.startsWith(root.path + File.separator)) {
            error("path outside download directory")
        }
        return Dest(
            out = target.outputStream(),
            commit = {},
            abort = { runCatching { target.delete() } },
        )
    }

    private fun legacyDir(context: Context) =
        File(context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: context.filesDir, "Airhand Plus")

    private fun copy(key: Long, path: List<String>, e: Entry, out: OutputStream) {
        val f = Native.filesOpen(key, JSONArray(path).toString(), e.size, e.mtime)
        check(f != 0L) { "the offer is gone" }
        try {
            val buf = ByteArray(CHUNK)
            var offset = 0L
            while (offset < e.size) {
                val n = Native.filesRead(f, offset, buf, buf.size)
                check(n >= 0) { "reading failed ($n)" }
                if (n == 0) break
                out.write(buf, 0, n)
                offset += n
            }
            check(offset == e.size) { "short read" }
        } finally {
            Native.filesClose(f)
        }
    }

    fun offer(context: Context, uris: List<Uri>, send: (OfferedFiles) -> Boolean): Boolean {
        val metas = JSONArray()
        val fds = ArrayList<Int>()
        val usedNames = HashSet<String>()
        for (uri in uris) {
            runCatching {
                var rawName = uri.lastPathSegment ?: "file"
                var size = -1L
                context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                    if (c.moveToFirst()) {
                        c.getString(0)?.let { rawName = it }
                        if (!c.isNull(1)) size = c.getLong(1)
                    }
                }
                val pfd = context.contentResolver.openFileDescriptor(uri, "r") ?: return@runCatching
                var detached = false
                try {
                    if (size < 0) size = pfd.statSize
                    if (size < 0) return@runCatching
                    val safeName = sanitizeOfferName(rawName, usedNames)
                    val meta = JSONObject().put("name", safeName).put("size", size)
                    val fd = pfd.detachFd()
                    detached = true
                    metas.put(meta)
                    fds.add(fd)
                } finally {
                    if (!detached) runCatching { pfd.close() }
                }
            }.onFailure { Log.w(TAG, "can't open a shared file", it) }
        }
        if (fds.isEmpty()) return false
        return send(OfferedFiles(metas.toString(), fds.toIntArray()))
    }

    class SaveReceiver : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == ACTION_SAVE) save(context, intent.getLongExtra(EXTRA_KEY, 0))
        }
    }
}
