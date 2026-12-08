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
            prefs: DevicePrefs(privacy: true, audio: false, mic: true, codec: "", touchMode: "trackpad", updatedAt: 4200)
        )
        let encoded = try JSONEncoder().encode(withPrefs)
        let roundTrip = try JSONDecoder().decode(SavedDevice.self, from: encoded)
        XCTAssertEqual(roundTrip, withPrefs)
    }

    func testVirtualDisplayAndClipboardSyncPrefs() throws {
        XCTAssertEqual(VirtualDisplayRes.sanitize(width: 1921, height: 1081)?.width, 1920)
        XCTAssertEqual(VirtualDisplayRes.sanitize(width: 1921, height: 1081)?.height, 1080)
        XCTAssertEqual(VirtualDisplayRes.sanitize(width: 300, height: 9999)?.width, 640)
        XCTAssertEqual(VirtualDisplayRes.sanitize(width: 300, height: 9999)?.height, 4320)
        XCTAssertNil(VirtualDisplayRes.sanitize(width: 0, height: 1080))
        XCTAssertEqual(VirtualDisplayRes.clamp(width: 0, height: 1080).width, 0)

        let raw: JSON = [
            "virtualDisplay": true,
            "virtualWidth": 2561,
            "virtualHeight": 1441,
            "clipboardSync": false,
            "swapCtrlCommand": true,
            "updatedAt": 1000
        ]
        let parsed = try XCTUnwrap(DevicePrefs.parse(raw))
        XCTAssertEqual(parsed.virtualDisplay, true)
        XCTAssertEqual(parsed.virtualWidth, 2560)
        XCTAssertEqual(parsed.virtualHeight, 1440)
        XCTAssertEqual(parsed.clipboardSync, false)
        XCTAssertEqual(parsed.swapCtrlCommand, true)
        XCTAssertEqual(DevicePrefs.parse(parsed.json), parsed)

        let olderCustom = DevicePrefs(virtualDisplay: true, virtualWidth: 1920, virtualHeight: 1080, updatedAt: 100)
        let newerAuto = DevicePrefs(virtualDisplay: true, updatedAt: 200)
        let mergedAuto = try XCTUnwrap(DevicePrefs.merge(local: olderCustom, cloud: newerAuto))
        XCTAssertEqual(mergedAuto.virtualDisplay, true)
        XCTAssertNil(mergedAuto.virtualWidth)
        XCTAssertNil(mergedAuto.virtualHeight)

        let newerLegacy = DevicePrefs(audio: false, updatedAt: 300)
        let mergedLegacy = try XCTUnwrap(DevicePrefs.merge(local: olderCustom, cloud: newerLegacy))
        XCTAssertEqual(mergedLegacy.virtualDisplay, true)
        XCTAssertEqual(mergedLegacy.virtualWidth, 1920)
        XCTAssertEqual(mergedLegacy.virtualHeight, 1080)
        XCTAssertEqual(mergedLegacy.audio, false)

        let existing: JSON = [
            "note": "keep",
            "virtualDisplay": true,
            "virtualWidth": 1920,
            "virtualHeight": 1080
        ]
        let patchedAuto = DevicePrefs.patchCloudJson(
            existing: existing,
            next: DevicePrefs(virtualDisplay: true, clipboardSync: false, updatedAt: 9000)
        )
        XCTAssertEqual(patchedAuto.str("note"), "keep")
        XCTAssertEqual(patchedAuto.optBool("virtualDisplay"), true)
        XCTAssertNil(patchedAuto["virtualWidth"])
        XCTAssertNil(patchedAuto["virtualHeight"])
        XCTAssertEqual(patchedAuto.optBool("clipboardSync"), false)

        let dev = SavedDevice(code: "123456", name: "Mac", hostOs: "macOS", prefs: parsed)
        let coded = try JSONEncoder().encode(dev)
        let decoded = try JSONDecoder().decode(SavedDevice.self, from: coded)
        XCTAssertEqual(decoded, dev)
    }

    func testVirtualMatchScreenPrefPreservesDesktopSettings() throws {
        var empty = DevicePrefs()
        XCTAssertNil(empty.virtualMatchScreen)
        XCTAssertTrue(empty.isEmpty)
        empty.virtualMatchScreen = .portrait
        XCTAssertFalse(empty.isEmpty)

        let parsed = try XCTUnwrap(DevicePrefs.parse(empty.json))
        XCTAssertEqual(parsed.virtualMatchScreen, .portrait)
        XCTAssertNil(parsed.virtualDisplay)
        XCTAssertNil(parsed.virtualWidth)
        XCTAssertNil(parsed.virtualHeight)

        let legacyBool = try XCTUnwrap(DevicePrefs.parse(["virtualMatchScreen": true]))
        XCTAssertEqual(legacyBool.virtualMatchScreen, .landscape)

        let desktop = DevicePrefs(virtualDisplay: true, virtualWidth: 2560, virtualHeight: 1440, updatedAt: 100)
        let merged = try XCTUnwrap(DevicePrefs.merge(local: desktop, cloud: DevicePrefs(virtualMatchScreen: .landscape, updatedAt: 200)))
        XCTAssertEqual(merged.virtualDisplay, true)
        XCTAssertEqual(merged.virtualWidth, 2560)
        XCTAssertEqual(merged.virtualHeight, 1440)
        XCTAssertEqual(merged.virtualMatchScreen, .landscape)

        let patched = DevicePrefs.patchCloudJson(
            existing: desktop.json,
            next: DevicePrefs(virtualMatchScreen: .off, updatedAt: 300)
        )
        XCTAssertEqual(patched.optBool("virtualDisplay"), true)
        XCTAssertEqual(patched.int("virtualWidth"), 2560)
        XCTAssertEqual(patched.int("virtualHeight"), 1440)
        XCTAssertEqual(patched.str("virtualMatchScreen"), "off")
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

    func testMachineIdStoreHashIsStableAndNormalized() {
        XCTAssertNil(MachineIdStore.hash(""))
        XCTAssertNil(MachineIdStore.hash("   \n"))
        let a = MachineIdStore.hash("  1234-ABCD  ")
        let b = MachineIdStore.hash("1234-abcd")
        XCTAssertEqual(a, b)
        XCTAssertEqual(a?.count, 64)
        XCTAssertNotEqual(a, MachineIdStore.hash("other-device"))
    }

    func testAutoBindDecision() {
        let user = AccountUser(id: "u1", username: "alice", displayName: "Alice", role: "user")
        let sess = AccountSession(token: "ahs_tok", apiUrl: nil, server: "relay.example.com:4433", user: user)
        let matching = HostBinding(
            deviceId: "d1",
            deviceToken: "ahd_dev",
            ownerUserId: "u1",
            hostKey: "hk1",
            server: "relay.example.com:4433"
        )

        XCTAssertFalse(AccountManager.shouldAutoBind(session: nil, hostBinding: nil, currentServer: "relay.example.com:4433", force: false))
        XCTAssertFalse(AccountManager.shouldAutoBind(session: nil, hostBinding: nil, currentServer: "relay.example.com:4433", force: true))
        XCTAssertFalse(AccountManager.shouldAutoBind(session: sess, hostBinding: nil, currentServer: "other.example.com:4433", force: true))

        XCTAssertTrue(AccountManager.shouldAutoBind(session: sess, hostBinding: nil, currentServer: "relay.example.com:4433", force: false))
        XCTAssertFalse(AccountManager.shouldAutoBind(session: sess, hostBinding: matching, currentServer: "relay.example.com:4433", force: false))
        XCTAssertTrue(AccountManager.shouldAutoBind(session: sess, hostBinding: matching, currentServer: "relay.example.com:4433", force: true))

        var emptyId = matching
        emptyId.deviceId = ""
        XCTAssertTrue(AccountManager.shouldAutoBind(session: sess, hostBinding: emptyId, currentServer: "relay.example.com:4433", force: false))

        var otherUser = matching
        otherUser.ownerUserId = "u2"
        XCTAssertTrue(AccountManager.shouldAutoBind(session: sess, hostBinding: otherUser, currentServer: "relay.example.com:4433", force: false))

        var otherServer = matching
        otherServer.server = "other.example.com:4433"
        XCTAssertTrue(AccountManager.shouldAutoBind(session: sess, hostBinding: otherServer, currentServer: "relay.example.com:4433", force: false))
    }

    func testUnifiedDeviceMergeAndGroupFilter() {
        let selfOwned = OwnedDevice(
            id: "own-self",
            code: "100001",
            hostName: "iPhone",
            hostOs: "iOS",
            alias: nil,
            groupId: nil,
            hostKey: "AA11",
            online: true,
            activeSessions: 0,
            liveName: nil,
            liveOs: nil,
            lastSeenAt: 1
        )
        let ownedMac = OwnedDevice(
            id: "own-mac",
            code: "200002",
            hostName: "MacBook",
            hostOs: "macOS",
            alias: nil,
            groupId: "grp-work",
            hostKey: "BB22",
            online: true,
            activeSessions: 0,
            liveName: nil,
            liveOs: nil,
            lastSeenAt: 2
        )
        let savedDupByCode = CloudSavedDevice(
            id: "sav-dup-code",
            groupId: nil,
            code: "200002",
            alias: "",
            hostName: "DupCode",
            hostOs: "macOS",
            hostKey: "CC33",
            resume: nil,
            updatedAt: 3
        )
        let savedDupByKey = CloudSavedDevice(
            id: "sav-dup-key",
            groupId: nil,
            code: "300003",
            alias: "",
            hostName: "DupKey",
            hostOs: "macOS",
            hostKey: "bb22",
            resume: nil,
            updatedAt: 4
        )
        let savedUnique = CloudSavedDevice(
            id: "sav-linux",
            groupId: nil,
            code: "400004",
            alias: "",
            hostName: "Linux-Box",
            hostOs: "Linux",
            hostKey: "DD44",
            resume: nil,
            updatedAt: 5
        )
        let localSelf = SavedDevice(code: "100001", name: "Self", hostOs: "iOS", hostKey: "aa11")
        let localDupCode = SavedDevice(code: "400004", name: "DupLocal", hostOs: "Linux", hostKey: "EE55")
        let localDupKey = SavedDevice(code: "500005", name: "DupKeyLocal", hostOs: "macOS", hostKey: "dd44")
        let localUnique = SavedDevice(code: "600006", name: "Win-PC", hostOs: "Windows", hostKey: "FF66")

        let cloud = CloudSnapshot(
            ownedDevices: [selfOwned, ownedMac],
            savedDevices: [savedDupByCode, savedDupByKey, savedUnique],
            groups: [DeviceGroup(id: "grp-work", name: "Work", sortOrder: 0, createdAt: 1)]
        )
        let localDevices = [localSelf, localDupCode, localDupKey, localUnique]
        let identity = LocalDeviceIdentity(deviceId: "own-self", code: "100001", hostKey: "aa11")

        let merged = UnifiedDevice.merge(
            signedIn: true,
            cloud: cloud,
            localDevices: localDevices,
            localIdentity: identity
        )
        XCTAssertEqual(merged.map(\.id), ["owned-own-mac", "csaved-sav-linux", "local-600006"])

        let signedOut = UnifiedDevice.merge(
            signedIn: false,
            cloud: cloud,
            localDevices: localDevices,
            localIdentity: identity
        )
        XCTAssertEqual(signedOut.map(\.id), ["local-400004", "local-500005", "local-600006"])

        XCTAssertEqual(merged.filter { $0.matchesGroupFilter(nil) }.count, 3)
        XCTAssertEqual(
            merged.filter { $0.matchesGroupFilter(UnifiedDevice.ungroupedFilter) }.map(\.id),
            ["csaved-sav-linux", "local-600006"]
        )
        XCTAssertEqual(
            merged.filter { $0.matchesGroupFilter("grp-work") }.map(\.id),
            ["owned-own-mac"]
        )
    }
}
