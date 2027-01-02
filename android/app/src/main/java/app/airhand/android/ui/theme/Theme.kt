package app.airhand.android.ui.theme

import android.app.Activity
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat

object Brand {
    val c1 = Color(0xFF18A654)
    val c2 = Color(0xFF16B364)
    val c3 = Color(0xFF2CC87C)
    val accent = Color(0xFF18A654)
    val accentSoft = Color(0xFFE8F8EE)
    val good = Color(0xFF18A654)
    val warn = Color(0xFFD97706)
    val bad = Color(0xFFD93025)
    val gradient = Brush.linearGradient(listOf(c1, c2))
}

private val Dark = darkColorScheme(
    primary = Color(0xFF3AD07E),
    onPrimary = Color(0xFF062815),
    primaryContainer = Color(0xFF143D26),
    onPrimaryContainer = Color(0xFFC6F6DA),
    secondary = Color(0xFF5EE0A0),
    onSecondary = Color(0xFF072917),
    secondaryContainer = Color(0xFF193629),
    onSecondaryContainer = Color(0xFFC4F5DC),
    background = Color(0xFF101412),
    onBackground = Color(0xFFE8EFEA),
    surface = Color(0xFF101412),
    onSurface = Color(0xFFE8EFEA),
    surfaceVariant = Color(0xFF1E2622),
    onSurfaceVariant = Color(0xFFA3B0A8),
    surfaceContainerLowest = Color(0xFF0B0E0C),
    surfaceContainerLow = Color(0xFF141916),
    surfaceContainer = Color(0xFF181E1B),
    surfaceContainerHigh = Color(0xFF1F2723),
    surfaceContainerHighest = Color(0xFF27312C),
    outline = Color(0xFF45524B),
    outlineVariant = Color(0xFF2B3530),
    error = Color(0xFFF27474),
    onError = Color(0xFF3D0609),
    errorContainer = Color(0xFF4A1A1E),
    onErrorContainer = Color(0xFFFFDAD6),
)

private val Light = lightColorScheme(
    primary = Color(0xFF18A654),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFE8F8EE),
    onPrimaryContainer = Color(0xFF0E6E37),
    secondary = Color(0xFF158F48),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFEDF7F1),
    onSecondaryContainer = Color(0xFF14532D),
    background = Color.White,
    onBackground = Color(0xFF1F2328),
    surface = Color.White,
    onSurface = Color(0xFF1F2328),
    surfaceVariant = Color(0xFFEFF3F1),
    onSurfaceVariant = Color(0xFF5F6368),
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF7FAF8),
    surfaceContainer = Color(0xFFF5F7F6),
    surfaceContainerHigh = Color(0xFFEEF2F0),
    surfaceContainerHighest = Color(0xFFE6ECE8),
    outline = Color(0xFF8C939A),
    outlineVariant = Color(0xFFE2E8E4),
    error = Color(0xFFD93025),
    onError = Color.White,
    errorContainer = Color(0xFFFCE8E6),
    onErrorContainer = Color(0xFFA50E0E),
)

val Mono = FontFamily.Monospace

@Composable
fun AirhandTheme(dark: Boolean = isSystemInDarkTheme(), phoneHome: Boolean = false, content: @Composable () -> Unit) {
    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window
            if (window != null) {
                val controller = WindowCompat.getInsetsController(window, view)
                controller.isAppearanceLightStatusBars = !dark
                controller.isAppearanceLightNavigationBars = !dark
            }
        }
    }
    val base = Typography()
    MaterialTheme(
        colorScheme = when {
            !phoneHome -> if (dark) Dark else Light
            dark -> Dark.copy(background = Dark.surfaceContainerLowest, surfaceContainerLow = Dark.surfaceContainer)
            else -> Light.copy(
                background = Color(0xFFF5F8F7),
                surfaceContainerLow = Color.White,
            )
        },
        typography = base.copy(
            headlineMedium = base.headlineMedium.copy(fontWeight = FontWeight.Medium),
            titleLarge = base.titleLarge.copy(fontWeight = FontWeight.Medium),
            titleMedium = base.titleMedium.copy(fontWeight = FontWeight.Medium),
            titleSmall = base.titleSmall.copy(fontWeight = FontWeight.Medium),
            labelLarge = base.labelLarge.copy(fontWeight = FontWeight.Medium),
        ),
        content = content,
    )
}

val CodeStyle = TextStyle(fontFamily = Mono, fontWeight = FontWeight.Medium, fontSize = 40.sp, letterSpacing = 2.sp)
