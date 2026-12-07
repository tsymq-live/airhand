package app.airhand.android.core

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.util.Log
import app.airhand.android.AirhandApp
import app.airhand.android.BuildConfig
import app.airhand.android.data.SettingsStore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

enum class UpdateChannel(val id: String) {
    STABLE("stable"),

    PRERELEASE("prerelease"),
    ;

    companion object {
        fun of(id: String?) = entries.firstOrNull { it.id == id } ?: STABLE
    }
}

data class AppVersion(val major: Int, val minor: Int, val patch: Int, val pre: List<String>) : Comparable<AppVersion> {
    val prerelease: Boolean get() = pre.isNotEmpty()

    override fun compareTo(other: AppVersion): Int {
        compareValuesBy(this, other, { it.major }, { it.minor }, { it.patch }).let { if (it != 0) return it }
        if (pre.isEmpty() || other.pre.isEmpty()) return other.pre.size.coerceAtMost(1) - pre.size.coerceAtMost(1)
        for (i in 0 until minOf(pre.size, other.pre.size)) {
            val a = pre[i]
            val b = other.pre[i]
            val an = a.toLongOrNull()
            val bn = b.toLongOrNull()
            val c = when {
                an != null && bn != null -> an.compareTo(bn)
                an != null -> -1
                bn != null -> 1
                else -> a.compareTo(b)
            }
            if (c != 0) return c
        }
        return pre.size.compareTo(other.pre.size)
    }

    override fun toString() = "$major.$minor.$patch" + if (pre.isEmpty()) "" else "-" + pre.joinToString(".")

    companion object {
        private val RE = Regex("""v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z.-]+)?""")

        fun parse(s: String): AppVersion? {
            val m = RE.matchEntire(s.trim()) ?: return null
            val (a, b, c, pre) = m.destructured
            return AppVersion(
                a.toIntOrNull() ?: return null,
                b.toIntOrNull() ?: return null,
                c.toIntOrNull() ?: return null,
                if (pre.isEmpty()) emptyList() else pre.split('.'),
            )
        }
    }
}

data class UpdateRelease(
    val version: String,
    val prerelease: Boolean,
    val page: String,
    val assetName: String,
    val url: String,
    val size: Long,
    val sha256: String?,
    val sums: String?,
)

sealed interface UpdateProblem {
    data class Network(val detail: String) : UpdateProblem

    data object Corrupted : UpdateProblem

    data object Declined : UpdateProblem

    data object Conflict : UpdateProblem

    data class Install(val detail: String) : UpdateProblem
}

sealed interface UpdateState {
    data object Idle : UpdateState
    data object Checking : UpdateState
    data object UpToDate : UpdateState
    data class Available(override val release: UpdateRelease) : UpdateState
    data class Downloading(override val release: UpdateRelease, val received: Long, val total: Long) : UpdateState

    data class Installing(override val release: UpdateRelease) : UpdateState
    data class Failed(val problem: UpdateProblem, override val release: UpdateRelease?) : UpdateState

    val release: UpdateRelease? get() = null

    val busy: Boolean get() = this is Checking || this is Downloading || this is Installing
}

object UpdateCheck {
    const val ASSET_SUFFIX = "android.apk"

    fun digest(d: String?): String? {
        val hex = d?.trim()?.removePrefix("sha256:")?.lowercase() ?: return null
        return hex.takeIf { d.trim().startsWith("sha256:") && isSha256(it) }
    }

    private fun isSha256(s: String) = s.length == 64 && s.all { it in '0'..'9' || it in 'a'..'f' }

    fun pick(releases: JSONArray, channel: UpdateChannel, current: AppVersion, repo: String, suffix: String = ASSET_SUFFIX): UpdateRelease? {
        val download = "https://github.com/$repo/releases/download/"
        val pages = "https://github.com/$repo/releases/"
        var best: Pair<AppVersion, UpdateRelease>? = null
        for (i in 0 until releases.length()) {
            val r = releases.optJSONObject(i) ?: continue
            if (r.optBoolean("draft")) continue
            val tag = r.optString("tag_name")
            val v = tag.takeIf { it.startsWith("v") }?.let { AppVersion.parse(it) } ?: continue
            val pre = r.optBoolean("prerelease") || v.prerelease
            if ((channel == UpdateChannel.STABLE && pre) || v <= current) continue
            if (best != null && v <= best.first) continue
            val name = "AirhandPlus_${v}_$suffix"
            val assets = r.optJSONArray("assets") ?: JSONArray()
            fun asset(n: String): JSONObject? = (0 until assets.length()).mapNotNull { assets.optJSONObject(it) }
                .firstOrNull { it.optString("name") == n && it.optString("browser_download_url").startsWith(download) }
            val apk = asset(name) ?: continue
            val html = r.optString("html_url")
            best = v to UpdateRelease(
                version = v.toString(),
                prerelease = pre,
                page = if (html.startsWith(pages)) html else "https://github.com/$repo/releases/tag/$tag",
                assetName = name,
                url = apk.optString("browser_download_url"),
                size = apk.optLong("size"),
                sha256 = digest(apk.optStringOrNull("digest")),
                sums = asset("SHA256SUMS.txt")?.optString("browser_download_url"),
            )
        }
        return best?.second
    }

    fun sumOf(sums: String, name: String): String? = sums.lineSequence().firstNotNullOfOrNull { line ->
        val parts = line.trim().split(Regex("\\s+"), limit = 2)
        if (parts.size == 2 && parts[1].trim().removePrefix("*") == name) parts[0].lowercase().takeIf(::isSha256) else null
    }

    fun validRepo(repo: String) = Regex("""[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+""").matches(repo)
}

class Updater(context: Context, private val settings: SettingsStore) {
    private val app = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _state = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state: StateFlow<UpdateState> = _state.asStateFlow()
    private var job: Job? = null

    @Volatile private var lastAuto = 0L

    @Volatile private var lastWasAuto = false
    @Volatile private var announced: String? = null

    @Volatile var pendingConfirm: Intent? = null
        private set

    private val dir = File(app.cacheDir, "update")

    init {
        scope.launch { dir.deleteRecursively() }
    }

    val enabled: Boolean get() = REPO != null

    val canInstall: Boolean get() = app.packageName == RELEASE_PACKAGE

    fun autoCheck() {
        if (!enabled || !settings.value.checkUpdates) return
        val now = SystemClock.elapsedRealtime()
        if (lastAuto != 0L && now - lastAuto < AUTO_EVERY_MS) return
        lastAuto = now
        check(manual = false, auto = true)
    }

    fun announce(release: UpdateRelease): Boolean {
        if (!lastWasAuto || announced == release.version) return false
        announced = release.version
        return true
    }

    fun check(manual: Boolean = true, auto: Boolean = false) {
        val repo = REPO ?: return
        if (_state.value.busy) return
        val before = _state.value
        val channel = settings.value.updateChannel
        lastWasAuto = auto
        _state.value = UpdateState.Checking
        job = scope.launch {
            try {
                val found = UpdateCheck.pick(releases(repo, channel), channel, CURRENT, repo)
                Log.i(TAG, if (found != null) "version ${found.version} is available" else "Airhand Plus is up to date (${channel.id})")
                if (settings.value.updateChannel != channel) {
                    _state.value = before
                    check(manual, auto)
                    return@launch
                }
                _state.value = if (found != null) UpdateState.Available(found) else UpdateState.UpToDate
            } catch (e: Exception) {
                Log.w(TAG, "checking for updates failed: $e")
                val detail = if (e is IOException) describe(e) else "unexpected answer from GitHub"
                val keep = !manual && (before is UpdateState.Available || before == UpdateState.UpToDate)
                _state.value = if (keep) before else UpdateState.Failed(UpdateProblem.Network(detail), null)
            }
        }
    }

    fun channelChanged() {
        if (_state.value.busy) return
        if (_state.value != UpdateState.Idle || settings.value.checkUpdates) check(manual = false)
    }

    fun install(context: Context) {
        val st = _state.value
        val release = st.release
        if (st is UpdateState.Installing) {
            pendingConfirm?.let { runCatching { context.startActivity(it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) } }
            return
        }
        if (release == null || st.busy) {
            if (!st.busy) check()
            return
        }
        if (!canInstall || (st is UpdateState.Failed && st.problem == UpdateProblem.Conflict)) {
            openPage(context)
            return
        }
        _state.value = UpdateState.Downloading(release, 0, release.size)
        job = scope.launch {
            val file = try {
                download(release)
            } catch (e: Corrupt) {
                _state.value = UpdateState.Failed(UpdateProblem.Corrupted, release)
                return@launch
            } catch (e: Exception) {
                Log.w(TAG, "downloading the update failed: $e")
                val problem = if (e is IOException) UpdateProblem.Network(describe(e)) else UpdateProblem.Install(e.toString())
                _state.value = UpdateState.Failed(problem, release)
                return@launch
            }
            _state.value = UpdateState.Installing(release)
            try {
                commit(file)
            } catch (e: Exception) {
                Log.w(TAG, "can't hand the update to the system: $e")
                _state.value = UpdateState.Failed(UpdateProblem.Install(e.message ?: e.toString()), release)
            }
        }
    }

    fun openPage(context: Context) {
        val repo = REPO ?: return
        val url = _state.value.release?.page ?: "https://github.com/$repo/releases"
        runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }.onFailure { Log.w(TAG, "can't open $url: $it") }
    }

    private fun open(url: String, accept: String? = null): HttpURLConnection {
        val parsed = URL(url)
        if (!parsed.protocol.equals("https", ignoreCase = true)) {
            throw IOException("non-HTTPS update URL")
        }
        val c = parsed.openConnection() as HttpURLConnection
        c.connectTimeout = 20_000
        c.readTimeout = 60_000
        c.instanceFollowRedirects = true
        c.setRequestProperty("User-Agent", "AirhandPlus/${BuildConfig.VERSION_NAME} (android)")
        accept?.let { c.setRequestProperty("Accept", it) }
        return c
    }

    private fun HttpURLConnection.text(limit: Int): String {
        val code = responseCode
        if (code !in 200..299) throw HttpError(code)
        return inputStream.use { s ->
            val bytes = s.readNBytesCompat(limit + 1)
            if (bytes.size > limit) throw IOException("answer too large")
            String(bytes, Charsets.UTF_8)
        }
    }

    private fun releases(repo: String, channel: UpdateChannel): JSONArray {
        val api = "https://api.github.com/repos/$repo/releases"
        val c = open(if (channel == UpdateChannel.STABLE) "$api/latest" else "$api?per_page=30", "application/vnd.github+json")
        try {
            return when (channel) {
                UpdateChannel.STABLE -> JSONArray().put(JSONObject(c.text(8 shl 20)))
                UpdateChannel.PRERELEASE -> JSONArray(c.text(8 shl 20))
            }
        } catch (e: HttpError) {
            if (channel == UpdateChannel.STABLE && e.code == 404) return JSONArray()
            throw e
        } finally {
            c.disconnect()
        }
    }

    private fun download(r: UpdateRelease): File {
        val expected = r.sha256 ?: r.sums?.let { url ->
            val c = open(url)
            try {
                UpdateCheck.sumOf(c.text(1 shl 20), r.assetName)
            } finally {
                c.disconnect()
            }
        } ?: throw Corrupt()
        dir.deleteRecursively()
        dir.mkdirs()
        val file = File(dir, r.assetName)
        val c = open(r.url)
        try {
            val code = c.responseCode
            if (code !in 200..299) throw HttpError(code)
            val total = c.contentLengthLong.takeIf { it > 0 } ?: r.size
            if (total > MAX_SIZE) throw Corrupt()
            val md = MessageDigest.getInstance("SHA-256")
            var received = 0L
            var shown = 0L
            c.inputStream.use { input ->
                file.outputStream().use { out ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        received += n
                        if (received > MAX_SIZE) throw Corrupt()
                        md.update(buf, 0, n)
                        out.write(buf, 0, n)
                        if (received - shown >= maxOf(total / 100, 64L * 1024) || received >= total) {
                            shown = received
                            _state.value = UpdateState.Downloading(r, received, maxOf(total, received))
                        }
                    }
                }
            }
            val got = md.digest().joinToString("") { "%02x".format(it) }
            if (got != expected || (r.size > 0 && received != r.size)) {
                Log.w(TAG, "the download doesn't match the published checksum")
                file.delete()
                throw Corrupt()
            }
            return file
        } finally {
            c.disconnect()
        }
    }

    private fun commit(file: File) {
        val installer = app.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(app.packageName)
            setSize(file.length())
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
        }
        val id = installer.createSession(params)
        try {
            installer.openSession(id).use { s ->
                s.openWrite("base.apk", 0, file.length()).use { out ->
                    file.inputStream().use { it.copyTo(out) }
                    s.fsync(out)
                }
                val intent = Intent(app, InstallReceiver::class.java).setAction(ACTION_INSTALL_RESULT)
                val mutable = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
                val sender = PendingIntent.getBroadcast(app, id, intent, PendingIntent.FLAG_UPDATE_CURRENT or mutable).intentSender
                s.commit(sender)
            }
            Log.i(TAG, "the update is handed to the system installer")
        } catch (e: Exception) {
            runCatching { installer.abandonSession(id) }
            throw e
        }
    }

    internal fun onInstallResult(context: Context, status: Int, message: String?, confirm: Intent?) {
        val release = _state.value.release
        when (status) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                pendingConfirm = confirm
                if (release != null) _state.value = UpdateState.Installing(release)
                confirm?.let { runCatching { context.startActivity(Intent(it).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) } }
            }
            PackageInstaller.STATUS_SUCCESS -> {
                pendingConfirm = null
                _state.value = UpdateState.UpToDate
            }
            else -> {
                pendingConfirm = null
                Log.w(TAG, "installing the update failed: $status $message")
                val problem = when (status) {
                    PackageInstaller.STATUS_FAILURE_ABORTED -> UpdateProblem.Declined
                    PackageInstaller.STATUS_FAILURE_CONFLICT, PackageInstaller.STATUS_FAILURE_INCOMPATIBLE -> UpdateProblem.Conflict
                    else -> UpdateProblem.Install(message ?: "status $status")
                }
                _state.value = UpdateState.Failed(problem, release)
            }
        }
    }

    private class HttpError(val code: Int) : IOException(
        if (code == 403 || code == 429) "GitHub refused the request (HTTP $code, rate limited?), try again later" else "GitHub answered HTTP $code",
    )

    private class Corrupt : IOException("checksum mismatch")

    private fun describe(e: IOException): String = when (e) {
        is HttpError -> e.message ?: "HTTP ${e.code}"
        is FileNotFoundException -> "not found"
        else -> e.message ?: e.toString()
    }

    companion object {
        private const val TAG = "airhand"

        const val RELEASE_PACKAGE = "app.airhandplus.android"

        const val ACTION_INSTALL_RESULT = "app.airhandplus.android.UPDATE_INSTALLED"
        private const val AUTO_EVERY_MS = 6 * 3600 * 1000L

        private const val MAX_SIZE = 512L shl 20

        val REPO: String? = BuildConfig.UPDATE_REPO.trim().takeIf { UpdateCheck.validRepo(it) }

        val CURRENT: AppVersion = AppVersion.parse(BuildConfig.VERSION_NAME) ?: AppVersion(0, 0, 0, emptyList())
    }
}

private fun java.io.InputStream.readNBytesCompat(limit: Int): ByteArray {
    val out = java.io.ByteArrayOutputStream()
    val buf = ByteArray(16 * 1024)
    while (out.size() < limit) {
        val n = read(buf, 0, minOf(buf.size, limit - out.size()))
        if (n < 0) break
        out.write(buf, 0, n)
    }
    return out.toByteArray()
}

class InstallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Updater.ACTION_INSTALL_RESULT) return
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
        val confirm = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(Intent.EXTRA_INTENT)
        }
        AirhandApp.instance.updater.onInstallResult(context, status, message, confirm)
    }
}
