import Carbon
import Cocoa
import CryptoKit

/// 두 번 클릭 설치와 앱 내 업데이트가 함께 쓰는 번들 교체 코드.
enum Installer {
    private static let home = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Input Methods/OrotIM.app")

    struct Failure: LocalizedError {
        let errorDescription: String?
        init(_ message: String) { errorDescription = message }
    }

    static let updatedFlag = "--updated"

    static var isInstalled: Bool { Bundle.main.bundlePath.contains("/Library/Input Methods/") }

    /// DMG 등 Input Methods 밖에서 열렸을 때: 제자리에 설치하고 그쪽을 실행한 뒤 끝낸다.
    static func installAndExit() -> Never {
        _ = NSApplication.shared
        if alert("오롯을 설치할까요?", "입력기 폴더에 설치하고 바로 실행합니다. 이미 있으면 이 버전으로 바꾸고, 설정과 학습 내용은 그대로 둡니다.",
                 buttons: ["설치", "취소"]) == .alertFirstButtonReturn {
            do {
                try replace(home, with: Bundle.main.bundleURL)
                quitOthers()
                register(home)
                try run("/usr/bin/open", [home.path])
                alert("오롯을 설치했습니다", "입력 메뉴에 오롯이 없으면 시스템 설정 → 키보드 → 입력 소스 → 편집… → + → 한국어에서 추가하세요.")
            } catch {
                alert("설치하지 못했습니다", error.localizedDescription)
            }
        }
        exit(0)
    }

    /// 내려받은 DMG를 검사해 지금 실행 중인 번들을 바꾼다. 실패하면 기존 앱은 그대로다.
    static func update(fromDMG dmg: URL, sha256: String, version: String) throws {
        let hash = SHA256.hash(data: try Data(contentsOf: dmg)).map { String(format: "%02x", $0) }.joined()
        guard hash == sha256 else { throw Failure("내려받은 파일이 릴리즈와 다릅니다.") }

        let mount = FileManager.default.temporaryDirectory.appendingPathComponent("orot-\(UUID().uuidString)")
        try run("/usr/bin/hdiutil", ["attach", dmg.path, "-nobrowse", "-readonly", "-mountpoint", mount.path])
        defer { try? run("/usr/bin/hdiutil", ["detach", mount.path, "-force"]) }

        let app = mount.appendingPathComponent("OrotIM.app")
        let info = NSDictionary(contentsOf: app.appendingPathComponent("Contents/Info.plist"))
        guard info?["CFBundleIdentifier"] as? String == Bundle.main.bundleIdentifier,
              let found = info?["CFBundleShortVersionString"] as? String,
              UpdateChecker.compareVersions(found, version) == 0 else {
            throw Failure("내려받은 앱의 버전이 릴리즈와 다릅니다.")
        }
        try replace(Bundle.main.bundleURL, with: app)
    }

    /// 이 프로세스가 끝나면 새 번들을 연다. 먼저 열면 같은 이름의 IMKServer가 겹친다.
    static func relaunch() {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", "while kill -0 $0 2>/dev/null; do sleep 0.1; done; exec /usr/bin/open \"$1\" --args $2",
                       "\(getpid())", Bundle.main.bundlePath, updatedFlag]
        try? p.run()
        NSApp.terminate(nil)
    }

    private static func replace(_ dest: URL, with source: URL) throws {
        let fm = FileManager.default
        let parent = dest.deletingLastPathComponent()
        try fm.createDirectory(at: parent, withIntermediateDirectories: true)
        // 대상과 같은 볼륨에 다 복사하고 검사한 다음 한 번에 바꾼다
        let dir = try fm.url(for: .itemReplacementDirectory, in: .userDomainMask, appropriateFor: parent, create: true)
        defer { try? fm.removeItem(at: dir) }
        let staged = dir.appendingPathComponent(dest.lastPathComponent)
        try fm.copyItem(at: source, to: staged)
        try? run("/usr/bin/xattr", ["-dr", "com.apple.quarantine", staged.path])
        try run("/usr/bin/codesign", ["--verify", "--deep", "--strict", staged.path])
        if fm.fileExists(atPath: dest.path) {
            _ = try fm.replaceItemAt(dest, withItemAt: staged)
        } else {
            try fm.moveItem(at: staged, to: dest)
        }
    }

    private static func quitOthers() {
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: Bundle.main.bundleIdentifier ?? "")
            .filter { $0.processIdentifier != getpid() }
        others.forEach { $0.terminate() }
        let deadline = Date() + 3
        while others.contains(where: { !$0.isTerminated }), Date() < deadline {
            RunLoop.current.run(until: Date() + 0.1)
        }
        others.filter { !$0.isTerminated }.forEach { $0.forceTerminate() }
    }

    private static func register(_ app: URL) {
        try? run("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister",
                 ["-f", app.path])
        TISRegisterInputSource(app as CFURL)
        let filter = [kTISPropertyBundleID as String: Bundle.main.bundleIdentifier ?? ""] as CFDictionary
        let sources = TISCreateInputSourceList(filter, true)?.takeRetainedValue() as? [TISInputSource] ?? []
        sources.forEach { TISEnableInputSource($0) }
        try? run("/usr/bin/killall", ["TextInputMenuAgent"])
    }

    private static func run(_ tool: String, _ args: [String]) throws {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: tool)
        p.arguments = args
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        try p.run()
        p.waitUntilExit()
        guard p.terminationStatus == 0 else {
            throw Failure("\((tool as NSString).lastPathComponent) 실행에 실패했습니다 (\(p.terminationStatus)).")
        }
    }

    @discardableResult
    private static func alert(_ title: String, _ message: String, buttons: [String] = ["확인"]) -> NSApplication.ModalResponse {
        NSApp.activate(ignoringOtherApps: true)
        let a = NSAlert()
        a.messageText = title
        a.informativeText = message
        buttons.forEach { a.addButton(withTitle: $0) }
        return a.runModal()
    }
}
