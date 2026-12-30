package app.airhand.android.ui.session

import android.app.Application
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import app.airhand.android.ui.theme.AirhandTheme
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35])
class ControlsRenderTest {
    @Test @Config(qualifiers = "zh-rCN-w390dp-h844dp-port-mdpi") fun phone() = render("phone")
    @Test @Config(qualifiers = "zh-rCN-w320dp-h568dp-port-night-mdpi") fun small() = render("small")
    @Test @Config(qualifiers = "en-rUS-w740dp-h360dp-land-mdpi") fun landscape() = render("landscape")
    @Test @Config(qualifiers = "zh-rCN-w800dp-h360dp-land-mdpi") fun wide() = render("wide")

    private fun render(name: String) {
        val landscape = name == "landscape" || name == "wide"
        val output = File(requireNotNull(System.getProperty("airhand.snapshots"))).apply { mkdirs() }
        val rail = capture(landscape, false)
        val drawer = capture(landscape, true)
        check(!rail.sameAs(drawer)) { "Drawer did not open" }
        for ((state, bitmap) in listOf("rail" to rail, "drawer" to drawer)) {
            File(output, "remote-$name-$state.png").outputStream().use {
                bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
            }
        }
    }

    private fun capture(landscape: Boolean, open: Boolean): Bitmap {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent {
            AirhandTheme {
                Box(Modifier.fillMaxSize().background(Color(0xff63728c))) {
                    RightQuickRail(
                        viewOnly = false, compactOnly = false, keyboardOpen = false,
                        activeTab = KeyboardTab.IME, supportsDesktopShortcuts = true,
                        onMenu = {}, onKeyboard = {}, onShowDesktop = {}, onShowWindows = {},
                        modifier = Modifier.align(Alignment.CenterEnd),
                    )
                    if (!open) FloatingWheel(landscape, 0.dp, 100, 1f, 1f, { _, _ -> }, {})
                    RightSideDrawer(open, {}) {
                        Column(Modifier.verticalScroll(rememberScrollState()).padding(top = 8.dp, bottom = 16.dp)) {
                            ControlHeader("macos", "MacBook Air", "HEVC · 1920×1080 · 60 fps · 11 ms · 8 Mbps", "123-456", landscape) {}
                            ControlPanel(
                                viewOnly = false, landscape = landscape, audioOn = true,
                                mode = UiMode.TRACKPAD, wheel = true, mouseButtons = false,
                                onMode = {}, onWheel = {}, onMouseButtons = {}, onKeyboard = {},
                                onRotate = {}, onAudio = {}, onDisconnect = {}, onPage = {}, activePages = emptySet(),
                            )
                        }
                    }
                }
            }
        }
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
        val view = activity.window.decorView
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(bitmap))
        controller.pause().stop().destroy()
        return bitmap
    }
}
