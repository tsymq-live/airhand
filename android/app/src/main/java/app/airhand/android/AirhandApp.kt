package app.airhand.android

import android.app.Application
import android.app.LocaleManager
import android.content.res.Resources
import android.os.Build
import android.os.LocaleList
import app.airhand.android.data.AppLanguage
import android.app.UiModeManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.content.res.Configuration
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import app.airhand.android.controller.ControllerClient
import app.airhand.android.controller.RemoteSession
import app.airhand.android.controller.TerminalSession
import app.airhand.android.core.CrashLog
import app.airhand.android.core.Native
import app.airhand.android.core.Updater
import app.airhand.android.data.DeviceStore
import app.airhand.android.data.GameStore
import app.airhand.android.data.HostCodeStore
import app.airhand.android.data.PairingStore
import app.airhand.android.data.Settings
import app.airhand.android.data.SettingsStore
import app.airhand.android.data.ShortcutStore
import app.airhand.android.host.HostService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

class AirhandApp : Application() {
    lateinit var settings: SettingsStore
        private set
    lateinit var account: app.airhand.android.data.AccountManager
        private set
    lateinit var devices: DeviceStore
        private set
    lateinit var hostCodes: HostCodeStore
        private set
    lateinit var pairing: PairingStore
        private set

    lateinit var games: GameStore
        private set
    lateinit var shortcuts: ShortcutStore
        private set
    lateinit var controller: ControllerClient
        private set
    lateinit var clipboard: Clipboard
        private set

    lateinit var updater: Updater
        private set

    private val _session = MutableStateFlow<RemoteSession?>(null)

    val session: StateFlow<RemoteSession?> = _session.asStateFlow()

    private val _terminal = MutableStateFlow<TerminalSession?>(null)

    val terminal: StateFlow<TerminalSession?> = _terminal.asStateFlow()

    private val _terminals = MutableStateFlow<List<TerminalSession>>(emptyList())

    val terminals: StateFlow<List<TerminalSession>> = _terminals.asStateFlow()

    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    override fun onCreate() {
        super.onCreate()
        CrashLog.install(this)
        instance = this
        Native.init(if (BuildConfig.DEBUG) "debug,quinn=info,rustls=info" else "info,quinn=warn")
        settings = SettingsStore(this)
        restoreLanguage()
        account = app.airhand.android.data.AccountManager(this, settings)
        devices = DeviceStore(this)
        hostCodes = HostCodeStore(this)
        pairing = PairingStore(this)
        games = GameStore(this)
        shortcuts = ShortcutStore(this)
        controller = ControllerClient(settings).apply {
            authTokenProvider = { account.state.value.session?.token }
            onServerMeta = { apiUrl, userId, username ->
                val meta = if (userId != null || username != null) {
                    app.airhand.android.data.ServerAccountMeta(userId.orEmpty(), username.orEmpty())
                } else {
                    null
                }
                account.onServerMeta(apiUrl, meta)
            }
            onDeviceStatus = { deviceId, code, online, name, os ->
                account.onDeviceStatus(deviceId, code, online, name, os)
            }
        }
        account.onAuthTokenForController = { tok -> controller.setAuthToken(tok) }
        account.onHostBindingChanged = { b -> HostService.refreshAuth(b?.deviceToken, b != null) }
        clipboard = Clipboard(this)
        updater = Updater(this, settings)

        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                controller.setForeground(true)
                if (account.state.value.signedIn) {
                    appScope.launch { runCatching { account.refreshDevices() } }
                }
            }
            override fun onStop(owner: LifecycleOwner) = controller.setForeground(false)
        })
        appScope.launch { account.restore() }
    }

    /** Android 13 起只读写系统的应用语言，不能用当前显示的语言推断是否选了「跟随系统」。 */
    var language: AppLanguage
        get() = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            AppLanguage.of(getSystemService(LocaleManager::class.java)!!.applicationLocales[0]?.language)
        } else settings.value.language
        set(value) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                getSystemService(LocaleManager::class.java)!!.applicationLocales = LocaleList.forLanguageTags(value.tag)
            } else {
                settings.update { it.copy(language = value) }
                updateLanguageResources()
                HostService.refreshNotification()
            }
        }

    private fun restoreLanguage() {
        val saved = settings.value.language
        if (saved == AppLanguage.SYSTEM) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            // 系统升级后只迁移一次，系统里已经选过的语言优先。
            if (getSystemService(LocaleManager::class.java)!!.applicationLocales.isEmpty) language = saved
            settings.update { it.copy(language = AppLanguage.SYSTEM) }
        } else {
            updateLanguageResources()
        }
    }

    /** 旧版 Android 只覆盖语言，不固定屏幕方向、字号、深色模式等其它配置。 */
    internal fun languageOverride(): Configuration? {
        val language = settings.value.language
        if (language == AppLanguage.SYSTEM) return null
        return Configuration().apply { setLocales(LocaleList.forLanguageTags(language.tag)) }
    }

    // Activity 外的提示（如终端、文件通知）也使用选中的语言。
    @Volatile private var languageResources: Resources? = null
    override fun getResources(): Resources = languageResources ?: super.getResources()

    private fun updateLanguageResources() {
        languageResources = languageOverride()?.let { createConfigurationContext(it).resources }
    }

    fun startSession(
        code: String,
        mode: RemoteSession.Mode,
        pairing: String? = null,
        hostKey: String? = null,
        resume: String? = null,
    ): RemoteSession {
        android.util.Log.i("airhand", "connecting to $code ($mode)")
        _session.value?.close()
        val saved = devices.get(code)
        val s = RemoteSession(
            this,
            code,
            resume ?: saved?.resume,
            mode,
            hostKey ?: saved?.hostKey,
            pairing,
        )
        _session.value = s
        s.start()
        return s
    }

    fun endSession(s: RemoteSession? = _session.value) {
        s?.close()
        if (s != null && _session.value === s) _session.value = null
    }

    fun startTerminal(
        code: String,
        pairing: String? = null,
        hostKey: String? = null,
        resume: String? = null,
    ): TerminalSession {
        android.util.Log.i("airhand", "opening a terminal on $code")
        _terminals.value.find { it.code == code }?.let { endTerminal(it) }
        val s = TerminalSession(this, code, pairing, hostKey, resume)
        _terminals.value += s
        _terminal.value = s
        s.start()
        return s
    }

    fun selectTerminal(s: TerminalSession) {
        if (s in _terminals.value) _terminal.value = s
    }

    fun endTerminal(s: TerminalSession) {
        s.close()
        _terminals.value -= s
        if (_terminal.value === s) _terminal.value = null
    }

    fun forgetPaired() {
        if (!HostService.forgetPaired()) pairing.forget()
    }

    fun updateSettings(f: (Settings) -> Settings) {
        val old = settings.value
        settings.update(f)
        val now = settings.value
        if (old.updateChannel != now.updateChannel || old.updateProxy != now.updateProxy) updater.sourceChanged()
        if (!old.checkUpdates && now.checkUpdates) updater.autoCheck()
        val trustReset = old.learnedFp != null && now.learnedFp == null
        if (old.server != now.server) {
            account.onServerSwitched(now.server)
        }
        if (old.server != now.server || old.fingerprint != now.fingerprint || old.deviceName != now.deviceName || trustReset) {
            endSession()
            _terminals.value.forEach { endTerminal(it) }
            controller.restart()
            HostService.restartIfRunning(this)
        }
    }

    companion object {
        lateinit var instance: AirhandApp
            private set

        fun isTv(context: Context): Boolean {
            val ui = context.getSystemService(Context.UI_MODE_SERVICE) as UiModeManager
            if (ui.currentModeType == Configuration.UI_MODE_TYPE_TELEVISION) return true
            return context.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)
        }

        fun isTablet(context: Context): Boolean =
            context.resources.configuration.smallestScreenWidthDp >= 600
    }
}

class Clipboard(context: Context) {
    private val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

    fun read(): String? = runCatching {
        cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()
    }.getOrNull()

    fun write(text: String, label: String = "Airhand") {
        runCatching { cm.setPrimaryClip(ClipData.newPlainText(label, text)) }
    }
}
