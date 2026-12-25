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
    private weak var lastClient: (AnyObject & IMKTextInput)?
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
        if let bundledOrot = Bundle.main.url(forResource: "model", withExtension: "orot")?.path {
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
        orot_engine_set_layout(handle, settings.sebeolsik ? 1 : 0)
        orot_engine_set_languages(handle, settings.languages.contains(.korean), settings.languages.contains(.english))
        syncModeUI(mode: orot_engine_get_mode(handle))
    }

    deinit {
        modelDirWatcher?.cancel()
        orot_engine_free(handle)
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

    func activate(client: IMKTextInput?) {
        isInputActive = true
        if let c = client {
            if let prev = lastClient, (prev as AnyObject) !== (c as AnyObject), !lastMarkedText.isEmpty {
                commit(client: prev)
            }
            lastClient = c
        }
        updateActiveApp(for: client)
        let mode = orot_engine_get_mode(handle)
        DebugLogger.shared.record(
            src: "activate",
            app: client?.bundleIdentifier() ?? settings.activeAppName,
            profile: settings.activeAppProfile,
            mode: mode,
            lastMarked: lastMarkedText,
            clientOK: client != nil,
            extraFlags: lastMarkedText.isEmpty ? [] : ["STALE_MARKED_ON_ACTIVATE"]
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
        DebugLogger.shared.record(
            src: "deactivate",
            app: client?.bundleIdentifier() ?? settings.activeAppName,
            profile: settings.activeAppProfile,
            mode: orot_engine_get_mode(handle),
            lastMarked: lastMarkedText,
            clientOK: (client ?? lastClient) != nil
        )
        isInputActive = false
        commit(client: client ?? lastClient)
        savePersonal(force: false)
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
        if let c = client, let active = lastClient, (c as AnyObject) !== (active as AnyObject) {
            return
        }
        lastLangSwitchTime = nil
        CandidatePanel.shared.close()
        let target = client ?? lastClient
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

        // 한/영 키 외 다른 키가 들어오면 더블탭 판정 초기화
        lastLangSwitchTime = nil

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
                commit(client: client)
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
            if settings.sebeolsik {
                if settings.isActiveAppPassthrough && !isKorean && lastMarkedText.isEmpty {
                    return false
                }
                // 숫자 키패드는 세벌식에서도 숫자다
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

        return consumed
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
                // insertText는 현재 markedText를 대체하며 compositionend를 동기적으로 완료한다.
                client.insertText(commitStr, replacementRange: notFoundRange)
                lastMarkedText = ""
                if !preeditStr.isEmpty {
                    let sel = NSRange(location: preeditStr.utf16.count, length: 0)
                    client.setMarkedText(preeditStr, selectionRange: sel, replacementRange: notFoundRange)
                    lastMarkedText = preeditStr
                }
            } else if preeditStr != lastMarkedText {
                // 직전과 다른 경우에만 setMarkedText 호출 (Slate/ProseMirror 불필요 갱신 차단)
                let sel = NSRange(location: preeditStr.utf16.count, length: 0)
                client.setMarkedText(preeditStr, selectionRange: sel, replacementRange: notFoundRange)
                lastMarkedText = preeditStr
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
