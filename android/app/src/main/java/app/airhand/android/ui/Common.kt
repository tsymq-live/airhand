package app.airhand.android.ui

import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.MutableState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import app.airhand.android.AirhandApp
import app.airhand.android.data.AppLanguage

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DesktopWindows
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.LaptopMac
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material.icons.outlined.TabletMac
import androidx.compose.material.icons.outlined.Tv
import androidx.compose.material3.AlertDialog
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.airhand.android.R
import app.airhand.android.core.DeviceForm
import app.airhand.android.core.DeviceIconSpec
import app.airhand.android.core.OsBrand
import app.airhand.android.core.ServerState
import app.airhand.android.ui.theme.Brand
import app.airhand.android.ui.theme.Mono
import kotlin.math.roundToInt

@Composable
fun Logo(size: Dp = 36.dp) {
    Box(
        Modifier
            .size(size)
            .clip(RoundedCornerShape(size * 0.28f))
            .background(MaterialTheme.colorScheme.surfaceContainerLow)
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(size * 0.28f)),
        contentAlignment = Alignment.Center,
    ) {
        Image(painterResource(R.drawable.ic_airhand_logo), null, Modifier.size(size * 0.72f))
    }
}

fun deviceFormIcon(form: DeviceForm): ImageVector = when (form) {
    DeviceForm.DESKTOP -> Icons.Outlined.DesktopWindows
    DeviceForm.LAPTOP -> Icons.Outlined.LaptopMac
    DeviceForm.PHONE -> Icons.Outlined.Smartphone
    DeviceForm.TABLET -> Icons.Outlined.TabletMac
    DeviceForm.TV -> Icons.Outlined.Tv
    DeviceForm.SERVER -> Icons.Outlined.Dns
}

fun osIcon(os: String?): ImageVector = deviceFormIcon(DeviceIconSpec.resolve(os).form)

private fun brandBadgeBg(brand: OsBrand): Color = when (brand) {
    OsBrand.WINDOWS -> Color(0xFF0078D4)
    OsBrand.APPLE -> Color(0xFF1F2937)
    OsBrand.ANDROID -> Color(0xFF29B45F)
    OsBrand.UBUNTU -> Color(0xFFE95420)
    OsBrand.LINUX -> Color(0xFFFCD34D)
    OsBrand.HARMONY -> Color(0xFF0A59F7)
    OsBrand.NONE -> Color.Transparent
}

private fun brandBadgeDrawable(brand: OsBrand): Int? = when (brand) {
    OsBrand.WINDOWS -> R.drawable.ic_os_windows
    OsBrand.APPLE -> R.drawable.ic_os_apple
    OsBrand.ANDROID -> R.drawable.ic_os_android
    OsBrand.UBUNTU -> R.drawable.ic_os_ubuntu
    OsBrand.LINUX -> R.drawable.ic_os_linux
    OsBrand.HARMONY -> R.drawable.ic_os_harmony
    OsBrand.NONE -> null
}

@Composable
fun OsAvatar(
    os: String?,
    size: Dp = 44.dp,
    tint: Color = MaterialTheme.colorScheme.primary,
    hostname: String? = null,
    name: String? = null,
    badgeRing: Color? = null,
) {
    val spec = remember(os, hostname, name) { DeviceIconSpec.resolve(os, hostname, name) }
    val onAccent = tint == Color.White
    val tileShape = RoundedCornerShape(size * 0.28f)
    val tileBg = if (onAccent) Color.White.copy(alpha = 0.20f) else MaterialTheme.colorScheme.surfaceContainerHigh
    val tileBorder = if (onAccent) Color.White.copy(alpha = 0.26f) else MaterialTheme.colorScheme.outlineVariant
    val glyphTint = if (onAccent) Color.White else MaterialTheme.colorScheme.onSurfaceVariant
    val ringColor = badgeRing ?: if (onAccent) Brand.c2 else MaterialTheme.colorScheme.surfaceContainerLow

    Box(Modifier.size(size)) {
        Box(
            Modifier
                .matchParentSize()
                .clip(tileShape)
                .background(tileBg)
                .border(1.dp, tileBorder, tileShape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                deviceFormIcon(spec.form),
                contentDescription = null,
                tint = glyphTint,
                modifier = Modifier.size(size * 0.50f),
            )
        }
        val badgeRes = brandBadgeDrawable(spec.brand)
        if (badgeRes != null) {
            val badgeSize = size * 0.44f
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = size * 0.06f, y = size * 0.06f)
                    .size(badgeSize)
                    .clip(CircleShape)
                    .background(ringColor)
                    .padding(1.5.dp)
                    .clip(CircleShape)
                    .background(brandBadgeBg(spec.brand)),
                contentAlignment = Alignment.Center,
            ) {
                Image(
                    painter = painterResource(badgeRes),
                    contentDescription = null,
                    modifier = Modifier.size(size * 0.28f),
                )
            }
        }
    }
}

@Composable
fun IconBadge(
    icon: ImageVector,
    tint: Color = MaterialTheme.colorScheme.primary,
    containerColor: Color = tint.copy(alpha = 0.12f),
    size: Dp = 36.dp,
) {
    Box(
        Modifier
            .size(size)
            .clip(RoundedCornerShape(10.dp))
            .background(containerColor),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, null, tint = tint, modifier = Modifier.size(size * 0.52f))
    }
}

@Composable
fun SettingsCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    Card(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(20.dp),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Column(content = content)
    }
}

fun serverColor(s: ServerState): Color = when (s) {
    ServerState.Connected -> Brand.good
    ServerState.Connecting -> Brand.warn
    is ServerState.Disconnected -> Brand.bad
}

private data class ServerPillStyle(
    val text: String,
    val bg: Color,
    val border: Color,
    val textColor: Color,
)

@Composable
fun ServerPill(state: ServerState, onClick: (() -> Unit)? = null) {
    val style = when (state) {
        ServerState.Connected -> ServerPillStyle(
            text = stringResource(R.string.server_online),
            bg = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.72f),
            border = MaterialTheme.colorScheme.primary.copy(alpha = 0.25f),
            textColor = MaterialTheme.colorScheme.onPrimaryContainer,
        )
        ServerState.Connecting -> ServerPillStyle(
            text = stringResource(R.string.server_connecting_short),
            bg = Brand.warn.copy(alpha = 0.12f),
            border = Brand.warn.copy(alpha = 0.28f),
            textColor = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        is ServerState.Disconnected -> ServerPillStyle(
            text = stringResource(R.string.server_offline),
            bg = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.85f),
            border = MaterialTheme.colorScheme.error.copy(alpha = 0.28f),
            textColor = MaterialTheme.colorScheme.onErrorContainer,
        )
    }
    Surface(
        shape = CircleShape,
        color = style.bg,
        border = BorderStroke(1.dp, style.border),
        modifier = if (onClick != null) Modifier.minimumInteractiveComponentSize().clip(CircleShape).clickable(onClick = onClick) else Modifier,
    ) {
        Row(Modifier.padding(horizontal = 10.dp, vertical = 5.dp), verticalAlignment = Alignment.CenterVertically) {
            if (state is ServerState.Connecting) {
                CircularProgressIndicator(
                    modifier = Modifier.size(10.dp),
                    strokeWidth = 1.6.dp,
                    color = Brand.warn,
                )
            } else {
                Box(Modifier.size(7.dp).clip(CircleShape).background(serverColor(state)))
            }
            Spacer(Modifier.width(6.dp))
            Text(
                style.text,
                style = MaterialTheme.typography.labelMedium,
                color = style.textColor,
                maxLines = 1,
            )
        }
    }
}

fun snapPercent(raw: Float, min: Int, max: Int, step: Int): Int = ((raw / step).roundToInt() * step).coerceIn(min, max)

/** 在系统设置里从「跟随系统」改为相同的语言时，Android 不一定会重建界面。 */
@Composable
internal fun rememberAppLanguage(): MutableState<AppLanguage> {
    val app = AirhandApp.instance
    val selected = remember { mutableStateOf(app.language) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { selected.value = app.language }
    return selected
}

@Composable
internal fun languageName(language: AppLanguage): String = stringResource(
    when (language) {
        AppLanguage.SYSTEM -> R.string.language_system
        AppLanguage.ENGLISH -> R.string.language_english
        AppLanguage.CHINESE -> R.string.language_chinese
    },
)

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = modifier.padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 8.dp),
    )
}

@Composable
fun CodeInput(
    value: String,
    onValueChange: (String) -> Unit,
    onComplete: (String) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    isError: Boolean = false,
    focusRequester: FocusRequester = remember { FocusRequester() },
) {
    var tfv by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    var focused by remember { mutableStateOf(false) }
    val infiniteTransition = rememberInfiniteTransition(label = "code-cursor")
    val cursorAlpha by infiniteTransition.animateFloat(
        initialValue = 1f,
        targetValue = 0.15f,
        animationSpec = infiniteRepeatable(tween(550), RepeatMode.Reverse),
        label = "cursor-alpha",
    )
    if (tfv.text != value) tfv = TextFieldValue(value, TextRange(value.length))
    BasicTextField(
        value = tfv,
        onValueChange = { v ->
            val digits = v.text.filter { it.isDigit() }.take(6)
            val old = tfv.text
            tfv = TextFieldValue(digits, TextRange(digits.length))
            if (digits != old) {
                onValueChange(digits)
                if (digits.length == 6) onComplete(digits)
            }
        },
        enabled = enabled,
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword, imeAction = ImeAction.Go),
        keyboardActions = KeyboardActions(onGo = { if (value.length == 6) onComplete(value) }),
        cursorBrush = SolidColor(Color.Transparent),
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = Color.Transparent),
        modifier = modifier
            .focusRequester(focusRequester)
            .onFocusChanged { focused = it.isFocused },
        decorationBox = { inner ->
            Box {
                Box(Modifier.size(1.dp)) { inner() }
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    val activeIndex = value.length.coerceAtMost(5)
                    for (i in 0 until 6) {
                        if (i == 3) {
                            Box(
                                Modifier
                                    .width(8.dp)
                                    .height(2.dp)
                                    .clip(CircleShape)
                                    .background(MaterialTheme.colorScheme.outlineVariant),
                            )
                        }
                        val c = value.getOrNull(i)
                        val active = focused && enabled && i == activeIndex
                        val filled = c != null && !isError
                        val bg = when {
                            isError -> MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.55f)
                            active -> MaterialTheme.colorScheme.surface
                            filled -> MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.65f)
                            else -> MaterialTheme.colorScheme.surface
                        }
                        val border = when {
                            isError -> MaterialTheme.colorScheme.error
                            active -> MaterialTheme.colorScheme.primary
                            filled -> MaterialTheme.colorScheme.primary.copy(alpha = 0.40f)
                            else -> MaterialTheme.colorScheme.outlineVariant
                        }
                        val borderWidth = when {
                            active -> 2.dp
                            isError -> 1.5.dp
                            filled -> 1.25.dp
                            else -> 1.dp
                        }
                        val textColor = when {
                            isError -> MaterialTheme.colorScheme.error
                            filled -> MaterialTheme.colorScheme.onPrimaryContainer
                            else -> MaterialTheme.colorScheme.onSurface
                        }
                        val shape = RoundedCornerShape(12.dp)
                        Box(
                            Modifier
                                .weight(1f)
                                .height(50.dp)
                                .clip(shape)
                                .background(bg)
                                .border(borderWidth, border, shape),
                            contentAlignment = Alignment.Center,
                        ) {
                            if (c != null) {
                                Text(
                                    c.toString(),
                                    fontFamily = Mono,
                                    fontSize = 22.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = textColor,
                                )
                            } else if (active) {
                                Box(
                                    Modifier
                                        .width(2.dp)
                                        .height(20.dp)
                                        .graphicsLayer { alpha = cursorAlpha }
                                        .clip(RoundedCornerShape(1.dp))
                                        .background(MaterialTheme.colorScheme.primary),
                                )
                            }
                        }
                    }
                }
            }
        },
    )
}

@Composable
internal fun AppDialog(
    onDismissRequest: () -> Unit,
    title: @Composable () -> Unit,
    text: @Composable () -> Unit,
    confirmButton: @Composable () -> Unit,
    dismissButton: (@Composable () -> Unit)? = null,
    icon: (@Composable () -> Unit)? = null,
) {
    AlertDialog(
        modifier = Modifier.padding(horizontal = 12.dp),
        onDismissRequest = onDismissRequest,
        shape = RoundedCornerShape(24.dp),
        containerColor = MaterialTheme.colorScheme.surface,
        tonalElevation = 0.dp,
        icon = icon,
        title = {
            androidx.compose.material3.ProvideTextStyle(
                MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold), title,
            )
        },
        text = text,
        confirmButton = confirmButton,
        dismissButton = dismissButton,
    )
}

@Composable
fun EditTextDialog(
    title: String,
    initial: String,
    onDismiss: () -> Unit,
    onSave: (String) -> Unit,
    label: String? = null,
    supporting: String? = null,
    placeholder: String? = null,
    validate: (String) -> String? = { null },
    singleLine: Boolean = true,
    keyboardType: KeyboardType = KeyboardType.Text,
    confirmLabel: String = stringResource(R.string.save),
) {
    var text by remember { mutableStateOf(TextFieldValue(initial, TextRange(initial.length))) }
    val error = validate(text.text)
    val focus = remember { FocusRequester() }
    AppDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                OutlinedTextField(
                    shape = RoundedCornerShape(14.dp),
                    value = text,
                    onValueChange = { text = it },
                    label = label?.let { { Text(it) } },
                    placeholder = placeholder?.let { { Text(it) } },
                    singleLine = singleLine,
                    isError = error != null,
                    supportingText = (error ?: supporting)?.let { { Text(it) } },
                    keyboardOptions = KeyboardOptions(keyboardType = keyboardType, imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { if (error == null) onSave(text.text) }),
                    modifier = Modifier.fillMaxWidth().focusRequester(focus),
                )
            }
            LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
        },
        confirmButton = {
            Button(onClick = { onSave(text.text) }, enabled = error == null, shape = RoundedCornerShape(14.dp)) { Text(confirmLabel) }
        },
        dismissButton = { FilledTonalButton(onClick = onDismiss, shape = RoundedCornerShape(14.dp)) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
fun ConfirmDialog(
    title: String,
    text: String,
    confirm: String,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
    destructive: Boolean = false,
) {
    AppDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(text, modifier = Modifier.verticalScroll(rememberScrollState()), style = MaterialTheme.typography.bodyMedium) },
        confirmButton = {
            Button(
                onClick = onConfirm,
                shape = RoundedCornerShape(14.dp),
                colors = if (destructive) ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.error,
                    contentColor = MaterialTheme.colorScheme.onError,
                ) else ButtonDefaults.buttonColors(),
            ) { Text(confirm) }
        },
        dismissButton = { FilledTonalButton(onClick = onDismiss, shape = RoundedCornerShape(14.dp)) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
fun <T> ChoiceDialog(
    title: String,
    options: List<T>,
    selected: T,
    label: @Composable (T) -> Unit,
    onDismiss: () -> Unit,
    onSelect: (T) -> Unit,
) {
    AppDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                options.forEach { o ->
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(12.dp))
                            .background(if (o == selected) MaterialTheme.colorScheme.primary.copy(alpha = 0.10f) else Color.Transparent)
                            .selectable(selected = o == selected, onClick = { onSelect(o) })
                            .padding(vertical = 14.dp, horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(Modifier.weight(1f)) { label(o) }
                        if (o == selected) Icon(Icons.Outlined.Check, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(20.dp))
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.close)) } },
    )
}

@Composable
internal fun NoticeProgress(accent: Color, durationMs: Int, modifier: Modifier = Modifier) {
    val fraction = remember(durationMs) { androidx.compose.animation.core.Animatable(1f) }
    LaunchedEffect(durationMs) {
        fraction.animateTo(0f, tween(durationMs, easing = androidx.compose.animation.core.LinearEasing))
    }
    Spacer(modifier.height(3.dp).clip(CircleShape).background(Color.White.copy(alpha = 0.14f)).drawBehind {
        drawRoundRect(accent, size = size.copy(width = size.width * fraction.value),
            cornerRadius = androidx.compose.ui.geometry.CornerRadius(size.height / 2))
    })
}
