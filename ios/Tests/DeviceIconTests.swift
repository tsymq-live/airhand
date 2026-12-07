import XCTest
@testable import Airhand

final class DeviceIconTests: XCTestCase {
    func testResolvesDeviceFormsAndBrands() {
        let cases: [(String, String, String, DeviceIconSpec)] = [
            ("Android 15", "23116PN5BC", "备用机", DeviceIconSpec(form: .phone, brand: .android)),
            ("Android 15", "Mac-Phone", "Mac's Phone", DeviceIconSpec(form: .phone, brand: .android)),
            ("Android Tablet 15", "Pixel Tablet", "", DeviceIconSpec(form: .tablet, brand: .android)),
            ("Android 14", "Xiaomi Pad 6", "", DeviceIconSpec(form: .tablet, brand: .android)),
            ("Android TV 14", "SHIELD", "", DeviceIconSpec(form: .tv, brand: .android)),
            ("Android 14", "客厅电视", "", DeviceIconSpec(form: .tv, brand: .android)),
            ("iOS 18.2", "iPhone", "主力机", DeviceIconSpec(form: .phone, brand: .apple)),
            ("iPadOS 18.2", "iPad Pro", "", DeviceIconSpec(form: .tablet, brand: .apple)),
            ("HarmonyOS 4.2", "Mate 60 Pro", "", DeviceIconSpec(form: .phone, brand: .harmony)),
            ("HarmonyOS 4.2", "MatePad Pro", "", DeviceIconSpec(form: .tablet, brand: .harmony)),
            ("Windows 11 Pro 24H2", "DESKTOP-9F2A", "", DeviceIconSpec(form: .desktop, brand: .windows)),
            ("Windows 11 Home", "ThinkPad-X1", "", DeviceIconSpec(form: .laptop, brand: .windows)),
            ("Windows 11", "Launch Pad", "", DeviceIconSpec(form: .desktop, brand: .windows)),
            ("Windows Server 2022", "AD-DC01", "", DeviceIconSpec(form: .server, brand: .windows)),
            ("macOS 15.2", "MacBook-Pro", "工作本", DeviceIconSpec(form: .laptop, brand: .apple)),
            ("macOS 15.2", "Mac-mini", "", DeviceIconSpec(form: .desktop, brand: .apple)),
            ("Ubuntu 24.04.1 LTS", "workstation", "", DeviceIconSpec(form: .desktop, brand: .ubuntu)),
            ("Ubuntu 24.04.1 LTS", "prod-server-01", "", DeviceIconSpec(form: .server, brand: .ubuntu)),
            ("Debian GNU/Linux 12", "dev-machine", "", DeviceIconSpec(form: .desktop, brand: .linux)),
            ("Arch Linux", "ThinkPad-T14", "", DeviceIconSpec(form: .laptop, brand: .linux)),
            ("", "dev-machine", "", DeviceIconSpec(form: .desktop, brand: .none)),
            ("", "群晖 NAS", "", DeviceIconSpec(form: .server, brand: .none)),
            ("", "", "482 913", DeviceIconSpec(form: .desktop, brand: .none))
        ]
        for (os, hostname, name, expected) in cases {
            XCTAssertEqual(DeviceIconSpec.resolve(os: os, hostname: hostname, name: name), expected, "(\(os), \(hostname), \(name))")
        }
    }

    func testFallbackPlatformAndValidSymbols() {
        XCTAssertNotEqual(OsKind.android.symbol, "smartphone")
        XCTAssertEqual(OsKind.android.symbol, "iphone")
        XCTAssertEqual(OsKind.of("Darwin 24.1"), .mac)
        XCTAssertEqual(OsKind.of("iPadOS 18.2"), .ios)
        for form in DeviceForm.allCases {
            XCTAssertFalse(form.symbol.isEmpty)
        }
        XCTAssertEqual(
            DeviceIconSpec.resolve(os: nil, hostname: "Living Room", fallbackPlatform: .android),
            DeviceIconSpec(form: .phone, brand: .android)
        )
        XCTAssertEqual(
            DeviceIconSpec.resolve(os: nil, hostname: "iPad Air", fallbackPlatform: .ios),
            DeviceIconSpec(form: .tablet, brand: .apple)
        )
    }
}
