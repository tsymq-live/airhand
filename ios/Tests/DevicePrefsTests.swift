import XCTest
@testable import Airhand

final class DevicePrefsTests: XCTestCase {
    func testQualityEncodesCodecAsWireStringAndValidatesBounds() throws {
        let q = Quality(fps: 60, kbps: 8000, maxShort: 1080, adaptive: false, codec: .av1)
        let data = try JSONEncoder().encode(q)
        let obj = try XCTUnwrap(Json.parse(data))
        XCTAssertEqual(obj.int("fps"), 60)
        XCTAssertEqual(obj.int("bitrateKbps"), 8000)
        XCTAssertEqual(obj.int("maxShort"), 1080)
        XCTAssertEqual(obj.optBool("adaptive"), false)
        XCTAssertEqual(obj.str("codec"), "av1")

        let decoded = try JSONDecoder().decode(Quality.self, from: data)
        XCTAssertEqual(decoded, q)

        XCTAssertEqual(Quality.parse(obj), q)
        XCTAssertNil(Quality.parse(["fps": 0, "bitrateKbps": 4000, "maxShort": 1080]))
        XCTAssertNil(Quality.parse(["fps": 60, "bitrateKbps": 50, "maxShort": 1080]))
    }

    func testDevicePrefsParseMergeAndPatchCloudPreservesUnknownKeys() {
        let parsed = DevicePrefs.parse([
            "privacy": true,
            "audio": false,
            "avSync": true,
            "mic": true,
            "gamepad": false,
            "codec": "h265",
            "displayName": "Main Display",
            "touchMode": "touch",
            "quality": ["fps": 60, "bitrateKbps": 16000, "maxShort": 1440, "adaptive": true, "codec": "h265"],
            "updatedAt": 2000,
        ])
        XCTAssertNotNil(parsed)
        XCTAssertEqual(parsed?.privacy, true)
        XCTAssertEqual(parsed?.audio, false)
        XCTAssertEqual(parsed?.avSync, true)
        XCTAssertEqual(parsed?.mic, true)
        XCTAssertEqual(parsed?.gamepad, false)
        XCTAssertEqual(parsed?.codec, "h265")
        XCTAssertEqual(parsed?.displayName, "Main Display")
        XCTAssertEqual(parsed?.touchMode, "touch")
        XCTAssertEqual(parsed?.quality?.codec, .h265)
        XCTAssertEqual(parsed?.updatedAt, 2000)

        let local = DevicePrefs(privacy: true, audio: false, codec: "av1", updatedAt: 1500)
        let cloud = DevicePrefs(privacy: false, avSync: true, touchMode: "trackpad", updatedAt: 2500)
        let merged = DevicePrefs.merge(local: local, cloud: cloud)
        XCTAssertEqual(merged?.privacy, false)
        XCTAssertEqual(merged?.audio, false)
        XCTAssertEqual(merged?.avSync, true)
        XCTAssertEqual(merged?.codec, "av1")
        XCTAssertEqual(merged?.touchMode, "trackpad")
        XCTAssertEqual(merged?.updatedAt, 2500)

        let existingCloud: JSON = [
            "note": "keep note",
            "mouse": "relative",
            "tvScale": "fill",
            "privacy": false,
        ]
        let patched = DevicePrefs.patchCloudJson(existing: existingCloud, next: parsed!)
        XCTAssertEqual(patched.str("note"), "keep note")
        XCTAssertEqual(patched.str("mouse"), "relative")
        XCTAssertEqual(patched.str("tvScale"), "fill")
        XCTAssertEqual(patched.optBool("privacy"), true)
        XCTAssertEqual(patched.str("displayName"), "Main Display")
    }

    func testSavedDeviceBackwardCompatibleDecodingAndPrefsRoundTrip() throws {
        let legacyJson = #"{"code":"123456","name":"Studio","hostOs":"macOS"}"#
        let legacy = try JSONDecoder().decode(SavedDevice.self, from: Data(legacyJson.utf8))
        XCTAssertEqual(legacy.code, "123456")
        XCTAssertNil(legacy.prefs)

        let withPrefs = SavedDevice(
            code: "123456",
            name: "Studio",
            hostOs: "macOS",
            prefs: DevicePrefs(privacy: true, audio: false, mic: true, codec: "", touchMode: "trackpad", updatedAt: 4200),
        )
        let encoded = try JSONEncoder().encode(withPrefs)
        let roundTrip = try JSONDecoder().decode(SavedDevice.self, from: encoded)
        XCTAssertEqual(roundTrip, withPrefs)
    }

    func testLocalDeviceIdentityMatchesByIdKeyAndCode() {
        let local = LocalDeviceIdentity(deviceId: "dev-self", code: "482913", hostKey: "AA11BB22")

        XCTAssertTrue(local.matches(deviceId: "dev-self", code: "000000", hostKey: nil))
        XCTAssertTrue(local.matches(deviceId: "other-id", code: "999999", hostKey: "aa11bb22"))
        XCTAssertTrue(local.matches(deviceId: nil, code: "482913", hostKey: "cc33"))
        XCTAssertFalse(local.matches(deviceId: nil, code: "123456", hostKey: "cc33"))

        let partial = LocalDeviceIdentity(deviceId: "", code: "000000", hostKey: "")
        XCTAssertFalse(partial.matches(deviceId: "", code: "000000", hostKey: ""))
        XCTAssertFalse(partial.matches(deviceId: "dev-other", code: "482913", hostKey: "aa11bb22"))
    }
}
