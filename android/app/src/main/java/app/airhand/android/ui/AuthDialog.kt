package app.airhand.android.ui

import android.content.Context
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.outlined.Badge
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Email
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Person
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.airhand.android.AirhandApp
import app.airhand.android.R
import app.airhand.android.data.AccountAuthRules
import app.airhand.android.data.AccountException
import app.airhand.android.data.LoginChallenge
import app.airhand.android.data.LoginResult
import app.airhand.android.ui.theme.Brand
import java.util.Locale
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

enum class AuthModalMode {
    LOGIN,
    REGISTER,
    FORGOT,
}

fun mapAccountError(ctx: Context, err: Throwable): String {
    if (err !is AccountException) return err.message ?: ctx.getString(R.string.account_err_network)
    return when (err.code) {
        "invalid_credentials" -> ctx.getString(R.string.account_err_invalid_credentials)
        "username_taken" -> ctx.getString(R.string.account_err_username_taken)
        "invalid_username" -> ctx.getString(R.string.account_err_username_rule)
        "invalid_password" -> ctx.getString(R.string.account_err_password_length)
        "invite_required" -> ctx.getString(R.string.account_err_invite_required)
        "invalid_invite_code" -> ctx.getString(R.string.account_err_invalid_invite)
        "invite_expired" -> ctx.getString(R.string.account_err_invite_expired)
        "invite_exhausted" -> ctx.getString(R.string.account_err_invite_exhausted)
        "registration_disabled" -> ctx.getString(R.string.account_err_registration_disabled)
        "account_disabled" -> ctx.getString(R.string.account_err_account_disabled)
        "rate_limited" -> ctx.getString(R.string.account_err_rate_limited)
        "setup_completed" -> ctx.getString(R.string.account_err_setup_completed)
        "email_required" -> ctx.getString(R.string.account_err_email_required)
        "invalid_email" -> ctx.getString(R.string.account_err_invalid_email)
        "email_taken" -> ctx.getString(R.string.account_err_email_taken)
        "email_code_required" -> ctx.getString(R.string.account_err_email_code_required)
        "email_code_invalid" -> ctx.getString(R.string.account_err_email_code_invalid)
        "email_code_expired" -> ctx.getString(R.string.account_err_email_code_expired)
        "email_code_too_many_attempts" -> ctx.getString(R.string.account_err_email_code_too_many)
        "email_cooldown" -> ctx.getString(R.string.account_err_email_cooldown)
        "email_send_failed" -> ctx.getString(R.string.account_err_email_send_failed)
        "smtp_not_configured" -> ctx.getString(R.string.account_err_smtp_not_configured)
        "invalid_login_challenge" -> ctx.getString(R.string.account_err_invalid_login_challenge)
        "ambiguous_email" -> ctx.getString(R.string.account_err_ambiguous_email)
        "network_error", "tls_error", "invalid_server" -> ctx.getString(R.string.account_err_network)
        else -> err.message.ifBlank { ctx.getString(R.string.account_err_network) }
    }
}

/**
 * 原生登录、注册与首次管理员初始化对话框（Google 极简白底 + 克制浅绿点缀）。
 */
@Composable
fun AuthDialog(
    initialMode: AuthModalMode,
    showBrowserOAuth: Boolean = true,
    onDismiss: () -> Unit,
) {
    val app = AirhandApp.instance
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val acct by app.account.state.collectAsState()
    val langTag = remember { if (Locale.getDefault().language.startsWith("zh")) "zh" else "en" }

    var mode by remember(initialMode) { mutableStateOf(initialMode) }
    var username by remember { mutableStateOf("") }
    var displayName by remember { mutableStateOf("") }
    var email by remember { mutableStateOf("") }
    var emailCode by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var confirmPassword by remember { mutableStateOf("") }
    var inviteCode by remember { mutableStateOf("") }
    var cooldown by remember { mutableStateOf(0) }
    var sendingCode by remember { mutableStateOf(false) }
    var codeSent by remember { mutableStateOf(false) }
    var challenge by remember { mutableStateOf<LoginChallenge?>(null) }
    var resetDone by remember { mutableStateOf(false) }
    var showPwd by remember { mutableStateOf(false) }
    var showConfirmPwd by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(cooldown) {
        if (cooldown > 0) {
            delay(1000L)
            cooldown -= 1
        }
    }

    LaunchedEffect(Unit) {
        runCatching { app.account.refreshServerInfo() }
    }
    LaunchedEffect(acct.signedIn) {
        if (acct.signedIn) onDismiss()
    }

    val isSetup = acct.serverInfo?.needsSetup == true
    val regMode = AccountAuthRules.normalizeRegistrationMode(acct.serverInfo?.registrationMode)
    val verifyEmailOnRegister = acct.serverInfo?.email?.verifyOnRegister == true
    val passwordResetEnabled = acct.serverInfo?.email?.passwordResetEnabled == true
    val portalUrl = acct.apiUrl ?: acct.serverInfo?.publicApiUrl

    fun resetEmailState() {
        emailCode = ""
        cooldown = 0
        codeSent = false
        challenge = null
        resetDone = false
    }

    fun switchMode(next: AuthModalMode) {
        error = null
        confirmPassword = ""
        showPwd = false
        showConfirmPwd = false
        resetEmailState()
        mode = next
    }

    fun openExternal(url: String) {
        runCatching {
            ctx.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }.onFailure {
            error = it.message ?: ctx.getString(R.string.account_err_network)
        }
    }

    fun submitLogin() {
        val u = username.trim()
        if (busy || u.isEmpty() || password.isEmpty()) return
        busy = true
        error = null
        scope.launch {
            runCatching { app.account.loginPassword(u, password, langTag) }
                .onSuccess { res ->
                    when (res) {
                        is LoginResult.Challenge -> {
                            challenge = res.challenge
                            email = ""
                            emailCode = ""
                            codeSent = !res.challenge.needsEmailBinding
                            cooldown = res.challenge.cooldownSecs.toInt().coerceAtLeast(0)
                            busy = false
                        }
                        is LoginResult.SignedIn -> {
                            password = ""
                            resetEmailState()
                            busy = false
                            onDismiss()
                        }
                    }
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    busy = false
                }
        }
    }

    fun sendCode(purpose: String) {
        if (sendingCode || cooldown > 0) return
        val curChallenge = challenge
        val needsAddress = purpose != "login" || (curChallenge?.needsEmailBinding == true)
        val trimmedEmail = email.trim()
        if (needsAddress && !AccountAuthRules.isValidEmail(trimmedEmail)) {
            error = ctx.getString(R.string.account_err_invalid_email)
            return
        }
        error = null
        sendingCode = true
        scope.launch {
            runCatching {
                app.account.sendEmailCode(
                    purpose = purpose,
                    email = if (needsAddress) trimmedEmail else null,
                    challengeToken = if (purpose == "login") curChallenge?.challengeToken else null,
                    lang = langTag,
                )
            }
                .onSuccess { res ->
                    codeSent = true
                    cooldown = if (res.cooldownSecs > 0) res.cooldownSecs.toInt() else 60
                    sendingCode = false
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    sendingCode = false
                }
        }
    }

    fun submitChallenge() {
        val cur = challenge ?: return
        val trimmedCode = emailCode.trim()
        if (busy || trimmedCode.isEmpty()) return
        val trimmedEmail = email.trim()
        if (cur.needsEmailBinding && !AccountAuthRules.isValidEmail(trimmedEmail)) {
            error = ctx.getString(R.string.account_err_invalid_email)
            return
        }
        busy = true
        error = null
        scope.launch {
            runCatching {
                app.account.verifyLoginEmail(
                    challengeToken = cur.challengeToken,
                    code = trimmedCode,
                    email = if (cur.needsEmailBinding) trimmedEmail else null,
                )
            }
                .onSuccess {
                    password = ""
                    resetEmailState()
                    busy = false
                    onDismiss()
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    busy = false
                }
        }
    }

    fun submitForgot() {
        if (busy) return
        val trimmedEmail = email.trim()
        if (!AccountAuthRules.isValidEmail(trimmedEmail)) {
            error = ctx.getString(R.string.account_err_invalid_email)
            return
        }
        val trimmedCode = emailCode.trim()
        if (trimmedCode.isEmpty()) {
            error = ctx.getString(R.string.account_err_email_code_required)
            return
        }
        if (!AccountAuthRules.isValidPassword(password)) {
            error = ctx.getString(R.string.account_err_password_length)
            return
        }
        if (password != confirmPassword) {
            error = ctx.getString(R.string.account_err_password_mismatch)
            return
        }
        busy = true
        error = null
        scope.launch {
            runCatching {
                app.account.confirmPasswordReset(
                    email = trimmedEmail,
                    code = trimmedCode,
                    newPassword = password,
                )
            }
                .onSuccess {
                    password = ""
                    confirmPassword = ""
                    emailCode = ""
                    resetDone = true
                    busy = false
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    busy = false
                }
        }
    }

    fun submitRegister() {
        if (busy) return
        val u = username.trim()
        if (!AccountAuthRules.isValidUsername(u)) {
            error = ctx.getString(R.string.account_err_username_rule)
            return
        }
        val trimmedEmail = email.trim()
        if (verifyEmailOnRegister) {
            if (!AccountAuthRules.isValidEmail(trimmedEmail)) {
                error = ctx.getString(R.string.account_err_email_required)
                return
            }
            if (emailCode.trim().isEmpty()) {
                error = ctx.getString(R.string.account_err_email_code_required)
                return
            }
        }
        if (!AccountAuthRules.isValidPassword(password)) {
            error = ctx.getString(R.string.account_err_password_length)
            return
        }
        if (password != confirmPassword) {
            error = ctx.getString(R.string.account_err_password_mismatch)
            return
        }
        if (regMode == "invite" && inviteCode.trim().isEmpty()) {
            error = ctx.getString(R.string.account_err_invite_required)
            return
        }
        busy = true
        error = null
        scope.launch {
            runCatching {
                app.account.registerPassword(
                    username = u,
                    password = password,
                    displayName = displayName.trim().takeIf { it.isNotEmpty() },
                    inviteCode = inviteCode.trim().takeIf { it.isNotEmpty() },
                    email = trimmedEmail.takeIf { it.isNotEmpty() },
                    emailCode = if (verifyEmailOnRegister) emailCode.trim() else null,
                )
            }
                .onSuccess {
                    password = ""
                    confirmPassword = ""
                    resetEmailState()
                    busy = false
                    onDismiss()
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    busy = false
                }
        }
    }

    fun submitSetup() {
        if (busy) return
        val u = username.trim()
        if (!AccountAuthRules.isValidUsername(u)) {
            error = ctx.getString(R.string.account_err_username_rule)
            return
        }
        if (!AccountAuthRules.isValidPassword(password)) {
            error = ctx.getString(R.string.account_err_password_length)
            return
        }
        if (password != confirmPassword) {
            error = ctx.getString(R.string.account_err_password_mismatch)
            return
        }
        busy = true
        error = null
        scope.launch {
            runCatching {
                app.account.completeSetup(
                    username = u,
                    password = password,
                    displayName = displayName.trim().takeIf { it.isNotEmpty() },
                )
            }
                .onSuccess {
                    password = ""
                    confirmPassword = ""
                    busy = false
                    onDismiss()
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    busy = false
                    if (err is AccountException && err.code == "setup_completed") {
                        runCatching { app.account.refreshServerInfo() }
                    }
                }
        }
    }

    fun startOAuth(provider: String? = null) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            runCatching { app.account.startBrowserLogin() }
                .onSuccess { start ->
                    busy = false
                    val url = if (provider != null) app.account.oauthUrl(provider, start) else start.loginUrl
                    openExternal(url)
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    busy = false
                }
        }
    }

    Dialog(
        onDismissRequest = { if (!busy) onDismiss() },
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(
            modifier = Modifier
                .fillMaxWidth(0.92f)
                .widthIn(max = 420.dp),
            shape = RoundedCornerShape(24.dp),
            color = MaterialTheme.colorScheme.surfaceContainerLowest,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            tonalElevation = 0.dp,
            shadowElevation = 12.dp,
        ) {
            Box(Modifier.fillMaxWidth()) {
                IconButton(
                    onClick = { if (!busy) onDismiss() },
                    enabled = !busy,
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(8.dp),
                ) {
                    Icon(
                        Icons.Outlined.Close,
                        contentDescription = stringResource(R.string.cancel),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 24.dp, vertical = 22.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Logo(48.dp)

                    if (isSetup) {
                        Surface(
                            shape = CircleShape,
                            color = MaterialTheme.colorScheme.primaryContainer,
                        ) {
                            Text(
                                stringResource(R.string.account_setup_badge),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary,
                                fontWeight = FontWeight.Medium,
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                            )
                        }
                    }

                    val title = when {
                        isSetup -> stringResource(R.string.account_setup_title)
                        challenge != null -> stringResource(R.string.account_verify_login_title)
                        mode == AuthModalMode.FORGOT -> stringResource(R.string.account_forgot_title)
                        mode == AuthModalMode.REGISTER -> stringResource(R.string.account_register_title)
                        else -> stringResource(R.string.account_login_title)
                    }
                    val subtitle = when {
                        isSetup -> stringResource(R.string.account_setup_sub)
                        challenge != null -> {
                            val ch = challenge!!
                            if (ch.needsEmailBinding) {
                                stringResource(R.string.account_verify_login_bind_sub)
                            } else {
                                stringResource(R.string.account_verify_login_sent_sub, ch.maskedEmail)
                            }
                        }
                        mode == AuthModalMode.FORGOT -> stringResource(R.string.account_forgot_sub)
                        mode == AuthModalMode.REGISTER -> stringResource(R.string.account_register_sub)
                        else -> stringResource(R.string.account_login_sub)
                    }
                    Text(
                        title,
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                        textAlign = TextAlign.Center,
                    )
                    Text(
                        subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )

                    if (!isSetup && !acct.browserLoginPending && mode != AuthModalMode.FORGOT && challenge == null) {
                        AuthSegmentedTabs(
                            mode = mode,
                            onSelect = ::switchMode,
                        )
                    }

                    error?.let { msg ->
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(12.dp),
                            color = MaterialTheme.colorScheme.errorContainer,
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Icon(
                                    Icons.Outlined.WarningAmber,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onErrorContainer,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(
                                    msg,
                                    color = MaterialTheme.colorScheme.onErrorContainer,
                                    style = MaterialTheme.typography.bodySmall,
                                )
                            }
                        }
                    }

                    when {
                        acct.browserLoginPending -> {
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(16.dp),
                                color = MaterialTheme.colorScheme.surfaceContainerLow,
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            ) {
                                Column(
                                    modifier = Modifier.padding(20.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.5.dp)
                                    Text(
                                        stringResource(R.string.account_browser_waiting),
                                        style = MaterialTheme.typography.titleSmall,
                                    )
                                    Text(
                                        stringResource(R.string.account_browser_hint),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        textAlign = TextAlign.Center,
                                    )
                                    OutlinedButton(
                                        onClick = { app.account.cancelBrowserLogin() },
                                        shape = CircleShape,
                                    ) {
                                        Text(stringResource(R.string.cancel))
                                    }
                                }
                            }
                        }

                        isSetup -> {
                            AuthTextField(
                                value = username,
                                onValueChange = { username = it },
                                label = stringResource(R.string.account_username),
                                placeholder = stringResource(R.string.account_username_hint),
                                leading = Icons.Outlined.Person,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthTextField(
                                value = displayName,
                                onValueChange = { displayName = it },
                                label = stringResource(R.string.account_display_name),
                                placeholder = stringResource(R.string.account_display_name_hint),
                                leading = Icons.Outlined.Badge,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = password,
                                onValueChange = { password = it },
                                label = stringResource(R.string.account_password),
                                placeholder = stringResource(R.string.account_password_hint),
                                visible = showPwd,
                                onToggleVisible = { showPwd = !showPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = confirmPassword,
                                onValueChange = { confirmPassword = it },
                                label = stringResource(R.string.account_confirm_password),
                                placeholder = stringResource(R.string.account_confirm_password_hint),
                                visible = showConfirmPwd,
                                onToggleVisible = { showConfirmPwd = !showConfirmPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Done,
                                onDone = ::submitSetup,
                            )
                            Button(
                                onClick = ::submitSetup,
                                enabled = !busy && username.isNotBlank() && password.isNotEmpty() && confirmPassword.isNotEmpty(),
                                shape = CircleShape,
                                modifier = Modifier.fillMaxWidth().height(46.dp),
                            ) {
                                if (busy) {
                                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                                    Spacer(Modifier.width(8.dp))
                                }
                                Text(stringResource(R.string.account_setup_submit))
                            }
                        }

                        challenge != null -> {
                            val ch = challenge!!
                            val needAddress = ch.needsEmailBinding
                            if (needAddress) {
                                AuthTextField(
                                    value = email,
                                    onValueChange = { email = it },
                                    label = stringResource(R.string.account_email),
                                    placeholder = stringResource(R.string.account_email_hint),
                                    leading = Icons.Outlined.Email,
                                    enabled = !busy,
                                    imeAction = ImeAction.Next,
                                    keyboardType = KeyboardType.Email,
                                )
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                AuthTextField(
                                    value = emailCode,
                                    onValueChange = { emailCode = it },
                                    label = stringResource(R.string.account_email_code),
                                    placeholder = stringResource(R.string.account_email_code_hint),
                                    leading = Icons.Outlined.Key,
                                    enabled = !busy,
                                    imeAction = ImeAction.Done,
                                    onDone = ::submitChallenge,
                                    keyboardType = KeyboardType.Number,
                                    modifier = Modifier.weight(1f),
                                )
                                OutlinedButton(
                                    onClick = { sendCode("login") },
                                    enabled = !busy &&
                                        !sendingCode &&
                                        cooldown == 0 &&
                                        (!needAddress || AccountAuthRules.isValidEmail(email.trim())),
                                    shape = RoundedCornerShape(14.dp),
                                    modifier = Modifier.height(56.dp),
                                ) {
                                    Text(
                                        when {
                                            cooldown > 0 -> stringResource(R.string.account_resend_in, cooldown)
                                            codeSent -> stringResource(R.string.account_resend_code)
                                            else -> stringResource(R.string.account_send_code)
                                        },
                                        maxLines = 1,
                                    )
                                }
                            }
                            Button(
                                onClick = ::submitChallenge,
                                enabled = !busy &&
                                    emailCode.trim().isNotEmpty() &&
                                    (!needAddress || AccountAuthRules.isValidEmail(email.trim())),
                                shape = CircleShape,
                                modifier = Modifier.fillMaxWidth().height(46.dp),
                            ) {
                                if (busy) {
                                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                                    Spacer(Modifier.width(8.dp))
                                }
                                Text(stringResource(R.string.account_verify_login_submit))
                            }
                            TextButton(
                                onClick = {
                                    error = null
                                    password = ""
                                    resetEmailState()
                                },
                                enabled = !busy,
                            ) {
                                Text(stringResource(R.string.account_back_to_login))
                            }
                        }

                        mode == AuthModalMode.FORGOT && !passwordResetEnabled -> {
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(16.dp),
                                color = MaterialTheme.colorScheme.surfaceContainerLow,
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            ) {
                                Column(
                                    modifier = Modifier.padding(18.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(40.dp)
                                            .clip(CircleShape)
                                            .background(Brand.warn.copy(alpha = 0.14f)),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Icon(Icons.Outlined.Info, null, tint = Brand.warn)
                                    }
                                    Text(
                                        stringResource(R.string.account_forgot_disabled),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        textAlign = TextAlign.Center,
                                    )
                                    Spacer(Modifier.height(4.dp))
                                    OutlinedButton(
                                        onClick = { switchMode(AuthModalMode.LOGIN) },
                                        shape = CircleShape,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Text(stringResource(R.string.account_back_to_login))
                                    }
                                }
                            }
                        }

                        mode == AuthModalMode.FORGOT && resetDone -> {
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(16.dp),
                                color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.45f),
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.35f)),
                            ) {
                                Column(
                                    modifier = Modifier.padding(18.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Icon(Icons.Outlined.Email, null, tint = MaterialTheme.colorScheme.primary)
                                    Text(
                                        stringResource(R.string.account_forgot_success),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurface,
                                        textAlign = TextAlign.Center,
                                    )
                                    Button(
                                        onClick = { switchMode(AuthModalMode.LOGIN) },
                                        shape = CircleShape,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Text(stringResource(R.string.account_back_to_login))
                                    }
                                }
                            }
                        }

                        mode == AuthModalMode.FORGOT -> {
                            AuthTextField(
                                value = email,
                                onValueChange = { email = it },
                                label = stringResource(R.string.account_email),
                                placeholder = stringResource(R.string.account_email_hint),
                                leading = Icons.Outlined.Email,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                                keyboardType = KeyboardType.Email,
                            )
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                AuthTextField(
                                    value = emailCode,
                                    onValueChange = { emailCode = it },
                                    label = stringResource(R.string.account_email_code),
                                    placeholder = stringResource(R.string.account_email_code_hint),
                                    leading = Icons.Outlined.Key,
                                    enabled = !busy,
                                    imeAction = ImeAction.Next,
                                    keyboardType = KeyboardType.Number,
                                    modifier = Modifier.weight(1f),
                                )
                                OutlinedButton(
                                    onClick = { sendCode("reset_password") },
                                    enabled = !busy && !sendingCode && cooldown == 0 && AccountAuthRules.isValidEmail(email.trim()),
                                    shape = RoundedCornerShape(14.dp),
                                    modifier = Modifier.height(56.dp),
                                ) {
                                    Text(
                                        when {
                                            cooldown > 0 -> stringResource(R.string.account_resend_in, cooldown)
                                            codeSent -> stringResource(R.string.account_resend_code)
                                            else -> stringResource(R.string.account_send_code)
                                        },
                                        maxLines = 1,
                                    )
                                }
                            }
                            if (codeSent) {
                                Surface(
                                    modifier = Modifier.fillMaxWidth(),
                                    shape = RoundedCornerShape(12.dp),
                                    color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.5f),
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        Icon(
                                            Icons.Outlined.Info,
                                            contentDescription = null,
                                            tint = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier.size(16.dp),
                                        )
                                        Text(
                                            stringResource(R.string.account_forgot_sent_banner),
                                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                                            style = MaterialTheme.typography.bodySmall,
                                        )
                                    }
                                }
                            }
                            AuthPasswordField(
                                value = password,
                                onValueChange = { password = it },
                                label = stringResource(R.string.account_new_password),
                                placeholder = stringResource(R.string.account_password_hint),
                                visible = showPwd,
                                onToggleVisible = { showPwd = !showPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = confirmPassword,
                                onValueChange = { confirmPassword = it },
                                label = stringResource(R.string.account_confirm_password),
                                placeholder = stringResource(R.string.account_confirm_password_hint),
                                visible = showConfirmPwd,
                                onToggleVisible = { showConfirmPwd = !showConfirmPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Done,
                                onDone = ::submitForgot,
                            )
                            Button(
                                onClick = ::submitForgot,
                                enabled = !busy &&
                                    AccountAuthRules.isValidEmail(email.trim()) &&
                                    emailCode.trim().isNotEmpty() &&
                                    password.isNotEmpty() &&
                                    confirmPassword.isNotEmpty(),
                                shape = CircleShape,
                                modifier = Modifier.fillMaxWidth().height(46.dp),
                            ) {
                                if (busy) {
                                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                                    Spacer(Modifier.width(8.dp))
                                }
                                Text(stringResource(R.string.account_forgot_submit))
                            }
                        }

                        mode == AuthModalMode.REGISTER && regMode == "admin_only" -> {
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(16.dp),
                                color = MaterialTheme.colorScheme.surfaceContainerLow,
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            ) {
                                Column(
                                    modifier = Modifier.padding(18.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(40.dp)
                                            .clip(CircleShape)
                                            .background(Brand.warn.copy(alpha = 0.14f)),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Icon(Icons.Outlined.Info, null, tint = Brand.warn)
                                    }
                                    Text(
                                        stringResource(R.string.account_register_disabled_title),
                                        style = MaterialTheme.typography.titleSmall,
                                        textAlign = TextAlign.Center,
                                    )
                                    Text(
                                        stringResource(R.string.account_register_disabled_desc),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        textAlign = TextAlign.Center,
                                    )
                                    Spacer(Modifier.height(4.dp))
                                    OutlinedButton(
                                        onClick = { switchMode(AuthModalMode.LOGIN) },
                                        shape = CircleShape,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Text(stringResource(R.string.account_back_to_login))
                                    }
                                    if (showBrowserOAuth) {
                                        OAuthButtons(
                                            oauth = acct.serverInfo?.oauth,
                                            busy = busy,
                                            onStartBrowser = { startOAuth(null) },
                                            onStartProvider = { startOAuth(it) },
                                        )
                                    }
                                }
                            }
                        }

                        mode == AuthModalMode.REGISTER -> {
                            AuthTextField(
                                value = username,
                                onValueChange = { username = it },
                                label = stringResource(R.string.account_username),
                                placeholder = stringResource(R.string.account_username_hint),
                                leading = Icons.Outlined.Person,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthTextField(
                                value = displayName,
                                onValueChange = { displayName = it },
                                label = stringResource(R.string.account_display_name),
                                placeholder = stringResource(R.string.account_display_name_hint),
                                leading = Icons.Outlined.Badge,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthTextField(
                                value = email,
                                onValueChange = { email = it },
                                label = stringResource(if (verifyEmailOnRegister) R.string.account_email else R.string.account_email_optional),
                                placeholder = stringResource(R.string.account_email_hint),
                                leading = Icons.Outlined.Email,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                                keyboardType = KeyboardType.Email,
                            )
                            if (verifyEmailOnRegister) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    AuthTextField(
                                        value = emailCode,
                                        onValueChange = { emailCode = it },
                                        label = stringResource(R.string.account_email_code),
                                        placeholder = stringResource(R.string.account_email_code_hint),
                                        leading = Icons.Outlined.Key,
                                        enabled = !busy,
                                        imeAction = ImeAction.Next,
                                        keyboardType = KeyboardType.Number,
                                        modifier = Modifier.weight(1f),
                                    )
                                    OutlinedButton(
                                        onClick = { sendCode("register") },
                                        enabled = !busy && !sendingCode && cooldown == 0 && AccountAuthRules.isValidEmail(email.trim()),
                                        shape = RoundedCornerShape(14.dp),
                                        modifier = Modifier.height(56.dp),
                                    ) {
                                        Text(
                                            when {
                                                cooldown > 0 -> stringResource(R.string.account_resend_in, cooldown)
                                                codeSent -> stringResource(R.string.account_resend_code)
                                                else -> stringResource(R.string.account_send_code)
                                            },
                                            maxLines = 1,
                                        )
                                    }
                                }
                            }
                            AuthPasswordField(
                                value = password,
                                onValueChange = { password = it },
                                label = stringResource(R.string.account_password),
                                placeholder = stringResource(R.string.account_password_hint),
                                visible = showPwd,
                                onToggleVisible = { showPwd = !showPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = confirmPassword,
                                onValueChange = { confirmPassword = it },
                                label = stringResource(R.string.account_confirm_password),
                                placeholder = stringResource(R.string.account_confirm_password_hint),
                                visible = showConfirmPwd,
                                onToggleVisible = { showConfirmPwd = !showConfirmPwd },
                                enabled = !busy,
                                imeAction = if (regMode == "invite") ImeAction.Next else ImeAction.Done,
                                onDone = if (regMode == "invite") ({}) else ::submitRegister,
                            )
                            if (regMode == "invite") {
                                AuthTextField(
                                    value = inviteCode,
                                    onValueChange = { inviteCode = it },
                                    label = stringResource(R.string.account_invite_code),
                                    placeholder = stringResource(R.string.account_invite_code_hint),
                                    leading = Icons.Outlined.Key,
                                    enabled = !busy,
                                    imeAction = ImeAction.Done,
                                    onDone = ::submitRegister,
                                )
                            }
                            Button(
                                onClick = ::submitRegister,
                                enabled = !busy &&
                                    username.isNotBlank() &&
                                    password.isNotEmpty() &&
                                    confirmPassword.isNotEmpty() &&
                                    (regMode != "invite" || inviteCode.isNotBlank()) &&
                                    (!verifyEmailOnRegister || (AccountAuthRules.isValidEmail(email.trim()) && emailCode.trim().isNotEmpty())),
                                shape = CircleShape,
                                modifier = Modifier.fillMaxWidth().height(46.dp),
                            ) {
                                if (busy) {
                                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                                    Spacer(Modifier.width(8.dp))
                                }
                                Text(stringResource(R.string.account_register_submit))
                            }
                        }

                        else -> {
                            AuthTextField(
                                value = username,
                                onValueChange = { username = it },
                                label = stringResource(R.string.account_username_or_email),
                                placeholder = stringResource(R.string.account_username_or_email),
                                leading = Icons.Outlined.Person,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = password,
                                onValueChange = { password = it },
                                label = stringResource(R.string.account_password),
                                placeholder = stringResource(R.string.account_password),
                                visible = showPwd,
                                onToggleVisible = { showPwd = !showPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Done,
                                onDone = ::submitLogin,
                            )
                            if (passwordResetEnabled) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.End,
                                ) {
                                    TextButton(
                                        onClick = { switchMode(AuthModalMode.FORGOT) },
                                        enabled = !busy,
                                        contentPadding = PaddingValues(horizontal = 4.dp, vertical = 0.dp),
                                    ) {
                                        Text(
                                            stringResource(R.string.account_forgot_password),
                                            style = MaterialTheme.typography.bodySmall,
                                        )
                                    }
                                }
                            }
                            Button(
                                onClick = ::submitLogin,
                                enabled = !busy && username.isNotBlank() && password.isNotEmpty(),
                                shape = CircleShape,
                                modifier = Modifier.fillMaxWidth().height(46.dp),
                            ) {
                                if (busy) {
                                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                                    Spacer(Modifier.width(8.dp))
                                }
                                Text(stringResource(R.string.account_sign_in))
                            }
                            if (showBrowserOAuth) {
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    HorizontalDivider(Modifier.weight(1f), color = MaterialTheme.colorScheme.outlineVariant)
                                    Text(
                                        stringResource(R.string.account_or),
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    HorizontalDivider(Modifier.weight(1f), color = MaterialTheme.colorScheme.outlineVariant)
                                }
                                OAuthButtons(
                                    oauth = acct.serverInfo?.oauth,
                                    busy = busy,
                                    onStartBrowser = { startOAuth(null) },
                                    onStartProvider = { startOAuth(it) },
                                )
                            }
                        }
                    }

                    if (!isSetup && !acct.browserLoginPending && challenge == null) {
                        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            if (mode == AuthModalMode.LOGIN) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        stringResource(R.string.account_no_account),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    TextButton(
                                        onClick = { switchMode(AuthModalMode.REGISTER) },
                                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                    ) {
                                        Text(stringResource(R.string.account_switch_to_register), style = MaterialTheme.typography.bodySmall)
                                    }
                                }
                            } else if (mode == AuthModalMode.FORGOT) {
                                TextButton(
                                    onClick = { switchMode(AuthModalMode.LOGIN) },
                                    contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                ) {
                                    Text(stringResource(R.string.account_back_to_login), style = MaterialTheme.typography.bodySmall)
                                }
                            } else {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        stringResource(R.string.account_has_account),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    TextButton(
                                        onClick = { switchMode(AuthModalMode.LOGIN) },
                                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp),
                                    ) {
                                        Text(stringResource(R.string.account_switch_to_login), style = MaterialTheme.typography.bodySmall)
                                    }
                                }
                            }
                            if (showBrowserOAuth && !portalUrl.isNullOrBlank()) {
                                TextButton(
                                    onClick = { openExternal(portalUrl) },
                                    contentPadding = PaddingValues(horizontal = 4.dp, vertical = 0.dp),
                                ) {
                                    Text(stringResource(R.string.account_open_portal), style = MaterialTheme.typography.bodySmall)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AuthSegmentedTabs(
    mode: AuthModalMode,
    onSelect: (AuthModalMode) -> Unit,
) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(modifier = Modifier.padding(3.dp)) {
            listOf(
                AuthModalMode.LOGIN to stringResource(R.string.account_tab_login),
                AuthModalMode.REGISTER to stringResource(R.string.account_tab_register),
            ).forEach { (item, label) ->
                val active = item == mode
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .clip(CircleShape)
                        .background(if (active) MaterialTheme.colorScheme.primaryContainer else Color.Transparent)
                        .clickable { onSelect(item) }
                        .padding(vertical = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        label,
                        style = MaterialTheme.typography.labelLarge,
                        color = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

@Composable
private fun AuthTextField(
    value: String,
    onValueChange: (String) -> Unit,
    label: String,
    placeholder: String,
    leading: androidx.compose.ui.graphics.vector.ImageVector,
    enabled: Boolean,
    imeAction: ImeAction,
    onDone: () -> Unit = {},
    keyboardType: KeyboardType = KeyboardType.Text,
    modifier: Modifier = Modifier.fillMaxWidth(),
) {
    OutlinedTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = true,
        label = { Text(label) },
        placeholder = { Text(placeholder, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        leadingIcon = { Icon(leading, contentDescription = null, modifier = Modifier.size(18.dp)) },
        shape = RoundedCornerShape(14.dp),
        keyboardOptions = KeyboardOptions(keyboardType = keyboardType, imeAction = imeAction),
        keyboardActions = KeyboardActions(onDone = { onDone() }),
        modifier = modifier,
    )
}

@Composable
private fun AuthPasswordField(
    value: String,
    onValueChange: (String) -> Unit,
    label: String,
    placeholder: String,
    visible: Boolean,
    onToggleVisible: () -> Unit,
    enabled: Boolean,
    imeAction: ImeAction,
    onDone: () -> Unit = {},
) {
    OutlinedTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = true,
        label = { Text(label) },
        placeholder = { Text(placeholder, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        leadingIcon = { Icon(Icons.Outlined.Lock, contentDescription = null, modifier = Modifier.size(18.dp)) },
        trailingIcon = {
            IconButton(onClick = onToggleVisible) {
                Icon(
                    if (visible) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                    contentDescription = stringResource(if (visible) R.string.account_hide_password else R.string.account_show_password),
                    modifier = Modifier.size(18.dp),
                )
            }
        },
        visualTransformation = if (visible) VisualTransformation.None else PasswordVisualTransformation(),
        shape = RoundedCornerShape(14.dp),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = imeAction),
        keyboardActions = KeyboardActions(onDone = { onDone() }),
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun OAuthButtons(
    oauth: app.airhand.android.data.OAuthProviders?,
    busy: Boolean,
    onStartBrowser: () -> Unit,
    onStartProvider: (String) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedButton(
            onClick = onStartBrowser,
            enabled = !busy,
            shape = CircleShape,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.onSurface),
            modifier = Modifier.fillMaxWidth().height(42.dp),
        ) {
            Icon(Icons.AutoMirrored.Outlined.OpenInNew, null, Modifier.size(16.dp))
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.account_sign_in_browser), maxLines = 1)
        }
        if (oauth?.google == true) {
            OutlinedButton(
                onClick = { onStartProvider("google") },
                enabled = !busy,
                shape = CircleShape,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth().height(42.dp),
            ) {
                Text(stringResource(R.string.account_oauth_google))
            }
        }
        if (oauth?.github == true) {
            OutlinedButton(
                onClick = { onStartProvider("github") },
                enabled = !busy,
                shape = CircleShape,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth().height(42.dp),
            ) {
                Text(stringResource(R.string.account_oauth_github))
            }
        }
        if (oauth?.wechat == true) {
            OutlinedButton(
                onClick = { onStartProvider("wechat") },
                enabled = !busy,
                shape = CircleShape,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth().height(42.dp),
            ) {
                Text(stringResource(R.string.account_oauth_wechat))
            }
        }
    }
}
