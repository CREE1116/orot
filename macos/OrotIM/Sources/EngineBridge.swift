import Carbon
import Cocoa
import InputMethodKit

enum OrotModeID {
    static let hangul = "local.inputmethod.orot.hangul"
    static let roman = "local.inputmethod.orot.roman"
}

final class EngineBridge {
    static let shared = EngineBridge()

    private let handle: OpaquePointer
    private let settings = SettingsStore.shared
    private var lastMarkedText: String = ""
    private var needsContextSync: Bool = true
    private var isInputActive: Bool = false
    private var isCommitting: Bool = false
    private weak var lastClient: (AnyObject & IMKTextInput)?
    /// Electron/Chromium에서 blur(deactivate) 중 insertText가 렌더러에 무시되는 문제를 막기 위해,
    /// deactivate 시점의 미확정 문자열을 보관했다가 해당 창이 진짜 포커스를 되찾았을 때 1회 확정한다.
    private var deferredElectronCommits: [ObjectIdentifier: String] = [:]
    private var deferredFlushWork: DispatchWorkItem?
    private var mouseDownMonitor: Any?
    private var lastPersonalSave = Date.distantPast
    private let supportDir: URL
    private let personalURL: URL
    private let hotSwapModelURL: URL
    private var modelDirWatcher: DispatchSourceFileSystemObject?
    private var modelDirFD: Int32 = -1
    private var reloadWork: DispatchWorkItem?
    private var lastModelStamp: (mtime: Date, size: UInt64)?

    // Caps Lock 길게 누르기 판정용 (입력기엔 F19 keyUp이 안 올 수 있으므로 실제 키 상태 확인)
    private var capsHoldWork: DispatchWorkItem?
    // 보류(held) 중인 공백 포함 markedText가 타이핑 멈춤 후 단축키(Cmd+Shift+방향키/복사붙여넣기)를 방해하지 않도록 자동 확정
    private var heldIdleCommitWork: DispatchWorkItem?
    // 한/영 키 빠른 2연타(자동↔수동 전환) 판정용
    private var lastLangSwitchTime: TimeInterval?

    private init() {
        let dir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/orot", isDirectory: true)
        let pURL = dir.appendingPathComponent("personal.tsv")
        let mURL = dir.appendingPathComponent("model.orot")
        self.supportDir = dir
        self.personalURL = pURL
        self.hotSwapModelURL = mURL
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let modelPath: String?
        let userPacksURL = dir.appendingPathComponent("packs", isDirectory: true)
        if FileManager.default.fileExists(atPath: userPacksURL.appendingPathComponent("ko.opack").path),
           FileManager.default.fileExists(atPath: userPacksURL.appendingPathComponent("en.opack").path) {
            modelPath = userPacksURL.path
        } else if let packsURL = Bundle.main.resourceURL?.appendingPathComponent("packs", isDirectory: true),
           FileManager.default.fileExists(atPath: packsURL.appendingPathComponent("ko.opack").path),
           FileManager.default.fileExists(atPath: packsURL.appendingPathComponent("en.opack").path) {
            modelPath = packsURL.path
        } else if let bundledOrot = Bundle.main.url(forResource: "model", withExtension: "orot")?.path {
            modelPath = bundledOrot
        } else {
            modelPath = Bundle.main.url(forResource: "orot_v2", withExtension: "dat")?.path
        }
        let created: OpaquePointer?
        if let modelPath {
            created = modelPath.withCString { orot_engine_new_with_model($0) }
        } else {
            created = orot_engine_new()
        }
        guard let h = created else {
            fatalError("Failed to initialize Rust OrotEngine")
        }
        self.handle = h
        // 앱에 든 모델과 지원 폴더의 모델 중 새것을 쓴다. 앱을 올렸는데 예전에 받아 둔 모델이 가리면 안 된다
        lastModelStamp = fileStamp(for: mURL)
        if lastModelStamp != nil {
            let bundledVersion = Self.modelVersion(h)
            let loaded = mURL.path.withCString { orot_engine_reload_model(h, $0) } == 0
            if loaded, let modelPath, UpdateChecker.compareVersions(Self.modelVersion(h), bundledVersion) < 0 {
                modelPath.withCString { _ = orot_engine_reload_model(h, $0) }
            }
        }
        refreshModelStatus()
        if settings.modelLoaded, FileManager.default.fileExists(atPath: personalURL.path) {
            personalURL.path.withCString { _ = orot_engine_load_personal(h, $0) }
        }
        settings.learnedWordCount = Int(orot_engine_personal_count(h))
        startWatchingHotSwapModel()
        if !settings.isKorean {
            let res = orot_engine_set_mode(h, UInt8(OROT_MODE_ENGLISH))
            orot_result_free(res)
        }
        orot_engine_set_esc_to_english(h, settings.escToEnglish)
        syncMlOptions()
        settings.onEscToEnglishChanged = { [weak self] enabled in
            guard let self else { return }
            orot_engine_set_esc_to_english(self.handle, enabled)
        }
        settings.onMlOptionsChanged = { [weak self] in
            self?.syncMlOptions()
        }
        // 마우스 클릭으로 커서가 이동할 수 있으므로 다음 입력 시 문맥 동기화만 예약한다.
        // (글로벌 모니터는 앱이 클릭을 처리해 커서를 옮긴 뒤 비동기로 호출되므로 여기서 insertText를 호출하면 안 된다.)
        mouseDownMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
            self?.needsContextSync = true
        }
    }

    private func syncMlOptions() {
        let autoOn = !settings.manualMode && settings.autoLangSwitch
        let typoOn = !settings.manualMode && settings.typoCorrection
        orot_engine_set_ml_options(
            handle,
            autoOn,
            typoOn,
            settings.electronOneSyllableSafe
        )
        orot_engine_set_learning(handle, settings.learnWords)
        orot_engine_set_layout(handle, settings.koEngineLayout)
        orot_engine_set_en_layout(handle, UInt8(settings.enLayout))
        orot_engine_set_languages(handle, settings.languages.contains(.korean), settings.languages.contains(.english))
        orot_engine_set_ja_options(
            handle,
            settings.languages.contains(.japanese),
            !settings.manualMode && settings.jaAutoConvert,
            !settings.manualMode && settings.jaEnParticle
        )
        orot_engine_set_zh_options(
            handle,
            settings.languages.contains(.chinese),
            !settings.manualMode && settings.zhAutoConvert
        )
        refreshPacksStatus()
        syncModeUI(mode: orot_engine_get_mode(handle))
    }

    private func activePacksDirectory() -> URL? {
        let userPacks = supportDir.appendingPathComponent("packs", isDirectory: true)
        if FileManager.default.fileExists(atPath: userPacks.appendingPathComponent("ko.opack").path) {
            return userPacks
        }
        if let bundled = Bundle.main.resourceURL?.appendingPathComponent("packs", isDirectory: true),
           FileManager.default.fileExists(atPath: bundled.appendingPathComponent("ko.opack").path) {
            return bundled
        }
        return nil
    }

    private func formatBytes(_ bytes: UInt64) -> String {
        if bytes >= 1_048_576 {
            return String(format: "%.1f MB", Double(bytes) / 1_048_576.0)
        }
        if bytes >= 1024 {
            return "\(bytes / 1024) KB"
        }
        return "\(bytes) B"
    }

    func refreshPacksStatus() {
        guard let raw = orot_engine_active_packs(handle) else {
            settings.loadedPacks = []
            return
        }
        defer { orot_string_free(raw) }
        let tsv = String(cString: raw)
        let dir = activePacksDirectory()
        var list: [PackInfo] = []
        for line in tsv.split(separator: "\n") {
            let p = line.split(separator: "\t", omittingEmptySubsequences: false).map(String.init)
            guard p.count >= 3 else { continue }
            var sizeStr = ""
            if let dir,
               let attrs = try? FileManager.default.attributesOfItem(atPath: dir.appendingPathComponent("\(p[0]).opack").path),
               let sz = attrs[.size] as? UInt64 {
                sizeStr = formatBytes(sz)
            }
            list.append(PackInfo(id: p[0], version: p[1], detail: p[2], sizeText: sizeStr))
        }
        settings.loadedPacks = list
    }

    /// 외부 `.opack` 파일(예: `ko.opack`, `en.opack`, `ja.opack`)을 지원 폴더의 `packs/`로 복사하고 즉시 리로드한다.
    @discardableResult
    func installPack(from sourceURL: URL) -> Bool {
        guard sourceURL.pathExtension.lowercased() == "opack" else { return false }
        let userPacks = supportDir.appendingPathComponent("packs", isDirectory: true)
        let fm = FileManager.default
        try? fm.createDirectory(at: userPacks, withIntermediateDirectories: true)
        // 최초 사용자 팩 설치 시 번들에 있던 기존 팩들도 함께 복사해 ko/en/ja 구성을 유지한다.
        if let bundled = Bundle.main.resourceURL?.appendingPathComponent("packs", isDirectory: true),
           let items = try? fm.contentsOfDirectory(at: bundled, includingPropertiesForKeys: nil) {
            for item in items where item.pathExtension.lowercased() == "opack" {
                let dst = userPacks.appendingPathComponent(item.lastPathComponent)
                if !fm.fileExists(atPath: dst.path) {
                    try? fm.copyItem(at: item, to: dst)
                }
            }
        }
        let target = userPacks.appendingPathComponent(sourceURL.lastPathComponent)
        do {
            if fm.fileExists(atPath: target.path) {
                try fm.removeItem(at: target)
            }
            try fm.copyItem(at: sourceURL, to: target)
        } catch {
            return false
        }
        return reloadModel(from: userPacks)
    }

    deinit {
        if let m = mouseDownMonitor { NSEvent.removeMonitor(m) }
        modelDirWatcher?.cancel()
        orot_engine_free(handle)
    }

    /// CGEventTap 마우스 클릭 시 호출된다.
    /// 같은 앱 창 내부 클릭(커서 이동·드래그 시작)에서는 insertText를 쏘지 않고 문맥 동기화만 예약하며,
    /// 다른 앱 창을 클릭해 포커스가 전환될 때만 blur 직전에 처리한다.
    func handleGlobalMouseDown(at screenPoint: CGPoint) {
        needsContextSync = true
        guard !lastMarkedText.isEmpty, !CandidatePanel.shared.isOpen else { return }
        if isClickOutsideFrontmostApp(at: screenPoint) {
            commitBeforeWindowSwitch()
        }
    }

    /// 주어진 전역 스크린 좌표(CGEvent 좌상단 원점)의 최상단 일반 창이 현재 활성 앱 소유가 아닌지 판정한다.
    private func isClickOutsideFrontmostApp(at point: CGPoint) -> Bool {
        guard let frontPID = NSWorkspace.shared.frontmostApplication?.processIdentifier else {
            return false
        }
        guard let list = CGWindowListCopyWindowInfo(
            [.optionOnScreenOnly, .excludeDesktopElements],
            kCGNullWindowID
        ) as? [[String: Any]] else {
            return false
        }
        for win in list {
            let layer = win[kCGWindowLayer as String] as? Int ?? 0
            if layer != 0 { continue }
            guard let boundsDict = win[kCGWindowBounds as String] as? NSDictionary,
                  let bounds = CGRect(dictionaryRepresentation: boundsDict),
                  bounds.contains(point) else { continue }
            let ownerPID = win[kCGWindowOwnerPID as String] as? pid_t ?? 0
            return ownerPID != frontPID
        }
        return false
    }

    /// Cmd+Tab / Cmd+` / 다른 앱 클릭 / 제스처 전환 직전에 호출된다.
    /// Electron/Chromium은 commitFromSystem을 통해 50ms 유예 후 창 전환 시 복귀 시점으로 확정을 미룬다.
    func commitBeforeWindowSwitch() {
        needsContextSync = true
        guard !lastMarkedText.isEmpty, !CandidatePanel.shared.isOpen else { return }
        commitFromSystem(client: lastClient)
    }

    private func fileStamp(for url: URL) -> (mtime: Date, size: UInt64)? {
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
              let mtime = attrs[.modificationDate] as? Date,
              let size = attrs[.size] as? UInt64 else { return nil }
        return (mtime, size)
    }

    private static func modelVersion(_ handle: OpaquePointer) -> String {
        guard let raw = orot_engine_model_version(handle) else { return "" }
        defer { orot_string_free(raw) }
        return String(cString: raw)
    }

    private func refreshModelStatus() {
        let loaded = orot_engine_has_model(handle)
        settings.modelLoaded = loaded
        if loaded, let raw = orot_engine_model_label(handle) {
            defer { orot_string_free(raw) }
            settings.modelLabel = String(cString: raw)
        } else {
            settings.modelLabel = ""
        }
        if loaded, let rawVer = orot_engine_model_version(handle) {
            defer { orot_string_free(rawVer) }
            settings.modelVersion = String(cString: rawVer)
        } else {
            settings.modelVersion = ""
        }
        refreshPacksStatus()
    }

    private func startWatchingHotSwapModel() {
        let fd = open(supportDir.path, O_EVTONLY)
        guard fd >= 0 else { return }
        modelDirFD = fd
        let source = DispatchSource.makeFileSystemObjectSource(
            fileDescriptor: fd,
            eventMask: [.write, .rename, .attrib],
            queue: .main
        )
        source.setEventHandler { [weak self] in
            self?.scheduleHotSwapCheck()
        }
        source.setCancelHandler { [weak self] in
            guard let self, self.modelDirFD >= 0 else { return }
            close(self.modelDirFD)
            self.modelDirFD = -1
        }
        modelDirWatcher = source
        source.resume()
    }

    private func scheduleHotSwapCheck() {
        reloadWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            guard let stamp = self.fileStamp(for: self.hotSwapModelURL) else { return }
            if let prev = self.lastModelStamp, prev.mtime == stamp.mtime && prev.size == stamp.size {
                return
            }
            if self.reloadModel(from: self.hotSwapModelURL) {
                self.lastModelStamp = stamp
            }
        }
        reloadWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3, execute: work)
    }

    @discardableResult
    func reloadModel(from url: URL) -> Bool {
        let rc = url.path.withCString { orot_engine_reload_model(handle, $0) }
        guard rc == 0 else { return false }
        syncMlOptions()
        refreshModelStatus()
        settings.learnedWordCount = Int(orot_engine_personal_count(handle))
        return true
    }

    func installHotSwapModel(from sourceURL: URL) -> Bool {
        try? FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)
        let tmpURL = supportDir.appendingPathComponent(".model.orot.tmp")
        try? FileManager.default.removeItem(at: tmpURL)
        do {
            try FileManager.default.copyItem(at: sourceURL, to: tmpURL)
        } catch {
            try? FileManager.default.removeItem(at: tmpURL)
            return false
        }
        // 임시 파일로 먼저 로드·검증한 뒤 성공할 때만 기존 model.orot를 원자적으로 교체한다.
        guard reloadModel(from: tmpURL) else {
            try? FileManager.default.removeItem(at: tmpURL)
            return false
        }
        do {
            if FileManager.default.fileExists(atPath: hotSwapModelURL.path) {
                _ = try FileManager.default.replaceItemAt(hotSwapModelURL, withItemAt: tmpURL)
            } else {
                try FileManager.default.moveItem(at: tmpURL, to: hotSwapModelURL)
            }
            lastModelStamp = fileStamp(for: hotSwapModelURL)
            return true
        } catch {
            try? FileManager.default.removeItem(at: tmpURL)
            return false
        }
    }

    /// Electron/Chromium 창이 포커스를 되찾았을 때 보관해 둔 미확정 문자열을 1회 확정(밑줄 해제)한다.
    @discardableResult
    private func flushDeferredElectronCommit(for client: IMKTextInput) -> String? {
        let key = ObjectIdentifier(client as AnyObject)
        guard let text = deferredElectronCommits.removeValue(forKey: key), !text.isEmpty else {
            return nil
        }
        deferredFlushWork?.cancel()
        deferredFlushWork = nil
        let marked = client.markedRange()
        let sel = client.selectedRange()
        let noMarked = (marked.location == NSNotFound || marked.length == 0)
        // Electron/Chromium은 조합 중인 밑줄 구간 자체를 selectedRange로 보고할 수 있으므로
        // sel != marked 일 때만 진짜 텍스트 드래그 선택으로 판정한다.
        let hasRealSelection = (sel.location != NSNotFound && sel.length > 0 && (noMarked || sel != marked))
        let cursorOutsideMarked = (!noMarked && sel.location != NSNotFound
            && (sel.location < marked.location || sel.location + sel.length > marked.location + marked.length))
        guard !noMarked, !hasRealSelection, !cursorOutsideMarked else {
            let reason = noMarked ? "NO_MARKED_RANGE" : (hasRealSelection ? "HAS_SELECTION" : "CURSOR_OUTSIDE_MARKED")
            DebugLogger.shared.record(
                src: "deferred_skip",
                app: client.bundleIdentifier() ?? settings.activeAppName,
                profile: settings.activeAppProfile,
                mode: orot_engine_get_mode(handle),
                commit: text,
                preedit: "",
                lastMarked: lastMarkedText,
                consumed: false,
                clientOK: true,
                extraFlags: [reason]
            )
            return nil
        }
        let notFound = NSRange(location: NSNotFound, length: NSNotFound)
        client.insertText(text, replacementRange: notFound)
        DebugLogger.shared.record(
            src: "deferred_commit",
            app: client.bundleIdentifier() ?? settings.activeAppName,
            profile: settings.activeAppProfile,
            mode: orot_engine_get_mode(handle),
            commit: text,
            preedit: "",
            lastMarked: lastMarkedText,
            consumed: false,
            clientOK: true
        )
        return "DEFERRED_FLUSH(\(text.count))"
    }

    func activate(client: IMKTextInput?) {
        isInputActive = true
        deferredFlushWork?.cancel()
        deferredFlushWork = nil
        var extraFlags: [String] = []
        if let c = client {
            if let prev = lastClient, (prev as AnyObject) !== (c as AnyObject), !lastMarkedText.isEmpty {
                if !deferElectronCommitIfNeeded(client: prev) {
                    commit(client: prev)
                }
            } else if !lastMarkedText.isEmpty {
                let marked = c.markedRange()
                if marked.location == NSNotFound || marked.length == 0 {
                    // 같은 창/탭으로 돌아왔을 때 앱이 이미 조합을 비웠다면 엔진 상태만 동기화해 잔여 조합 꼬임을 막는다
                    orot_engine_abandon(handle)
                    lastMarkedText = ""
                    needsContextSync = true
                }
            }
            lastClient = c
            // 스페이스 스와이프 도중 발생하는 10ms짜리 가짜 activate 바운스를 피하기 위해
            // 150ms 뒤에도 여전히 이 창이 활성이면 보관해 둔 미확정 문자열을 확정(밑줄 해제)한다.
            let key = ObjectIdentifier(c as AnyObject)
            if deferredElectronCommits[key] != nil {
                extraFlags.append("HAS_DEFERRED")
                let work = DispatchWorkItem { [weak self, weak c] in
                    guard let self, let c, self.isInputActive, (self.lastClient as AnyObject?) === (c as AnyObject) else { return }
                    _ = self.flushDeferredElectronCommit(for: c)
                }
                deferredFlushWork = work
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: work)
            }
        }
        updateActiveApp(for: client)
        let mode = orot_engine_get_mode(handle)
        if !lastMarkedText.isEmpty { extraFlags.append("STALE_MARKED_ON_ACTIVATE") }
        DebugLogger.shared.record(
            src: "activate",
            app: client?.bundleIdentifier() ?? settings.activeAppName,
            profile: settings.activeAppProfile,
            mode: mode,
            lastMarked: lastMarkedText,
            clientOK: client != nil,
            extraFlags: extraFlags
        )
        syncModeUI(mode: mode)
    }

    func deactivate(client: IMKTextInput?) {
        // 이미 다른 클라이언트가 활성화된 뒤 늦게 도착한 이전 클라이언트의 deactivate는 무시
        // (앱 전환 직후 첫 글자가 이전 앱의 지연된 deactivate에 의해 증발하는 현상 방지)
        if let c = client, let active = lastClient, (c as AnyObject) !== (active as AnyObject) {
            DebugLogger.shared.record(
                src: "deactivate_stale",
                app: c.bundleIdentifier() ?? settings.activeAppName,
                profile: settings.activeAppProfile,
                mode: orot_engine_get_mode(handle),
                lastMarked: lastMarkedText,
                clientOK: true
            )
            return
        }
        deferredFlushWork?.cancel()
        deferredFlushWork = nil
        DebugLogger.shared.record(
            src: "deactivate",
            app: client?.bundleIdentifier() ?? settings.activeAppName,
            profile: settings.activeAppProfile,
            mode: orot_engine_get_mode(handle),
            lastMarked: lastMarkedText,
            clientOK: (client ?? lastClient) != nil
        )
        isInputActive = false
        let target = client ?? lastClient
        // Electron/Chromium은 deactivate 시점에 이미 렌더러가 blur되어 insertText를 무시하고 밑줄을 남긴다.
        // Rust 엔진만 비워 확정 문자열을 보관해 두고, 이 창으로 돌아와 포커스가 살아났을 때 1회 확정한다.
        if let target, deferElectronCommitIfNeeded(client: target) {
            return
        }
        commit(client: target)
        savePersonal(force: false)
    }

    /// Electron/Chromium의 blur 직전/직후(`commitComposition` 또는 `deactivate`) 호출 시
    /// 이미 blur된 렌더러에 insertText를 버리지 않고 보관했다가 포커스 복귀 시 1회 확정한다.
    private func deferElectronCommitIfNeeded(client target: IMKTextInput) -> Bool {
        guard !lastMarkedText.isEmpty,
              settings.activeAppProfile == UInt8(OROT_APP_ELECTRON) else {
            return false
        }
        CandidatePanel.shared.close()
        let res = orot_engine_force_commit(handle)
        let commitStr = res.commit.map { String(cString: $0) } ?? lastMarkedText
        orot_result_free(res)
        if !commitStr.isEmpty {
            deferredElectronCommits[ObjectIdentifier(target as AnyObject)] = commitStr
        }
        lastMarkedText = ""
        needsContextSync = true
        savePersonal(force: false)
        return true
    }

    /// macOS `IMKInputController.commitComposition` 진입점.
    /// Electron/Chromium에서 창/스페이스 전환 blur 직전(1ms 전)에 호출되는 경우를 대비해
    /// 50ms 대기 후 `deactivate`가 오지 않고 같은 창이 계속 활성일 때만 바로 확정하고,
    /// `deactivate`가 오면 창 복귀 시점으로 확정을 미룬다.
    func commitFromSystem(client: IMKTextInput?) {
        let target = client ?? lastClient
        if let target, deferElectronCommitIfNeeded(client: target) {
            deferredFlushWork?.cancel()
            let work = DispatchWorkItem { [weak self, weak target] in
                guard let self, let target, self.isInputActive, (self.lastClient as AnyObject?) === (target as AnyObject) else { return }
                _ = self.flushDeferredElectronCommit(for: target)
            }
            deferredFlushWork = work
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05, execute: work)
            return
        }
        commit(client: target)
    }

    func savePersonal(force: Bool = true) {
        guard settings.modelLoaded else { return }
        if !force && Date().timeIntervalSince(lastPersonalSave) < 20 { return }
        let dir = personalURL.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let rc = personalURL.path.withCString { orot_engine_save_personal(handle, $0) }
        if rc == 0 {
            lastPersonalSave = Date()
            settings.learnedWordCount = Int(orot_engine_personal_count(handle))
        }
    }

    func listLearnedWords() -> [LearnedWordRow] {
        guard let raw = orot_engine_dump_personal(handle) else { return [] }
        defer { orot_string_free(raw) }
        let tsv = String(cString: raw)
        var out: [LearnedWordRow] = []
        for line in tsv.split(separator: "\n") {
            let parts = line.split(separator: "\t")
            if parts.count == 3, parts[0] == "WORD", let n = Double(parts[2]) {
                let key = String(parts[1])
                out.append(LearnedWordRow(id: "w:" + key, key: key, ko: 0, en: 0, uses: Int(n)))
                continue
            }
            if parts.count == 3, parts[0] == "SNIP" {
                let key = String(parts[1])
                out.append(LearnedWordRow(id: "s:" + key, key: key, ko: 0, en: 0, expansion: String(parts[2])))
                continue
            }
            guard parts.count == 3,
                  let ko = Double(parts[1]),
                  let en = Double(parts[2]) else { continue }
            let key = String(parts[0])
            out.append(LearnedWordRow(id: key, key: key, ko: ko, en: en))
        }
        return out
    }

    func removeLearnedWord(_ row: LearnedWordRow) {
        if row.expansion != nil {
            _ = orot_engine_set_snippet(handle, row.key, "")
        } else {
            _ = orot_engine_remove_personal(handle, row.key)
        }
        savePersonal(force: true)
    }

    /// `expansion`이 비어 있으면 단어, 아니면 상용구로 넣는다.
    func addWord(_ word: String, expansion: String) -> Bool {
        let ok = expansion.isEmpty ? orot_engine_add_word(handle, word) : orot_engine_set_snippet(handle, word, expansion)
        savePersonal(force: true)
        return ok
    }

    func exportPersonal(to url: URL) -> Bool {
        guard orot_engine_save_personal(handle, url.path) == 0, let file = try? FileHandle(forWritingTo: url) else { return false }
        defer { try? file.close() }
        return (try? file.seekToEnd()) != nil && (try? file.write(contentsOf: Data(settings.exportRows().utf8))) != nil
    }

    func importPersonal(from url: URL) -> Bool {
        guard let text = try? String(contentsOf: url, encoding: .utf8),
              text.range(of: "(?m)^(WORD|GUARD|PAIR|SNIP|SET)\t", options: .regularExpression) != nil,
              orot_engine_merge_personal(handle, url.path) >= 0 else { return false }
        settings.importRows(text)
        savePersonal(force: true)
        return true
    }

    func clearLearnedWords() {
        orot_engine_clear_personal(handle)
        savePersonal(force: true)
    }

    func setMode(_ modeID: String, client: IMKTextInput?) {
        lastLangSwitchTime = nil
        let mode: UInt8 = (modeID == OrotModeID.roman) ? UInt8(OROT_MODE_ENGLISH) : UInt8(OROT_MODE_KOREAN)
        let res = orot_engine_set_mode(handle, mode)
        _ = apply(res, to: client)
    }

    func commit(client: IMKTextInput?) {
        // insertText 동기 XPC 실행 중 deactivate/commitComposition이 재진입하면
        // 빈 preedit로 setMarkedText("")가 호출되어 확정 글자를 지울 수 있으므로 재진입을 차단한다.
        if isCommitting { return }
        if let c = client, let active = lastClient, (c as AnyObject) !== (active as AnyObject) {
            return
        }
        isCommitting = true
        defer { isCommitting = false }
        lastLangSwitchTime = nil
        CandidatePanel.shared.close()
        let target = client ?? lastClient
        if let target,
           !lastMarkedText.isEmpty,
           settings.activeAppProfile == UInt8(OROT_APP_ELECTRON) {
            let marked = target.markedRange()
            let sel = target.selectedRange()
            let noMarked = (marked.location == NSNotFound || marked.length == 0)
            let hasRealSelection = (sel.location != NSNotFound && sel.length > 0 && (noMarked || sel != marked))
            let cursorOutsideMarked = (!noMarked && sel.location != NSNotFound
                && (sel.location < marked.location || sel.location + sel.length > marked.location + marked.length))
            if noMarked || hasRealSelection || cursorOutsideMarked {
                // Electron/Chromium이 이미 자체적으로 조합을 확정했거나,
                // 클릭·드래그로 커서가 조합 영역 밖으로 이동/선택된 상태라면
                // insertText가 새 커서 위치에 붙여넣어지거나 선택 영역을 덮어쓰므로 엔진 상태만 정리한다.
                let stale = lastMarkedText
                orot_engine_abandon(handle)
                lastMarkedText = ""
                needsContextSync = true
                let reason = noMarked ? "NO_MARKED_RANGE" : (hasRealSelection ? "HAS_SELECTION" : "CURSOR_OUTSIDE_MARKED")
                DebugLogger.shared.record(
                    src: "commit_skip",
                    app: target.bundleIdentifier() ?? settings.activeAppName,
                    profile: settings.activeAppProfile,
                    mode: orot_engine_get_mode(handle),
                    commit: stale,
                    preedit: "",
                    lastMarked: stale,
                    consumed: false,
                    clientOK: true,
                    extraFlags: [reason]
                )
                return
            }
        }
        let res = orot_engine_force_commit(handle)
        _ = apply(res, to: target)
        needsContextSync = true
        savePersonal(force: false)
    }

    private func syncContextFromClient(_ client: IMKTextInput) {
        guard !IsSecureEventInputEnabled() else { return }
        let sel = client.selectedRange()
        guard sel.location != NSNotFound, sel.location > 0 else { return }
        let len = min(sel.location, 64)
        let reqRange = NSRange(location: sel.location - len, length: len)
        guard let attr = client.attributedSubstring(from: reqRange),
              !attr.string.isEmpty
        else { return }
        attr.string.withCString { orot_engine_sync_context(handle, $0) }
        syncModeUI(mode: orot_engine_get_mode(handle))
    }

    func handle(_ event: NSEvent, client: IMKTextInput) -> Bool {
        lastClient = client
        // keyUp은 절대 삼키지 않는다 (메모 악센트 창·앱 단축키 꼬임 방지)
        // 단, F19(Caps Lock 매핑) keyUp이 오면 길게 누르기 타이머만 취소
        if event.type == .keyUp {
            if event.keyCode == KeyCode.f19 {
                capsHoldWork?.cancel()
                capsHoldWork = nil
                return true
            }
            return false
        }

        guard event.type == .keyDown else { return false }

        // 비밀번호 입력칸(Secure Event Input)에서는 fail-closed:
        // 조합(setMarkedText)·자동전환·학습을 일절 하지 않고 키를 앱으로 즉시 통과
        if IsSecureEventInputEnabled() {
            if !lastMarkedText.isEmpty {
                let res = orot_engine_force_commit(handle)
                _ = apply(res, to: nil)
                lastMarkedText = ""
            }
            return false
        }

        // 활성 앱 프로파일 갱신
        updateActiveApp(for: client)

        // F19 (Caps Lock 매핑): 짧게 = 한/영, 빠르게 2번 = 자동/수동 전환, 0.5초 길게 = Caps Lock
        if event.keyCode == KeyCode.f19 {
            return handleCapsLockF19(event, client: client)
        }
        // 외장 키보드 전용 한/영 키(Lang1 / JIS Kana)
        if event.keyCode == KeyCode.jisKana {
            if !event.isARepeat {
                _ = handleCapsLockTrigger(isRepeat: false, client: client, modifiers: event.modifierFlags)
                capsHoldWork?.cancel()
                capsHoldWork = nil
            }
            return true
        }

        // 한/영 키 외 다른 키가 들어오면 더블탭 판정 초기화
        lastLangSwitchTime = nil

        // 복귀 직후 150ms 타이머가 뒤늦게 터져 새 입력/단축키와 꼬이지 않도록 먼저 정리한다
        if lastMarkedText.isEmpty {
            _ = flushDeferredElectronCommit(for: client)
        }

        if CandidatePanel.shared.isOpen {
            let shortcut = !event.modifierFlags.intersection([.command, .control, .option]).isEmpty
            if shortcut {
                CandidatePanel.shared.close()
            } else if CandidatePanel.shared.handle(keyCode: event.keyCode, characters: event.characters) {
                return true
            }
        }

        // Command / Control / Option 단축키는 조합을 먼저 확정하고 앱으로 통과
        let mods = event.modifierFlags.intersection([.command, .control, .option])
        if mods == .option, event.keyCode == KeyCode.returnKey, settings.candidateKey, openCandidates(client: client) {
            return true
        }
        if !mods.isEmpty {
            if !lastMarkedText.isEmpty {
                let marked = client.markedRange()
                let sel = client.selectedRange()
                let noMarked = (marked.location == NSNotFound || marked.length == 0)
                if sel.location != NSNotFound && sel.length > 0 && (noMarked || sel != marked) {
                    orot_engine_abandon(handle)
                    lastMarkedText = ""
                    needsContextSync = true
                } else {
                    commit(client: client)
                }
            }
            return false
        }

        let shift = event.modifierFlags.contains(.shift)
        // Caps Lock 켜짐 시: 영어는 대문자, 한글은 옵션에 따라 쌍자음·쌍모음
        let capsOn = event.modifierFlags.contains(.capsLock)
        let isKorean = orot_engine_get_mode(handle) == UInt8(OROT_MODE_KOREAN)
        let upperOrDouble = shift || (capsOn && (!isKorean || (settings.capsLockDoubleJamo && !settings.sebeolsik)))
        let kc = event.keyCode

        // 1. QWERTY 알파벳 키
        if let ascii = qwertyLetterKeys[kc] {
            if lastMarkedText.isEmpty && needsContextSync {
                needsContextSync = false
                syncContextFromClient(client)
            }
            if settings.isActiveAppPassthrough && !isKorean && lastMarkedText.isEmpty {
                return false
            }
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_LETTER), ascii, upperOrDouble)
            let ch = UnicodeScalar(ascii).map { String($0) } ?? "\(kc)"
            return apply(res, to: client, src: "letter", key: upperOrDouble ? ch.uppercased() : ch)
        }

        // 2. 한글 모드에서도 ₩ 대신 백틱(`) 입력 (Shift+`는 ~)
        if kc == KeyCode.grave && settings.backtickInKorean {
            if shift {
                let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_FORCED_PUNCT), 0x7E, true) // ~
                return apply(res, to: client, src: "fpunct", key: "~")
            } else {
                let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_FORCED_PUNCT), 0x60, false) // `
                return apply(res, to: client, src: "fpunct", key: "`")
            }
        }

        // 2. 특수 경계 키
        switch kc {
        case KeyCode.space:
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_SPACE), 0, shift)
            return apply(res, to: client, src: "space", key: "Space")
        case KeyCode.returnKey, KeyCode.enterPad:
            let composing = !lastMarkedText.isEmpty
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_ENTER), 0, shift)
            let consumed = apply(res, to: client, src: "enter", key: "Enter")
            return composing ? resendAfterCommit(kc, shift: shift) : consumed
        case KeyCode.tab:
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_TAB), 0, shift)
            let consumed = apply(res, to: client, src: "tab", key: "Tab")
            return consumed && resendAfterCommit(kc, shift: shift)
        case KeyCode.backspace:
            if lastMarkedText.isEmpty {
                needsContextSync = true
            }
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_BACKSPACE), 0, shift)
            return apply(res, to: client, src: "bs", key: "BS")
        case KeyCode.escape:
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_ESCAPE), 0, shift)
            return apply(res, to: client, src: "esc", key: "ESC")
        case KeyCode.leftArrow, KeyCode.rightArrow, KeyCode.upArrow, KeyCode.downArrow,
             KeyCode.home, KeyCode.end, KeyCode.pageUp, KeyCode.pageDown, KeyCode.forwardDelete:
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_NAV_BOUNDARY), 0, shift)
            needsContextSync = true
            return apply(res, to: client, src: "nav", key: "kc:\(kc)")
        default:
            break
        }

        // 3. 숫자·문장부호 등 출력 가능한 단일 문자
        if let chars = event.characters, chars.unicodeScalars.count == 1,
           let scalar = chars.unicodeScalars.first, scalar.value >= 0x21 && scalar.value != 0x7F {
            if settings.sebeolsik || (!isKorean && settings.enLayout != 0) {
                if settings.isActiveAppPassthrough && !isKorean && lastMarkedText.isEmpty {
                    return false
                }
                // 숫자 키패드는 세벌식·대체 영문 자판에서도 그대로 숫자다
                if event.modifierFlags.contains(.numericPad) {
                    let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_FORCED_PUNCT), scalar.value, shift)
                    return apply(res, to: client, src: "fpunct", key: chars)
                }
            }
            let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_PUNCT), scalar.value, shift)
            return apply(res, to: client, src: "punct", key: chars)
        }

        // 그 외 기능키: 조합 중이면 확정 후 통과
        if !lastMarkedText.isEmpty {
            commit(client: client)
        }
        return false
    }

    /// 조합 중인 글자나 선택한 글자의 후보를 연다. 바꿀 것이 없으면 false라서 키는 앱으로 간다.
    private func openCandidates(client: IMKTextInput) -> Bool {
        let composing = !lastMarkedText.isEmpty
        var source = lastMarkedText
        if !composing {
            let selection = client.selectedRange()
            guard selection.location != NSNotFound, (1...200).contains(selection.length) else { return false }
            source = client.attributedSubstring(from: selection)?.string ?? ""
        }
        guard let raw = source.withCString({ orot_engine_candidates(handle, $0) }) else { return false }
        defer { orot_string_free(raw) }
        let items = String(cString: raw).split(separator: "\u{1e}").map { row in
            let p = row.split(separator: "\u{1f}", omittingEmptySubsequences: false).map(String.init)
            return Candidate(text: p[0], note: p.count > 1 ? p[1] : "")
        }
        let here = NSRange(location: NSNotFound, length: NSNotFound)
        if !composing {
            // 선택한 글자를 조합 중인 글자로 바꾼다. 조합이 없으면 크롬 계열은 입력기가 받은 Return도 앱에서 다시 처리한다
            client.setMarkedText(source, selectionRange: NSRange(location: source.utf16.count, length: 0), replacementRange: here)
            lastMarkedText = source
        }
        CandidatePanel.shared.open(items, near: { StatusBarController.shared.compositionRect(for: client) }, onCancel: { [weak self] in
            // 선택했던 글자는 엔진이 모르므로 여기서 되돌려 놓는다
            guard let self, !composing else { return }
            client.insertText(source, replacementRange: here)
            self.lastMarkedText = ""
        }) { [weak self] picked in
            guard let self else { return }
            client.insertText(picked.text, replacementRange: here)
            self.lastMarkedText = ""
            guard composing else { return }
            picked.text.withCString { orot_engine_replace_composition(self.handle, $0) }
            self.syncModeUI(mode: orot_engine_get_mode(self.handle))
        }
        return true
    }

    func handleCapsLockFromTap(isKeyDown: Bool, isRepeat: Bool, flags: CGEventFlags) {
        if !isKeyDown {
            capsHoldWork?.cancel()
            capsHoldWork = nil
            return
        }
        var mods: NSEvent.ModifierFlags = []
        if flags.contains(.maskCommand) { mods.insert(.command) }
        if flags.contains(.maskAlternate) { mods.insert(.option) }
        if flags.contains(.maskShift) { mods.insert(.shift) }
        if flags.contains(.maskControl) { mods.insert(.control) }
        _ = handleCapsLockTrigger(isRepeat: isRepeat, client: lastClient, modifiers: mods)
    }

    private func handleCapsLockF19(_ event: NSEvent, client: IMKTextInput) -> Bool {
        handleCapsLockTrigger(isRepeat: event.isARepeat, client: client, modifiers: event.modifierFlags)
    }

    private func matchesManualToggleModifier(_ mods: NSEvent.ModifierFlags) -> Bool {
        let relevant = mods.intersection([.command, .option, .shift, .control])
        switch settings.manualToggleShortcut {
        case "cmd": return relevant == .command
        case "opt": return relevant == .option
        case "shift": return relevant == .shift
        default: return false
        }
    }

    private func handleCapsLockTrigger(isRepeat: Bool, client: IMKTextInput?, modifiers: NSEvent.ModifierFlags) -> Bool {
        if isRepeat {
            return true
        }
        capsHoldWork?.cancel()

        // 조합키(⌘/⌥/⇧ + 한/영)로 자동↔수동 전환 (언어는 유지하고 즉시 토글)
        if matchesManualToggleModifier(modifiers) {
            lastLangSwitchTime = nil
            capsHoldWork = nil
            settings.manualMode.toggle()
            StatusBarController.shared.updateIcon(korean: settings.isKorean)
            if isInputActive {
                StatusBarController.shared.showModeToast(manual: settings.manualMode, client: client)
            }
            return true
        }

        let capsWas = HIDMapper.shared.capsLock()

        // 언어가 하나면 바꿀 것이 없으니 본래의 Caps Lock으로 쓴다
        guard settings.languages.count > 1 else {
            HIDMapper.shared.capsLock(set: !capsWas)
            return true
        }

        let useDoubleTap = (settings.manualToggleShortcut == "doubleTap")
        let now = ProcessInfo.processInfo.systemUptime
        let doubleTapWindow = Double(settings.langDoubleTapMs) / 1000.0
        let isDoubleTap = useDoubleTap && (lastLangSwitchTime.map { now - $0 <= doubleTapWindow } ?? false)

        // 짧은 누름은 즉시 한/영 전환 (체감 지연 0)
        // 빠르게 2번 누르면 직전 전환이 원래 언어로 되돌아오면서 자동/수동 모드가 전환된다.
        let res = orot_engine_handle_key(handle, UInt8(OROT_KEY_LANG_SWITCH), 0, false)
        let consumed = apply(res, to: client, src: isDoubleTap ? "caps_double" : "caps", key: "F19")

        if isDoubleTap {
            lastLangSwitchTime = nil
            capsHoldWork = nil
            settings.manualMode.toggle()
            StatusBarController.shared.updateIcon(korean: settings.isKorean)
            if isInputActive {
                StatusBarController.shared.showModeToast(manual: settings.manualMode, client: client)
            }
            return consumed
        }

        lastLangSwitchTime = useDoubleTap ? now : nil

        // 0.5초 뒤에도 실제로 F19(Caps Lock)가 눌려 있으면 방금 한 한/영 전환을 되돌리고 Caps Lock만 토글
        if settings.capsLockLongPress {
            let work = DispatchWorkItem { [weak self] in
                guard let self else { return }
                guard CGEventSource.keyState(.hidSystemState, key: CGKeyCode(KeyCode.f19)) else { return }
                self.lastLangSwitchTime = nil
                let reverted = orot_engine_revert_lang_switch(self.handle)
                _ = self.apply(reverted, to: client, src: "caps_hold", key: "F19")
                HIDMapper.shared.capsLock(set: !capsWas)
            }
            capsHoldWork = work
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: work)
        }

        if !lastMarkedText.isEmpty && lastMarkedText.contains(" ") {
            scheduleHeldIdleCommit()
        } else {
            heldIdleCommitWork?.cancel()
            heldIdleCommitWork = nil
        }
        return consumed
    }

    private func scheduleHeldIdleCommit() {
        heldIdleCommitWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, !self.lastMarkedText.isEmpty, self.lastMarkedText.contains(" ") else { return }
            self.commit(client: self.lastClient)
        }
        heldIdleCommitWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.45, execute: work)
    }

    private func apply(_ result: OrotResult, to client: IMKTextInput?, src: String = "apply", key: String = "") -> Bool {
        defer { orot_result_free(result) }

        let commitStr = result.commit.map { String(cString: $0) }
        let preeditStr = result.preedit.map { String(cString: $0) } ?? ""
        let notFoundRange = NSRange(location: NSNotFound, length: NSNotFound)
        let prevMarked = lastMarkedText

        DebugLogger.shared.record(
            src: src,
            app: client?.bundleIdentifier() ?? settings.activeAppName,
            profile: settings.activeAppProfile,
            key: key,
            mode: result.mode,
            commit: commitStr,
            preedit: preeditStr,
            lastMarked: prevMarked,
            consumed: result.consume_key,
            clientOK: client != nil
        )

        if let client {
            if let commitStr, !commitStr.isEmpty {
                // insertText는 동기 XPC 호출이라 실행 중 deactivate/commitComposition이 재진입할 수 있다.
                // 재진입 시 setMarkedText("")가 호출되지 않도록 상태를 먼저 비운 뒤 insertText를 호출한다.
                lastMarkedText = ""
                client.insertText(commitStr, replacementRange: notFoundRange)
                if !preeditStr.isEmpty {
                    lastMarkedText = preeditStr
                    let sel = NSRange(location: preeditStr.utf16.count, length: 0)
                    client.setMarkedText(preeditStr, selectionRange: sel, replacementRange: notFoundRange)
                }
            } else if preeditStr != lastMarkedText {
                // 직전과 다른 경우에만 setMarkedText 호출 (Slate/ProseMirror 불필요 갱신 차단)
                lastMarkedText = preeditStr
                let sel = NSRange(location: preeditStr.utf16.count, length: 0)
                client.setMarkedText(preeditStr, selectionRange: sel, replacementRange: notFoundRange)
            }

            // 시스템 selectMode 대신 오롯 자체 메뉴바 아이콘을 즉시 갱신한다 (조합 중 강제 확정 방지)
            syncModeUI(mode: result.mode)
        } else {
            lastMarkedText = preeditStr
            syncModeUI(mode: result.mode)
        }

        return result.consume_key
    }

    /// 확정과 같은 틱에 온 Enter·Tab으로 `/` 메뉴의 항목을 고르면 친 글자가 함께 남는 앱이 있다. 키를 가져가고 잠시 뒤에 다시 보낸다.
    /// 손쉬운 사용 권한이 없으면 다시 보낸 키가 사라지므로 false를 돌려주어 앱이 바로 받게 한다.
    private func resendAfterCommit(_ code: UInt16, shift: Bool) -> Bool {
        guard AXIsProcessTrusted() else { return false }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.01) {
            guard let src = CGEventSource(stateID: .hidSystemState),
                  let down = CGEvent(keyboardEventSource: src, virtualKey: CGKeyCode(code), keyDown: true),
                  let up = CGEvent(keyboardEventSource: src, virtualKey: CGKeyCode(code), keyDown: false) else {
                return
            }
            if shift {
                down.flags = .maskShift
                up.flags = .maskShift
            }
            down.post(tap: .cghidEventTap)
            up.post(tap: .cghidEventTap)
        }
        return true
    }

    private func updateActiveApp(for client: IMKTextInput?) {
        let profile = AppDetector.shared.detectProfile(for: client)
        orot_engine_set_app_profile(handle, profile)
        settings.activeAppProfile = profile
        if let bid = client?.bundleIdentifier() ?? NSWorkspace.shared.frontmostApplication?.bundleIdentifier {
            settings.activeAppBundleID = bid
        }
        if let app = NSWorkspace.shared.frontmostApplication, let name = app.localizedName {
            settings.activeAppName = name
        }
    }

    private func syncModeUI(mode: UInt8) {
        let korean = (mode == UInt8(OROT_MODE_KOREAN))
        if settings.isKorean != korean {
            settings.isKorean = korean
        }
        StatusBarController.shared.updateIcon(korean: korean)
    }

    func dumpDiagnostics() -> URL? {
        guard let raw = orot_engine_dump_diag(handle) else { return nil }
        defer { orot_string_free(raw) }
        let text = String(cString: raw)

        let dir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/orot", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let fileURL = dir.appendingPathComponent("diag.tsv")
        do {
            try text.write(to: fileURL, atomically: true, encoding: .utf8)
            return fileURL
        } catch {
            return nil
        }
    }
}
