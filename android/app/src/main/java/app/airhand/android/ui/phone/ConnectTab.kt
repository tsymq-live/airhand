package app.airhand.android.ui.phone

import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.foundation.layout.heightIn
import android.content.Intent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.DevicesOther
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.LinkOff
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Person
import androidx.compose.material.icons.outlined.PowerSettingsNew
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.RestartAlt
import androidx.compose.material.icons.outlined.Support
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.controller.DeviceAction
import app.airhand.android.controller.RemoteSession
import app.airhand.android.controller.TerminalSession
import app.airhand.android.core.Code
import app.airhand.android.core.OsKind
import app.airhand.android.core.ServerState
import app.airhand.android.data.CloudSavedDevice
import app.airhand.android.data.DeviceGroup
import app.airhand.android.data.LocalDeviceIdentity
import app.airhand.android.data.OwnedDevice
import app.airhand.android.data.SavedDevice
import app.airhand.android.data.UnifiedDevice
import app.airhand.android.data.matchesGroupFilter
import app.airhand.android.data.mergeUnifiedDevices
import app.airhand.android.host.HostState
import app.airhand.android.ui.AuthModalMode
import app.airhand.android.ui.ChoiceDialog
import app.airhand.android.ui.ConfirmDialog
import app.airhand.android.ui.EditTextDialog
import app.airhand.android.ui.Logo
import app.airhand.android.ui.Messages
import app.airhand.android.ui.OsAvatar
import app.airhand.android.ui.ServerPill
import app.airhand.android.ui.SettingsCard
import app.airhand.android.ui.session.SessionActivity
import app.airhand.android.ui.terminal.TerminalActivity
import app.airhand.android.ui.theme.Brand
import kotlinx.coroutines.launch

private data class DeviceActionTarget(
    val title: String,
    val code: String,
    val hostKey: String?,
    val resume: String?,
)

private val DeviceAction.label get() = when (this) {
    DeviceAction.LOCK_SCREEN -> R.string.action_lock_screen
    DeviceAction.RESTART -> R.string.action_restart
    DeviceAction.SHUTDOWN -> R.string.action_shutdown
    DeviceAction.POWER_MENU -> R.string.action_power_menu
}

private val DeviceAction.destructive get() = this == DeviceAction.RESTART || this == DeviceAction.SHUTDOWN
private val OsKind.canOpenTerminal get() = this != OsKind.ANDROID && this != OsKind.IOS

@Composable
fun ConnectTab(
    modifier: Modifier,
    snackbar: SnackbarHostState,
    connectError: Pair<String?, String>?,
    onConnect: (String, RemoteSession.Mode, String?, String?) -> Unit,
    onOpenTerminal: (String, String?, String?) -> Unit,
    onCloseTerminal: (TerminalSession) -> Unit,
    onGoAssist: () -> Unit,
    onOpenSettings: () -> Unit,
    onOpenAuth: (AuthModalMode) -> Unit = {},
) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val server by app.controller.server.collectAsState()
    val pendingActions by app.controller.pendingActions.collectAsState()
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
    val terminals by app.terminals.collectAsState()
    val phases = terminals.associateWith { t -> key(t) { t.phase.collectAsState().value } }

    var serverDetails by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf<SavedDevice?>(null) }
    var confirming by remember { mutableStateOf<Pair<DeviceActionTarget, DeviceAction>?>(null) }
    var selectedGroup by remember { mutableStateOf<String?>(null) }
    var showNewGroup by remember { mutableStateOf(false) }
    var renamingGroup by remember { mutableStateOf<DeviceGroup?>(null) }
    var deletingGroup by remember { mutableStateOf<DeviceGroup?>(null) }
    var renamingOwned by remember { mutableStateOf<OwnedDevice?>(null) }
    var renamingCloudSaved by remember { mutableStateOf<CloudSavedDevice?>(null) }
    var movingGroupTarget by remember { mutableStateOf<Pair<Boolean, String>?>(null) }
    var unbindingOwned by remember { mutableStateOf<OwnedDevice?>(null) }
    var deletingCloudSaved by remember { mutableStateOf<CloudSavedDevice?>(null) }
    var deleting by remember { mutableStateOf<SavedDevice?>(null) }

    val busyCode = session?.code.takeIf { phase is RemoteSession.Phase.Connecting }
    val waitingCode = session?.code.takeIf { phase is RemoteSession.Phase.WaitingHost }
    val termBusyCode = terminals.find { phases[it] is RemoteSession.Phase.Connecting }?.code
    val waitingTerminals = terminals.filter { !it.presented && phases[it] is RemoteSession.Phase.WaitingHost }.associateBy { it.code }
    val desktopMode = RemoteSession.Mode.CONTROL

    val compactHeader = LocalConfiguration.current.screenWidthDp < 380 || LocalDensity.current.fontScale > 1.15f
    LazyColumn(modifier, contentPadding = PaddingValues(bottom = 24.dp)) {
        item {
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(start = if (compactHeader) 12.dp else 20.dp, end = if (compactHeader) 8.dp else 16.dp, top = 16.dp, bottom = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(if (compactHeader) 4.dp else 8.dp),
            ) {
                Logo(if (compactHeader) 26.dp else 32.dp)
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
                        .minimumInteractiveComponentSize()
                        .semantics {
                            if (compactHeader && signedInUser != null) contentDescription = signedInUser.label
                        }
                        .clip(CircleShape)
                        .clickable {
                            if (signedInUser != null) onOpenSettings() else onOpenAuth(AuthModalMode.LOGIN)
                        },
                ) {
                    Row(
                        modifier = Modifier.padding(
                            start = if (signedInUser != null) 6.dp else 10.dp,
                            end = if (compactHeader && signedInUser != null) 6.dp else 10.dp,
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
                        if (!compactHeader || signedInUser == null) Text(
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

        val s = session
        if (s != null && (phase is RemoteSession.Phase.Live || phase is RemoteSession.Phase.Reconnecting)) {
            item {
                ActiveSessionCard(
                    name = s.hostName.collectAsState().value.ifBlank { Code.format(s.code) },
                    os = s.hostOs.collectAsState().value,
                    status = stringResource(if (s.viewOnly) R.string.view_only else R.string.session_active),
                    onOpen = { ctx.startActivity(Intent(ctx, SessionActivity::class.java)) },
                    onDisconnect = { app.endSession(s) },
                )
            }
        }
        for ((t, p) in phases) {
            if (p !is RemoteSession.Phase.Live && p !is RemoteSession.Phase.Reconnecting &&
                p !is RemoteSession.Phase.Ended && !(p is RemoteSession.Phase.WaitingHost && t.presented)
            ) continue
            item(key = "terminal-${t.code}") {
                val count = t.tabs.collectAsState().value.size
                ActiveSessionCard(
                    name = t.hostName.collectAsState().value.ifBlank { Code.format(t.code) },
                    os = t.hostOs.collectAsState().value,
                    status = when (p) {
                        is RemoteSession.Phase.Ended -> stringResource(R.string.session_ended)
                        is RemoteSession.Phase.Reconnecting, is RemoteSession.Phase.WaitingHost -> stringResource(R.string.session_reconnecting)
                        else -> stringResource(R.string.terminal_active, count)
                    },
                    action = stringResource(if (count == 1) R.string.terminal_close else R.string.terminal_close_all),
                    onOpen = {
                        t.presented = true
                        app.selectTerminal(t)
                        ctx.startActivity(Intent(ctx, TerminalActivity::class.java))
                    },
                    onDisconnect = { onCloseTerminal(t) },
                )
            }
        }

        if (server is ServerState.Disconnected) {
            item {
                ServerProblemCard((server as ServerState.Disconnected).let { Messages.problem(ctx, it.reason) })
            }
        }

        val effectiveGroup = if (!acct.signedIn) {
            null
        } else {
            selectedGroup?.takeIf { selected -> acct.cloud.groups.any { g -> g.id == selected } }
        }
        val allDevices = mergeUnifiedDevices(
            signedIn = acct.signedIn,
            cloud = acct.cloud,
            localDevices = devices,
            localIdentity = localIdentity,
        )
        val visibleDevices = allDevices.filter { it.matchesGroupFilter(effectiveGroup) }

        item(key = "my-devices-header") {
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(
                        start = 20.dp,
                        end = if (acct.signedIn) 8.dp else 20.dp,
                        top = if (acct.signedIn) 12.dp else 20.dp,
                        bottom = if (acct.signedIn) 4.dp else 8.dp,
                    ),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.my_devices),
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                if (acct.signedIn) {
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
            }
        }

        if (acct.signedIn) {
            item(key = "my-devices-groups") {
                LazyRow(
                    contentPadding = PaddingValues(horizontal = 16.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    item(key = "grp-all") {
                        FilterChip(
                            selected = effectiveGroup == null,
                            onClick = { selectedGroup = null },
                            label = { Text(stringResource(R.string.account_group_all)) },
                        )
                    }
                    items(acct.cloud.groups, key = { "grp-${it.id}" }) { g ->
                        var groupMenu by remember { mutableStateOf(false) }
                        Box {
                            FilterChip(
                                selected = effectiveGroup == g.id,
                                onClick = {
                                    if (effectiveGroup == g.id) groupMenu = true else selectedGroup = g.id
                                },
                                label = { Text(g.name) },
                                trailingIcon = if (effectiveGroup == g.id) {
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
                                        renamingGroup = g
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.account_group_delete), color = MaterialTheme.colorScheme.error) },
                                    leadingIcon = { Icon(Icons.Outlined.DeleteOutline, null, tint = MaterialTheme.colorScheme.error) },
                                    onClick = {
                                        groupMenu = false
                                        deletingGroup = g
                                    },
                                )
                            }
                        }
                    }
                    item(key = "grp-new") {
                        FilterChip(
                            selected = false,
                            onClick = { showNewGroup = true },
                            leadingIcon = { Icon(Icons.Outlined.Add, null, Modifier.size(16.dp)) },
                            label = { Text(stringResource(R.string.account_group_new)) },
                        )
                    }
                }
            }
        }

        if (visibleDevices.isEmpty()) {
            if (!acct.signedIn) {
                item(key = "devices-empty") {
                    EmptyDevices(
                        onSignIn = { onOpenAuth(AuthModalMode.LOGIN) },
                        onGoAssist = onGoAssist,
                    )
                }
            } else {
                item(key = "devices-empty") {
                    SettingsCard(Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 20.dp, vertical = 22.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Text(
                                stringResource(
                                    if (effectiveGroup == null) R.string.my_devices_empty else R.string.account_group_empty,
                                ),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                textAlign = TextAlign.Center,
                            )
                            if (effectiveGroup == null) {
                                Spacer(Modifier.height(12.dp))
                                OutlinedButton(
                                    onClick = onGoAssist,
                                    shape = CircleShape,
                                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                                ) {
                                    Icon(Icons.Outlined.Support, null, Modifier.size(16.dp))
                                    Spacer(Modifier.width(6.dp))
                                    Text(stringResource(R.string.go_remote_assist))
                                }
                            }
                        }
                    }
                }
            }
        } else {
            items(visibleDevices, key = { it.key }) { item ->
                when (item) {
                    is UnifiedDevice.Owned -> {
                        val d = item.device
                        val osKind = OsKind.of(d.displayOs)
                        val waiting = waitingCode == d.code || d.code in waitingTerminals
                        val connecting = busyCode == d.code || termBusyCode == d.code || d.code in pendingActions
                        CloudDeviceRow(
                            title = d.label,
                            code = d.code,
                            os = d.displayOs,
                            osKind = osKind,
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
                            online = d.online,
                            connecting = connecting,
                            waiting = waiting,
                            error = if (connectError?.first == d.code) connectError.second else null,
                            onClick = {
                                if (!waiting && !connecting) onConnect(d.code, if (osKind == OsKind.IOS) RemoteSession.Mode.VIEW_ONLY else desktopMode, d.hostKey, null)
                            },
                            onControl = {
                                if (!waiting && !connecting) onConnect(d.code, RemoteSession.Mode.CONTROL, d.hostKey, null)
                            },
                            onViewOnly = {
                                if (!waiting && !connecting) onConnect(d.code, RemoteSession.Mode.VIEW_ONLY, d.hostKey, null)
                            },
                            onTerminal = {
                                if (d.code !in waitingTerminals && termBusyCode != d.code) {
                                    onOpenTerminal(d.code, d.hostKey, null)
                                }
                            },
                            actions = if (d.hostKey.isNullOrBlank()) emptyList() else DeviceAction.forHost(osKind),
                            onAction = { confirming = DeviceActionTarget(d.label, d.code, d.hostKey, null) to it },
                            onCancel = { waitingTerminals[d.code]?.let { app.endTerminal(it) } ?: app.endSession() },
                            onRename = { renamingOwned = d },
                            onMoveGroup = { movingGroupTarget = true to d.id },
                            onCopy = {
                                app.clipboard.write(Code.format(d.code))
                                scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                            },
                            destructiveLabel = stringResource(R.string.account_unbind),
                            destructiveIcon = Icons.Outlined.LinkOff,
                            onDestructive = { unbindingOwned = d },
                        )
                    }
                    is UnifiedDevice.CloudSaved -> {
                        val d = item.device
                        val osKind = OsKind.of(d.hostOs)
                        val waiting = waitingCode == d.code || d.code in waitingTerminals
                        val connecting = busyCode == d.code || termBusyCode == d.code || d.code in pendingActions
                        CloudDeviceRow(
                            title = d.label,
                            code = d.code,
                            os = d.hostOs,
                            osKind = osKind,
                            hostname = d.hostName,
                            subtitle = listOf(Code.format(d.code), d.hostOs).filter { it.isNotBlank() }.joinToString(" · "),
                            online = null,
                            connecting = connecting,
                            waiting = waiting,
                            error = if (connectError?.first == d.code) connectError.second else null,
                            onClick = {
                                if (!waiting && !connecting) onConnect(d.code, if (osKind == OsKind.IOS) RemoteSession.Mode.VIEW_ONLY else desktopMode, d.hostKey, d.resume)
                            },
                            onControl = {
                                if (!waiting && !connecting) onConnect(d.code, RemoteSession.Mode.CONTROL, d.hostKey, d.resume)
                            },
                            onViewOnly = {
                                if (!waiting && !connecting) onConnect(d.code, RemoteSession.Mode.VIEW_ONLY, d.hostKey, d.resume)
                            },
                            onTerminal = {
                                if (d.code !in waitingTerminals && termBusyCode != d.code) {
                                    onOpenTerminal(d.code, d.hostKey, d.resume)
                                }
                            },
                            actions = if (d.hostKey.isBlank()) emptyList() else DeviceAction.forHost(osKind),
                            onAction = { confirming = DeviceActionTarget(d.label, d.code, d.hostKey, d.resume) to it },
                            onCancel = { waitingTerminals[d.code]?.let { app.endTerminal(it) } ?: app.endSession() },
                            onRename = { renamingCloudSaved = d },
                            onMoveGroup = { movingGroupTarget = false to d.id },
                            onCopy = {
                                app.clipboard.write(Code.format(d.code))
                                scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                            },
                            destructiveLabel = stringResource(R.string.delete),
                            destructiveIcon = Icons.Outlined.DeleteOutline,
                            onDestructive = { deletingCloudSaved = d },
                        )
                    }
                    is UnifiedDevice.Local -> {
                        val d = item.device
                        val osKind = OsKind.of(d.hostOs)
                        val connecting = busyCode == d.code || termBusyCode == d.code || d.code in pendingActions
                        val waiting = waitingCode == d.code || d.code in waitingTerminals
                        DeviceRow(
                            d,
                            osKind = osKind,
                            connecting = connecting,
                            waiting = waiting,
                            error = if (connectError?.first == d.code) connectError.second else null,
                            onClick = {
                                if (waiting || connecting) return@DeviceRow
                                onConnect(d.code, if (osKind == OsKind.IOS) RemoteSession.Mode.VIEW_ONLY else desktopMode, null, null)
                            },
                            onControl = {
                                if (waiting || connecting) return@DeviceRow
                                onConnect(d.code, RemoteSession.Mode.CONTROL, null, null)
                            },
                            onViewOnly = {
                                if (waiting || connecting) return@DeviceRow
                                onConnect(d.code, RemoteSession.Mode.VIEW_ONLY, null, null)
                            },
                            onTerminal = {
                                if (d.code in waitingTerminals || termBusyCode == d.code) return@DeviceRow
                                onOpenTerminal(d.code, null, null)
                            },
                            actions = if (d.hostKey.isNullOrBlank()) emptyList() else DeviceAction.forHost(osKind),
                            onAction = {
                                confirming = DeviceActionTarget(
                                    title = d.title().ifBlank { Code.format(d.code) },
                                    code = d.code,
                                    hostKey = d.hostKey,
                                    resume = d.resume,
                                ) to it
                            },
                            onCancel = { waitingTerminals[d.code]?.let { app.endTerminal(it) } ?: app.endSession() },
                            onRename = { renaming = d },
                            onCopy = {
                                app.clipboard.write(Code.format(d.code))
                                scope.launch { snackbar.showSnackbar(ctx.getString(R.string.copied)) }
                            },
                            onDelete = { deleting = d },
                        )
                    }
                }
            }
        }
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
    confirming?.let { (target, action) ->
        val name = listOf(target.title, Code.format(target.code)).filter { it.isNotBlank() }.distinct().joinToString(" · ")
        val label = stringResource(action.label)
        val message = when (action) {
            DeviceAction.LOCK_SCREEN -> R.string.device_lock_confirm
            DeviceAction.RESTART -> R.string.device_restart_confirm
            DeviceAction.SHUTDOWN -> R.string.device_shutdown_confirm
            DeviceAction.POWER_MENU -> R.string.device_power_menu_confirm
        }
        ConfirmDialog(
            title = label,
            text = stringResource(message, name),
            confirm = label,
            destructive = action.destructive,
            onDismiss = { confirming = null },
            onConfirm = {
                if (confirming == null) return@ConfirmDialog
                confirming = null
                scope.launch {
                    val problem = app.controller.deviceAction(target.code, target.hostKey, target.resume, action)
                    val result = if (problem == null) {
                        ctx.getString(R.string.device_action_received, name, label)
                    } else "$name · ${Messages.problem(ctx, problem)}"
                    snackbar.showSnackbar(result)
                }
            },
        )
    }
}

@Composable
private fun CloudDeviceRow(
    title: String,
    code: String,
    os: String,
    osKind: OsKind,
    hostname: String? = null,
    subtitle: String,
    online: Boolean?,
    connecting: Boolean,
    waiting: Boolean,
    error: String? = null,
    onClick: () -> Unit,
    onControl: () -> Unit,
    onViewOnly: () -> Unit,
    onTerminal: () -> Unit,
    actions: List<DeviceAction>,
    onAction: (DeviceAction) -> Unit,
    onCancel: () -> Unit,
    onRename: () -> Unit,
    onMoveGroup: () -> Unit,
    onCopy: () -> Unit,
    destructiveLabel: String,
    destructiveIcon: ImageVector,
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
            OsAvatar(os, hostname = hostname, name = title)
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
                if (!waiting && error != null) {
                    Text(error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
            }
            if (connecting) {
                CircularProgressIndicator(Modifier.padding(horizontal = 10.dp).size(20.dp), strokeWidth = 2.dp)
            } else if (waiting) {
                TextButton(onClick = onCancel) { Text(stringResource(R.string.cancel)) }
            } else {
                if (osKind.canOpenTerminal) {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
                        modifier = Modifier
                            .minimumInteractiveComponentSize().size(36.dp)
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
            }
            Box {
                IconButton(onClick = { menu = true }, enabled = !connecting && !waiting) {
                    Icon(Icons.Outlined.MoreVert, "$title · ${stringResource(R.string.more)}")
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    @Composable
                    fun item(label: Int, icon: ImageVector, destructive: Boolean = false, click: () -> Unit) {
                        val color = if (destructive) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
                        DropdownMenuItem(
                            text = { Text(stringResource(label), color = color) },
                            leadingIcon = { Icon(icon, null, tint = color) },
                            onClick = { menu = false; click() },
                        )
                    }

                    if (osKind != OsKind.IOS) item(R.string.control, Icons.Outlined.Computer) { onControl() }
                    item(R.string.view_only, Icons.Outlined.Visibility) { onViewOnly() }
                    if (osKind.canOpenTerminal) item(R.string.terminal_open, Icons.Outlined.Terminal) { onTerminal() }

                    if (actions.isNotEmpty()) HorizontalDivider()
                    for (action in actions) {
                        val icon = when (action) {
                            DeviceAction.LOCK_SCREEN -> Icons.Outlined.Lock
                            DeviceAction.RESTART -> Icons.Outlined.RestartAlt
                            DeviceAction.SHUTDOWN, DeviceAction.POWER_MENU -> Icons.Outlined.PowerSettingsNew
                        }
                        item(action.label, icon, action.destructive) { onAction(action) }
                    }

                    HorizontalDivider()
                    item(R.string.device_rename, Icons.Outlined.Edit, click = onRename)
                    item(R.string.account_move_group, Icons.Outlined.Folder, click = onMoveGroup)
                    item(R.string.copy_code, Icons.Outlined.ContentCopy, click = onCopy)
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
internal fun ActiveSessionCard(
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
                OsAvatar(os, 40.dp, tint = Color.White, name = name, badgeRing = Brand.c1)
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
internal fun ServerProblemCard(text: String) {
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
private fun EmptyDevices(onSignIn: () -> Unit = {}, onGoAssist: () -> Unit = {}) {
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
            Spacer(Modifier.height(16.dp))
            Button(
                onClick = onSignIn,
                shape = CircleShape,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Icon(Icons.Outlined.Person, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.account_sign_in_or_register))
            }
            Spacer(Modifier.height(8.dp))
            OutlinedButton(
                onClick = onGoAssist,
                shape = CircleShape,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Icon(Icons.Outlined.Support, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.go_remote_assist))
            }
        }
    }
}

@Composable
private fun DeviceRow(
    d: SavedDevice,
    osKind: OsKind,
    connecting: Boolean,
    waiting: Boolean,
    error: String?,
    onClick: () -> Unit,
    onControl: () -> Unit,
    onViewOnly: () -> Unit,
    onTerminal: () -> Unit,
    actions: List<DeviceAction>,
    onAction: (DeviceAction) -> Unit,
    onCancel: () -> Unit,
    onRename: () -> Unit,
    onCopy: () -> Unit,
    onDelete: () -> Unit,
) {
    val ctx = LocalContext.current
    val title = d.title().ifBlank { Code.format(d.code) }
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
            OsAvatar(d.hostOs, hostname = d.hostName, name = d.alias)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    title,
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
                    if (osKind.canOpenTerminal) {
                        Spacer(Modifier.width(6.dp))
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
                            modifier = Modifier
                                .minimumInteractiveComponentSize().size(36.dp)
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
                            Icon(Icons.Outlined.MoreVert, "$title · ${stringResource(R.string.more)}")
                        }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            @Composable
                            fun item(label: Int, icon: ImageVector, destructive: Boolean = false, click: () -> Unit) {
                                val color = if (destructive) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
                                DropdownMenuItem(
                                    text = { Text(stringResource(label), color = color) },
                                    leadingIcon = { Icon(icon, null, tint = color) },
                                    onClick = { menu = false; click() },
                                )
                            }

                            if (osKind != OsKind.IOS) item(R.string.control, Icons.Outlined.Computer) { onControl() }
                            item(R.string.view_only, Icons.Outlined.Visibility) { onViewOnly() }
                            if (osKind.canOpenTerminal) item(R.string.terminal_open, Icons.Outlined.Terminal) { onTerminal() }

                            if (actions.isNotEmpty()) HorizontalDivider()
                            for (action in actions) {
                                val icon = when (action) {
                                    DeviceAction.LOCK_SCREEN -> Icons.Outlined.Lock
                                    DeviceAction.RESTART -> Icons.Outlined.RestartAlt
                                    DeviceAction.SHUTDOWN, DeviceAction.POWER_MENU -> Icons.Outlined.PowerSettingsNew
                                }
                                item(action.label, icon, action.destructive) { onAction(action) }
                            }

                            HorizontalDivider()
                            item(R.string.device_rename, Icons.Outlined.Edit, click = onRename)
                            item(R.string.copy_code, Icons.Outlined.ContentCopy, click = onCopy)
                            item(R.string.delete, Icons.Outlined.DeleteOutline, destructive = true, click = onDelete)
                        }
                    }
                }
            }
        }
    }
}
