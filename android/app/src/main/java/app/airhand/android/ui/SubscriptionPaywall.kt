package app.airhand.android.ui

import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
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
private val PaywallBlue = Color(0xFF174FBA)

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
    var groupsExpanded by remember { mutableStateOf(false) }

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

    Dialog(onDismissRequest = { if (!busy) onClose() }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize(), color = PaywallBg, contentColor = PaywallInk) {
            Column(Modifier.fillMaxSize().background(Brush.verticalGradient(listOf(Color(0xFFD5E9FF), PaywallBg, Color(0xFFF8FBFF)))).windowInsetsPadding(WindowInsets.safeDrawing)) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.account_upgrade_plan), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                    TextButton(onClick = onClose, enabled = !busy) { Text(stringResource(R.string.cancel), color = PaywallBlue) }
                }
                Column(
                    Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Column(Modifier.widthIn(max = 700.dp).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        Column(
                            Modifier.fillMaxWidth().background(Brush.linearGradient(listOf(Color(0xFFF7FCFF), Color(0xFFAFCFFF))), RoundedCornerShape(22.dp)).padding(24.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Text("AIRHAND PLUS", color = PaywallBlue, style = MaterialTheme.typography.labelLarge)
                            Text(label("升级 Airhand Plus", "Upgrade to Airhand Plus"), style = MaterialTheme.typography.headlineLarge)
                        }
                        val activeOrder = order
                        if (activeOrder == null) {
                            Text(label("选择套餐", "Choose a plan"), style = MaterialTheme.typography.titleLarge)
                            if (plans == null && error == null) CircularProgressIndicator(color = PaywallBlue)
                            if (plans == null && error != null) {
                                TextButton(onClick = { error = null; attempt++ }) { Text(label("重新加载", "Reload"), color = PaywallBlue) }
                            }
                            if (plans?.isEmpty() == true) Text(label("当前没有可购买的套餐。", "No plans are available to purchase."))
                            if (groups.size > 1 && group != null) {
                                Box {
                                    OutlinedButton(onClick = { groupsExpanded = true }, enabled = !busy) {
                                        Text(label("套餐", "Plan") + " · " + group, color = PaywallBlue)
                                    }
                                    DropdownMenu(expanded = groupsExpanded, onDismissRequest = { groupsExpanded = false }) {
                                        groups.forEach { (name, variants) ->
                                            DropdownMenuItem(text = { Text(name) }, onClick = {
                                                groupsExpanded = false
                                                val next = variants.firstOrNull { it.optString("billingPeriod") == plan?.optString("billingPeriod") }
                                                    ?: variants.firstOrNull { it.optString("billingPeriod") == "yearly" }
                                                    ?: variants.first()
                                                selection = next.optString("id")
                                            })
                                        }
                                    }
                                }
                            }
                            if (group != null) Text(label("付款周期", "Billing period"), style = MaterialTheme.typography.labelLarge)
                            Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                (group?.let { groups[it] }).orEmpty().forEach { item ->
                                    val id = item.optString("id")
                                    val selected = id == selection
                                    Surface(
                                        Modifier.fillMaxWidth().selectable(selected, enabled = !busy, role = Role.RadioButton) { selection = id },
                                        shape = RoundedCornerShape(16.dp),
                                        color = if (selected) Color(0xFFE1EEFF) else Color(0xF7FFFFFF),
                                        border = androidx.compose.foundation.BorderStroke(if (selected) 2.dp else 1.dp, if (selected) PaywallBlue.copy(alpha = 0.7f) else Color.White),
                                    ) {
                                        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                            val days = item.optInt("durationDays", 0)
                                            val period = when (item.optString("billingPeriod")) {
                                                "monthly" -> label("按月", "Monthly")
                                                "quarterly" -> label("按季度", "Quarterly")
                                                "yearly" -> label("按年", "Yearly")
                                                else -> if (days > 0) label("$days 天", "$days days") else label("一次性", "One-time")
                                            }
                                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                                Text(period, color = if (selected) PaywallBlue else PaywallInk, modifier = Modifier.weight(1f))
                                                Text(price(item.optLong("priceCents")), style = MaterialTheme.typography.titleMedium)
                                            }
                                            if (days > 0) Text(label("$days 天", "$days days"), style = MaterialTheme.typography.bodySmall)
                                        }
                                    }
                                }
                            }
                            if (plan != null) {
                                Surface(shape = RoundedCornerShape(20.dp), color = Color.White.copy(alpha = 0.78f)) {
                                    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                        Text(plan.optString("name"), style = MaterialTheme.typography.titleLarge)
                                        val description = plan.optString("description")
                                        if (description.isNotBlank()) Text(description)
                                        plan.optJSONArray("features")?.let { features ->
                                            for (i in 0 until features.length()) {
                                                val feature = features.optJSONObject(i) ?: continue
                                                if (feature.optBoolean("included", true)) {
                                                    Text(listOf(feature.optString("label"), feature.optString("value")).filter(String::isNotBlank).joinToString(" · "))
                                                }
                                            }
                                        }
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
                }
                if (order == null && plan != null) {
                    Button(
                        enabled = !busy,
                        modifier = Modifier.align(Alignment.CenterHorizontally).widthIn(max = 700.dp).fillMaxWidth().padding(20.dp),
                        colors = ButtonDefaults.buttonColors(containerColor = PaywallBlue, contentColor = Color.White),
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
                    ) {
                        Text(if (busy) label("正在创建订单…", "Creating order…") else label("支付宝扫码支付", "Pay with Alipay"))
                        Spacer(Modifier.width(12.dp))
                        Text(price(plan.optLong("priceCents")))
                    }
                }
            }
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
