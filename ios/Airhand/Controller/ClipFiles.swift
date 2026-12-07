import Darwin
import Foundation

enum ClipFiles {
    static let maxPathDepth = 64

    struct OfferedFiles {
        var metaJson: String
        var fds: [Int32]

        func closeAll() {
            for fd in fds where fd > 2 {
                Darwin.close(fd)
            }
        }
    }

    static func isValidSegment(_ seg: String) -> Bool {
        guard !seg.isEmpty, seg != ".", seg != ".." else { return false }
        for scalar in seg.unicodeScalars {
            if scalar == "/" || scalar == "\\" || scalar == ":" || scalar.value == 0 || scalar.value < 0x20 || scalar.value == 0x7f {
                return false
            }
        }
        return true
    }

    static func isValidPath(_ path: [String]) -> Bool {
        !path.isEmpty && path.count <= maxPathDepth && path.allSatisfy(isValidSegment)
    }

    static func sanitizeOfferName(_ raw: String, used: inout Set<String>) -> String {
        var clean = String(raw.unicodeScalars.map { s in
            (s == "/" || s == "\\" || s == ":" || s.value == 0 || s.value < 0x20 || s.value == 0x7f)
                ? Character("_")
                : Character(s)
        }).trimmingCharacters(in: .whitespacesAndNewlines)
        if clean.count > 200 { clean = String(clean.prefix(200)).trimmingCharacters(in: .whitespacesAndNewlines) }
        if clean.isEmpty || clean == "." || clean == ".." { clean = "file" }
        if used.insert(clean).inserted { return clean }
        let ext = (clean as NSString).pathExtension
        let stem = (clean as NSString).deletingPathExtension
        var n = 2
        while true {
            let cand = ext.isEmpty ? "\(stem) (\(n))" : "\(stem) (\(n)).\(ext)"
            if used.insert(cand).inserted { return cand }
            n += 1
        }
    }

    static var folder: URL {
        let d = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("Airhand Plus", isDirectory: true)
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d
    }

    static func received(key: Int64, items: [JSON]) {
        let valid = items.filter { isValidPath($0.strings("path")) && ($0.int64("size") ?? 0) >= 0 }
        Native.filesReady(key)
        guard !valid.isEmpty else { return }
        AppModel.shared.show(L.t("files_received", valid.count), action: L.t("files_save")) {
            save(key: key, items: valid)
        }
    }

    static func save(key: Int64, items: [JSON]) {
        AppModel.shared.show(L.t("files_saving"))
        DispatchQueue.global(qos: .userInitiated).async {
            let rootUrl = folder.standardizedFileURL
            let rootPath = rootUrl.path
            var failed: [String] = []
            for item in items {
                let path = item.strings("path")
                guard let name = path.last else { continue }
                let size = item.int64("size") ?? 0
                guard isValidPath(path), size >= 0 else {
                    failed.append(name)
                    continue
                }
                let dst = rootUrl.appendingPathComponent(unique(name)).standardizedFileURL
                guard dst.path.hasPrefix(rootPath + "/") else {
                    failed.append(name)
                    continue
                }
                do {
                    try saveEntry(key: key, path: path, kind: item.str("kind") ?? "file", size: size,
                                  mtime: item.int64("mtime"), to: dst)
                } catch {
                    Log.warn("couldn't save \(name): \(error)")
                    failed.append(name)
                }
            }
            DispatchQueue.main.async {
                AppModel.shared.show(failed.isEmpty ? L.t("files_saved") : L.t("files_failed", failed.joined(separator: ", ")))
            }
        }
    }

    struct FileFailure: Error { let code: Int64 }

    private static func saveEntry(key: Int64, path: [String], kind: String, size: Int64, mtime: Int64?, to dst: URL) throws {
        guard isValidPath(path), size >= 0 else {
            throw NSError(domain: "airhandplus", code: 2, userInfo: [NSLocalizedDescriptionKey: "invalid path"])
        }
        let dstUrl = dst.standardizedFileURL
        let dstRoot = dstUrl.path
        switch kind {
        case "dir":
            try FileManager.default.createDirectory(at: dstUrl, withIntermediateDirectories: true)
            let r = Json.parse(Native.filesList(key, Json.string(path), recursive: true))
            if let e = r?.str("error") { throw NSError(domain: "airhandplus", code: 1, userInfo: [NSLocalizedDescriptionKey: e]) }
            for entry in (r?.arr("entries") ?? []).compactMap({ $0 as? JSON }) {
                let rel = entry.strings("path")
                guard isValidPath(rel), isValidPath(path + rel) else { continue }
                let entrySize = entry.int64("size") ?? 0
                guard entrySize >= 0 else { continue }
                let target = rel.reduce(dstUrl) { $0.appendingPathComponent($1) }.standardizedFileURL
                guard target.path.hasPrefix(dstRoot + "/") else { continue }
                switch entry.str("kind") {
                case "dir": try FileManager.default.createDirectory(at: target, withIntermediateDirectories: true)
                case "file":
                    try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
                    try download(key: key, path: path + rel, size: entrySize, mtime: entry.int64("mtime"), to: target)
                default: break
                }
            }
        case "file":
            try download(key: key, path: path, size: size, mtime: mtime, to: dstUrl)
        default: break
        }
    }

    private static func download(key: Int64, path: [String], size: Int64, mtime: Int64?, to dst: URL) throws {
        guard size >= 0 else { throw FileFailure(code: -1) }
        let f = Native.filesOpen(key, Json.string(path), size: size, mtime: mtime ?? -1)
        guard f != 0 else { throw FileFailure(code: 0) }
        defer { Native.filesClose(f) }
        guard FileManager.default.createFile(atPath: dst.path, contents: nil) else {
            throw NSError(domain: "airhandplus", code: 3, userInfo: [NSLocalizedDescriptionKey: "cannot create file"])
        }
        var committed = false
        defer {
            if !committed { try? FileManager.default.removeItem(at: dst) }
        }
        let h = try FileHandle(forWritingTo: dst)
        defer { try? h.close() }
        var buf = [UInt8](repeating: 0, count: 1 << 20)
        var offset: Int64 = 0
        while offset < size {
            let n = buf.withUnsafeMutableBytes { Native.filesRead(f, offset: offset, into: $0) }
            if n < 0 { throw FileFailure(code: n) }
            if n == 0 { break }
            try h.write(contentsOf: Data(buf[0..<Int(n)]))
            offset += n
        }
        guard offset == size else { throw FileFailure(code: -2) }
        if let mtime, mtime >= 0 {
            try? FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSince1970: Double(mtime) / 1000)], ofItemAtPath: dst.path)
        }
        committed = true
    }

    private static func unique(_ name: String) -> String {
        let fm = FileManager.default
        if !fm.fileExists(atPath: folder.appendingPathComponent(name).path) { return name }
        let ext = (name as NSString).pathExtension
        let base = (name as NSString).deletingPathExtension
        for i in 2..<1000 {
            let n = ext.isEmpty ? "\(base) (\(i))" : "\(base) (\(i)).\(ext)"
            if !fm.fileExists(atPath: folder.appendingPathComponent(n).path) { return n }
        }
        return UUID().uuidString + "-" + name
    }

    static func offer(_ urls: [URL], to session: RemoteSession) {
        var metas: [JSON] = []
        var fds: [Int32] = []
        var used: Set<String> = []
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            let fd = open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW)
            guard fd >= 0 else { continue }
            var st = stat()
            guard fstat(fd, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG, st.st_size >= 0 else {
                Darwin.close(fd)
                continue
            }
            let mtime = UInt64(max(Int64(0), Int64(st.st_mtimespec.tv_sec))) * 1000
            let name = sanitizeOfferName(url.lastPathComponent, used: &used)
            metas.append(["name": name, "size": Int64(st.st_size), "mtime": mtime])
            fds.append(fd)
        }
        guard !fds.isEmpty else { return }
        if session.offerFiles(OfferedFiles(metaJson: Json.string(metas), fds: fds)) {
            AppModel.shared.show(L.t("files_sent"))
        }
    }
}
