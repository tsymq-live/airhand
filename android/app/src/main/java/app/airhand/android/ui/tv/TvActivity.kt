package app.airhand.android.ui.tv

import app.airhand.android.ui.UpdateProxyDialog
import app.airhand.android.ui.updateProxyName
import android.content.Intent
import android.os.Bundle
import android.view.KeyEvent as AndroidKeyEvent
import app.airhand.android.data.AppLanguage
import app.airhand.android.ui.AirhandActivity
import app.airhand.android.ui.languageName
import app.airhand.android.ui.rememberAppLanguage
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Backspace
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.nativeKeyCode
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.RemoteSession
import app.airhand.android.core.Code
import app.airhand.android.core.Native
import app.airhand.android.core.UpdateChannel
import app.airhand.android.core.UpdateState
import app.airhand.android.data.LocalDeviceIdentity
import app.airhand.android.data.SavedDevice
import app.airhand.android.data.SettingsStore
import app.airhand.android.data.UnifiedDevice
import app.airhand.android.data.mergeUnifiedDevices
import app.airhand.android.host.HostState
import app.airhand.android.ui.AuthDialog
import app.airhand.android.ui.AuthModalMode
import app.airhand.android.ui.EditTextDialog
import app.airhand.android.ui.Logo
import app.airhand.android.ui.Messages
import app.airhand.android.ui.OsAvatar
import app.airhand.android.ui.ServerPill
import app.airhand.android.ui.session.SessionActivity
import app.airhand.android.ui.theme.AirhandTheme
import app.airhand.android.ui.theme.Brand
import app.airhand.android.ui.theme.Mono
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class TvActivity : AirhandActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        AirhandApp.instance.updater.autoCheck()
        setContent {
            AirhandTheme(dark = true) {
                var settings by remember { mutableStateOf(false) }
                var focusUpdate by remember { mutableStateOf(false) }
                Surface(color = MaterialTheme.colorScheme.background, modifier = Modifier.fillMaxSize()) {
                    if (settings) TvSettings(focusUpdate = focusUpdate, onBack = { settings = false })
                    else TvHome(onSettings = { update -> focusUpdate = update; settings = true })
                }
            }
        }
    }
}

@Composable
private fun TvHome(onSettings: (Boolean) -> Unit) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val server by app.controller.server.collectAsState()
    val devices by app.devices.flow.collectAsState()
    val acct by app.account.state.collectAsState()
    val hostStatus by HostState.flow.collectAsState()
    val savedHostCode = remember(hostStatus.code) {
        app.hostCodes.load()?.code?.takeIf { it > 0 }?.toString()?.padStart(6, '0')
    }
    val localIdentity = LocalDeviceIdentity(
        deviceId = acct.hostBinding?.deviceId,
        code = hostStatus.code?.padStart(6, '0') ?: savedHostCode,
        hostKey = acct.hostKey ?: acct.hostBinding?.hostKey ?: hostStatus.hostKey,
    )
    val session by app.session.collectAsState()
    val phase = session?.phase?.collectAsState()?.value
    var code by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    val firstKey = remember { FocusRequester() }
    var opened by remember { mutableStateOf<RemoteSession?>(null) }
    var deleting by remember { mutableStateOf<SavedDevice?>(null) }
    var pairingFor by remember { mutableStateOf<String?>(null) }
    val cardFocus = remember { HashMap<String, FocusRequester>() }
    var refocus by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(Unit) { runCatching { firstKey.requestFocus() } }
    LaunchedEffect(session, phase) {
        val s = session ?: return@LaunchedEffect
        when (phase) {
            is RemoteSession.Phase.Live -> if (opened !== s) {
                opened = s
                ctx.startActivity(Intent(ctx, SessionActivity::class.java))
            }
            is RemoteSession.Phase.Failed -> {
                error = Messages.problem(ctx, phase.reason)
                if (phase.reason.needsPairing) {
                    pairingFor = s.code
                    code = ""
                }
                app.endSession(s)
            }
            else -> {}
        }
    }

    val busy = phase is RemoteSession.Phase.Connecting
    val waitingCode = session?.code.takeIf { phase is RemoteSession.Phase.WaitingHost }

    fun connect(c: String) {
        pairingFor?.let { target ->
            if (c.length != 6) return
            pairingFor = null
            error = null
            code = ""
            app.startSession(target, RemoteSession.Mode.TV, pairing = c)
            return
        }
        val parsed = Code.parse(c) ?: run {
            error = ctx.getString(R.string.problem_invalid_code)
            return
        }
        error = null
        app.startSession(parsed, RemoteSession.Mode.TV)
    }

    fun type(d: Char) {
        if (busy || code.length >= 6) return
        error = null
        code += d
        if (code.length == 6) connect(code)
    }

    BackHandler(enabled = session != null && (busy || waitingCode != null)) { app.endSession() }
    BackHandler(enabled = pairingFor != null && session == null) {
        pairingFor = null
        code = ""
        error = null
    }

    fun delete(d: SavedDevice) {
        val i = devices.indexOfFirst { it.code == d.code }
        val rest = devices.filter { it.code != d.code }
        if (session?.code == d.code) app.endSession()
        app.devices.delete(d.code)
        cardFocus.remove(d.code)
        refocus = rest.getOrNull(i.coerceIn(0, (rest.size - 1).coerceAtLeast(0)))?.code ?: ""
    }

    LaunchedEffect(refocus) {
        val target = refocus ?: return@LaunchedEffect
        delay(150)
        runCatching { (cardFocus[target] ?: firstKey).requestFocus() }
        refocus = null
    }

    Row(
        Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .onPreviewKeyEvent { e ->
                if (e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                val k = e.key.nativeKeyCode
                when {
                    k in AndroidKeyEvent.KEYCODE_0..AndroidKeyEvent.KEYCODE_9 -> {
                        type('0' + (k - AndroidKeyEvent.KEYCODE_0)); true
                    }
                    k in AndroidKeyEvent.KEYCODE_NUMPAD_0..AndroidKeyEvent.KEYCODE_NUMPAD_9 -> {
                        type('0' + (k - AndroidKeyEvent.KEYCODE_NUMPAD_0)); true
                    }
                    k == AndroidKeyEvent.KEYCODE_DEL -> {
                        code = code.dropLast(1); true
                    }
                    else -> false
                }
            }
            .padding(horizontal = 56.dp, vertical = 28.dp),
    ) {
        Column(Modifier.weight(1f).fillMaxHeight()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Logo(44.dp)
                Spacer(Modifier.width(16.dp))
                Text(stringResource(R.string.app_name), style = MaterialTheme.typography.headlineMedium)
                Spacer(Modifier.width(20.dp))
                ServerPill(server)
            }
            Spacer(Modifier.height(20.dp))
            Text(
                stringResource(if (pairingFor != null) R.string.pairing_title else R.string.tv_enter_code),
                style = MaterialTheme.typography.titleLarge,
            )
            Spacer(Modifier.height(2.dp))
            Text(
                stringResource(if (pairingFor != null) R.string.pairing_hint else R.string.tv_enter_code_hint),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
            Spacer(Modifier.height(14.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                for (i in 0 until 6) {
                    if (i == 3) Spacer(Modifier.width(8.dp))
                    Box(
                        Modifier
                            .size(width = 50.dp, height = 56.dp)
                            .clip(RoundedCornerShape(12.dp))
                            .background(MaterialTheme.colorScheme.surfaceContainerHighest)
                            .border(
                                2.dp,
                                if (error != null) MaterialTheme.colorScheme.error else if (i == code.length) MaterialTheme.colorScheme.primary else Color.Transparent,
                                RoundedCornerShape(12.dp),
                            ),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(code.getOrNull(i)?.toString() ?: "", fontFamily = Mono, fontSize = 30.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
                if (busy) {
                    Spacer(Modifier.width(20.dp))
                    CircularProgressIndicator(Modifier.size(32.dp))
                }
            }
            Text(
                error ?: "",
                color = if (error != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                modifier = Modifier.padding(top = 6.dp).height(22.dp),
            )
            Spacer(Modifier.height(6.dp))
            val rows = listOf("123", "456", "789")
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                rows.forEachIndexed { r, row ->
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        row.forEachIndexed { c, d ->
                            TvKey(d.toString(), if (r == 0 && c == 0) Modifier.focusRequester(firstKey) else Modifier) { type(d) }
                        }
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    TvKey(icon = Icons.AutoMirrored.Outlined.Backspace) { code = code.dropLast(1); error = null }
                    TvKey("0") { type('0') }
                    TvKey(stringResource(R.string.connect), accent = true, enabled = code.length == 6 && !busy, wide = true) { connect(code) }
                }
            }
        }

        Spacer(Modifier.width(56.dp))

        Column(Modifier.weight(1f).fillMaxHeight()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.tv_recent), style = MaterialTheme.typography.titleLarge)
                    acct.session?.let { sess ->
                        Text(
                            stringResource(R.string.account_badge, sess.user.label),
                            color = MaterialTheme.colorScheme.primary,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
                val update by app.updater.state.collectAsState()
                val hasUpdate = update is UpdateState.Available
                val settingsLabel = (update as? UpdateState.Available)?.let { stringResource(R.string.update_found, it.release.version) }
                    ?: stringResource(R.string.tab_settings)
                TvKey(settingsLabel, icon = Icons.Outlined.Settings, accent = hasUpdate, wide = true) { onSettings(hasUpdate) }
            }
            Spacer(Modifier.height(16.dp))
            val unifiedDevices = mergeUnifiedDevices(
                signedIn = acct.signedIn,
                cloud = acct.cloud,
                localDevices = devices,
                localIdentity = localIdentity,
            )
            if (unifiedDevices.isEmpty()) {
                Text(stringResource(R.string.tv_recent_empty), color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            LazyColumn(Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                items(unifiedDevices, key = { it.key }) { item ->
                    when (item) {
                        is UnifiedDevice.Owned -> {
                            val d = item.device
                            TvCloudCard(
                                title = d.label,
                                hostname = d.liveName?.takeIf { it.isNotBlank() } ?: d.hostName,
                                subtitle = buildString {
                                    append(Code.format(d.code))
                                    append(" · ")
                                    append(stringResource(if (d.online) R.string.account_online else R.string.account_offline))
                                    if (d.displayOs.isNotBlank()) {
                                        append(" · ")
                                        append(d.displayOs)
                                    }
                                },
                                os = d.displayOs,
                                online = d.online,
                                waiting = waitingCode == d.code,
                                connecting = busy && session?.code == d.code,
                            ) {
                                if (waitingCode == d.code) {
                                    app.endSession()
                                } else {
                                    error = null
                                    app.startSession(d.code, mode = RemoteSession.Mode.TV, hostKey = d.hostKey)
                                }
                            }
                        }
                        is UnifiedDevice.CloudSaved -> {
                            val d = item.device
                            TvCloudCard(
                                title = d.label,
                                hostname = d.hostName,
                                subtitle = listOf(Code.format(d.code), d.hostOs).filter { it.isNotBlank() }.joinToString(" · "),
                                os = d.hostOs,
                                online = null,
                                waiting = waitingCode == d.code,
                                connecting = busy && session?.code == d.code,
                            ) {
                                if (waitingCode == d.code) {
                                    app.endSession()
                                } else {
                                    error = null
                                    app.startSession(d.code, mode = RemoteSession.Mode.TV, hostKey = d.hostKey, resume = d.resume)
                                }
                            }
                        }
                        is UnifiedDevice.Local -> {
                            val d = item.device
                            val focus = cardFocus.getOrPut(d.code) { FocusRequester() }
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                TvDeviceCard(
                                    d,
                                    waiting = waitingCode == d.code,
                                    connecting = busy && session?.code == d.code,
                                    modifier = Modifier.weight(1f).focusRequester(focus),
                                    onDelete = { deleting = d },
                                ) {
                                    if (waitingCode == d.code) app.endSession() else connect(d.code)
                                }
                                Spacer(Modifier.width(14.dp))
                                TvKey(icon = Icons.Outlined.DeleteOutline) { deleting = d }
                            }
                        }
                    }
                }
            }
            if (unifiedDevices.any { it is UnifiedDevice.Local }) {
                Spacer(Modifier.height(10.dp))
                Text(stringResource(R.string.tv_device_delete_hint), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
            }
        }
    }

    deleting?.let { d ->
        val focus = remember { FocusRequester() }
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text(stringResource(R.string.device_delete_title)) },
            text = { Text(stringResource(R.string.device_delete_text, d.title().ifBlank { Code.format(d.code) })) },
            confirmButton = {
                TextButton(
                    onClick = {
                        deleting = null
                        delete(d)
                    },
                    modifier = Modifier.focusRequester(focus),
                ) { Text(stringResource(R.string.delete), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text(stringResource(R.string.cancel)) } },
        )
        LaunchedEffect(Unit) {
            delay(100)
            runCatching { focus.requestFocus() }
        }
    }
}

@Composable
private fun TvCloudCard(
    title: String,
    hostname: String? = null,
    subtitle: String,
    os: String,
    online: Boolean?,
    waiting: Boolean,
    connecting: Boolean,
    onClick: () -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(16.dp)
    Surface(
        shape = shape,
        color = if (focused) MaterialTheme.colorScheme.primary.copy(alpha = 0.2f) else MaterialTheme.colorScheme.surfaceContainer,
        modifier = Modifier
            .fillMaxWidth()
            .border(
                width = if (focused) 2.dp else 1.dp,
                color = if (focused) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
                shape = shape,
            )
            .onFocusChanged { focused = it.isFocused }
            .clickOnCenter(onClick)
            .focusable(),
    ) {
        Row(
            Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OsAvatar(
                os,
                hostname = hostname,
                name = title,
                badgeRing = MaterialTheme.colorScheme.surfaceContainer,
            )
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (online != null) {
                        Box(
                            Modifier
                                .size(8.dp)
                                .clip(androidx.compose.foundation.shape.CircleShape)
                                .background(if (online) Brand.good else MaterialTheme.colorScheme.outline),
                        )
                    }
                    Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Text(
                    if (waiting) stringResource(R.string.device_waiting) else subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (waiting) Brand.warn else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (connecting) {
                Spacer(Modifier.width(8.dp))
                CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            }
        }
    }
}

@Composable
private fun TvDeviceCard(
    d: SavedDevice,
    waiting: Boolean,
    connecting: Boolean,
    modifier: Modifier = Modifier,
    onDelete: () -> Unit,
    onClick: () -> Unit,
) {
    val ctx = LocalContext.current
    var focused by remember { mutableStateOf(false) }
    val longPress = remember { booleanArrayOf(false) }
    Row(
        modifier
            .fillMaxWidth()
            .scale(if (focused) 1.03f else 1f)
            .clip(RoundedCornerShape(18.dp))
            .background(if (focused) MaterialTheme.colorScheme.surfaceContainerHighest else MaterialTheme.colorScheme.surfaceContainer)
            .border(2.dp, if (focused) Color.White else Color.Transparent, RoundedCornerShape(18.dp))
            .onFocusChanged { focused = it.isFocused }
            .onPreviewKeyEvent { e ->
                val k = e.key.nativeKeyCode
                when {
                    k == AndroidKeyEvent.KEYCODE_MENU -> {
                        if (e.type == KeyEventType.KeyUp) onDelete()
                        true
                    }
                    k == AndroidKeyEvent.KEYCODE_DPAD_CENTER || k == AndroidKeyEvent.KEYCODE_ENTER || k == AndroidKeyEvent.KEYCODE_NUMPAD_ENTER -> {
                        when (e.type) {
                            KeyEventType.KeyDown -> longPress[0] = e.nativeKeyEvent.repeatCount > 0
                            KeyEventType.KeyUp -> {
                                if (longPress[0]) onDelete() else onClick()
                                longPress[0] = false
                            }
                        }
                        true
                    }
                    else -> false
                }
            }
            .focusable()
            .padding(16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        OsAvatar(
            d.hostOs,
            52.dp,
            hostname = d.hostName,
            name = d.alias,
            badgeRing = if (focused) MaterialTheme.colorScheme.surfaceContainerHighest else MaterialTheme.colorScheme.surfaceContainer,
        )
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f)) {
            Text(d.title().ifBlank { Code.format(d.code) }, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                listOf(Code.format(d.code), d.hostOs, Messages.ago(ctx, d.lastUsed)).filter { it.isNotBlank() }.joinToString(" · "),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodyMedium,
                maxLines = 1,
            )
            if (waiting) Text(stringResource(R.string.device_waiting_tv), color = Brand.warn, style = MaterialTheme.typography.bodyMedium)
        }
        if (connecting) CircularProgressIndicator(Modifier.size(28.dp))
    }
}

fun Modifier.clickOnCenter(onClick: () -> Unit): Modifier = onPreviewKeyEvent { e ->
    val k = e.key.nativeKeyCode
    if (k == AndroidKeyEvent.KEYCODE_DPAD_CENTER || k == AndroidKeyEvent.KEYCODE_ENTER || k == AndroidKeyEvent.KEYCODE_NUMPAD_ENTER) {
        if (e.type == KeyEventType.KeyUp) onClick()
        true
    } else {
        false
    }
}

@Composable
private fun TvKey(
    label: String? = null,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    accent: Boolean = false,
    enabled: Boolean = true,
    wide: Boolean = false,
    height: androidx.compose.ui.unit.Dp = 48.dp,
    onClick: () -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    val bg = when {
        focused -> Color.White
        accent && enabled -> MaterialTheme.colorScheme.primary
        else -> MaterialTheme.colorScheme.surfaceContainerHigh
    }
    val fg = when {
        focused -> Color(0xFF101412)
        !enabled -> MaterialTheme.colorScheme.onSurface.copy(alpha = 0.4f)
        else -> MaterialTheme.colorScheme.onSurface
    }
    Row(
        modifier
            .height(height)
            .then(if (wide) Modifier else Modifier.width(if (label != null && label.length > 1) 120.dp else 76.dp))
            .scale(if (focused) 1.06f else 1f)
            .clip(RoundedCornerShape(14.dp))
            .background(bg)
            .onFocusChanged { focused = it.isFocused }
            .clickOnCenter { if (enabled) onClick() }
            .focusable()
            .padding(horizontal = 18.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        icon?.let { Icon(it, label, tint = fg) }
        if (icon != null && label != null && wide) Spacer(Modifier.width(10.dp))
        if (label != null && (icon == null || wide)) Text(label, color = fg, fontSize = 22.sp, fontWeight = FontWeight.Medium)
    }
}

@Composable
private fun TvSettings(focusUpdate: Boolean, onBack: () -> Unit) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val s = app.settings.value
    val acct by app.account.state.collectAsState()
    var name by remember { mutableStateOf(s.deviceName) }
    val currentLanguage by rememberAppLanguage()
    var language by remember(currentLanguage) { mutableStateOf(currentLanguage) }
    val defaultName = remember { SettingsStore.defaultDeviceName(ctx) }
    var tvAuthMode by remember { mutableStateOf<AuthModalMode?>(null) }
    val focusUpdater = focusUpdate && app.updater.enabled
    val first = remember { FocusRequester() }
    val save = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
    BackHandler(onBack = onBack)

    Column(
        Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 96.dp, vertical = 28.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.tab_settings), style = MaterialTheme.typography.headlineMedium)
            Spacer(Modifier.width(24.dp))
            Text(stringResource(R.string.tv_edit_hint), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Spacer(Modifier.height(16.dp))
        TvTextSetting(
            title = stringResource(R.string.device_name),
            value = name,
            emptyText = defaultName,
            supporting = stringResource(R.string.device_name_hint),
            modifier = if (focusUpdater) Modifier else Modifier.focusRequester(first),
        ) { name = it }
        Spacer(Modifier.height(12.dp))
        TvOptions(stringResource(R.string.settings_language)) {
            AppLanguage.entries.forEach { option ->
                TvOption(languageName(option), language == option, Modifier.focusProperties { down = save }) {
                    language = option
                }
            }
        }
        Spacer(Modifier.height(16.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            TvKey(
                stringResource(R.string.save),
                modifier = Modifier.focusRequester(save),
                accent = true,
                wide = true,
            ) {
                app.updateSettings {
                    it.copy(deviceName = name.trim())
                }
                if (language != currentLanguage) app.language = language
                onBack()
            }
            TvKey(stringResource(R.string.cancel), wide = true) { onBack() }
        }
        Spacer(Modifier.height(24.dp))
        Text(stringResource(R.string.settings_account), style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(8.dp))
        val sess = acct.session
        if (sess != null) {
            Text(
                stringResource(R.string.account_signed_in_summary, sess.user.label, sess.user.username),
                color = MaterialTheme.colorScheme.onSurface,
            )
            Text(
                stringResource(R.string.account_tv_manage_hint),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.bodySmall,
            )
            Spacer(Modifier.height(12.dp))
            val upgradeUrl = (acct.apiUrl ?: acct.serverInfo?.publicApiUrl)
                ?.trimEnd('/')
                ?.takeIf { it.startsWith("https://") || it.startsWith("http://") }
                ?.let { "$it/manage/account/upgrade" }
            Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                TvKey(stringResource(R.string.account_sync_now), wide = true, enabled = !acct.loading) {
                    scope.launch { runCatching { app.account.refreshDevices() } }
                }
                if (upgradeUrl != null) {
                    TvKey(stringResource(R.string.account_upgrade_plan), wide = true) {
                        runCatching {
                            ctx.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(upgradeUrl)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                        }
                    }
                }
                TvKey(stringResource(R.string.account_sign_out), wide = true) {
                    scope.launch { app.account.logout() }
                }
            }
        } else {
            val needsSetup = acct.serverInfo?.needsSetup == true
            Text(
                stringResource(if (needsSetup) R.string.account_setup_needed else R.string.account_signed_out_summary),
                color = if (needsSetup) Brand.warn else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(12.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                TvKey(
                    stringResource(if (needsSetup) R.string.account_setup_submit else R.string.account_sign_in_password),
                    accent = true,
                    wide = true,
                ) {
                    tvAuthMode = AuthModalMode.LOGIN
                }
                if (!needsSetup) {
                    TvKey(stringResource(R.string.account_register_now), wide = true) {
                        tvAuthMode = AuthModalMode.REGISTER
                    }
                }
            }
        }
        if (app.updater.enabled) TvUpdate(if (focusUpdater) Modifier.focusRequester(first) else Modifier)
        Spacer(Modifier.height(24.dp))
        Text(stringResource(R.string.data_note), color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            stringResource(R.string.version_value, app.packageManager.getPackageInfo(app.packageName, 0).versionName ?: "", Native.protocolVersion()),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }

    tvAuthMode?.let { mode ->
        AuthDialog(
            initialMode = mode,
            showBrowserOAuth = false,
            onDismiss = { tvAuthMode = null },
        )
    }
}

/** 浏览时只聚焦普通按钮。按确认才创建输入框；完成后只改草稿，整页保存时再一起应用。 */
@Composable
private fun TvTextSetting(
    title: String,
    value: String,
    supporting: String,
    modifier: Modifier = Modifier,
    emptyText: String = "",
    keyboardType: KeyboardType = KeyboardType.Text,
    validate: (String) -> String? = { null },
    onChange: (String) -> Unit,
) {
    var editing by remember { mutableStateOf(false) }
    var focused by remember { mutableStateOf(false) }
    val colors = MaterialTheme.colorScheme
    val fg = if (focused) colors.background else colors.onSurface
    val error = validate(value)
    Row(
        modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(if (focused) Color.White else colors.surfaceContainerHigh)
            .onFocusChanged { focused = it.isFocused }
            .clickable(role = Role.Button) { editing = true }
            .padding(horizontal = 18.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 16.dp)) {
            Text(title, color = fg, style = MaterialTheme.typography.titleMedium)
            Text(
                error ?: value.ifBlank { emptyText },
                color = if (error != null) colors.error else fg.copy(alpha = 0.75f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Icon(Icons.Outlined.Edit, null, tint = fg)
    }
    if (editing) {
        EditTextDialog(
            title = title,
            initial = value,
            supporting = supporting,
            placeholder = emptyText,
            keyboardType = keyboardType,
            validate = validate,
            confirmLabel = stringResource(R.string.tv_done),
            onDismiss = { editing = false },
            onSave = {
                onChange(it.trim())
                editing = false
            },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TvUpdate(actionModifier: Modifier) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val updater = app.updater
    val state by updater.state.collectAsState()
    val s by app.settings.flow.collectAsState()
    val release = state.release
    val editable = state !is UpdateState.Downloading && state !is UpdateState.Installing
    var proxyDialog by remember { mutableStateOf(false) }
    if (proxyDialog) UpdateProxyDialog(s.updateProxy) { proxyDialog = false }
    Spacer(Modifier.height(24.dp))
    Text(stringResource(R.string.update_title), style = MaterialTheme.typography.titleLarge)
    Spacer(Modifier.height(8.dp))
    Text(Messages.update(ctx, state), color = if (state is UpdateState.Failed) Brand.warn else MaterialTheme.colorScheme.onSurfaceVariant)
    Spacer(Modifier.height(12.dp))
    FlowRow(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        val action = when {
            state is UpdateState.Installing -> stringResource(R.string.update_continue)
            release != null && updater.canInstall -> stringResource(R.string.update_install, release.version)
            release != null -> stringResource(R.string.update_download, release.version)
            else -> stringResource(R.string.update_check)
        }
        TvKey(action, actionModifier, accent = release != null, enabled = state !is UpdateState.Checking && state !is UpdateState.Downloading, wide = true) {
            if (release != null || state is UpdateState.Installing) updater.install(ctx) else updater.check()
        }
        val channel = if (s.updateChannel == UpdateChannel.STABLE) R.string.update_channel_stable else R.string.update_channel_prerelease
        TvKey("${stringResource(R.string.update_channel)}: ${stringResource(channel)}", wide = true, enabled = editable) {
            app.updateSettings {
                it.copy(updateChannel = if (it.updateChannel == UpdateChannel.STABLE) UpdateChannel.PRERELEASE else UpdateChannel.STABLE)
            }
        }
        if (updater.supportsProxy) {
            TvKey("${stringResource(R.string.update_proxy)}: ${updateProxyName(s.updateProxy)}", wide = true, enabled = editable) {
                proxyDialog = true
            }
        }
        TvKey("${stringResource(R.string.update_auto)}: ${stringResource(if (s.checkUpdates) R.string.on else R.string.off)}", wide = true) {
            app.updateSettings { it.copy(checkUpdates = !it.checkUpdates) }
        }
    }
    Spacer(Modifier.height(8.dp))
    Text(
        stringResource(if (s.updateChannel == UpdateChannel.STABLE) R.string.update_channel_stable_desc else R.string.update_channel_prerelease_desc),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    if (release != null) Text(stringResource(R.string.update_restart_note), color = MaterialTheme.colorScheme.onSurfaceVariant)
}
