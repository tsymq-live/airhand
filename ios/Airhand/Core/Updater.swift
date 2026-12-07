import Foundation
import Observation
import UIKit

enum UpdateChannel: String, CaseIterable, Identifiable {
    case stable
    case prerelease

    var id: String { rawValue }
}

struct AppVersion: Comparable, CustomStringConvertible {
    var major: Int
    var minor: Int
    var patch: Int
    var pre: [String]

    var prerelease: Bool { !pre.isEmpty }

    init(major: Int, minor: Int, patch: Int, pre: [String] = []) {
        (self.major, self.minor, self.patch, self.pre) = (major, minor, patch, pre)
    }

    init?(_ text: String) {
        var s = Substring(text.trimmingCharacters(in: .whitespaces))
        if s.hasPrefix("v") { s = s.dropFirst() }
        if let plus = s.firstIndex(of: "+") { s = s[..<plus] }
        var pre: [String] = []
        if let dash = s.firstIndex(of: "-") {
            pre = s[s.index(after: dash)...].split(separator: ".", omittingEmptySubsequences: false).map(String.init)
            guard !pre.isEmpty, pre.allSatisfy({ !$0.isEmpty && $0.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") } }) else { return nil }
            s = s[..<dash]
        }
        let nums = s.split(separator: ".", omittingEmptySubsequences: false)
        guard nums.count == 3, nums.allSatisfy({ !$0.isEmpty && $0.allSatisfy { $0.isASCII && $0.isNumber } }),
              let a = Int(nums[0]), let b = Int(nums[1]), let c = Int(nums[2]) else { return nil }
        self.init(major: a, minor: b, patch: c, pre: pre)
    }

    var description: String { "\(major).\(minor).\(patch)" + (pre.isEmpty ? "" : "-" + pre.joined(separator: ".")) }

    static func < (a: AppVersion, b: AppVersion) -> Bool { compare(a, b) < 0 }
    static func == (a: AppVersion, b: AppVersion) -> Bool { compare(a, b) == 0 }

    private static func compare(_ a: AppVersion, _ b: AppVersion) -> Int {
        for (x, y) in [(a.major, b.major), (a.minor, b.minor), (a.patch, b.patch)] where x != y { return x < y ? -1 : 1 }
        if a.pre.isEmpty || b.pre.isEmpty { return (b.pre.isEmpty ? 0 : 1) - (a.pre.isEmpty ? 0 : 1) }
        for (x, y) in zip(a.pre, b.pre) where x != y {
            switch (Int(x), Int(y)) {
            case let (i?, j?): return i < j ? -1 : 1
            case (_?, nil): return -1
            case (nil, _?): return 1
            default: return x < y ? -1 : 1
            }
        }
        return a.pre.count == b.pre.count ? 0 : (a.pre.count < b.pre.count ? -1 : 1)
    }
}

struct UpdateRelease: Equatable {
    var version: String
    var prerelease: Bool
    var page: String
}

enum UpdateCheck {
    static let assetSuffix = "ios-unsigned.ipa"

    static func pick(_ releases: [JSON], channel: UpdateChannel, current: AppVersion, repo: String, suffix: String = assetSuffix) -> UpdateRelease? {
        let download = "https://github.com/\(repo)/releases/download/"
        let pages = "https://github.com/\(repo)/releases/"
        var best: (AppVersion, UpdateRelease)?
        for r in releases where !r.bool("draft") {
            guard let tag = r.str("tag_name"), tag.hasPrefix("v"), let v = AppVersion(tag) else { continue }
            let pre = r.bool("prerelease") || v.prerelease
            if (channel == .stable && pre) || v <= current { continue }
            if let b = best, v <= b.0 { continue }
            let name = "AirhandPlus_\(v)_\(suffix)"
            let assets = (r["assets"] as? [JSON]) ?? []
            guard assets.contains(where: { $0.str("name") == name && ($0.str("browser_download_url") ?? "").hasPrefix(download) }) else { continue }
            let html = r.str("html_url") ?? ""
            best = (v, UpdateRelease(version: v.description, prerelease: pre,
                                     page: html.hasPrefix(pages) ? html : "https://github.com/\(repo)/releases/tag/\(tag)"))
        }
        return best?.1
    }

    static func validRepo(_ s: String) -> Bool {
        let parts = s.split(separator: "/", omittingEmptySubsequences: false)
        return parts.count == 2 && parts.allSatisfy { p in
            !p.isEmpty && p.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || "-_.".contains($0)) }
        }
    }
}

@Observable
final class Updater {
    enum State: Equatable {
        case idle, checking, upToDate
        case available(UpdateRelease)
        case failed(String)

        var release: UpdateRelease? { if case .available(let r) = self { return r } else { return nil } }
    }

    private(set) var state: State = .idle

    @ObservationIgnored private var lastAuto: Date?
    @ObservationIgnored private var announced: String?

    static let repo: String? = {
        let v = ((Bundle.main.object(forInfoDictionaryKey: "AirhandUpdateRepo") as? String) ?? "").trimmingCharacters(in: .whitespaces)
        return UpdateCheck.validRepo(v) ? v : nil
    }()

    static var current: AppVersion { AppVersion(AppModel.version) ?? AppVersion(major: 0, minor: 0, patch: 0) }

    var enabled: Bool { Updater.repo != nil }

    private var channel: UpdateChannel { UpdateChannel(rawValue: AppModel.shared.settings.updateChannel) ?? .stable }

    func autoCheck() {
        guard enabled, AppModel.shared.settings.checkUpdates else { return }
        if let last = lastAuto, Date().timeIntervalSince(last) < 6 * 3600 { return }
        lastAuto = Date()
        check(manual: false, auto: true)
    }

    func channelChanged() {
        guard enabled, state != .checking else { return }
        if state != .idle || AppModel.shared.settings.checkUpdates { check(manual: false) }
    }

    func check(manual: Bool = true, auto: Bool = false) {
        guard let repo = Updater.repo, state != .checking else { return }
        let before = state
        let channel = self.channel
        state = .checking
        Task {
            let result: Result<UpdateRelease?, Error>
            do {
                let list = try await Updater.releases(repo, channel)
                result = .success(UpdateCheck.pick(list, channel: channel, current: Updater.current, repo: repo))
            } catch {
                result = .failure(error)
            }
            await MainActor.run { self.finish(result, before: before, manual: manual, auto: auto, channel: channel) }
        }
    }

    private func finish(_ result: Result<UpdateRelease?, Error>, before: State, manual: Bool, auto: Bool, channel: UpdateChannel) {
        if channel != self.channel {
            state = before
            check(manual: manual, auto: auto)
            return
        }
        switch result {
        case .success(let found?):
            state = .available(found)
            if auto, announced != found.version {
                announced = found.version
                AppModel.shared.show(L.t("update_found", found.version), action: L.t("update_view")) { [weak self] in self?.openPage() }
            }
        case .success(nil):
            state = .upToDate
        case .failure(let e):
            let keep = !manual && (before.release != nil || before == .upToDate)
            state = keep ? before : .failed(Updater.describe(e))
        }
    }

    func openPage() {
        guard let repo = Updater.repo,
              let url = URL(string: state.release?.page ?? "https://github.com/\(repo)/releases"),
              url.scheme?.lowercased() == "https" else { return }
        UIApplication.shared.open(url)
    }

    private enum UpdateError: Error {
        case http(Int)
        case format
    }

    private static func describe(_ e: Error) -> String {
        switch e {
        case UpdateError.http(let c) where c == 403 || c == 429: return "GitHub refused the request (HTTP \(c), rate limited?), try again later"
        case UpdateError.http(let c): return "GitHub answered HTTP \(c)"
        case UpdateError.format: return "unexpected answer from GitHub"
        default: return e.localizedDescription
        }
    }

    private static func releases(_ repo: String, _ channel: UpdateChannel) async throws -> [JSON] {
        let api = "https://api.github.com/repos/\(repo)/releases"
        var req = URLRequest(url: URL(string: channel == .stable ? "\(api)/latest" : "\(api)?per_page=30")!)
        req.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        req.setValue("AirhandPlus/\(AppModel.version) (ios)", forHTTPHeaderField: "User-Agent")
        req.timeoutInterval = 30
        let (data, resp) = try await URLSession.shared.data(for: req)
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
        if channel == .stable && code == 404 { return [] }
        guard (200..<300).contains(code) else { throw UpdateError.http(code) }
        let obj = try? JSONSerialization.jsonObject(with: data)
        if let one = obj as? JSON { return [one] }
        if let list = obj as? [JSON] { return list }
        throw UpdateError.format
    }
}
