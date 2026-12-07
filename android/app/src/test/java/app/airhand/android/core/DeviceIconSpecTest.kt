package app.airhand.android.core

import app.airhand.android.controller.ControllerClient
import org.junit.Assert.assertEquals
import org.junit.Test

class DeviceIconSpecTest {
    @Test
    fun resolvesDeviceFormsAndBrands() {
        val cases = listOf(
            Quad("Android 15", "23116PN5BC", "备用机", DeviceIconSpec(DeviceForm.PHONE, OsBrand.ANDROID)),
            Quad("Android 15", "Mac-Phone", "Mac's Phone", DeviceIconSpec(DeviceForm.PHONE, OsBrand.ANDROID)),
            Quad("Android Tablet 15", "Pixel Tablet", "", DeviceIconSpec(DeviceForm.TABLET, OsBrand.ANDROID)),
            Quad("Android 14", "Xiaomi Pad 6", "", DeviceIconSpec(DeviceForm.TABLET, OsBrand.ANDROID)),
            Quad("Android TV 14", "SHIELD", "", DeviceIconSpec(DeviceForm.TV, OsBrand.ANDROID)),
            Quad("Android 14", "客厅电视", "", DeviceIconSpec(DeviceForm.TV, OsBrand.ANDROID)),
            Quad("iOS 18.2", "iPhone", "主力机", DeviceIconSpec(DeviceForm.PHONE, OsBrand.APPLE)),
            Quad("iPadOS 18.2", "iPad Pro", "", DeviceIconSpec(DeviceForm.TABLET, OsBrand.APPLE)),
            Quad("HarmonyOS 4.2", "Mate 60 Pro", "", DeviceIconSpec(DeviceForm.PHONE, OsBrand.HARMONY)),
            Quad("HarmonyOS 4.2", "MatePad Pro", "", DeviceIconSpec(DeviceForm.TABLET, OsBrand.HARMONY)),
            Quad("Windows 11 Pro 24H2", "DESKTOP-9F2A", "", DeviceIconSpec(DeviceForm.DESKTOP, OsBrand.WINDOWS)),
            Quad("Windows 11 Home", "ThinkPad-X1", "", DeviceIconSpec(DeviceForm.LAPTOP, OsBrand.WINDOWS)),
            Quad("Windows 11", "Launch Pad", "", DeviceIconSpec(DeviceForm.DESKTOP, OsBrand.WINDOWS)),
            Quad("Windows Server 2022", "AD-DC01", "", DeviceIconSpec(DeviceForm.SERVER, OsBrand.WINDOWS)),
            Quad("macOS 15.2", "MacBook-Pro", "工作本", DeviceIconSpec(DeviceForm.LAPTOP, OsBrand.APPLE)),
            Quad("macOS 15.2", "Mac-mini", "", DeviceIconSpec(DeviceForm.DESKTOP, OsBrand.APPLE)),
            Quad("Ubuntu 24.04.1 LTS", "workstation", "", DeviceIconSpec(DeviceForm.DESKTOP, OsBrand.UBUNTU)),
            Quad("Ubuntu 24.04.1 LTS", "prod-server-01", "", DeviceIconSpec(DeviceForm.SERVER, OsBrand.UBUNTU)),
            Quad("Debian GNU/Linux 12", "dev-machine", "", DeviceIconSpec(DeviceForm.DESKTOP, OsBrand.LINUX)),
            Quad("Arch Linux", "ThinkPad-T14", "", DeviceIconSpec(DeviceForm.LAPTOP, OsBrand.LINUX)),
            Quad("", "dev-machine", "", DeviceIconSpec(DeviceForm.DESKTOP, OsBrand.NONE)),
            Quad("", "群晖 NAS", "", DeviceIconSpec(DeviceForm.SERVER, OsBrand.NONE)),
            Quad("", "", "482 913", DeviceIconSpec(DeviceForm.DESKTOP, OsBrand.NONE)),
        )
        for ((os, hostname, name, expected) in cases) {
            assertEquals("($os, $hostname, $name)", expected, DeviceIconSpec.resolve(os, hostname, name))
        }
    }

    @Test
    fun osKindAndControllerOsName() {
        assertEquals(OsKind.IOS, OsKind.of("iPadOS 18.2"))
        assertEquals(OsKind.IOS, OsKind.of("iPhone"))
        assertEquals(OsKind.MAC, OsKind.of("Darwin 24.1"))
        assertEquals(OsKind.LINUX, OsKind.of("Ubuntu 24.04.1 LTS"))
        assertEquals(OsKind.UNKNOWN, OsKind.of(""))

        assertEquals("Android 15", ControllerClient.formatOsName("15", isTv = false, isTablet = false))
        assertEquals("Android Tablet 15", ControllerClient.formatOsName("15", isTv = false, isTablet = true))
        assertEquals("Android TV 14", ControllerClient.formatOsName("14", isTv = true, isTablet = false))
        assertEquals("Android TV", ControllerClient.formatOsName("", isTv = true, isTablet = true))
    }

    private data class Quad(
        val os: String,
        val hostname: String,
        val name: String,
        val expected: DeviceIconSpec,
    )
}
