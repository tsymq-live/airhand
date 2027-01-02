package app.airhand.android.ui

import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.heightIn
import android.content.Context
import android.content.Intent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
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
import androidx.compose.foundation.layout.imePadding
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
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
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
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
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

private val ACCOUNT_ERROR_RES = mapOf(
    "invalid_credentials" to R.string.account_err_invalid_credentials,
    "username_taken" to R.string.account_err_username_taken,
    "invalid_username" to R.string.account_err_username_rule,
    "invalid_password" to R.string.account_err_password_length,
    "invite_required" to R.string.account_err_invite_required,
    "invalid_invite_code" to R.string.account_err_invalid_invite,
    "invite_expired" to R.string.account_err_invite_expired,
    "invite_exhausted" to R.string.account_err_invite_exhausted,
    "registration_disabled" to R.string.account_err_registration_disabled,
    "account_disabled" to R.string.account_err_account_disabled,
    "rate_limited" to R.string.account_err_rate_limited,
    "setup_completed" to R.string.account_err_setup_completed,
    "email_required" to R.string.account_err_email_required,
    "invalid_email" to R.string.account_err_invalid_email,
    "email_taken" to R.string.account_err_email_taken,
    "email_code_required" to R.string.account_err_email_code_required,
    "email_code_invalid" to R.string.account_err_email_code_invalid,
    "email_code_expired" to R.string.account_err_email_code_expired,
    "email_code_too_many_attempts" to R.string.account_err_email_code_too_many,
    "email_cooldown" to R.string.account_err_email_cooldown,
    "email_send_failed" to R.string.account_err_email_send_failed,
    "smtp_not_configured" to R.string.account_err_smtp_not_configured,
    "invalid_login_challenge" to R.string.account_err_invalid_login_challenge,
    "ambiguous_email" to R.string.account_err_ambiguous_email,
    "network_error" to R.string.account_err_network,
    "tls_error" to R.string.account_err_network,
    "invalid_server" to R.string.account_err_network,
    "timeout" to R.string.account_err_network,
)

fun mapAccountError(ctx: Context, err: Throwable): String {
    if (err !is AccountException) return err.message ?: ctx.getString(R.string.account_err_network)
    val res = ACCOUNT_ERROR_RES[err.code]
    return if (res != null) ctx.getString(res) else err.message.ifBlank { ctx.getString(R.string.account_err_network) }
}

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
    val portalUrl = (acct.apiUrl ?: acct.serverInfo?.publicApiUrl)?.trimEnd('/')?.let { "$it/manage" }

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
        val uri = runCatching { android.net.Uri.parse(url) }.getOrNull()
        val scheme = uri?.scheme?.lowercase()
        if (uri == null || (scheme != "http" && scheme != "https")) {
            error = ctx.getString(R.string.account_err_network)
            return
        }
        runCatching {
            ctx.startActivity(Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }.onFailure {
            error = it.message ?: ctx.getString(R.string.account_err_network)
        }
    }

    fun <T> launchBusy(
        onFailureExtra: ((Throwable) -> Unit)? = null,
        block: suspend () -> T,
        onOk: (T) -> Unit,
    ) {
        busy = true
        error = null
        scope.launch {
            runCatching { block() }
                .onSuccess {
                    onOk(it)
                    busy = false
                }
                .onFailure { err ->
                    error = mapAccountError(ctx, err)
                    busy = false
                    onFailureExtra?.invoke(err)
                }
        }
    }

    fun submitLogin() {
        val u = username.trim()
        if (busy || u.isEmpty() || password.isEmpty()) return
        launchBusy(block = { app.account.loginPassword(u, password, langTag) }) { res ->
            when (res) {
                is LoginResult.Challenge -> {
                    challenge = res.challenge
                    email = ""
                    emailCode = ""
                    codeSent = !res.challenge.needsEmailBinding
                    cooldown = res.challenge.cooldownSecs.toInt().coerceAtLeast(0)
                }
                is LoginResult.SignedIn -> {
                    password = ""
                    resetEmailState()
                    onDismiss()
                }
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
        launchBusy(block = {
            app.account.verifyLoginEmail(
                challengeToken = cur.challengeToken,
                code = trimmedCode,
                email = if (cur.needsEmailBinding) trimmedEmail else null,
            )
        }) {
            password = ""
            resetEmailState()
            onDismiss()
        }
    }

    fun validateNewPassword(): Boolean {
        if (!AccountAuthRules.isValidPassword(password)) {
            error = ctx.getString(R.string.account_err_password_length)
            return false
        }
        if (password != confirmPassword) {
            error = ctx.getString(R.string.account_err_password_mismatch)
            return false
        }
        return true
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
        if (!validateNewPassword()) return
        launchBusy(block = {
            app.account.confirmPasswordReset(
                email = trimmedEmail,
                code = trimmedCode,
                newPassword = password,
            )
        }) {
            password = ""
            confirmPassword = ""
            emailCode = ""
            resetDone = true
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
        if (!validateNewPassword()) return
        if (regMode == "invite" && inviteCode.trim().isEmpty()) {
            error = ctx.getString(R.string.account_err_invite_required)
            return
        }
        launchBusy(block = {
            app.account.registerPassword(
                username = u,
                password = password,
                displayName = displayName.trim().takeIf { it.isNotEmpty() },
                inviteCode = inviteCode.trim().takeIf { it.isNotEmpty() },
                email = trimmedEmail.takeIf { it.isNotEmpty() },
                emailCode = if (verifyEmailOnRegister) emailCode.trim() else null,
            )
        }) {
            password = ""
            confirmPassword = ""
            resetEmailState()
            onDismiss()
        }
    }

    fun submitSetup() {
        if (busy) return
        val u = username.trim()
        if (!AccountAuthRules.isValidUsername(u)) {
            error = ctx.getString(R.string.account_err_username_rule)
            return
        }
        if (!validateNewPassword()) return
        launchBusy(
            onFailureExtra = { err ->
                if (err is AccountException && err.code == "setup_completed") {
                    scope.launch { runCatching { app.account.refreshServerInfo() } }
                }
            },
            block = {
                app.account.completeSetup(
                    username = u,
                    password = password,
                    displayName = displayName.trim().takeIf { it.isNotEmpty() },
                )
            },
        ) {
            password = ""
            confirmPassword = ""
            onDismiss()
        }
    }

    fun startOAuth(provider: String? = null) {
        if (busy) return
        launchBusy(block = { app.account.startBrowserLogin() }) { start ->
            val url = if (provider != null) app.account.oauthUrl(provider, start) else start.loginUrl
            openExternal(url)
        }
    }

    val scrollState = rememberScrollState()
    val showBarTitle by remember { derivedStateOf { scrollState.value > 140 } }
    LaunchedEffect(mode, challenge, resetDone) {
        scrollState.animateScrollTo(0)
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

    Dialog(
        onDismissRequest = { if (!busy) onDismiss() },
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            dismissOnBackPress = !busy,
            dismissOnClickOutside = !busy,
        ),
    ) {
        Surface(
            modifier = Modifier
                .padding(horizontal = 16.dp, vertical = 20.dp)
                .imePadding()
                .widthIn(max = 420.dp)
                .fillMaxWidth(),
            shape = RoundedCornerShape(28.dp),
            color = MaterialTheme.colorScheme.surfaceContainerLowest,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            tonalElevation = 0.dp,
            shadowElevation = 16.dp,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .animateContentSize(),
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(
                            Brush.verticalGradient(
                                listOf(
                                    MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.42f),
                                    Color.Transparent,
                                ),
                            ),
                        ),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (!isSetup && !acct.browserLoginPending && (challenge != null || mode == AuthModalMode.FORGOT)) {
                            IconButton(
                                onClick = {
                                    error = null
                                    password = ""
                                    resetEmailState()
                                    if (mode == AuthModalMode.FORGOT) switchMode(AuthModalMode.LOGIN)
                                },
                                enabled = !busy,
                                modifier = Modifier.size(40.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(34.dp)
                                        .clip(CircleShape)
                                        .background(MaterialTheme.colorScheme.surfaceContainerHigh),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(
                                        Icons.AutoMirrored.Outlined.ArrowBack,
                                        contentDescription = stringResource(R.string.account_back_to_login),
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                        } else {
                            Spacer(Modifier.size(40.dp))
                        }

                        Box(
                            modifier = Modifier.weight(1f),
                            contentAlignment = Alignment.Center,
                        ) {
                            androidx.compose.animation.AnimatedVisibility(
                                visible = showBarTitle,
                                enter = fadeIn(),
                                exit = fadeOut(),
                            ) {
                                Text(
                                    title,
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.SemiBold,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }

                        IconButton(
                            onClick = { if (!busy) onDismiss() },
                            enabled = !busy,
                            modifier = Modifier.size(40.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(34.dp)
                                    .clip(CircleShape)
                                    .background(MaterialTheme.colorScheme.surfaceContainerHigh),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    Icons.Outlined.Close,
                                    contentDescription = stringResource(R.string.close),
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        }
                    }
                }

                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f, fill = false)
                        .verticalScroll(scrollState)
                        .padding(start = 22.dp, end = 22.dp, top = 4.dp, bottom = 22.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Logo(52.dp)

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

                    Text(
                        title,
                        style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                        textAlign = TextAlign.Center,
                    )
                    Text(
                        subtitle,
                        style = MaterialTheme.typography.bodySmall.copy(lineHeight = 18.sp),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.padding(horizontal = 8.dp),
                    )

                    if (!isSetup && !acct.browserLoginPending && mode != AuthModalMode.FORGOT && challenge == null) {
                        AuthSegmentedTabs(
                            mode = mode,
                            onSelect = ::switchMode,
                        )
                    }

                    AnimatedVisibility(
                        visible = error != null,
                        enter = fadeIn() + expandVertically(),
                        exit = fadeOut() + shrinkVertically(),
                    ) {
                        error?.let { msg ->
                            Surface(
                                modifier = Modifier.fillMaxWidth(),
                                shape = RoundedCornerShape(12.dp),
                                color = MaterialTheme.colorScheme.errorContainer,
                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.25f)),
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
                                onValueChange = { username = it; error = null },
                                label = stringResource(R.string.account_username),
                                placeholder = stringResource(R.string.account_username_hint),
                                leading = Icons.Outlined.Person,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthTextField(
                                value = displayName,
                                onValueChange = { displayName = it; error = null },
                                label = stringResource(R.string.account_display_name),
                                placeholder = stringResource(R.string.account_display_name_hint),
                                leading = Icons.Outlined.Badge,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                                autoCorrectEnabled = true,
                            )
                            AuthPasswordField(
                                value = password,
                                onValueChange = { password = it; error = null },
                                label = stringResource(R.string.account_password),
                                placeholder = stringResource(R.string.account_password_hint),
                                visible = showPwd,
                                onToggleVisible = { showPwd = !showPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = confirmPassword,
                                onValueChange = { confirmPassword = it; error = null },
                                label = stringResource(R.string.account_confirm_password),
                                placeholder = stringResource(R.string.account_confirm_password_hint),
                                visible = showConfirmPwd,
                                onToggleVisible = { showConfirmPwd = !showConfirmPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Done,
                                onDone = ::submitSetup,
                            )
                            AuthPrimaryButton(
                                text = stringResource(R.string.account_setup_submit),
                                enabled = !busy && username.isNotBlank() && password.isNotEmpty() && confirmPassword.isNotEmpty(),
                                busy = busy,
                                onClick = ::submitSetup,
                            )
                        }

                        challenge != null -> {
                            val ch = challenge!!
                            val needAddress = ch.needsEmailBinding
                            if (needAddress) {
                                AuthEmailField(
                                    value = email,
                                    onValueChange = { email = it; error = null },
                                    label = stringResource(R.string.account_email),
                                    enabled = !busy,
                                )
                            }
                            EmailCodeRow(
                                code = emailCode,
                                onCodeChange = { emailCode = it; error = null },
                                enabled = !busy,
                                canSend = !busy && !sendingCode && cooldown == 0 && (!needAddress || AccountAuthRules.isValidEmail(email.trim())),
                                sendingCode = sendingCode,
                                cooldown = cooldown,
                                codeSent = codeSent,
                                imeAction = ImeAction.Done,
                                onDone = ::submitChallenge,
                                onSend = { sendCode("login") },
                            )
                            AuthPrimaryButton(
                                text = stringResource(R.string.account_verify_login_submit),
                                enabled = !busy && emailCode.trim().isNotEmpty() && (!needAddress || AccountAuthRules.isValidEmail(email.trim())),
                                busy = busy,
                                onClick = ::submitChallenge,
                            )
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
                            AuthEmailField(
                                value = email,
                                onValueChange = { email = it; error = null },
                                label = stringResource(R.string.account_email),
                                enabled = !busy,
                            )
                            EmailCodeRow(
                                code = emailCode,
                                onCodeChange = { emailCode = it; error = null },
                                enabled = !busy,
                                canSend = !busy && !sendingCode && cooldown == 0 && AccountAuthRules.isValidEmail(email.trim()),
                                sendingCode = sendingCode,
                                cooldown = cooldown,
                                codeSent = codeSent,
                                imeAction = ImeAction.Next,
                                onSend = { sendCode("reset_password") },
                            )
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
                                onValueChange = { password = it; error = null },
                                label = stringResource(R.string.account_new_password),
                                placeholder = stringResource(R.string.account_password_hint),
                                visible = showPwd,
                                onToggleVisible = { showPwd = !showPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = confirmPassword,
                                onValueChange = { confirmPassword = it; error = null },
                                label = stringResource(R.string.account_confirm_password),
                                placeholder = stringResource(R.string.account_confirm_password_hint),
                                visible = showConfirmPwd,
                                onToggleVisible = { showConfirmPwd = !showConfirmPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Done,
                                onDone = ::submitForgot,
                            )
                            AuthPrimaryButton(
                                text = stringResource(R.string.account_forgot_submit),
                                enabled = !busy && AccountAuthRules.isValidEmail(email.trim()) && emailCode.trim().isNotEmpty() && password.isNotEmpty() && confirmPassword.isNotEmpty(),
                                busy = busy,
                                onClick = ::submitForgot,
                            )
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
                                onValueChange = { username = it; error = null },
                                label = stringResource(R.string.account_username),
                                placeholder = stringResource(R.string.account_username_hint),
                                leading = Icons.Outlined.Person,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthTextField(
                                value = displayName,
                                onValueChange = { displayName = it; error = null },
                                label = stringResource(R.string.account_display_name),
                                placeholder = stringResource(R.string.account_display_name_hint),
                                leading = Icons.Outlined.Badge,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                                autoCorrectEnabled = true,
                            )
                            AuthEmailField(
                                value = email,
                                onValueChange = { email = it; error = null },
                                label = stringResource(if (verifyEmailOnRegister) R.string.account_email else R.string.account_email_optional),
                                enabled = !busy,
                            )
                            if (verifyEmailOnRegister) {
                                EmailCodeRow(
                                    code = emailCode,
                                    onCodeChange = { emailCode = it; error = null },
                                    enabled = !busy,
                                    canSend = !busy && !sendingCode && cooldown == 0 && AccountAuthRules.isValidEmail(email.trim()),
                                    sendingCode = sendingCode,
                                    cooldown = cooldown,
                                    codeSent = codeSent,
                                    imeAction = ImeAction.Next,
                                    onSend = { sendCode("register") },
                                )
                            }
                            AuthPasswordField(
                                value = password,
                                onValueChange = { password = it; error = null },
                                label = stringResource(R.string.account_password),
                                placeholder = stringResource(R.string.account_password_hint),
                                visible = showPwd,
                                onToggleVisible = { showPwd = !showPwd },
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = confirmPassword,
                                onValueChange = { confirmPassword = it; error = null },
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
                                    onValueChange = { inviteCode = it; error = null },
                                    label = stringResource(R.string.account_invite_code),
                                    placeholder = stringResource(R.string.account_invite_code_hint),
                                    leading = Icons.Outlined.Key,
                                    enabled = !busy,
                                    imeAction = ImeAction.Done,
                                    onDone = ::submitRegister,
                                )
                            }
                            AuthPrimaryButton(
                                text = stringResource(R.string.account_register_submit),
                                enabled = !busy &&
                                    username.isNotBlank() &&
                                    password.isNotEmpty() &&
                                    confirmPassword.isNotEmpty() &&
                                    (regMode != "invite" || inviteCode.isNotBlank()) &&
                                    (!verifyEmailOnRegister || (AccountAuthRules.isValidEmail(email.trim()) && emailCode.trim().isNotEmpty())),
                                busy = busy,
                                onClick = ::submitRegister,
                            )
                        }

                        else -> {
                            AuthTextField(
                                value = username,
                                onValueChange = { username = it; error = null },
                                label = stringResource(R.string.account_username_or_email),
                                placeholder = stringResource(R.string.account_username_or_email),
                                leading = Icons.Outlined.Person,
                                enabled = !busy,
                                imeAction = ImeAction.Next,
                            )
                            AuthPasswordField(
                                value = password,
                                onValueChange = { password = it; error = null },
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
                                    Text(
                                        stringResource(R.string.account_forgot_password),
                                        style = MaterialTheme.typography.bodySmall,
                                        fontWeight = FontWeight.Medium,
                                        color = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(8.dp))
                                            .clickable(enabled = !busy) { switchMode(AuthModalMode.FORGOT) }
                                            .padding(horizontal = 6.dp, vertical = 4.dp),
                                    )
                                }
                            }
                            AuthPrimaryButton(
                                text = stringResource(R.string.account_sign_in),
                                enabled = !busy && username.isNotBlank() && password.isNotEmpty(),
                                busy = busy,
                                onClick = ::submitLogin,
                            )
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
                        Column(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            when (mode) {
                                AuthModalMode.LOGIN -> {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.Center,
                                    ) {
                                        Text(
                                            stringResource(R.string.account_no_account),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                        Spacer(Modifier.width(4.dp))
                                        Text(
                                            stringResource(R.string.account_switch_to_register),
                                            style = MaterialTheme.typography.bodySmall,
                                            fontWeight = FontWeight.Medium,
                                            color = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(8.dp))
                                                .clickable(enabled = !busy) { switchMode(AuthModalMode.REGISTER) }
                                                .padding(horizontal = 6.dp, vertical = 4.dp),
                                        )
                                    }
                                }
                                AuthModalMode.FORGOT -> {
                                    Text(
                                        stringResource(R.string.account_back_to_login),
                                        style = MaterialTheme.typography.bodySmall,
                                        fontWeight = FontWeight.Medium,
                                        color = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(8.dp))
                                            .clickable(enabled = !busy) { switchMode(AuthModalMode.LOGIN) }
                                            .padding(horizontal = 8.dp, vertical = 4.dp),
                                    )
                                }
                                AuthModalMode.REGISTER -> {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.Center,
                                    ) {
                                        Text(
                                            stringResource(R.string.account_has_account),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                        Spacer(Modifier.width(4.dp))
                                        Text(
                                            stringResource(R.string.account_switch_to_login),
                                            style = MaterialTheme.typography.bodySmall,
                                            fontWeight = FontWeight.Medium,
                                            color = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(8.dp))
                                                .clickable(enabled = !busy) { switchMode(AuthModalMode.LOGIN) }
                                                .padding(horizontal = 6.dp, vertical = 4.dp),
                                        )
                                    }
                                }
                            }
                            if (showBrowserOAuth && !portalUrl.isNullOrBlank()) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    modifier = Modifier
                                        .clip(RoundedCornerShape(8.dp))
                                        .clickable(enabled = !busy) { openExternal(portalUrl) }
                                        .padding(horizontal = 8.dp, vertical = 4.dp),
                                ) {
                                    Icon(
                                        Icons.AutoMirrored.Outlined.OpenInNew,
                                        contentDescription = null,
                                        tint = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        stringResource(R.string.account_open_portal),
                                        style = MaterialTheme.typography.bodySmall,
                                        fontWeight = FontWeight.Medium,
                                        color = MaterialTheme.colorScheme.primary,
                                    )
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
private fun AuthPrimaryButton(
    text: String,
    enabled: Boolean,
    busy: Boolean,
    onClick: () -> Unit,
) {
    Button(
        onClick = onClick,
        enabled = enabled,
        shape = CircleShape,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
    ) {
        if (busy) {
            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
            Spacer(Modifier.width(8.dp))
        }
        Text(text, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun AuthEmailField(
    value: String,
    onValueChange: (String) -> Unit,
    label: String,
    enabled: Boolean,
) {
    AuthTextField(
        value = value,
        onValueChange = onValueChange,
        label = label,
        placeholder = stringResource(R.string.account_email_hint),
        leading = Icons.Outlined.Email,
        enabled = enabled,
        imeAction = ImeAction.Next,
        keyboardType = KeyboardType.Email,
    )
}

@Composable
private fun EmailCodeRow(
    code: String,
    onCodeChange: (String) -> Unit,
    enabled: Boolean,
    canSend: Boolean,
    sendingCode: Boolean,
    cooldown: Int,
    codeSent: Boolean,
    imeAction: ImeAction,
    onDone: () -> Unit = {},
    onSend: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        AuthTextField(
            value = code,
            onValueChange = onCodeChange,
            label = stringResource(R.string.account_email_code),
            placeholder = stringResource(R.string.account_email_code_hint),
            leading = Icons.Outlined.Key,
            enabled = enabled,
            imeAction = imeAction,
            onDone = onDone,
            keyboardType = KeyboardType.Number,
            modifier = Modifier.weight(1f),
        )
        FilledTonalButton(
            onClick = onSend,
            enabled = canSend,
            shape = RoundedCornerShape(14.dp),
            contentPadding = PaddingValues(horizontal = 14.dp),
            colors = ButtonDefaults.filledTonalButtonColors(
                containerColor = MaterialTheme.colorScheme.primaryContainer,
                contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
            ),
            modifier = Modifier
                .padding(top = 8.dp)
                .height(56.dp),
        ) {
            if (sendingCode) {
                CircularProgressIndicator(
                    Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                )
            } else {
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
}

@Composable
private fun AuthSegmentedTabs(
    mode: AuthModalMode,
    onSelect: (AuthModalMode) -> Unit,
) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
    ) {
        Row(
            modifier = Modifier.padding(4.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            listOf(
                AuthModalMode.LOGIN to stringResource(R.string.account_tab_login),
                AuthModalMode.REGISTER to stringResource(R.string.account_tab_register),
            ).forEach { (item, label) ->
                val active = item == mode
                Surface(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 48.dp)
                        .clip(CircleShape)
                        .selectable(active, role = androidx.compose.ui.semantics.Role.Tab) { onSelect(item) },
                    shape = CircleShape,
                    color = if (active) MaterialTheme.colorScheme.surfaceContainerLowest else Color.Transparent,
                    shadowElevation = if (active) 1.dp else 0.dp,
                    border = if (active) BorderStroke(0.5.dp, MaterialTheme.colorScheme.outlineVariant) else null,
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Text(
                            label,
                            style = MaterialTheme.typography.labelLarge,
                            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                            color = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun authFieldColors() = OutlinedTextFieldDefaults.colors(
    focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
    unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
    focusedBorderColor = MaterialTheme.colorScheme.primary,
    unfocusedBorderColor = MaterialTheme.colorScheme.outlineVariant,
    focusedLeadingIconColor = MaterialTheme.colorScheme.primary,
    unfocusedLeadingIconColor = MaterialTheme.colorScheme.onSurfaceVariant,
    focusedLabelColor = MaterialTheme.colorScheme.primary,
)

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
    autoCorrectEnabled: Boolean = false,
    modifier: Modifier = Modifier.fillMaxWidth(),
) {
    val focusManager = LocalFocusManager.current
    OutlinedTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = true,
        label = { Text(label) },
        placeholder = { Text(placeholder, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        leadingIcon = { Icon(leading, contentDescription = null, modifier = Modifier.size(18.dp)) },
        shape = RoundedCornerShape(14.dp),
        colors = authFieldColors(),
        keyboardOptions = KeyboardOptions(
            keyboardType = keyboardType,
            imeAction = imeAction,
            autoCorrectEnabled = autoCorrectEnabled,
        ),
        keyboardActions = KeyboardActions(
            onNext = { focusManager.moveFocus(FocusDirection.Down) },
            onDone = {
                focusManager.clearFocus()
                onDone()
            },
        ),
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
    val focusManager = LocalFocusManager.current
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
        colors = authFieldColors(),
        keyboardOptions = KeyboardOptions(
            keyboardType = KeyboardType.Password,
            imeAction = imeAction,
            autoCorrectEnabled = false,
        ),
        keyboardActions = KeyboardActions(
            onNext = { focusManager.moveFocus(FocusDirection.Down) },
            onDone = {
                focusManager.clearFocus()
                onDone()
            },
        ),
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
    val providers = listOf(
        Triple("google", R.string.account_oauth_google, oauth?.google == true),
        Triple("github", R.string.account_oauth_github, oauth?.github == true),
        Triple("wechat", R.string.account_oauth_wechat, oauth?.wechat == true),
    )
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedButton(
            onClick = onStartBrowser,
            enabled = !busy,
            shape = CircleShape,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            colors = ButtonDefaults.outlinedButtonColors(
                containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
                contentColor = MaterialTheme.colorScheme.onSurface,
            ),
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        ) {
            Icon(Icons.AutoMirrored.Outlined.OpenInNew, null, Modifier.size(16.dp))
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.account_sign_in_browser), fontWeight = FontWeight.Medium, maxLines = 1)
        }
        providers.forEach { (id, labelRes, shown) ->
            if (shown) {
                OutlinedButton(
                    onClick = { onStartProvider(id) },
                    enabled = !busy,
                    shape = CircleShape,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    colors = ButtonDefaults.outlinedButtonColors(
                        containerColor = MaterialTheme.colorScheme.surfaceContainerLowest,
                        contentColor = MaterialTheme.colorScheme.onSurface,
                    ),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                ) {
                    Text(stringResource(labelRes), fontWeight = FontWeight.Medium)
                }
            }
        }
    }
}
