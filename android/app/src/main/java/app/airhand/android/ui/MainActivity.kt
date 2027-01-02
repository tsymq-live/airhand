package app.airhand.android.ui

import androidx.compose.ui.Alignment
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.layout.fillMaxWidth
import android.content.Intent
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Support
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Support
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.IconButton
import androidx.compose.material3.TextButton
import androidx.compose.material3.Surface
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.RemoteSession
import app.airhand.android.controller.TerminalSession
import app.airhand.android.core.Code
import app.airhand.android.core.CrashLog
import app.airhand.android.core.Problem
import app.airhand.android.core.UpdateState
import app.airhand.android.host.HostState
import app.airhand.android.ui.phone.ConnectTab
import app.airhand.android.ui.phone.SettingsTab
import app.airhand.android.ui.phone.ShareTab
import app.airhand.android.ui.session.SessionActivity
import app.airhand.android.ui.terminal.TerminalActivity
import app.airhand.android.ui.theme.AirhandTheme
import app.airhand.android.ui.tv.TvActivity
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext

class MainActivity : AirhandActivity() {
    private val tab = mutableIntStateOf(TAB_CONNECT)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (AirhandApp.isTv(this)) {
            startActivity(Intent(this, TvActivity::class.java))
            finish()
            return
        }
        intent?.let { tab.intValue = it.getIntExtra(EXTRA_TAB, tab.intValue) }
        enableEdgeToEdge()
        setContent {
            AirhandTheme(phoneHome = true) {
                PhoneHome(tab.intValue) { tab.intValue = it }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.hasExtra(EXTRA_TAB)) tab.intValue = intent.getIntExtra(EXTRA_TAB, TAB_CONNECT)
    }

    companion object {
        const val EXTRA_TAB = "tab"
        const val TAB_CONNECT = 0
        const val TAB_SHARE = 1
        const val TAB_SETTINGS = 2
    }
}

@Composable
private fun PhoneHome(tab: Int, onTab: (Int) -> Unit) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val focus = LocalFocusManager.current
    val snackbar = remember { SnackbarHostState() }
    val host by HostState.flow.collectAsState()
    val session by app.session.collectAsState()
    val phase = session?.phase?.collectAsState()?.value
    val terminals by app.terminals.collectAsState()
    val update by app.updater.state.collectAsState()
    var authModal by remember { mutableStateOf<AuthModalMode?>(null) }
    var assistCode by rememberSaveable { mutableStateOf("") }
    var connectError by remember { mutableStateOf<Pair<String?, String>?>(null) }
    var askPairing by remember { mutableStateOf<Triple<String, Problem, RemoteSession.Mode?>?>(null) }
    var closingTerminal by remember { mutableStateOf<TerminalSession?>(null) }

    val selectTab: (Int) -> Unit = { next ->
        if (next != tab) connectError = null
        onTab(next)
    }

    LaunchedEffect(session) {
        val s = session ?: return@LaunchedEffect
        var opened = false
        s.phase.collect { p ->
            if (p is RemoteSession.Phase.Live && !opened) {
                opened = true
                ctx.startActivity(Intent(ctx, SessionActivity::class.java))
            }
        }
    }

    for (s in terminals) key(s) {
        val p = s.phase.collectAsState().value
        LaunchedEffect(s) {
            s.phase.collect { phase ->
                if (phase is RemoteSession.Phase.Live && !s.presented && app.terminal.value === s) {
                    s.presented = true
                    ctx.startActivity(Intent(ctx, TerminalActivity::class.java))
                }
            }
        }
        LaunchedEffect(p) {
            if (p is RemoteSession.Phase.Failed) {
                connectError = s.code to Messages.problem(ctx, p.reason)
                if (p.reason.needsPairing) askPairing = Triple(s.code, p.reason, null)
                app.endTerminal(s)
            }
            if (p is RemoteSession.Phase.Live) {
                connectError = null
                if (Code.parse(assistCode) == s.code) assistCode = ""
            }
        }
    }

    LaunchedEffect(session, phase) {
        val s = session ?: return@LaunchedEffect
        if (phase is RemoteSession.Phase.Failed) {
            connectError = s.code to Messages.problem(ctx, phase.reason)
            if (phase.reason.needsPairing) askPairing = Triple(s.code, phase.reason, s.mode)
            app.endSession(s)
        }
        if (phase is RemoteSession.Phase.Live) {
            connectError = null
            if (Code.parse(assistCode) == s.code) assistCode = ""
        }
    }

    fun connect(
        c: String,
        mode: RemoteSession.Mode = RemoteSession.Mode.CONTROL,
        knownHostKey: String? = null,
        knownResume: String? = null,
    ) {
        val parsed = Code.parse(c)
        if (parsed == null) {
            connectError = c to ctx.getString(R.string.problem_invalid_code)
            return
        }
        val cur = app.session.value
        if (cur != null && cur.code == parsed && cur.mode == mode && cur.phase.value !is RemoteSession.Phase.Failed && cur.phase.value !is RemoteSession.Phase.Closed) return
        connectError = null
        app.startSession(parsed, mode, hostKey = knownHostKey, resume = knownResume)
        focus.clearFocus()
    }

    fun showTerminal(t: TerminalSession) {
        t.presented = true
        app.selectTerminal(t)
        ctx.startActivity(Intent(ctx, TerminalActivity::class.java))
    }

    fun openTerminal(
        c: String,
        knownHostKey: String? = null,
        knownResume: String? = null,
    ) {
        val parsed = Code.parse(c)
        if (parsed == null) {
            connectError = c to ctx.getString(R.string.problem_invalid_code)
            return
        }
        val cur = app.terminals.value.find { it.code == parsed }
        val p = cur?.phase?.value
        if (cur != null && p != null && p !is RemoteSession.Phase.Failed &&
            p !is RemoteSession.Phase.Ended && p !is RemoteSession.Phase.Closed
        ) {
            if (p is RemoteSession.Phase.Live || cur.presented) showTerminal(cur)
            return
        }
        connectError = null
        app.startTerminal(parsed, hostKey = knownHostKey, resume = knownResume)
        focus.clearFocus()
    }

    LaunchedEffect(Unit) {
        app.updater.autoCheck()
        app.updater.state.collect { st ->
            if (st is UpdateState.Available && app.updater.announce(st.release)) {
                val r = snackbar.showSnackbar(
                    ctx.getString(R.string.update_found, st.release.version),
                    ctx.getString(R.string.update_now),
                    withDismissAction = true,
                    duration = SnackbarDuration.Long,
                )
                if (r == SnackbarResult.ActionPerformed) app.updater.install(ctx)
            }
        }
    }

    LaunchedEffect(Unit) {
        CrashLog.unseen.first { it }
        withContext(Dispatchers.IO) { CrashLog.markSeen() }
        val r = snackbar.showSnackbar(
            ctx.getString(R.string.crash_log_notice),
            ctx.getString(R.string.crash_log_view),
            withDismissAction = true,
            duration = SnackbarDuration.Long,
        )
        if (r == SnackbarResult.ActionPerformed) selectTab(MainActivity.TAB_SETTINGS)
    }

    val navItemColors = NavigationBarItemDefaults.colors(
        selectedIconColor = MaterialTheme.colorScheme.primary,
        selectedTextColor = MaterialTheme.colorScheme.primary,
        indicatorColor = MaterialTheme.colorScheme.primaryContainer,
        unselectedIconColor = MaterialTheme.colorScheme.onSurfaceVariant,
        unselectedTextColor = MaterialTheme.colorScheme.onSurfaceVariant,
    )

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        snackbarHost = { AppSnackbarHost(snackbar) },
        bottomBar = {
            androidx.compose.foundation.layout.Column {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                NavigationBar(
                    containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                    tonalElevation = 0.dp,
                ) {
                    NavigationBarItem(
                        selected = tab == MainActivity.TAB_CONNECT,
                        onClick = { selectTab(MainActivity.TAB_CONNECT) },
                        icon = { Icon(if (tab == 0) Icons.Filled.Devices else Icons.Outlined.Devices, null) },
                        label = { Text(stringResource(R.string.tab_connect)) },
                        colors = navItemColors,
                    )
                    NavigationBarItem(
                        selected = tab == MainActivity.TAB_SHARE,
                        onClick = { selectTab(MainActivity.TAB_SHARE) },
                        icon = {
                            BadgedBox(badge = { if (host.running) Badge() }) {
                                Icon(if (tab == 1) Icons.Filled.Support else Icons.Outlined.Support, null)
                            }
                        },
                        label = { Text(stringResource(R.string.tab_share)) },
                        colors = navItemColors,
                    )
                    NavigationBarItem(
                        selected = tab == MainActivity.TAB_SETTINGS,
                        onClick = { selectTab(MainActivity.TAB_SETTINGS) },
                        icon = {
                            BadgedBox(badge = { if (app.updater.enabled && update is UpdateState.Available) Badge() }) {
                                Icon(if (tab == 2) Icons.Filled.Settings else Icons.Outlined.Settings, null)
                            }
                        },
                        label = { Text(stringResource(R.string.tab_settings)) },
                        colors = navItemColors,
                    )
                }
            }
        },
    ) { padding ->
        val m = Modifier.padding(padding)
            .fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally)
            .widthIn(max = 720.dp).fillMaxWidth()
        Crossfade(targetState = tab, animationSpec = tween(160), label = "phone-tab") { activeTab ->
            when (activeTab) {
                MainActivity.TAB_SHARE -> ShareTab(
                    modifier = m,
                    snackbar = snackbar,
                    code = assistCode,
                    onCodeChange = { assistCode = it },
                    connectError = connectError,
                    onClearConnectError = { connectError = null },
                    onConnect = { c, mode -> connect(c, mode) },
                    onOpenTerminal = { c -> openTerminal(c) },
                    onCloseTerminal = { closingTerminal = it },
                )
                MainActivity.TAB_SETTINGS -> SettingsTab(m, snackbar, onOpenAuth = { authModal = it })
                else -> ConnectTab(
                    modifier = m,
                    snackbar = snackbar,
                    connectError = connectError,
                    onConnect = { c, mode, hk, res -> connect(c, mode, knownHostKey = hk, knownResume = res) },
                    onOpenTerminal = { c, hk, res -> openTerminal(c, knownHostKey = hk, knownResume = res) },
                    onCloseTerminal = { closingTerminal = it },
                    onGoAssist = { selectTab(MainActivity.TAB_SHARE) },
                    onOpenSettings = { selectTab(MainActivity.TAB_SETTINGS) },
                    onOpenAuth = { authModal = it },
                )
            }
        }
    }

    askPairing?.let { (c, p, mode) ->
        val hint = stringResource(R.string.pairing_hint)
        EditTextDialog(
            title = stringResource(R.string.pairing_title),
            initial = "",
            label = stringResource(R.string.pairing_label),
            supporting = Messages.problem(ctx, p),
            placeholder = "000000",
            keyboardType = KeyboardType.Number,
            validate = { if (it.count(Char::isDigit) == 6) null else hint },
            onDismiss = { askPairing = null },
            onSave = {
                askPairing = null
                connectError = null
                if (mode == null) {
                    app.startTerminal(c, pairing = it.filter(Char::isDigit))
                } else {
                    app.startSession(c, mode, pairing = it.filter(Char::isDigit))
                }
            },
        )
    }
    closingTerminal?.let { cur ->
        val count = cur.tabs.collectAsState().value.size
        val host = cur.hostName.collectAsState().value.ifBlank { Code.format(cur.code) }
        ConfirmDialog(
            title = stringResource(if (count == 1) R.string.terminal_close_title else R.string.terminal_close_all),
            text = if (count == 1) {
                stringResource(R.string.terminal_close_text, host)
            } else {
                stringResource(R.string.terminal_close_all_text, host, count)
            },
            confirm = stringResource(if (count == 1) R.string.terminal_close else R.string.terminal_close_all),
            destructive = true,
            onDismiss = { closingTerminal = null },
            onConfirm = {
                closingTerminal = null
                app.endTerminal(cur)
            },
        )
    }

    authModal?.let { mode ->
        AuthDialog(
            initialMode = mode,
            showBrowserOAuth = true,
            onDismiss = { authModal = null },
        )
    }
}

@Composable
private fun AppSnackbarHost(state: SnackbarHostState) {
    SnackbarHost(state) { data ->
        key(data) {
            val accent = Color(0xFF78E5B1)
            // Match Material 3 and the system accessibility timeout used by SnackbarHost.
            val base = when (data.visuals.duration) {
                SnackbarDuration.Short -> 4000L
                SnackbarDuration.Long -> 10000L
                SnackbarDuration.Indefinite -> Long.MAX_VALUE
            }
            val timeout = LocalAccessibilityManager.current?.calculateRecommendedTimeoutMillis(
                base, containsIcons = true, containsText = true, containsControls = data.visuals.actionLabel != null,
            ) ?: base
            Surface(
                modifier = Modifier.widthIn(max = 504.dp).padding(12.dp),
                shape = RoundedCornerShape(18.dp),
                color = Color(0xFF1B2227),
                contentColor = Color.White,
                shadowElevation = 6.dp,
            ) {
                Column {
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 16.dp, end = 4.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Text(data.visuals.message, Modifier.weight(1f).padding(end = 8.dp, top = 12.dp, bottom = 10.dp),
                            style = MaterialTheme.typography.bodyMedium)
                        data.visuals.actionLabel?.let { label ->
                            TextButton(onClick = data::performAction) { Text(label, color = accent) }
                        }
                        if (data.visuals.withDismissAction) {
                            IconButton(onClick = data::dismiss) {
                                Icon(Icons.Outlined.Close, stringResource(R.string.close))
                            }
                        }
                    }
                    if (timeout in 1L..Int.MAX_VALUE.toLong()) {
                        NoticeProgress(accent, timeout.toInt(),
                            Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 10.dp))
                    }
                }
            }
        }
    }
}
