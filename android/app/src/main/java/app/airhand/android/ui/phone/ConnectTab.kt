package app.airhand.android.ui.phone

import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.DesktopWindows
import androidx.compose.material.icons.outlined.DevicesOther
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Person
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.RemoteSession
import app.airhand.android.core.Code
import app.airhand.android.core.Problem
import app.airhand.android.core.ServerState
import app.airhand.android.data.AccountState
import app.airhand.android.data.CloudSavedDevice
import app.airhand.android.data.DeviceGroup
import app.airhand.android.data.LocalDeviceIdentity
import app.airhand.android.data.OwnedDevice
import app.airhand.android.data.SavedDevice
import app.airhand.android.host.HostState
import app.airhand.android.ui.AuthModalMode
import app.airhand.android.ui.ChoiceDialog
import app.airhand.android.ui.CodeInput
import app.airhand.android.ui.ConfirmDialog
import app.airhand.android.ui.EditTextDialog
import app.airhand.android.ui.Logo
import app.airhand.android.ui.Messages
import app.airhand.android.ui.OsAvatar
import app.airhand.android.ui.SectionTitle
import app.airhand.android.ui.ServerPill
import app.airhand.android.ui.SettingsCard
import app.airhand.android.ui.session.SessionActivity
import app.airhand.android.ui.terminal.TerminalActivity
import app.airhand.android.ui.theme.Brand
import kotlinx.coroutines.launch

@Composable
fun ConnectTab(
    modifier: Modifier,
    snackbar: SnackbarHostState,
    onOpenSettings: () -> Unit,
    onOpenAuth: (AuthModalMode) -> Unit = {},
) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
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
    val terminal by app.terminal.collectAsState()
    val termPhase = terminal?.phase?.collectAsState()?.value

    var code by rememberSaveable { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var errorCode by remember { mutableStateOf<String?>(null) }
    var serverDetails by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf<SavedDevice?>(null) }
    var selectedGroup by remember { mutableStateOf<String?>(null) }
    var showNewGroup by remember { mutableStateOf(false) }
    var renamingGroup by remember { mutableStateOf<DeviceGroup?>(null) }
    var deletingGroup by remember { mutableStateOf<DeviceGroup?>(null) }
    var renamingOwned by remember { mutableStateOf<OwnedDevice?>(null) }
    var renamingCloudSaved by remember { mutableStateOf<CloudSavedDevice?>(null) }
    var movingGroupTarget by remember { mutableStateOf<Pair<Boolean, String>?>(null) }
    var unbindingOwned by remember { mutableStateOf<OwnedDevice?>(null) }
    var deletingCloudSaved by remember { mutableStateOf<CloudSavedDevice?>(null) }
    var askUser by remember { mutableStateOf<Triple<String, Problem, Boolean>?>(null) }
    var deleting by remember { mutableStateOf<SavedDevice?>(null) }
    var replacing by remember { mutableStateOf<Triple<String, String?, String?>?>(null) }
    var closingTerminal by remember { mutableStateOf(false) }
    val clipHasText = rememberClipHasText()

    LaunchedEffect(session, phase) {
        val s = session ?: return@LaunchedEffect
        if (phase is RemoteSession.Phase.Failed) {
            error = Messages.problem(ctx, phase.reason)
            errorCode = s.code
            if (phase.reason.needsPairing) askUser = Triple(s.code, phase.reason, false)
            app.endSession(s)
        }
        if (phase is RemoteSession.Phase.Live && Code.parse(code) == s.code) code = ""
    }
    LaunchedEffect(terminal, termPhase) {
        val t = terminal ?: return@LaunchedEffect
        if (termPhase is RemoteSession.Phase.Failed) {
            error = Messages.problem(ctx, termPhase.reason)
            errorCode = t.code
            if (termPhase.reason.needsPairing) askUser = Triple(t.code, termPhase.reason, true)
            app.endTerminal(t)
        }
        if (termPhase is RemoteSession.Phase.Live && Code.parse(code) == t.code) code = ""
    }

    fun connect(c: String, knownHostKey: String? = null, knownResume: String? = null) {
        val parsed = Code.parse(c)
        if (parsed == null) {
            error = ctx.getString(R.string.problem_invalid_code)
            errorCode = c
            return
        }
        val cur = app.session.value
        if (cur != null && cur.code == parsed && cur.phase.value !is RemoteSession.Phase.Failed && cur.phase.value !is RemoteSession.Phase.Closed) return
        error = null
        errorCode = null
        app.startSession(parsed, viewOnly = false, hostKey = knownHostKey, resume = knownResume)
        focus.clearFocus()
    }

    fun openTerminal(
        c: String,
        confirmed: Boolean = false,
        knownHostKey: String? = null,
        knownResume: String? = null,
    ) {
        val parsed = Code.parse(c)
        if (parsed == null) {
            error = ctx.getString(R.string.problem_invalid_code)
            errorCode = c
            return
        }
        val cur = app.terminal.value
        val p = cur?.phase?.value
        if (cur != null && cur.code == parsed && p != null && p !is RemoteSession.Phase.Failed &&
            p !is RemoteSession.Phase.Ended && p !is RemoteSession.Phase.Closed
        ) {
            if (p is RemoteSession.Phase.Live) ctx.startActivity(Intent(ctx, TerminalActivity::class.java))
            return
        }
        if (!confirmed && (p is RemoteSession.Phase.Live || p is RemoteSession.Phase.Reconnecting)) {
            replacing = Triple(parsed, knownHostKey, knownResume)
            return
        }
        error = null
        errorCode = null
        app.startTerminal(parsed, hostKey = knownHostKey, resume = knownResume)
        focus.clearFocus()
    }

    val busyCode = session?.code.takeIf { phase is RemoteSession.Phase.Connecting }
    val waitingCode = session?.code.takeIf { phase is RemoteSession.Phase.WaitingHost }
    val termBusyCode = terminal?.code.takeIf { termPhase is RemoteSession.Phase.Connecting }
    val termWaitingCode = terminal?.code.takeIf { termPhase is RemoteSession.Phase.WaitingHost }

    val preferTerminal = app.settings.flow.collectAsState().value.preferTerminal
    val codeFocus = remember { FocusRequester() }
    fun go(c: String) = if (preferTerminal) openTerminal(c) else connect(c)

    fun choose(terminalMode: Boolean) {
        if (preferTerminal != terminalMode) app.updateSettings { it.copy(preferTerminal = terminalMode) }
        if (code.length == 6) {
            if (terminalMode) openTerminal(code) else connect(code)
        } else {
            runCatching { codeFocus.requestFocus() }
        }
    }

    LazyColumn(modifier, contentPadding = PaddingValues(bottom = 24.dp)) {
        item {
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(start = 20.dp, end = 16.dp, top = 16.dp, bottom = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Logo(32.dp)
                Spacer(Modifier.width(2.dp))
                Text(
                    stringResource(R.string.app_name),
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                ServerPill(server) { serverDetails = true }
                val signedInUser = acct.session?.user
                Surface(
                    shape = CircleShape,
                    color = if (signedInUser != null) MaterialTheme.colorScheme.surfaceContainerLow else MaterialTheme.colorScheme.primaryContainer,
                    border = if (signedInUser != null) {
                        BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                    } else {
                        BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.25f))
                    },
                    modifier = Modifier
                        .clip(CircleShape)
                        .clickable {
                            if (signedInUser != null) onOpenSettings() else onOpenAuth(AuthModalMode.LOGIN)
                        },
                ) {
                    Row(
                        modifier = Modifier.padding(
                            start = if (signedInUser != null) 6.dp else 10.dp,
                            end = 10.dp,
                            top = if (signedInUser != null) 4.dp else 5.dp,
                            bottom = if (signedInUser != null) 4.dp else 5.dp,
                        ),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (signedInUser != null) {
                            Box(
                                Modifier
                                    .size(20.dp)
                                    .clip(CircleShape)
                                    .background(MaterialTheme.colorScheme.primaryContainer),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    signedInUser.label.firstOrNull()?.uppercase() ?: "U",
                                    style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                                    color = MaterialTheme.colorScheme.primary,
                                )
                            }
                        } else {
                            Icon(
                                Icons.Outlined.Person,
                                contentDescription = null,
                                modifier = Modifier.size(14.dp),
                                tint = MaterialTheme.colorScheme.primary,
                            )
                        }
                        Text(
                            text = signedInUser?.label ?: stringResource(R.string.account_sign_in_short),
                            style = MaterialTheme.typography.labelMedium,
                            color = if (signedInUser != null) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.widthIn(max = 84.dp),
                        )
                    }
                }
            }
        }

        item {
            Card(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 6.dp),
                shape = RoundedCornerShape(24.dp),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            ) {
                Column(Modifier.padding(20.dp)) {
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            stringResource(R.string.connect_title),
                            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                            modifier = Modifier.weight(1f),
                        )
                        if (busyCode == null && termBusyCode == null) {
                            if (code.isNotEmpty()) {
                                Surface(
                                    shape = CircleShape,
                                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                                    modifier = Modifier
                                        .clip(CircleShape)
                                        .clickable {
                                            code = ""
                                            error = null
                                            errorCode = null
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
                                                code = found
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
                    Spacer(Modifier.height(4.dp))
                    Text(
                        stringResource(R.string.connect_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Spacer(Modifier.height(16.dp))
                    CodeInput(
                        value = code,
                        onValueChange = {
                            code = it
                            if (errorCode != null) {
                                error = null
                                errorCode = null
                            }
                        },
                        onComplete = { go(it) },
                        enabled = busyCode == null && termBusyCode == null,
                        isError = error != null && errorCode == code,
                        modifier = Modifier.fillMaxWidth(),
                        focusRequester = codeFocus,
                    )
                    androidx.compose.animation.AnimatedVisibility(error != null && (errorCode == null || errorCode == code || code.isEmpty())) {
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
                                    error ?: "",
                                    color = MaterialTheme.colorScheme.onErrorContainer,
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                    }
                    Spacer(Modifier.height(16.dp))
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        ModeButton(
                            primary = preferTerminal,
                            enabled = busyCode == null && termBusyCode == null,
                            onClick = { choose(true) },
                            modifier = Modifier.weight(1f),
                        ) {
                            if (termBusyCode != null && termBusyCode == Code.parse(code)) {
                                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                            } else {
                                Icon(Icons.Outlined.Terminal, null, Modifier.size(18.dp))
                            }
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.terminal), maxLines = 1)
                        }
                        ModeButton(
                            primary = !preferTerminal,
                            enabled = busyCode == null && termBusyCode == null,
                            onClick = { choose(false) },
                            modifier = Modifier.weight(1f),
                        ) {
                            if (busyCode != null && busyCode == Code.parse(code)) {
                                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.connecting), maxLines = 1)
                            } else {
                                Icon(Icons.Outlined.DesktopWindows, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(8.dp))
                                Text(stringResource(R.string.connect), maxLines = 1)
                            }
                        }
                    }
                    Text(
                        stringResource(R.string.terminal_connect_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(top = 10.dp),
                    )
                }
            }
        }

        val s = session
        if (s != null && (phase is RemoteSession.Phase.Live || phase is RemoteSession.Phase.Reconnecting)) {
            item {
                ActiveSessionCard(
                    name = s.hostName.collectAsState().value.ifBlank { Code.format(s.code) },
                    os = s.hostOs.collectAsState().value,
                    onOpen = { ctx.startActivity(Intent(ctx, SessionActivity::class.java)) },
                    onDisconnect = { app.endSession(s) },
                )
            }
        }
        val t = terminal
        if (t != null && (termPhase is RemoteSession.Phase.Live || termPhase is RemoteSession.Phase.Reconnecting)) {
            item {
                ActiveSessionCard(
                    name = t.hostName.collectAsState().value.ifBlank { Code.format(t.code) },
                    os = t.hostOs.collectAsState().value,
                    status = stringResource(R.string.terminal_active),
                    action = stringResource(R.string.terminal_close),
                    onOpen = { ctx.startActivity(Intent(ctx, TerminalActivity::class.java)) },
                    onDisconnect = { closingTerminal = true },
                )
            }
        }

        if (server is ServerState.Disconnected) {
            item {
                ServerProblemCard((server as ServerState.Disconnected).let { Messages.problem(ctx, it.reason) })
            }
        }

        if (acct.signedIn) {
            cloudConnectSection(
                acct = acct,
                app = app,
                snackbar = snackbar,
                localIdentity = localIdentity,
                selectedGroup = selectedGroup,
                waitingCode = waitingCode,
                termWaitingCode = termWaitingCode,
                busyCode = busyCode,
                termBusyCode = termBusyCode,
                onSelectGroup = { selectedGroup = it },
                onNewGroup = { showNewGroup = true },
                onRenameGroup = { renamingGroup = it },
                onDeleteGroup = { deletingGroup = it },
                onConnect = { c, hk, res -> connect(c, knownHostKey = hk, knownResume = res) },
                onOpenTerminal = { c, hk, res -> openTerminal(c, knownHostKey = hk, knownResume = res) },
                onRenameOwned = { renamingOwned = it },
                onMoveOwned = { movingGroupTarget = true to it.id },
                onUnbindOwned = { unbindingOwned = it },
                onRenameSaved = { renamingCloudSaved = it },
                onMoveSaved = { movingGroupTarget = false to it.id },
                onDeleteSaved = { deletingCloudSaved = it },
            )
        }

        val cloudCodes = if (acct.signedIn) {
            (acct.cloud.ownedDevices.map { it.code } + acct.cloud.savedDevices.map { it.code }).toSet()
        } else {
            emptySet()
        }
        val visibleLocal = devices.filter {
            !localIdentity.matches(code = it.code, hostKey = it.hostKey) && (!acct.signedIn || it.code !in cloudCodes)
        }
        if (!acct.signedIn || visibleLocal.isNotEmpty()) {
            item {
                SectionTitle(
                    stringResource(if (acct.signedIn) R.string.account_local_devices else R.string.my_devices),
                )
            }
            if (!acct.signedIn && visibleLocal.isEmpty()) {
                item { EmptyDevices(onSignIn = { onOpenAuth(AuthModalMode.LOGIN) }) }
            }
        }
        items(visibleLocal, key = { it.code }) { d ->
            DeviceRow(
                d,
                connecting = busyCode == d.code || termBusyCode == d.code,
                waiting = waitingCode == d.code || termWaitingCode == d.code,
                error = if (errorCode == d.code && code != d.code) error else null,
                onClick = {
                    if (waitingCode == d.code || busyCode == d.code) return@DeviceRow
                    connect(d.code)
                },
                onTerminal = {
                    if (termWaitingCode == d.code || termBusyCode == d.code) return@DeviceRow
                    openTerminal(d.code)
                },
                onCancel = { if (termWaitingCode == d.code) app.endTerminal() else app.endSession() },
                onRename = { renaming = d },
                onCopy = {
                    app.clipboard.write(Code.format(d.code))
                    scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                },
                onDelete = { deleting = d },
            )
        }
    }

    askUser?.let { (c, p, term) ->
        val hint = stringResource(R.string.pairing_hint)
        EditTextDialog(
            title = stringResource(R.string.pairing_title),
            initial = "",
            label = stringResource(R.string.pairing_label),
            supporting = Messages.problem(ctx, p),
            placeholder = "000000",
            keyboardType = KeyboardType.Number,
            validate = { if (it.count(Char::isDigit) == 6) null else hint },
            onDismiss = { askUser = null },
            onSave = {
                askUser = null
                error = null
                errorCode = null
                if (term) {
                    app.startTerminal(c, pairing = it.filter(Char::isDigit))
                } else {
                    app.startSession(c, viewOnly = false, pairing = it.filter(Char::isDigit))
                }
            },
        )
    }
    replacing?.let { (c, hk, res) ->
        val cur = terminal
        ConfirmDialog(
            title = stringResource(R.string.terminal_replace_title),
            text = stringResource(
                R.string.terminal_replace_text,
                cur?.hostName?.collectAsState()?.value?.ifBlank { null } ?: Code.format(cur?.code ?: ""),
            ),
            confirm = stringResource(R.string.terminal_close),
            destructive = true,
            onDismiss = { replacing = null },
            onConfirm = {
                replacing = null
                openTerminal(c, confirmed = true, knownHostKey = hk, knownResume = res)
            },
        )
    }
    if (closingTerminal) {
        val cur = terminal
        ConfirmDialog(
            title = stringResource(R.string.terminal_close_title),
            text = stringResource(
                R.string.terminal_close_text,
                cur?.hostName?.collectAsState()?.value?.ifBlank { null } ?: Code.format(cur?.code ?: ""),
            ),
            confirm = stringResource(R.string.terminal_close),
            destructive = true,
            onDismiss = { closingTerminal = false },
            onConfirm = {
                closingTerminal = false
                app.endTerminal(cur)
            },
        )
    }
    renaming?.let { d ->
        EditTextDialog(
            title = stringResource(R.string.device_rename),
            initial = d.title(),
            placeholder = d.hostName.ifBlank { Code.format(d.code) },
            onDismiss = { renaming = null },
            onSave = {
                app.devices.rename(d.code, it.takeIf { n -> n != d.hostName })
                renaming = null
            },
        )
    }
    deleting?.let { d ->
        ConfirmDialog(
            title = stringResource(R.string.device_delete_title),
            text = stringResource(R.string.device_delete_text, d.title().ifBlank { Code.format(d.code) }),
            confirm = stringResource(R.string.delete),
            destructive = true,
            onDismiss = { deleting = null },
            onConfirm = {
                deleting = null
                val removed = d
                app.devices.delete(d.code)
                scope.launch {
                    val r = snackbar.showSnackbar(ctx.getString(R.string.device_deleted), ctx.getString(R.string.undo), withDismissAction = true)
                    if (r == SnackbarResult.ActionPerformed) app.devices.restore(removed)
                }
            },
        )
    }
    fun launchSnack(block: suspend () -> Unit) {
        scope.launch {
            runCatching { block() }.onFailure { e -> snackbar.showSnackbar(e.message ?: "Failed") }
        }
    }
    if (showNewGroup) {
        EditTextDialog(
            title = stringResource(R.string.account_group_new),
            initial = "",
            label = stringResource(R.string.account_group_name),
            validate = { if (it.isBlank()) ctx.getString(R.string.account_group_name) else null },
            onDismiss = { showNewGroup = false },
            onSave = { name ->
                showNewGroup = false
                launchSnack { app.account.createGroup(name) }
            },
        )
    }
    renamingGroup?.let { g ->
        EditTextDialog(
            title = stringResource(R.string.account_group_rename),
            initial = g.name,
            label = stringResource(R.string.account_group_name),
            validate = { if (it.isBlank()) ctx.getString(R.string.account_group_name) else null },
            onDismiss = { renamingGroup = null },
            onSave = { name ->
                renamingGroup = null
                launchSnack { app.account.renameGroup(g.id, name) }
            },
        )
    }
    deletingGroup?.let { g ->
        ConfirmDialog(
            title = stringResource(R.string.account_group_delete),
            text = stringResource(R.string.account_group_delete_text, g.name),
            confirm = stringResource(R.string.delete),
            destructive = true,
            onDismiss = { deletingGroup = null },
            onConfirm = {
                deletingGroup = null
                if (selectedGroup == g.id) selectedGroup = null
                launchSnack { app.account.deleteGroup(g.id) }
            },
        )
    }
    renamingOwned?.let { d ->
        EditTextDialog(
            title = stringResource(R.string.device_rename),
            initial = d.alias ?: "",
            placeholder = d.hostName.ifBlank { Code.format(d.code) },
            onDismiss = { renamingOwned = null },
            onSave = { alias ->
                renamingOwned = null
                launchSnack { app.account.renameOwnedDevice(d.id, alias) }
            },
        )
    }
    renamingCloudSaved?.let { d ->
        EditTextDialog(
            title = stringResource(R.string.device_rename),
            initial = d.alias,
            placeholder = d.hostName.ifBlank { Code.format(d.code) },
            onDismiss = { renamingCloudSaved = null },
            onSave = { alias ->
                renamingCloudSaved = null
                launchSnack { app.account.renameSavedDevice(d.id, alias) }
            },
        )
    }
    movingGroupTarget?.let { (isOwned, deviceId) ->
        val currentGroupId = if (isOwned) {
            acct.cloud.ownedDevices.firstOrNull { it.id == deviceId }?.groupId
        } else {
            acct.cloud.savedDevices.firstOrNull { it.id == deviceId }?.groupId
        }
        val options: List<DeviceGroup?> = listOf(null) + acct.cloud.groups
        ChoiceDialog(
            title = stringResource(R.string.account_move_group),
            options = options,
            selected = options.firstOrNull { it?.id == currentGroupId },
            label = { g -> Text(g?.name ?: stringResource(R.string.account_group_ungrouped)) },
            onDismiss = { movingGroupTarget = null },
            onSelect = { g ->
                movingGroupTarget = null
                launchSnack {
                    if (isOwned) app.account.moveOwnedDevice(deviceId, g?.id)
                    else app.account.moveSavedDevice(deviceId, g?.id)
                }
            },
        )
    }
    unbindingOwned?.let { d ->
        ConfirmDialog(
            title = stringResource(R.string.account_unbind_device_title),
            text = stringResource(R.string.account_unbind_device_text, d.label),
            confirm = stringResource(R.string.account_unbind),
            destructive = true,
            onDismiss = { unbindingOwned = null },
            onConfirm = {
                unbindingOwned = null
                launchSnack { app.account.unbindOwnedDevice(d.id) }
            },
        )
    }
    deletingCloudSaved?.let { d ->
        ConfirmDialog(
            title = stringResource(R.string.device_delete_title),
            text = stringResource(R.string.device_delete_text, d.label),
            confirm = stringResource(R.string.delete),
            destructive = true,
            onDismiss = { deletingCloudSaved = null },
            onConfirm = {
                deletingCloudSaved = null
                launchSnack { app.account.deleteSavedDevice(d.id) }
            },
        )
    }
    if (serverDetails) {
        AlertDialog(
            onDismissRequest = { serverDetails = false },
            title = { Text(stringResource(R.string.server)) },
            text = {
                Text(Messages.server(ctx, server), color = MaterialTheme.colorScheme.onSurfaceVariant)
            },
            confirmButton = { TextButton(onClick = { serverDetails = false }) { Text(stringResource(R.string.close)) } },
        )
    }
}

private const val UNGROUPED_FILTER = "__ungrouped__"

private fun matchesGroup(groupId: String?, selected: String?): Boolean = when (selected) {
    null -> true
    UNGROUPED_FILTER -> groupId.isNullOrBlank()
    else -> groupId == selected
}

private fun LazyListScope.cloudConnectSection(
    acct: AccountState,
    app: AirhandApp,
    snackbar: SnackbarHostState,
    localIdentity: LocalDeviceIdentity,
    selectedGroup: String?,
    waitingCode: String?,
    termWaitingCode: String?,
    busyCode: String?,
    termBusyCode: String?,
    onSelectGroup: (String?) -> Unit,
    onNewGroup: () -> Unit,
    onRenameGroup: (DeviceGroup) -> Unit,
    onDeleteGroup: (DeviceGroup) -> Unit,
    onConnect: (String, String?, String?) -> Unit,
    onOpenTerminal: (String, String?, String?) -> Unit,
    onRenameOwned: (OwnedDevice) -> Unit,
    onMoveOwned: (OwnedDevice) -> Unit,
    onUnbindOwned: (OwnedDevice) -> Unit,
    onRenameSaved: (CloudSavedDevice) -> Unit,
    onMoveSaved: (CloudSavedDevice) -> Unit,
    onDeleteSaved: (CloudSavedDevice) -> Unit,
) {
    item(key = "cloud-groups") {
        val ctx = LocalContext.current
        val scope = rememberCoroutineScope()
        Column(Modifier.fillMaxWidth()) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = acct.session?.user?.let {
                        stringResource(R.string.account_badge, it.label)
                    } ?: stringResource(R.string.settings_account),
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    enabled = !acct.loading,
                    onClick = {
                        scope.launch {
                            runCatching { app.account.refreshDevices() }
                                .onFailure { e -> snackbar.showSnackbar(e.message ?: "Sync failed") }
                        }
                    },
                ) {
                    if (acct.loading) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    } else {
                        Icon(Icons.Outlined.Refresh, stringResource(R.string.account_refresh))
                    }
                }
            }
            LazyRow(
                contentPadding = PaddingValues(horizontal = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                item(key = "grp-all") {
                    FilterChip(
                        selected = selectedGroup == null,
                        onClick = { onSelectGroup(null) },
                        label = { Text(stringResource(R.string.account_group_all)) },
                    )
                }
                items(acct.cloud.groups, key = { "grp-${it.id}" }) { g ->
                    var groupMenu by remember { mutableStateOf(false) }
                    Box {
                        FilterChip(
                            selected = selectedGroup == g.id,
                            onClick = {
                                if (selectedGroup == g.id) groupMenu = true else onSelectGroup(g.id)
                            },
                            label = { Text(g.name) },
                            trailingIcon = if (selectedGroup == g.id) {
                                { Icon(Icons.Outlined.MoreVert, null, Modifier.size(16.dp)) }
                            } else {
                                null
                            },
                        )
                        DropdownMenu(expanded = groupMenu, onDismissRequest = { groupMenu = false }) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.account_group_rename)) },
                                leadingIcon = { Icon(Icons.Outlined.Edit, null) },
                                onClick = {
                                    groupMenu = false
                                    onRenameGroup(g)
                                },
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.account_group_delete), color = MaterialTheme.colorScheme.error) },
                                leadingIcon = { Icon(Icons.Outlined.DeleteOutline, null, tint = MaterialTheme.colorScheme.error) },
                                onClick = {
                                    groupMenu = false
                                    onDeleteGroup(g)
                                },
                            )
                        }
                    }
                }
                item(key = "grp-ungrouped") {
                    FilterChip(
                        selected = selectedGroup == UNGROUPED_FILTER,
                        onClick = { onSelectGroup(UNGROUPED_FILTER) },
                        label = { Text(stringResource(R.string.account_group_ungrouped)) },
                    )
                }
                item(key = "grp-new") {
                    FilterChip(
                        selected = false,
                        onClick = onNewGroup,
                        leadingIcon = { Icon(Icons.Outlined.Add, null, Modifier.size(16.dp)) },
                        label = { Text(stringResource(R.string.account_group_new)) },
                    )
                }
            }
        }
    }

    val filteredOwned = acct.cloud.ownedDevices.filter {
        !localIdentity.matches(deviceId = it.id, code = it.code, hostKey = it.hostKey) && matchesGroup(it.groupId, selectedGroup)
    }
    if (filteredOwned.isNotEmpty()) {
        item(key = "owned-header") { SectionTitle(stringResource(R.string.account_bound_hosts)) }
        items(filteredOwned, key = { "owned-${it.id}" }) { d ->
            val ctx = LocalContext.current
            val scope = rememberCoroutineScope()
            val waiting = waitingCode == d.code || termWaitingCode == d.code
            val connecting = busyCode == d.code || termBusyCode == d.code
            CloudDeviceRow(
                title = d.label,
                code = d.code,
                os = d.displayOs,
                subtitle = buildString {
                    append(Code.format(d.code))
                    append(" · ")
                    append(stringResource(if (d.online) R.string.account_online else R.string.account_offline))
                    if (d.displayOs.isNotBlank()) {
                        append(" · ")
                        append(d.displayOs)
                    }
                },
                online = d.online,
                connecting = connecting,
                waiting = waiting,
                onClick = {
                    if (!waiting && !connecting) onConnect(d.code, d.hostKey, null)
                },
                onTerminal = {
                    if (termWaitingCode != d.code && termBusyCode != d.code) onOpenTerminal(d.code, d.hostKey, null)
                },
                onCancel = { if (termWaitingCode == d.code) app.endTerminal() else app.endSession() },
                onRename = { onRenameOwned(d) },
                onMoveGroup = { onMoveOwned(d) },
                onCopy = {
                    app.clipboard.write(Code.format(d.code))
                    scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                },
                destructiveLabel = stringResource(R.string.account_unbind),
                destructiveIcon = Icons.Outlined.LinkOff,
                onDestructive = { onUnbindOwned(d) },
            )
        }
    }

    val filteredSaved = acct.cloud.savedDevices.filter {
        !localIdentity.matches(code = it.code, hostKey = it.hostKey) && matchesGroup(it.groupId, selectedGroup)
    }
    if (filteredSaved.isNotEmpty()) {
        item(key = "cloud-saved-header") { SectionTitle(stringResource(R.string.account_cloud_saved)) }
        items(filteredSaved, key = { "csaved-${it.id}" }) { d ->
            val ctx = LocalContext.current
            val scope = rememberCoroutineScope()
            val waiting = waitingCode == d.code || termWaitingCode == d.code
            val connecting = busyCode == d.code || termBusyCode == d.code
            CloudDeviceRow(
                title = d.label,
                code = d.code,
                os = d.hostOs,
                subtitle = listOf(Code.format(d.code), d.hostOs).filter { it.isNotBlank() }.joinToString(" · "),
                online = null,
                connecting = connecting,
                waiting = waiting,
                onClick = {
                    if (!waiting && !connecting) onConnect(d.code, d.hostKey, d.resume)
                },
                onTerminal = {
                    if (termWaitingCode != d.code && termBusyCode != d.code) onOpenTerminal(d.code, d.hostKey, d.resume)
                },
                onCancel = { if (termWaitingCode == d.code) app.endTerminal() else app.endSession() },
                onRename = { onRenameSaved(d) },
                onMoveGroup = { onMoveSaved(d) },
                onCopy = {
                    app.clipboard.write(Code.format(d.code))
                    scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                },
                destructiveLabel = stringResource(R.string.delete),
                destructiveIcon = Icons.Outlined.DeleteOutline,
                onDestructive = { onDeleteSaved(d) },
            )
        }
    }

    if (filteredOwned.isEmpty() && filteredSaved.isEmpty()) {
        item(key = "cloud-empty") {
            SettingsCard(Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                Text(
                    stringResource(R.string.account_group_empty),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 20.dp, vertical = 22.dp),
                )
            }
        }
    }
}

@Composable
private fun CloudDeviceRow(
    title: String,
    code: String,
    os: String,
    subtitle: String,
    online: Boolean?,
    connecting: Boolean,
    waiting: Boolean,
    onClick: () -> Unit,
    onTerminal: () -> Unit,
    onCancel: () -> Unit,
    onRename: () -> Unit,
    onMoveGroup: () -> Unit,
    onCopy: () -> Unit,
    destructiveLabel: String,
    destructiveIcon: androidx.compose.ui.graphics.vector.ImageVector,
    onDestructive: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(18.dp)
    Card(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 5.dp)
            .clip(shape)
            .clickable(enabled = !connecting && !waiting, onClick = onClick),
        shape = shape,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        border = BorderStroke(
            1.dp,
            if (waiting) Brand.warn.copy(alpha = 0.45f) else MaterialTheme.colorScheme.outlineVariant,
        ),
    ) {
        Row(
            Modifier.padding(start = 14.dp, top = 12.dp, bottom = 12.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OsAvatar(os)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                    if (online != null) {
                        Box(
                            Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(if (online) Brand.good else MaterialTheme.colorScheme.outline),
                        )
                    }
                    Text(
                        title,
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Medium),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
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
                CircularProgressIndicator(Modifier.padding(horizontal = 10.dp).size(20.dp), strokeWidth = 2.dp)
            } else if (waiting) {
                TextButton(onClick = onCancel) { Text(stringResource(R.string.cancel)) }
            } else {
                Spacer(Modifier.width(6.dp))
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
                    modifier = Modifier
                        .size(36.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .clickable(onClick = onTerminal),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            Icons.Outlined.Terminal,
                            stringResource(R.string.terminal_open),
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
            Box {
                IconButton(onClick = { menu = true }) {
                    Icon(Icons.Outlined.MoreVert, stringResource(R.string.more))
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.terminal_open)) },
                        leadingIcon = { Icon(Icons.Outlined.Terminal, null) },
                        onClick = {
                            menu = false
                            onTerminal()
                        },
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.device_rename)) },
                        leadingIcon = { Icon(Icons.Outlined.Edit, null) },
                        onClick = {
                            menu = false
                            onRename()
                        },
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.account_move_group)) },
                        leadingIcon = { Icon(Icons.Outlined.Folder, null) },
                        onClick = {
                            menu = false
                            onMoveGroup()
                        },
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.copy_code)) },
                        leadingIcon = { Icon(Icons.Outlined.ContentCopy, null) },
                        onClick = {
                            menu = false
                            onCopy()
                        },
                    )
                    DropdownMenuItem(
                        text = { Text(destructiveLabel, color = MaterialTheme.colorScheme.error) },
                        leadingIcon = { Icon(destructiveIcon, null, tint = MaterialTheme.colorScheme.error) },
                        onClick = {
                            menu = false
                            onDestructive()
                        },
                    )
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
    val shape = RoundedCornerShape(14.dp)
    if (primary) {
        Button(onClick = onClick, modifier = modifier.height(48.dp), enabled = enabled, shape = shape, content = content)
    } else {
        OutlinedButton(
            onClick = onClick,
            modifier = modifier.height(48.dp),
            enabled = enabled,
            shape = shape,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            content = content,
        )
    }
}

@Composable
private fun ActiveSessionCard(
    name: String,
    os: String,
    onOpen: () -> Unit,
    onDisconnect: () -> Unit,
    status: String = stringResource(R.string.session_active),
    action: String = stringResource(R.string.disconnect),
) {
    Card(
        onClick = onOpen,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 5.dp),
        shape = RoundedCornerShape(18.dp),
        colors = CardDefaults.cardColors(containerColor = Color.Transparent),
    ) {
        Box(
            Modifier
                .fillMaxWidth()
                .background(Brand.gradient),
        ) {
            Row(
                Modifier.padding(start = 14.dp, end = 12.dp, top = 12.dp, bottom = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OsAvatar(os, 40.dp, tint = Color.White)
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        name,
                        style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                        color = Color.White,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        status,
                        style = MaterialTheme.typography.bodySmall,
                        color = Color.White.copy(alpha = 0.85f),
                    )
                }
                Spacer(Modifier.width(8.dp))
                Surface(
                    shape = CircleShape,
                    color = Color.White.copy(alpha = 0.18f),
                    modifier = Modifier
                        .clip(CircleShape)
                        .clickable(onClick = onDisconnect),
                ) {
                    Text(
                        action,
                        color = Color.White,
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun ServerProblemCard(text: String) {
    Card(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 5.dp),
        shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.25f)),
    ) {
        Row(
            Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Outlined.ErrorOutline, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.error)
            Text(
                text,
                color = MaterialTheme.colorScheme.onErrorContainer,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@Composable
private fun EmptyDevices(onSignIn: () -> Unit = {}) {
    SettingsCard(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
        Column(
            Modifier
                .fillMaxWidth()
                .padding(horizontal = 24.dp, vertical = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                Modifier
                    .size(52.dp)
                    .clip(CircleShape)
                    .background(MaterialTheme.colorScheme.primaryContainer),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Outlined.DevicesOther,
                    null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(26.dp),
                )
            }
            Spacer(Modifier.height(12.dp))
            Text(
                stringResource(R.string.my_devices_empty),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            Spacer(Modifier.height(14.dp))
            Button(onClick = onSignIn, shape = CircleShape, modifier = Modifier.height(44.dp)) {
                Icon(Icons.Outlined.Person, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.account_sign_in_or_register))
            }
        }
    }
}

@Composable
private fun DeviceRow(
    d: SavedDevice,
    connecting: Boolean,
    waiting: Boolean,
    error: String?,
    onClick: () -> Unit,
    onTerminal: () -> Unit,
    onCancel: () -> Unit,
    onRename: () -> Unit,
    onCopy: () -> Unit,
    onDelete: () -> Unit,
) {
    val ctx = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(18.dp)
    Card(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 5.dp)
            .clip(shape)
            .clickable(enabled = !connecting && !waiting, onClick = onClick),
        shape = shape,
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        border = BorderStroke(
            1.dp,
            if (waiting) Brand.warn.copy(alpha = 0.45f) else MaterialTheme.colorScheme.outlineVariant,
        ),
    ) {
        Row(
            Modifier.padding(start = 14.dp, top = 12.dp, bottom = 12.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OsAvatar(d.hostOs)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    d.title().ifBlank { Code.format(d.code) },
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Medium),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val sub = listOf(Code.format(d.code), d.hostOs, Messages.ago(ctx, d.lastUsed)).filter { it.isNotBlank() }.joinToString(" · ")
                Text(
                    sub,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                when {
                    waiting -> Text(stringResource(R.string.device_waiting), style = MaterialTheme.typography.bodySmall, color = Brand.warn)
                    error != null -> Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
            }
            when {
                connecting -> Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                }
                waiting -> TextButton(onClick = onCancel) { Text(stringResource(R.string.cancel)) }
                else -> Row(verticalAlignment = Alignment.CenterVertically) {
                    Spacer(Modifier.width(6.dp))
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
                        modifier = Modifier
                            .size(36.dp)
                            .clip(RoundedCornerShape(10.dp))
                            .clickable(onClick = onTerminal),
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(
                                Icons.Outlined.Terminal,
                                stringResource(R.string.terminal_open),
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    Box {
                        IconButton(onClick = { menu = true }) { Icon(Icons.Outlined.MoreVert, stringResource(R.string.more)) }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.terminal_open)) },
                                leadingIcon = { Icon(Icons.Outlined.Terminal, null) },
                                onClick = { menu = false; onTerminal() },
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.device_rename)) },
                                leadingIcon = { Icon(Icons.Outlined.Edit, null) },
                                onClick = { menu = false; onRename() },
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.copy_code)) },
                                leadingIcon = { Icon(Icons.Outlined.ContentCopy, null) },
                                onClick = { menu = false; onCopy() },
                            )
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.delete), color = MaterialTheme.colorScheme.error) },
                                leadingIcon = { Icon(Icons.Outlined.DeleteOutline, null, tint = MaterialTheme.colorScheme.error) },
                                onClick = { menu = false; onDelete() },
                            )
                        }
                    }
                }
            }
        }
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
