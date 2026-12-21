import Carbon
import Cocoa

/// 입력기 동작에 전혀 개입하지 않는 순수 관측용 로컬 블랙박스 디버거.
/// - 최근 500개 이벤트를 메모리 링버퍼에 보관하고, 원할 때 `debug.tsv`로 스냅샷을 저장한다.
/// - 설정에서 상시 기록을 켜면 `~/Library/Application Support/orot/debug.tsv`에 실시간 기록한다.
/// - 보안 입력(비밀번호창)에서는 원문을 마스킹한다.
final class DebugLogger {
    static let shared = DebugLogger()

    private let maxEntries = 500
    private let maxFileBytes: UInt64 = 2 * 1024 * 1024 // 2MB 로테이션
    private var ring: [String] = []
    private let header = "time\tapp\tprofile\tsrc\tkey\tmode\tcommit\tpreedit\tlastMarked\tconsumed\tclientOK\tflags"
    private let logURL: URL
    private let formatter: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "HH:mm:ss.SSS"
        return f
    }()

    private init() {
        let dir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/orot", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        self.logURL = dir.appendingPathComponent("debug.tsv")
    }

    func record(
        src: String,
        app: String,
        profile: UInt8,
        key: String = "",
        mode: UInt8,
        commit: String? = nil,
        preedit: String = "",
        lastMarked: String = "",
        consumed: Bool? = nil,
        clientOK: Bool,
        extraFlags: [String] = []
    ) {
        let secure = IsSecureEventInputEnabled()
        let sanitize: (String) -> String = { s in
            if s.isEmpty { return "" }
            if secure { return "***(\(s.count))" }
            return s
                .replacingOccurrences(of: "\t", with: "\\t")
                .replacingOccurrences(of: "\n", with: "\\n")
                .replacingOccurrences(of: "\r", with: "\\r")
        }

        var flags = extraFlags
        if let c = commit, !c.isEmpty, !clientOK {
            flags.append("DROP_NIL_CLIENT")
        }
        if !lastMarked.isEmpty && (commit == nil || commit!.isEmpty) && preedit.isEmpty && src != "bs" {
            flags.append("PREEDIT_VANISHED")
        }

        let profStr: String
        switch profile {
        case UInt8(OROT_APP_ELECTRON): profStr = "electron"
        case UInt8(OROT_APP_TERMINAL): profStr = "terminal"
        default: profStr = "normal"
        }
        let modeStr = (mode == UInt8(OROT_MODE_KOREAN)) ? "KO" : "EN"
        let consumedStr = consumed.map { $0 ? "1" : "0" } ?? "-"

        let line = [
            formatter.string(from: Date()),
            app,
            profStr,
            src,
            sanitize(key),
            modeStr,
            sanitize(commit ?? ""),
            sanitize(preedit),
            sanitize(lastMarked),
            consumedStr,
            clientOK ? "1" : "0",
            flags.joined(separator: ",")
        ].joined(separator: "\t")

        if ring.count >= maxEntries {
            ring.removeFirst(ring.count - maxEntries + 1)
        }
        ring.append(line)

        if SettingsStore.shared.debugLogEnabled {
            appendToDisk(line)
        }
    }

    func saveSnapshot() -> URL? {
        let content = ([header] + ring).joined(separator: "\n") + "\n"
        do {
            try content.write(to: logURL, atomically: true, encoding: .utf8)
            return logURL
        } catch {
            return nil
        }
    }

    var fileURL: URL { logURL }

    private func appendToDisk(_ line: String) {
        let fm = FileManager.default
        if let attrs = try? fm.attributesOfItem(atPath: logURL.path),
           let size = attrs[.size] as? UInt64,
           size > maxFileBytes {
            let oldURL = logURL.deletingLastPathComponent().appendingPathComponent("debug.prev.tsv")
            try? fm.removeItem(at: oldURL)
            try? fm.moveItem(at: logURL, to: oldURL)
        }
        if !fm.fileExists(atPath: logURL.path) {
            try? (header + "\n").write(to: logURL, atomically: true, encoding: .utf8)
        }
        guard let data = (line + "\n").data(using: .utf8),
              let fh = try? FileHandle(forWritingTo: logURL) else { return }
        defer { try? fh.close() }
        _ = try? fh.seekToEnd()
        try? fh.write(contentsOf: data)
    }
}
