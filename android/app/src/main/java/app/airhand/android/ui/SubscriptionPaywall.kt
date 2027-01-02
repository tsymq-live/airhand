package app.airhand.android.ui

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.material.icons.filled.Check
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.airhand.android.R
import app.airhand.android.data.AccountManager
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.text.NumberFormat
import java.util.Currency

private val PaywallBg = Color(0xFFEBF5FF)
private val PaywallInk = Color(0xFF102343)
private val PaywallBlue = Color(0xFF175BD7)

@Composable
fun SubscriptionPaywall(account: AccountManager, onClose: () -> Unit) {
    val context = LocalContext.current
    val zh = LocalConfiguration.current.locales[0].language == "zh"
    fun label(cn: String, en: String) = if (zh) cn else en
    fun price(cents: Long): String = NumberFormat.getCurrencyInstance().apply {
        currency = Currency.getInstance("CNY")
    }.format(cents / 100.0)

    var plans by remember { mutableStateOf<List<JSONObject>?>(null) }
    var selection by remember { mutableStateOf("") }
    var order by remember { mutableStateOf<JSONObject?>(null) }
    var qr by remember { mutableStateOf<Bitmap?>(null) }
    var paymentUri by remember { mutableStateOf<Uri?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    val scope = rememberCoroutineScope()
    val pending = order?.takeIf { it.optString("status") == "pending" }?.optString("outTradeNo").orEmpty()
    val plan = plans?.firstOrNull { it.optString("id") == selection }
    val groups = plans.orEmpty().groupBy { it.optString("name").trim() }
    val group = plan?.optString("name")?.trim()
    fun duration(item: JSONObject) = item.optInt("durationDays").takeIf { it > 0 }?.let { label("$it 天", "$it days") }
    fun period(item: JSONObject) = when (item.optString("billingPeriod")) {
        "monthly" -> label("按月", "Monthly")
        "quarterly" -> label("按季度", "Quarterly")
        "yearly" -> label("按年", "Yearly")
        else -> duration(item) ?: label("一次性", "One-time")
    }

    val scroll = rememberScrollState()
    LaunchedEffect(order != null) { scroll.scrollTo(0) }

    LaunchedEffect(attempt) {
        try {
            val entries = account.payment("plans").optJSONArray("plans")
            val rows = entries?.let { array -> (0 until array.length()).mapNotNull(array::optJSONObject) }.orEmpty()
            plans = rows
            selection = (rows.firstOrNull { it.optString("billingPeriod") == "yearly" } ?: rows.firstOrNull())?.optString("id").orEmpty()
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { error = label("无法加载套餐，请重试。", "Could not load plans. Try again.") }
    }
    LaunchedEffect(pending) {
        if (pending.isBlank()) return@LaunchedEffect
        while (true) {
            delay(4000)
            try {
                val updated = account.payment("status", "orderNo", pending).optJSONObject("order") ?: continue
                order = updated
                if (updated.optString("status") == "paid") {
                    scope.launch { account.restore() }
                    break
                }
                if (updated.optString("status") != "pending") break
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { /* A later poll can confirm payment after a temporary network error. */ }
        }
    }

    Dialog(onDismissRequest = { if (!busy) onClose() }, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        PaywallSurface {
            PaywallLayout(scroll, header = {
                Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("AIRHAND  PLUS", color = PaywallBlue, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                    TextButton(onClick = onClose, enabled = !busy) { Text(stringResource(R.string.cancel), color = PaywallBlue) }
                }
            }, body = {
                Column(Modifier.widthIn(max = 700.dp).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    val activeOrder = order
                    if (activeOrder == null) {
                        PlanHeading(label("选择适合你的套餐", "Choose your plan"))
                        if (plans == null && error == null) CircularProgressIndicator(color = PaywallBlue)
                        if (plans == null && error != null) {
                            TextButton(onClick = { error = null; attempt++ }) { Text(label("重新加载", "Reload"), color = PaywallBlue) }
                        }
                        if (plans?.isEmpty() == true) Text(label("当前没有可购买的套餐。", "No plans are available to purchase."))
                        if (plan != null && group != null) {
                            if (groups.size > 1) {
                                TierPicker(groups.keys.toList(), group, !busy) { name ->
                                    val variants = groups.getValue(name)
                                    val next = variants.firstOrNull { it.optString("billingPeriod") == plan.optString("billingPeriod") }
                                        ?: variants.firstOrNull { it.optString("billingPeriod") == "yearly" }
                                        ?: variants.first()
                                    selection = next.optString("id")
                                }
                            }
                            fun quota(key: String) = if (plan.isNull(key)) label("不限", "Unlimited") else plan.optString(key)
                            val benefits = buildList {
                                add(label("设备额度", "Devices") to quota("maxOwnedDevices"))
                                add(label("并发会话", "Concurrent sessions") to quota("maxConcurrentSessions"))
                                if (!plan.isNull("maxRelayKbps")) {
                                    val kbps = plan.optLong("maxRelayKbps")
                                    val speed = if (kbps >= 1024) {
                                        val mbps = NumberFormat.getNumberInstance().apply { maximumFractionDigits = 1 }
                                        "${mbps.format(kbps / 1024.0)} Mbps"
                                    } else "$kbps kbps"
                                    add(label("中继带宽", "Relay bandwidth") to speed)
                                }
                            }
                            val features = plan.optJSONArray("features")
                            val included = (0 until (features?.length() ?: 0)).mapNotNull { index ->
                                val feature = features?.optJSONObject(index) ?: return@mapNotNull null
                                if (!feature.optBoolean("included", true)) return@mapNotNull null
                                listOf(feature.optString("label"), feature.optString("value"))
                                    .filter(String::isNotBlank).joinToString(" · ").takeIf(String::isNotBlank)
                            }
                            PlanSummary(group, plan.optString("badge"), plan.optString("description"), benefits, included)
                            Text(label("付款周期", "Billing period"), style = MaterialTheme.typography.titleMedium)
                            Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                groups.getValue(group).forEach { item ->
                                    val id = item.optString("id")
                                    val title = period(item)
                                    BillingOption(title, duration(item)?.takeUnless { it == title },
                                        price(item.optLong("priceCents")), id == selection, !busy) { selection = id }
                                }
                            }
                        }
                    } else {
                        Column(Modifier.fillMaxWidth().padding(12.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Text(
                                when {
                                    activeOrder.optString("status") == "paid" -> label("支付成功", "Payment complete")
                                    pending.isNotBlank() -> label("支付宝扫码付款", "Scan with Alipay")
                                    else -> label("订单已结束", "Order ended")
                                },
                                style = MaterialTheme.typography.titleLarge,
                            )
                            Text(price(activeOrder.optLong("totalAmountCents")))
                            if (pending.isNotBlank()) {
                                paymentUri?.let { uri ->
                                    Button(
                                        enabled = !busy,
                                        colors = ButtonDefaults.buttonColors(containerColor = PaywallBlue, contentColor = Color.White),
                                        onClick = {
                                            try {
                                                context.startActivity(Intent(Intent.ACTION_VIEW, uri)
                                                    .setPackage("com.eg.android.AlipayGphone")
                                                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                                            } catch (_: android.content.ActivityNotFoundException) {
                                                error = label("无法打开支付宝，请使用二维码付款。", "Could not open Alipay. Use the QR code to pay.")
                                            } catch (_: SecurityException) {
                                                error = label("无法打开支付宝，请使用二维码付款。", "Could not open Alipay. Use the QR code to pay.")
                                            }
                                        },
                                    ) { Text(label("打开支付宝", "Open Alipay")) }
                                }
                                qr?.let { Image(it.asImageBitmap(), label("支付宝付款二维码", "Alipay payment QR code"), Modifier.size(212.dp).background(Color.White, RoundedCornerShape(12.dp)).padding(12.dp)) }
                                Text(label("可用另一台设备扫码，付款后自动确认。", "Scan with another device. Payment is confirmed automatically."))
                                TextButton(enabled = !busy, onClick = {
                                    busy = true
                                    scope.launch {
                                        try {
                                            val confirmed = account.payment("cancel", "orderNo", pending).optJSONObject("order")
                                            order = confirmed?.takeIf { it.optString("status") == "paid" }
                                            if (order != null) scope.launch { account.restore() }
                                            qr = null; paymentUri = null; error = null
                                        } catch (e: CancellationException) { throw e }
                                        catch (_: Exception) { error = label("暂时无法取消，请等待状态刷新。", "Could not cancel. Wait for the order status to refresh.") }
                                        finally { busy = false }
                                    }
                                }) { Text(label("取消订单", "Cancel order"), color = PaywallBlue) }
                            }
                        }
                    }
                    error?.let { Text(it, color = Color(0xFF9B321C)) }
                }
            }) {
                if (order == null && plan != null) {
                    PaymentBar(
                        summary = listOf(label("本次应付", "Due now"), plan.optString("name"), period(plan)).joinToString(" · "),
                        total = price(plan.optLong("priceCents")),
                        action = if (busy) label("正在创建订单…", "Creating order…") else label("支付宝支付", "Pay with Alipay"),
                        enabled = !busy,
                        onClick = {
                            busy = true; error = null; qr = null; paymentUri = null
                            scope.launch {
                                try {
                                    val response = account.payment("checkout", "planId", selection)
                                    order = requireNotNull(response.optJSONObject("order"))
                                    val payload = response.getString("qrCode")
                                    paymentUri = alipayUri(payload)
                                    qr = withContext(Dispatchers.Default) { paymentQR(payload) }
                                } catch (e: CancellationException) { throw e }
                                catch (_: Exception) { error = label("无法生成付款二维码。", "Could not create the payment QR code.") }
                                finally { busy = false }
                            }
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun PaywallSurface(content: @Composable () -> Unit) {
    // The blue glass surfaces stay light even when the surrounding app is dark.
    MaterialTheme(colorScheme = lightColorScheme(primary = PaywallBlue, onSurface = PaywallInk)) {
        Surface(Modifier.fillMaxSize(), color = PaywallBg, contentColor = PaywallInk, content = content)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PaywallLayout(
    scroll: ScrollState,
    header: @Composable () -> Unit,
    body: @Composable () -> Unit,
    footer: @Composable () -> Unit,
) {
    val safeArea = WindowInsets.safeDrawing.union(WindowInsets.navigationBarsIgnoringVisibility)
    BoxWithConstraints(
        Modifier.fillMaxSize()
            .background(Brush.verticalGradient(listOf(Color(0xFFD5E9FF), PaywallBg, Color(0xFFF8FBFF))))
            .windowInsetsPadding(safeArea),
    ) {
        // Keep one scroll owner. On short windows the footer must be reachable even at large text sizes.
        val inline = maxHeight < 420.dp || LocalDensity.current.fontScale >= 1.5f
        Column(Modifier.fillMaxSize().then(if (inline) Modifier.verticalScroll(scroll) else Modifier)) {
            header()
            Column(
                Modifier.fillMaxWidth()
                    .then(if (inline) Modifier else Modifier.weight(1f).verticalScroll(scroll))
                    .padding(horizontal = 16.dp, vertical = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) { body() }
            footer()
        }
    }
}

@Composable
private fun PlanHeading(title: String) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Box(Modifier.size(76.dp, 60.dp).rotate(14f), contentAlignment = Alignment.Center) {
            val shape = RoundedCornerShape(13.dp)
            Box(Modifier.offset(12.dp, (-5).dp).size(45.dp).background(Color(0xFF91BFFF), shape))
            Box(Modifier.size(45.dp).background(Brush.linearGradient(listOf(Color(0xFF90D7FF), PaywallBlue)), shape))
            Surface(Modifier.offset((-12).dp, 5.dp).size(45.dp), shape = shape, color = Color(0x85ACDAFF),
                border = androidx.compose.foundation.BorderStroke(1.dp, Color.White)) {
                Icon(Icons.Default.Add, null, Modifier.padding(5.dp), tint = Color.White)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TierPicker(names: List<String>, current: String, enabled: Boolean, choose: (String) -> Unit) {
    FlowRow(Modifier.fillMaxWidth().selectableGroup().background(Color(0x3396B9E2), RoundedCornerShape(16.dp)).padding(4.dp),
        maxItemsInEachRow = 3, horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp)) {
        names.forEach { name ->
            val active = name == current
            Surface(Modifier.weight(1f).widthIn(min = 84.dp).heightIn(min = 48.dp)
                .selectable(active, enabled = enabled, role = Role.Tab) { choose(name) },
                color = if (active) Color.White else Color.Transparent, shape = RoundedCornerShape(12.dp)) {
                Box(Modifier.padding(6.dp), contentAlignment = Alignment.Center) {
                    Text(name, color = if (active) PaywallBlue else PaywallInk, style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PlanSummary(name: String, badge: String, description: String,
                        benefits: List<Pair<String, String>>, features: List<String>) {
    Surface(Modifier.fillMaxWidth(), color = Color(0xD9FFFFFF), contentColor = PaywallInk,
        shape = RoundedCornerShape(20.dp), border = androidx.compose.foundation.BorderStroke(1.dp, Color.White)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(name, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            if (badge.isNotBlank()) Text(badge, color = PaywallBlue, style = MaterialTheme.typography.labelLarge)
            if (description.isNotBlank()) Text(description, color = PaywallInk.copy(alpha = .76f), style = MaterialTheme.typography.bodySmall)
            benefits.forEach { (title, value) ->
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                    Text(value, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                }
            }
            if (features.isNotEmpty()) HorizontalDivider(color = Color(0xFFDCE7F4))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                features.forEach {
                    Row(horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                        Icon(Icons.Default.Check, null, Modifier.size(17.dp), tint = PaywallBlue)
                        Text(it, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        }
    }
}

@Composable
private fun PaymentBar(summary: String, total: String, action: String, enabled: Boolean, onClick: () -> Unit) {
    Box(Modifier.fillMaxWidth().background(Color(0xEEFFFFFF)), contentAlignment = Alignment.Center) {
        Column(Modifier.widthIn(max = 700.dp).fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (LocalDensity.current.fontScale >= 1.5f) {
                Text(summary, style = MaterialTheme.typography.bodySmall)
                Text(total, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            } else {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(summary, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, maxLines = 2,
                        overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                    Text(total, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                }
            }
            Button(onClick, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = enabled, shape = RoundedCornerShape(15.dp),
                colors = ButtonDefaults.buttonColors(containerColor = PaywallBlue, contentColor = Color.White)) { Text(action) }
        }
    }
}

@Composable
private fun BillingOption(
    period: String, duration: String?, amount: String, selected: Boolean, enabled: Boolean,
    onSelect: () -> Unit,
) {
    val shape = RoundedCornerShape(16.dp)
    Surface(
        modifier = Modifier.fillMaxWidth().selectable(selected, enabled = enabled, role = Role.RadioButton, onClick = onSelect),
        shape = shape,
        contentColor = PaywallInk,
        color = if (selected) Color(0xFFE1EEFF) else Color(0xF7FFFFFF),
        border = androidx.compose.foundation.BorderStroke(
            if (selected) 2.dp else 1.dp, if (selected) PaywallBlue.copy(alpha = 0.7f) else Color.White,
        ),
    ) {
        Row(Modifier.padding(horizontal = 14.dp, vertical = 8.dp).heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(period, color = if (selected) PaywallBlue else PaywallInk, style = MaterialTheme.typography.titleMedium)
                duration?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = PaywallInk.copy(alpha = 0.75f)) }
            }
            if (selected) Icon(Icons.Default.Check, null, Modifier.size(20.dp), tint = PaywallBlue)
            Text(amount, style = MaterialTheme.typography.titleMedium)
        }
    }
}

private fun paymentQR(payload: String): Bitmap {
    val matrix = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, 320, 320)
    val pixels = IntArray(matrix.width * matrix.height) { i ->
        if (matrix[i % matrix.width, i / matrix.width]) android.graphics.Color.BLACK else android.graphics.Color.WHITE
    }
    return Bitmap.createBitmap(pixels, matrix.width, matrix.height, Bitmap.Config.ARGB_8888)
}

private fun alipayUri(payload: String): Uri? {
    val source = Uri.parse(payload)
    if (source.scheme != "https" || !source.host.equals("qr.alipay.com", ignoreCase = true) ||
        source.userInfo != null || source.port != -1
    ) return null
    return Uri.Builder().scheme("alipays").authority("platformapi").path("startapp")
        .appendQueryParameter("saId", "10000007")
        .appendQueryParameter("qrcode", payload)
        .build()
}
