import XCTest
@testable import Airhand

final class UpdateTests: XCTestCase {
    private let repo = "sqlpxc/airhand"

    private func v(_ s: String) -> AppVersion { AppVersion(s)! }

    private func release(_ tag: String, prerelease: Bool, ipa: Bool = true, draft: Bool = false) -> JSON {
        let ver = tag.hasPrefix("v") ? String(tag.dropFirst()) : tag
        var assets: [JSON] = [["name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/\(repo)/releases/download/\(tag)/SHA256SUMS.txt"]]
        if ipa {
            assets.append([
                "name": "AirhandPlus_\(ver)_ios-unsigned.ipa",
                "browser_download_url": "https://github.com/\(repo)/releases/download/\(tag)/AirhandPlus_\(ver)_ios-unsigned.ipa",
            ])
        }
        return ["tag_name": tag, "draft": draft, "prerelease": prerelease,
                "html_url": "https://github.com/\(repo)/releases/tag/\(tag)", "assets": assets]
    }

    private var list: [JSON] {
        [release("v0.4.1-rc.4", prerelease: true), release("v0.4.1-rc.10", prerelease: true), release("v0.4.0", prerelease: false),
         release("v0.4.0-rc.5", prerelease: true), release("v0.3.1", prerelease: false)]
    }

    private func picked(_ l: [JSON], _ c: UpdateChannel, _ current: String) -> String? {
        UpdateCheck.pick(l, channel: c, current: v(current), repo: repo)?.version
    }

    func testVersions() {
        XCTAssertGreaterThan(v("0.4.1"), v("0.4.1-rc.10"))
        XCTAssertGreaterThan(v("0.4.1-rc.10"), v("0.4.1-rc.9"))
        XCTAssertGreaterThan(v("0.4.1-rc.1"), v("0.4.0"))
        XCTAssertGreaterThan(v("0.10.0"), v("0.9.9"))
        XCTAssertLessThan(v("1.0.0-alpha"), v("1.0.0-alpha.1"))
        XCTAssertLessThan(v("1.0.0-alpha.1"), v("1.0.0-beta"))
        XCTAssertLessThan(v("1.0.0-2"), v("1.0.0-rc"))
        XCTAssertEqual(v("v0.4.0"), v("0.4.0"))
        XCTAssertEqual(v("0.4.1-rc.4").description, "0.4.1-rc.4")
        XCTAssertTrue(v("0.4.1-rc.4").prerelease)
        XCTAssertNil(AppVersion("nightly"))
        XCTAssertNil(AppVersion("0.4"))
    }

    func testStableChannelOnlyTakesReleases() {
        XCTAssertEqual(picked(list, .stable, "0.3.1"), "0.4.0")
        XCTAssertNil(picked(list, .stable, "0.4.0"))
        XCTAssertNil(picked(list, .stable, "0.4.1-rc.4"))
    }

    func testPrereleaseChannelTakesTheNewest() {
        XCTAssertEqual(picked(list, .prerelease, "0.4.0"), "0.4.1-rc.10")
        XCTAssertNil(picked(list, .prerelease, "0.4.1-rc.10"))
        XCTAssertEqual(picked(list + [release("v0.4.1", prerelease: false)], .prerelease, "0.4.1-rc.10"), "0.4.1")
    }

    func testSkipsDraftsOddTagsAndReleasesWithoutTheIpa() {
        let l = [
            release("v0.5.0", prerelease: false, draft: true),
            release("v0.4.2-rc.1", prerelease: false),
            release("nightly", prerelease: false),
            release("v0.4.3", prerelease: false, ipa: false),
            release("v0.4.1", prerelease: false),
        ]
        XCTAssertEqual(picked(l, .stable, "0.4.0"), "0.4.1")
    }

    func testIpaMustComeFromTheRepo() {
        var r = release("v0.4.1", prerelease: false)
        var assets = r["assets"] as! [JSON]
        assets[1]["browser_download_url"] = "https://example.com/AirhandPlus.ipa"
        r["assets"] = assets
        XCTAssertNil(picked([r], .stable, "0.4.0"))
    }

    func testPickedReleaseDetails() {
        let r = UpdateCheck.pick([release("v0.4.1-rc.2", prerelease: true)], channel: .prerelease, current: v("0.4.0"), repo: repo)!
        XCTAssertTrue(r.prerelease)
        XCTAssertEqual(r.page, "https://github.com/\(repo)/releases/tag/v0.4.1-rc.2")
    }

    func testRepoNames() {
        XCTAssertTrue(UpdateCheck.validRepo("sqlpxc/airhand"))
        for bad in ["", "airhand", "/airhand", "sqlpxc/", "a/b/c", "a b/c"] { XCTAssertFalse(UpdateCheck.validRepo(bad), bad) }
    }

    func testSettings() throws {
        let def = try JSONDecoder().decode(AppSettings.self, from: Data("{}".utf8))
        XCTAssertEqual(def.updateChannel, "stable")
        XCTAssertTrue(def.checkUpdates)
        XCTAssertFalse(def.floatingBall)
        XCTAssertTrue(def.virtualScrollbar)
        XCTAssertTrue(def.virtualMouseButtons)
        XCTAssertFalse(def.autoRotate)
        var s = AppSettings()
        s.updateChannel = "prerelease"
        s.checkUpdates = false
        s.floatingBall = true
        s.virtualScrollbar = false
        s.virtualMouseButtons = false
        s.autoRotate = true
        let back = try JSONDecoder().decode(AppSettings.self, from: JSONEncoder().encode(s))
        XCTAssertEqual(back.updateChannel, "prerelease")
        XCTAssertFalse(back.checkUpdates)
        XCTAssertTrue(back.floatingBall)
        XCTAssertFalse(back.virtualScrollbar)
        XCTAssertFalse(back.virtualMouseButtons)
        XCTAssertTrue(back.autoRotate)
        let odd = try JSONDecoder().decode(AppSettings.self, from: Data(#"{"updateChannel":"beta"}"#.utf8))
        XCTAssertEqual(odd.updateChannel, "stable")
    }

    func testScreenOrientation() {
        XCTAssertTrue(ScreenOrientation().landscape)
        XCTAssertTrue(ScreenOrientation(initialOs: .unknown).landscape)
        XCTAssertTrue(ScreenOrientation(initialOs: .windows).landscape)
        XCTAssertTrue(ScreenOrientation(initialOs: .mac).landscape)
        XCTAssertTrue(ScreenOrientation(initialOs: .linux).landscape)
        XCTAssertFalse(ScreenOrientation(initialOs: .android).landscape)
        XCTAssertFalse(ScreenOrientation(initialOs: .ios).landscape)

        var o = ScreenOrientation()
        o.remoteOs(.unknown)
        XCTAssertTrue(o.landscape)
        o.remoteOs(.android)
        XCTAssertFalse(o.landscape)
        o.remoteOs(.unknown)
        XCTAssertFalse(o.landscape)
        o.remoteOs(.windows)
        XCTAssertTrue(o.landscape)

        XCTAssertNil(o.chosen)
        o.toggle()
        XCTAssertEqual(o.chosen, false)
        XCTAssertFalse(o.landscape)
        o.remoteOs(.windows)
        XCTAssertFalse(o.landscape)
        o.remoteOs(.android)
        XCTAssertFalse(o.landscape)

        o.toggle(currentLandscape: false)
        XCTAssertEqual(o.chosen, true)
        XCTAssertTrue(o.landscape)
        o.clearChoice()
        XCTAssertNil(o.chosen)
        XCTAssertFalse(o.landscape)

        o.set(landscape: true)
        XCTAssertEqual(o.chosen, true)
        XCTAssertTrue(o.landscape)
        o.set(landscape: false)
        XCTAssertEqual(o.chosen, false)
        XCTAssertFalse(o.landscape)
    }

    func testVirtualScrollMath() {
        var acc: CGFloat = 0
        var total = 0
        for _ in 0..<4 {
            let (step, rem) = VirtualScrollMath.dragWheelDelta(dragDyPx: 1, density: 2, speedPercent: 100, acc: acc)
            total += step
            acc = rem
        }
        XCTAssertLessThan(total, 0)
        XCTAssertGreaterThan(VirtualScrollMath.dragWheelDelta(dragDyPx: -20, density: 2, speedPercent: 100, acc: 0).0, 0)

        XCTAssertEqual(VirtualScrollMath.edgeAutoScrollStep(normalized: 0), 0)
        XCTAssertEqual(VirtualScrollMath.edgeAutoScrollStep(normalized: 0.71), 0)
        XCTAssertEqual(VirtualScrollMath.edgeAutoScrollStep(normalized: -0.71), 0)
        XCTAssertGreaterThan(VirtualScrollMath.edgeAutoScrollStep(normalized: -1), 0)
        XCTAssertLessThan(VirtualScrollMath.edgeAutoScrollStep(normalized: 1), 0)
        XCTAssertGreaterThan(VirtualScrollMath.arrowStep(up: true), 0)
        XCTAssertLessThan(VirtualScrollMath.arrowStep(up: false), 0)
    }

    func testIndependentMouseKeyPositions() {
        let travel = CGRect(x: 8, y: 12, width: 200, height: 300)
        let left = MouseKeyPosition(normalized: CGPoint(x: 0, y: 1))
        var right = MouseKeyPosition(normalized: CGPoint(x: 1, y: 1))
        right.move(to: CGPoint(x: 108, y: -30), in: travel)
        XCTAssertEqual(right.origin(in: travel), CGPoint(x: 108, y: 12))
        XCTAssertEqual(left.origin(in: travel), CGPoint(x: 8, y: 312))
        XCTAssertEqual(right.origin(in: CGRect(x: 0, y: 0, width: 400, height: 100)), CGPoint(x: 200, y: 0))
        right.move(to: CGPoint(x: -8, y: 800), in: travel)
        XCTAssertEqual(right.normalized, CGPoint(x: 0, y: 1))
    }
}
