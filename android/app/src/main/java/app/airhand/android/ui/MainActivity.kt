package app.airhand.android.ui

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.automirrored.filled.ScreenShare
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.automirrored.outlined.ScreenShare
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.RemoteSession
import app.airhand.android.core.CrashLog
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

class MainActivity : ComponentActivity() {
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
            AirhandTheme {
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
    val snackbar = remember { SnackbarHostState() }
    val host by HostState.flow.collectAsState()
    val session by app.session.collectAsState()
    val terminal by app.terminal.collectAsState()
    val update by app.updater.state.collectAsState()
    var authModal by remember { mutableStateOf<AuthModalMode?>(null) }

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

    LaunchedEffect(terminal) {
        val s = terminal ?: return@LaunchedEffect
        var opened = false
        s.phase.collect { p ->
            if (p is RemoteSession.Phase.Live && !opened) {
                opened = true
                ctx.startActivity(Intent(ctx, TerminalActivity::class.java))
            }
        }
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
        if (r == SnackbarResult.ActionPerformed) onTab(MainActivity.TAB_SETTINGS)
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
        snackbarHost = { SnackbarHost(snackbar) },
        bottomBar = {
            androidx.compose.foundation.layout.Column {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                NavigationBar(
                    containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
                    tonalElevation = 0.dp,
                ) {
                    NavigationBarItem(
                        selected = tab == MainActivity.TAB_CONNECT,
                        onClick = { onTab(MainActivity.TAB_CONNECT) },
                        icon = { Icon(if (tab == 0) Icons.Filled.Devices else Icons.Outlined.Devices, null) },
                        label = { Text(stringResource(R.string.tab_connect)) },
                        colors = navItemColors,
                    )
                    NavigationBarItem(
                        selected = tab == MainActivity.TAB_SHARE,
                        onClick = { onTab(MainActivity.TAB_SHARE) },
                        icon = {
                            BadgedBox(badge = { if (host.running) Badge() }) {
                                @Suppress("DEPRECATION")
                                Icon(if (tab == 1) Icons.AutoMirrored.Filled.ScreenShare else Icons.AutoMirrored.Outlined.ScreenShare, null)
                            }
                        },
                        label = { Text(stringResource(R.string.tab_share)) },
                        colors = navItemColors,
                    )
                    NavigationBarItem(
                        selected = tab == MainActivity.TAB_SETTINGS,
                        onClick = { onTab(MainActivity.TAB_SETTINGS) },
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
        Crossfade(targetState = tab, animationSpec = tween(160), label = "phone-tab") { activeTab ->
            when (activeTab) {
                MainActivity.TAB_SHARE -> ShareTab(m, snackbar, onOpenAuth = { authModal = it })
                MainActivity.TAB_SETTINGS -> SettingsTab(m, snackbar, onOpenAuth = { authModal = it })
                else -> ConnectTab(
                    m,
                    snackbar,
                    onOpenSettings = { onTab(MainActivity.TAB_SETTINGS) },
                    onOpenAuth = { authModal = it },
                )
            }
        }
    }

    authModal?.let { mode ->
        AuthDialog(
            initialMode = mode,
            showBrowserOAuth = true,
            onDismiss = { authModal = null },
        )
    }
}
