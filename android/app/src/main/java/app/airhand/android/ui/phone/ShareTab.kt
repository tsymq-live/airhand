package app.airhand.android.ui.phone

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ScreenShare
import androidx.compose.material.icons.automirrored.outlined.VolumeUp
import androidx.compose.material.icons.outlined.BatteryAlert
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.DesktopWindows
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.Notifications
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.TouchApp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.RemoteSession
import app.airhand.android.core.Code
import app.airhand.android.core.ServerState
import app.airhand.android.host.HostService
import app.airhand.android.host.HostState
import app.airhand.android.host.InputService
import app.airhand.android.ui.AuthModalMode
import app.airhand.android.ui.CodeInput
import app.airhand.android.ui.ConfirmDialog
import app.airhand.android.ui.IconBadge
import app.airhand.android.ui.Messages
import app.airhand.android.ui.SectionTitle
import app.airhand.android.ui.ServerPill
import app.airhand.android.ui.SettingsCard
import app.airhand.android.ui.session.SessionActivity
import app.airhand.android.ui.terminal.TerminalActivity
import app.airhand.android.ui.theme.Brand
import app.airhand.android.ui.theme.CodeStyle
import app.airhand.android.ui.theme.Mono
import kotlinx.coroutines.launch

@Composable
fun ShareTab(
    modifier: Modifier,
    snackbar: SnackbarHostState,
    code: String,
    onCodeChange: (String) -> Unit,
    connectError: Pair<String?, String>?,
    onClearConnectError: () -> Unit,
    onConnect: (String) -> Unit,
    onOpenTerminal: (String) -> Unit,
    onCloseTerminal: () -> Unit,
    onOpenAuth: (AuthModalMode) -> Unit = {},
) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val st by HostState.flow.collectAsState()
    val server by app.controller.server.collectAsState()
    val acct by app.account.state.collectAsState()
    val session by app.session.collectAsState()
    val phase = session?.phase?.collectAsState()?.value
    val terminal by app.terminal.collectAsState()
    val termPhase = terminal?.phase?.collectAsState()?.value
    var serverDetails by remember { mutableStateOf(false) }
    var confirmStop by remember { mutableStateOf(false) }
    var confirmNewCode by remember { mutableStateOf(false) }
    var confirmKick by remember { mutableStateOf(false) }
    var confirmForget by remember { mutableStateOf(false) }
    var confirmUnbind by remember { mutableStateOf(false) }
    var bindingBusy by remember { mutableStateOf(false) }
    val pairing by app.pairing.flow.collectAsState()
    var showA11yGuide by remember { mutableStateOf(false) }
    val perms = rememberPermissions()
    val savedCode = remember(st.running, st.code) { app.hostCodes.load()?.code?.toString() }
    val busyCode = session?.code.takeIf { phase is RemoteSession.Phase.Connecting }
    val termBusyCode = terminal?.code.takeIf { termPhase is RemoteSession.Phase.Connecting }

    val projection = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        val data = r.data
        if (r.resultCode == Activity.RESULT_OK && data != null) {
            HostService.start(ctx, r.resultCode, data)
        } else {
            scope.launch { snackbar.showSnackbar(ctx.getString(R.string.share_cancelled)) }
        }
    }
    fun askProjection() {
        val mpm = ctx.getSystemService(Context.MEDIA_PROJECTION_SERVICE) as MediaProjectionManager
        projection.launch(mpm.createScreenCaptureIntent())
    }
    val runtime = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        perms.refresh()
        askProjection()
    }
    fun start() {
        HostState.update { it.copy(stoppedReason = null) }
        val needed = buildList {
            if (Build.VERSION.SDK_INT >= 33 && !perms.notifications) add(Manifest.permission.POST_NOTIFICATIONS)
            if (Build.VERSION.SDK_INT >= 29 && !perms.audio) add(Manifest.permission.RECORD_AUDIO)
        }
        if (needed.isNotEmpty()) runtime.launch(needed.toTypedArray()) else askProjection()
    }

    Column(
        modifier
            .verticalScroll(rememberScrollState())
            .padding(bottom = 24.dp),
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .padding(start = 20.dp, end = 16.dp, top = 16.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                stringResource(R.string.tab_share),
                style = MaterialTheme.typography.titleLarge,
            )
            ServerPill(if (st.running) st.server else server) { serverDetails = true }
        }

        val s = session
        if (s != null && (phase is RemoteSession.Phase.Live || phase is RemoteSession.Phase.Reconnecting)) {
            ActiveSessionCard(
                name = s.hostName.collectAsState().value.ifBlank { Code.format(s.code) },
                os = s.hostOs.collectAsState().value,
                onOpen = { ctx.startActivity(Intent(ctx, SessionActivity::class.java)) },
                onDisconnect = { app.endSession(s) },
            )
        }
        val t = terminal
        if (t != null && (termPhase is RemoteSession.Phase.Live || termPhase is RemoteSession.Phase.Reconnecting)) {
            ActiveSessionCard(
                name = t.hostName.collectAsState().value.ifBlank { Code.format(t.code) },
                os = t.hostOs.collectAsState().value,
                status = stringResource(R.string.terminal_active),
                action = stringResource(R.string.terminal_close),
                onOpen = { ctx.startActivity(Intent(ctx, TerminalActivity::class.java)) },
                onDisconnect = onCloseTerminal,
            )
        }

        if (!st.running && server is ServerState.Disconnected) {
            ServerProblemCard((server as ServerState.Disconnected).let { Messages.problem(ctx, it.reason) })
        }

        if (!st.running) {
            ConnectCodeCard(
                app = app,
                snackbar = snackbar,
                code = code,
                onCodeChange = onCodeChange,
                connectError = connectError,
                onClearConnectError = onClearConnectError,
                busyCode = busyCode,
                termBusyCode = termBusyCode,
                onConnect = onConnect,
                onOpenTerminal = onOpenTerminal,
            )

            SectionTitle(stringResource(R.string.share_title))
            SettingsCard(Modifier.padding(horizontal = 16.dp)) {
                Column(Modifier.padding(18.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Box(
                        Modifier
                            .size(52.dp)
                            .clip(CircleShape)
                            .background(MaterialTheme.colorScheme.primaryContainer),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            Icons.AutoMirrored.Outlined.ScreenShare,
                            null,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(26.dp),
                        )
                    }
                    Spacer(Modifier.height(12.dp))
                    Text(
                        stringResource(R.string.share_intro_title),
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(5.dp))
                    Text(
                        stringResource(R.string.share_intro_body),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(12.dp))
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        ShareQuickPermChip(
                            label = stringResource(R.string.perm_control),
                            granted = perms.accessibility,
                        )
                        if (Build.VERSION.SDK_INT >= 29) {
                            ShareQuickPermChip(
                                label = stringResource(R.string.perm_audio),
                                granted = perms.audio,
                            )
                        }
                    }
                    st.stoppedReason?.let {
                        Spacer(Modifier.height(10.dp))
                        Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center)
                    }
                    Spacer(Modifier.height(14.dp))
                    Button(
                        onClick = { start() },
                        shape = RoundedCornerShape(14.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(48.dp),
                    ) {
                        Icon(Icons.AutoMirrored.Outlined.ScreenShare, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.share_start), style = MaterialTheme.typography.titleSmall)
                    }
                }
            }

            if (savedCode != null) {
                SettingsCard(Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp)) {
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 18.dp, vertical = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                stringResource(R.string.share_your_code),
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            Text(
                                Code.format(savedCode),
                                fontFamily = Mono,
                                fontSize = 26.sp,
                                fontWeight = FontWeight.SemiBold,
                                letterSpacing = 1.5.sp,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            Text(
                                stringResource(R.string.share_saved_code_hint),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Surface(
                            shape = CircleShape,
                            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.75f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.25f)),
                            modifier = Modifier
                                .clip(CircleShape)
                                .clickable {
                                    app.clipboard.write(Code.format(savedCode))
                                    scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                                },
                        ) {
                            Row(
                                Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                            ) {
                                Icon(Icons.Outlined.ContentCopy, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.primary)
                                Text(
                                    stringResource(R.string.copy),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                            }
                        }
                    }
                }
            }
        } else {
            SharingCard(
                code = st.code,
                server = st.server,
                onCopy = {
                    st.code?.let { app.clipboard.write(Code.format(it)) }
                    scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                },
                onShare = {
                    st.code?.let { c ->
                        val p = pairing?.takeIf { !it.locked }?.code
                        val text = if (p != null) {
                            ctx.getString(R.string.share_codes_message, Code.format(c), Code.format(p))
                        } else {
                            ctx.getString(R.string.share_code_message, Code.format(c))
                        }
                        ctx.startActivity(
                            Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null),
                        )
                    }
                },
            )

            PairingCard(
                code = pairing?.code,
                locked = pairing?.locked == true,
                paired = pairing?.paired?.size ?: 0,
                onCopy = {
                    pairing?.code?.let { app.clipboard.write(Code.format(it)) }
                    scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                },
                onNewCode = { HostService.newPairingCode() },
                onForget = { confirmForget = true },
            )

            SectionTitle(stringResource(R.string.share_viewers))
            SettingsCard(Modifier.padding(horizontal = 16.dp)) {
                if (st.viewers.isEmpty()) {
                    Text(
                        stringResource(R.string.share_no_viewers),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(18.dp),
                    )
                } else {
                    Column(Modifier.padding(vertical = 8.dp)) {
                        st.viewers.forEach { v ->
                            Row(Modifier.padding(horizontal = 18.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                                Box(Modifier.size(8.dp).clip(CircleShape).background(Brand.good))
                                Spacer(Modifier.width(12.dp))
                                Column(Modifier.weight(1f)) {
                                    Text(v.name.ifBlank { stringResource(R.string.unknown_device) }, style = MaterialTheme.typography.bodyLarge)
                                    Text(
                                        "${v.ip} · " + stringResource(R.string.session_safety, v.safety),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                        }
                        HorizontalDivider(Modifier.padding(vertical = 4.dp), color = MaterialTheme.colorScheme.outlineVariant)
                        TextButton(onClick = { confirmKick = true }, modifier = Modifier.padding(horizontal = 8.dp)) {
                            Text(stringResource(R.string.share_kick_all), color = MaterialTheme.colorScheme.error)
                        }
                    }
                }
            }

            Spacer(Modifier.height(14.dp))
            Row(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedButton(
                    onClick = { confirmNewCode = true },
                    modifier = Modifier.weight(1f).height(48.dp),
                    shape = RoundedCornerShape(14.dp),
                    enabled = st.server == ServerState.Connected,
                ) {
                    Icon(Icons.Outlined.Refresh, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.share_new_code_button), maxLines = 1)
                }
                Button(
                    onClick = { if (st.viewers.isEmpty()) HostService.stop(ctx) else confirmStop = true },
                    modifier = Modifier.weight(1f).height(48.dp),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                ) {
                    Text(stringResource(R.string.share_stop))
                }
            }

            Spacer(Modifier.height(16.dp))
            ConnectCodeCard(
                app = app,
                snackbar = snackbar,
                code = code,
                onCodeChange = onCodeChange,
                connectError = connectError,
                onClearConnectError = onClearConnectError,
                busyCode = busyCode,
                termBusyCode = termBusyCode,
                onConnect = onConnect,
                onOpenTerminal = onOpenTerminal,
            )
        }

        HostBindingCard(
            boundOwner = acct.hostBinding?.let {
                acct.session?.user?.label ?: acct.serverAccount?.username ?: it.ownerUserId.take(8)
            },
            signedInUser = acct.session?.user?.label,
            busy = bindingBusy || acct.loading,
            onSignIn = { onOpenAuth(AuthModalMode.LOGIN) },
            onBind = {
                bindingBusy = true
                scope.launch {
                    val currentCode = st.code?.toIntOrNull() ?: app.hostCodes.load()?.code
                    val err = runCatching { app.account.bindThisDevice(currentCode = currentCode) }.exceptionOrNull()
                    bindingBusy = false
                    snackbar.showSnackbar(err?.message ?: ctx.getString(R.string.account_bind_done))
                }
            },
            onUnbind = { confirmUnbind = true },
        )

        SectionTitle(stringResource(R.string.permissions))
        SettingsCard(Modifier.padding(horizontal = 16.dp)) {
            Column(Modifier.padding(vertical = 4.dp)) {
                PermissionRow(
                    icon = Icons.Outlined.TouchApp,
                    title = stringResource(R.string.perm_control),
                    desc = stringResource(R.string.perm_control_desc),
                    granted = perms.accessibility,
                    action = stringResource(R.string.turn_on),
                    onAction = { showA11yGuide = true },
                )
                if (Build.VERSION.SDK_INT >= 29) {
                    HorizontalDivider(
                        Modifier.padding(start = 68.dp),
                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f),
                    )
                    PermissionRow(
                        icon = Icons.AutoMirrored.Outlined.VolumeUp,
                        title = stringResource(R.string.perm_audio),
                        desc = stringResource(R.string.perm_audio_desc),
                        granted = perms.audio,
                        action = stringResource(R.string.allow),
                        onAction = { runtime.launch(arrayOf(Manifest.permission.RECORD_AUDIO)) },
                        problem = st.audioProblem.takeIf { st.running },
                    )
                }
                if (Build.VERSION.SDK_INT >= 33) {
                    HorizontalDivider(
                        Modifier.padding(start = 68.dp),
                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f),
                    )
                    PermissionRow(
                        icon = Icons.Outlined.Notifications,
                        title = stringResource(R.string.perm_notifications),
                        desc = stringResource(R.string.perm_notifications_desc),
                        granted = perms.notifications,
                        action = stringResource(R.string.allow),
                        onAction = { runtime.launch(arrayOf(Manifest.permission.POST_NOTIFICATIONS)) },
                    )
                }
                HorizontalDivider(
                    Modifier.padding(start = 68.dp),
                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f),
                )
                PermissionRow(
                    icon = Icons.Outlined.BatteryAlert,
                    title = stringResource(R.string.perm_battery),
                    desc = stringResource(R.string.perm_battery_desc),
                    granted = perms.battery,
                    action = stringResource(R.string.allow),
                    onAction = { requestIgnoreBattery(ctx) },
                )
            }
        }
    }

    if (confirmStop) {
        ConfirmDialog(
            title = stringResource(R.string.share_stop_title),
            text = pluralStringResource(R.plurals.share_stop_text, st.viewers.size, st.viewers.size),
            confirm = stringResource(R.string.share_stop),
            destructive = true,
            onDismiss = { confirmStop = false },
            onConfirm = {
                confirmStop = false
                HostService.stop(ctx)
            },
        )
    }
    if (confirmNewCode) {
        ConfirmDialog(
            title = stringResource(R.string.share_new_code_title),
            text = stringResource(R.string.share_new_code_text),
            confirm = stringResource(R.string.share_new_code),
            onDismiss = { confirmNewCode = false },
            onConfirm = {
                confirmNewCode = false
                HostService.newCode()
            },
        )
    }
    if (confirmKick) {
        ConfirmDialog(
            title = stringResource(R.string.share_kick_all),
            text = stringResource(R.string.share_kick_text),
            confirm = stringResource(R.string.disconnect),
            destructive = true,
            onDismiss = { confirmKick = false },
            onConfirm = {
                confirmKick = false
                HostService.kickAll()
            },
        )
    }
    if (confirmForget) {
        ConfirmDialog(
            title = stringResource(R.string.share_forget_paired_title),
            text = stringResource(R.string.share_forget_paired_text),
            confirm = stringResource(R.string.forget),
            destructive = true,
            onDismiss = { confirmForget = false },
            onConfirm = {
                confirmForget = false
                app.forgetPaired()
            },
        )
    }
    if (confirmUnbind) {
        val deviceId = acct.hostBinding?.deviceId
        ConfirmDialog(
            title = stringResource(R.string.account_unbind_confirm_title),
            text = stringResource(R.string.account_unbind_confirm_text),
            confirm = stringResource(R.string.account_unbind_this),
            destructive = true,
            onDismiss = { confirmUnbind = false },
            onConfirm = {
                confirmUnbind = false
                if (deviceId != null) {
                    bindingBusy = true
                    scope.launch {
                        val err = runCatching { app.account.unbindOwnedDevice(deviceId) }.exceptionOrNull()
                        bindingBusy = false
                        snackbar.showSnackbar(err?.message ?: ctx.getString(R.string.account_unbind_done))
                    }
                }
            },
        )
    }
    if (showA11yGuide) {
        AccessibilityGuide(onDismiss = { showA11yGuide = false })
    }
    if (serverDetails) {
        val activeServer = if (st.running) st.server else server
        AlertDialog(
            onDismissRequest = { serverDetails = false },
            title = { Text(stringResource(R.string.server)) },
            text = {
                Text(Messages.server(ctx, activeServer), color = MaterialTheme.colorScheme.onSurfaceVariant)
            },
            confirmButton = { TextButton(onClick = { serverDetails = false }) { Text(stringResource(R.string.close)) } },
        )
    }
}

@Composable
private fun ConnectCodeCard(
    app: AirhandApp,
    snackbar: SnackbarHostState,
    code: String,
    onCodeChange: (String) -> Unit,
    connectError: Pair<String?, String>?,
    onClearConnectError: () -> Unit,
    busyCode: String?,
    termBusyCode: String?,
    onConnect: (String) -> Unit,
    onOpenTerminal: (String) -> Unit,
) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    val preferTerminal = app.settings.flow.collectAsState().value.preferTerminal
    val codeFocus = remember { FocusRequester() }
    val clipHasText = rememberClipHasText()
    val idle = busyCode == null && termBusyCode == null

    fun go(c: String) {
        focus.clearFocus()
        if (preferTerminal) onOpenTerminal(c) else onConnect(c)
    }

    fun choose(terminalMode: Boolean) {
        if (preferTerminal != terminalMode) app.updateSettings { it.copy(preferTerminal = terminalMode) }
        if (code.length == 6) {
            focus.clearFocus()
            if (terminalMode) onOpenTerminal(code) else onConnect(code)
        } else {
            runCatching { codeFocus.requestFocus() }
        }
    }

    val errorMatches = connectError != null && (
        connectError.first == null ||
            connectError.first == code ||
            Code.parse(code) == connectError.first ||
            code.isEmpty()
        )
    val inputError = connectError != null && (connectError.first == code || Code.parse(code) == connectError.first)

    Card(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp),
        shape = RoundedCornerShape(22.dp),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Column(Modifier.padding(18.dp)) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        stringResource(R.string.connect_title),
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                    )
                    Text(
                        stringResource(R.string.connect_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (idle) {
                    if (code.isNotEmpty()) {
                        Surface(
                            shape = CircleShape,
                            color = MaterialTheme.colorScheme.surfaceContainerHigh,
                            modifier = Modifier
                                .clip(CircleShape)
                                .clickable {
                                    onCodeChange("")
                                    onClearConnectError()
                                },
                        ) {
                            Row(
                                Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Icon(Icons.Outlined.Close, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                Text(
                                    stringResource(R.string.connect_clear),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    } else if (clipHasText) {
                        Surface(
                            shape = CircleShape,
                            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.25f)),
                            modifier = Modifier
                                .clip(CircleShape)
                                .clickable {
                                    val found = Code.find(app.clipboard.read())
                                    if (found != null) {
                                        onCodeChange(found)
                                        onClearConnectError()
                                        go(found)
                                    } else {
                                        scope.launch { snackbar.showSnackbar(ctx.getString(R.string.connect_no_code_in_clipboard)) }
                                    }
                                },
                        ) {
                            Row(
                                Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Icon(Icons.Outlined.ContentPaste, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.primary)
                                Text(
                                    stringResource(R.string.connect_paste),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.height(14.dp))
            CodeInput(
                value = code,
                onValueChange = {
                    onCodeChange(it)
                    if (connectError != null) onClearConnectError()
                },
                onComplete = { go(it) },
                enabled = idle,
                isError = inputError,
                modifier = Modifier.fillMaxWidth(),
                focusRequester = codeFocus,
            )
            AnimatedVisibility(errorMatches) {
                Surface(
                    Modifier
                        .fillMaxWidth()
                        .padding(top = 12.dp),
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.errorContainer,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.25f)),
                ) {
                    Row(
                        Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.Outlined.ErrorOutline, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.error)
                        Text(
                            connectError?.second.orEmpty(),
                            color = MaterialTheme.colorScheme.onErrorContainer,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
            Spacer(Modifier.height(14.dp))
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                val connectEnabled = termBusyCode == null
                val terminalEnabled = busyCode == null
                ModeButton(
                    primary = !preferTerminal,
                    enabled = connectEnabled,
                    onClick = {
                        if (busyCode != null) app.endSession() else choose(false)
                    },
                    modifier = Modifier.weight(1.35f),
                ) {
                    if (busyCode != null) {
                        CircularProgressIndicator(Modifier.size(17.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                        Spacer(Modifier.width(7.dp))
                        Text(stringResource(R.string.connecting), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    } else {
                        Icon(
                            Icons.Outlined.DesktopWindows,
                            null,
                            Modifier.size(18.dp),
                            tint = if (!preferTerminal) LocalContentColor.current else MaterialTheme.colorScheme.primary.copy(alpha = if (connectEnabled) 1f else 0.38f),
                        )
                        Spacer(Modifier.width(7.dp))
                        Text(stringResource(R.string.connect), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                ModeButton(
                    primary = preferTerminal,
                    enabled = terminalEnabled,
                    onClick = {
                        if (termBusyCode != null) app.endTerminal() else choose(true)
                    },
                    modifier = Modifier.weight(0.95f),
                ) {
                    if (termBusyCode != null) {
                        CircularProgressIndicator(Modifier.size(17.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                    } else {
                        Icon(
                            Icons.Outlined.Terminal,
                            null,
                            Modifier.size(18.dp),
                            tint = if (preferTerminal) LocalContentColor.current else MaterialTheme.colorScheme.primary.copy(alpha = if (terminalEnabled) 1f else 0.38f),
                        )
                    }
                    Spacer(Modifier.width(7.dp))
                    Text(stringResource(R.string.terminal), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

@Composable
private fun ModeButton(
    primary: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier,
    content: @Composable RowScope.() -> Unit,
) {
    val shape = RoundedCornerShape(13.dp)
    val pad = PaddingValues(horizontal = 12.dp)
    if (primary) {
        Button(
            onClick = onClick,
            modifier = modifier.height(46.dp),
            enabled = enabled,
            shape = shape,
            contentPadding = pad,
            content = content,
        )
    } else {
        OutlinedButton(
            onClick = onClick,
            modifier = modifier.height(46.dp),
            enabled = enabled,
            shape = shape,
            colors = ButtonDefaults.outlinedButtonColors(
                containerColor = MaterialTheme.colorScheme.surface,
                contentColor = MaterialTheme.colorScheme.onSurface,
            ),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            contentPadding = pad,
            content = content,
        )
    }
}

@Composable
private fun rememberClipHasText(): Boolean {
    val ctx = LocalContext.current
    val owner = LocalLifecycleOwner.current
    var has by remember { mutableStateOf(false) }
    DisposableEffect(owner) {
        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        fun check() {
            has = runCatching {
                cm.hasPrimaryClip() && cm.primaryClipDescription?.let {
                    it.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN) || it.hasMimeType(ClipDescription.MIMETYPE_TEXT_HTML)
                } == true
            }.getOrDefault(false)
        }
        val listener = ClipboardManager.OnPrimaryClipChangedListener { check() }
        val obs = LifecycleEventObserver { _, e -> if (e == Lifecycle.Event.ON_RESUME) check() }
        owner.lifecycle.addObserver(obs)
        cm.addPrimaryClipChangedListener(listener)
        check()
        onDispose {
            owner.lifecycle.removeObserver(obs)
            cm.removePrimaryClipChangedListener(listener)
        }
    }
    return has
}

@Composable
private fun ShareQuickPermChip(label: String, granted: Boolean) {
    Surface(
        shape = CircleShape,
        color = if (granted) {
            MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f)
        } else {
            MaterialTheme.colorScheme.surfaceContainerHigh
        },
        border = BorderStroke(
            1.dp,
            if (granted) MaterialTheme.colorScheme.primary.copy(alpha = 0.25f) else MaterialTheme.colorScheme.outlineVariant,
        ),
    ) {
        Row(
            Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Box(
                Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(if (granted) Brand.good else MaterialTheme.colorScheme.outline),
            )
            Text(
                label,
                style = MaterialTheme.typography.labelSmall,
                color = if (granted) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun HostBindingCard(
    boundOwner: String?,
    signedInUser: String?,
    busy: Boolean,
    onSignIn: () -> Unit,
    onBind: () -> Unit,
    onUnbind: () -> Unit,
) {
    SectionTitle(stringResource(R.string.share_binding_title))
    SettingsCard(Modifier.padding(horizontal = 16.dp)) {
        Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                IconBadge(
                    icon = if (boundOwner != null) Icons.Outlined.Link else Icons.Outlined.LinkOff,
                    tint = if (boundOwner != null) Brand.good else MaterialTheme.colorScheme.onSurfaceVariant,
                    containerColor = if (boundOwner != null) {
                        MaterialTheme.colorScheme.primaryContainer
                    } else {
                        MaterialTheme.colorScheme.surfaceContainerHigh
                    },
                )
                Text(
                    text = if (boundOwner != null) {
                        stringResource(R.string.share_bound_title)
                    } else {
                        stringResource(R.string.share_unbound_title)
                    },
                    style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                )
            }
            Text(
                text = when {
                    boundOwner != null -> stringResource(R.string.share_bound_desc, boundOwner)
                    signedInUser != null -> stringResource(R.string.share_unbound_desc, signedInUser)
                    else -> stringResource(R.string.share_binding_signed_out)
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (boundOwner != null && signedInUser != null) {
                OutlinedButton(onClick = onUnbind, enabled = !busy, shape = RoundedCornerShape(12.dp)) {
                    Text(stringResource(R.string.account_unbind_this))
                }
            } else if (boundOwner == null && signedInUser != null) {
                FilledTonalButton(onClick = onBind, enabled = !busy, shape = RoundedCornerShape(12.dp)) {
                    Text(stringResource(R.string.account_bind_this))
                }
            } else if (signedInUser == null) {
                FilledTonalButton(onClick = onSignIn, enabled = !busy, shape = RoundedCornerShape(12.dp)) {
                    Text(stringResource(R.string.account_sign_in_now))
                }
            }
        }
    }
}

@Composable
private fun PairingCard(
    code: String?,
    locked: Boolean,
    paired: Int,
    onCopy: () -> Unit,
    onNewCode: () -> Unit,
    onForget: () -> Unit,
) {
    SettingsCard(Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp)) {
        Column(Modifier.padding(start = 18.dp, end = 16.dp, top = 16.dp, bottom = 8.dp)) {
            Text(
                stringResource(R.string.share_pairing),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(8.dp))
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.surfaceContainer,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    Modifier.padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        code?.let { Code.format(it) } ?: "––– –––",
                        fontFamily = Mono,
                        fontSize = 24.sp,
                        fontWeight = FontWeight.SemiBold,
                        letterSpacing = 1.5.sp,
                        color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (locked || code == null) 0.45f else 1f),
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(onClick = onCopy, enabled = code != null && !locked) {
                        Icon(Icons.Outlined.ContentCopy, stringResource(R.string.copy))
                    }
                }
            }
            Spacer(Modifier.height(8.dp))
            if (locked) {
                Text(stringResource(R.string.share_pairing_locked), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            } else {
                Text(
                    stringResource(R.string.share_pairing_desc),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = onNewCode, enabled = code != null) {
                    Text(stringResource(R.string.share_pairing_new))
                }
                Spacer(Modifier.weight(1f))
                if (paired > 0) {
                    TextButton(onClick = onForget) {
                        Text(pluralStringResource(R.plurals.share_forget_paired, paired, paired), color = MaterialTheme.colorScheme.error)
                    }
                }
            }
        }
    }
}

@Composable
private fun SharingCard(code: String?, server: ServerState, onCopy: () -> Unit, onShare: () -> Unit) {
    val ctx = LocalContext.current
    Card(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp),
        shape = RoundedCornerShape(24.dp),
        colors = CardDefaults.cardColors(containerColor = Color.Transparent),
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .background(Brand.gradient)
                .padding(22.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                stringResource(R.string.share_your_code),
                style = MaterialTheme.typography.labelLarge,
                color = Color.White.copy(alpha = 0.85f),
            )
            Spacer(Modifier.height(8.dp))
            Text(
                code?.let { Code.format(it) } ?: "––– –––",
                style = CodeStyle,
                color = Color.White.copy(alpha = if (server == ServerState.Connected) 1f else 0.55f),
            )
            Spacer(Modifier.height(10.dp))
            Surface(
                shape = CircleShape,
                color = Color.White.copy(alpha = 0.16f),
            ) {
                Row(
                    Modifier.padding(horizontal = 12.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val dotColor = when (server) {
                        ServerState.Connected -> Color.White
                        ServerState.Connecting -> Color(0xFFFDE68A)
                        is ServerState.Disconnected -> Color(0xFFFECACA)
                    }
                    Box(Modifier.size(7.dp).clip(CircleShape).background(dotColor))
                    Spacer(Modifier.width(7.dp))
                    Text(
                        if (server == ServerState.Connected) stringResource(R.string.share_ready) else Messages.server(ctx, server),
                        style = MaterialTheme.typography.bodySmall,
                        color = Color.White,
                        textAlign = TextAlign.Center,
                    )
                }
            }
            Spacer(Modifier.height(16.dp))
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Button(
                    onClick = onCopy,
                    enabled = code != null,
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = Color.White,
                        contentColor = Brand.c1,
                    ),
                    modifier = Modifier.weight(1f).height(44.dp),
                ) {
                    Icon(Icons.Outlined.ContentCopy, null, Modifier.size(17.dp))
                    Spacer(Modifier.width(7.dp))
                    Text(stringResource(R.string.copy))
                }
                Button(
                    onClick = onShare,
                    enabled = code != null,
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = Color.White.copy(alpha = 0.18f),
                        contentColor = Color.White,
                    ),
                    modifier = Modifier.weight(1f).height(44.dp),
                ) {
                    Icon(Icons.Outlined.Share, null, Modifier.size(17.dp))
                    Spacer(Modifier.width(7.dp))
                    Text(stringResource(R.string.share))
                }
            }
        }
    }
}

@Composable
private fun PermissionRow(
    icon: ImageVector,
    title: String,
    desc: String,
    granted: Boolean,
    action: String,
    onAction: () -> Unit,
    problem: String? = null,
) {
    Row(Modifier.padding(start = 16.dp, end = 14.dp, top = 12.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        IconBadge(
            icon = icon,
            tint = if (granted) Brand.good else MaterialTheme.colorScheme.onSurfaceVariant,
            containerColor = if (granted) {
                MaterialTheme.colorScheme.primaryContainer
            } else {
                MaterialTheme.colorScheme.surfaceContainerHigh
            },
        )
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium))
            Text(desc, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            problem?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = Brand.warn) }
        }
        Spacer(Modifier.width(8.dp))
        if (granted) {
            Surface(
                shape = CircleShape,
                color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
            ) {
                Row(
                    Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Icon(Icons.Outlined.CheckCircle, null, Modifier.size(14.dp), tint = Brand.good)
                    Text(
                        stringResource(R.string.granted),
                        style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                    )
                }
            }
        } else {
            FilledTonalButton(onClick = onAction, shape = RoundedCornerShape(12.dp)) { Text(action) }
        }
    }
}

@Composable
private fun AccessibilityGuide(onDismiss: () -> Unit) {
    val ctx = LocalContext.current
    AlertDialog(
        onDismissRequest = onDismiss,
        icon = { Icon(Icons.Outlined.TouchApp, null) },
        title = { Text(stringResource(R.string.a11y_guide_title)) },
        text = {
            Column {
                Text(stringResource(R.string.a11y_guide_steps))
                if (Build.VERSION.SDK_INT >= 33) {
                    Spacer(Modifier.height(12.dp))
                    Text(
                        stringResource(R.string.a11y_guide_restricted),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                onDismiss()
                runCatching { ctx.startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            }) { Text(stringResource(R.string.open_settings)) }
        },
        dismissButton = {
            if (Build.VERSION.SDK_INT >= 33) {
                TextButton(onClick = {
                    onDismiss()
                    runCatching {
                        ctx.startActivity(
                            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", ctx.packageName, null))
                                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                        )
                    }
                }) { Text(stringResource(R.string.app_info)) }
            } else {
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) }
            }
        },
    )
}

class PermissionState(private val ctx: Context) {
    var accessibility by mutableStateOf(false)
    var audio by mutableStateOf(false)
    var notifications by mutableStateOf(false)
    var battery by mutableStateOf(false)
    var version by mutableIntStateOf(0)

    fun refresh() {
        accessibility = InputService.isEnabled(ctx)
        audio = Build.VERSION.SDK_INT < 29 || granted(Manifest.permission.RECORD_AUDIO)
        notifications = Build.VERSION.SDK_INT < 33 || granted(Manifest.permission.POST_NOTIFICATIONS)
        battery = (ctx.getSystemService(Context.POWER_SERVICE) as PowerManager).isIgnoringBatteryOptimizations(ctx.packageName)
        version++
    }

    private fun granted(p: String) = ctx.checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED
}

@Composable
private fun rememberPermissions(): PermissionState {
    val ctx = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val state = remember { PermissionState(ctx).apply { refresh() } }
    val a11y by InputService.connected.collectAsState()
    LaunchedEffect(a11y) { state.refresh() }
    DisposableEffect(owner) {
        val obs = LifecycleEventObserver { _, e -> if (e == Lifecycle.Event.ON_RESUME) state.refresh() }
        owner.lifecycle.addObserver(obs)
        onDispose { owner.lifecycle.removeObserver(obs) }
    }
    return state
}

@SuppressLint("BatteryLife")
private fun requestIgnoreBattery(ctx: Context) {
    val i = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:${ctx.packageName}"))
    runCatching { ctx.startActivity(i) }.onFailure {
        runCatching { ctx.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }
    }
}
