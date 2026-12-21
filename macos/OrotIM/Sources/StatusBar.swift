import Cocoa
import CoreText
import SwiftUI

final class StatusBarController: NSObject {
    static let shared = StatusBarController()

    private var statusItem: NSStatusItem?
    private var settingsWindow: NSWindow?
    private var onboardingWindow: NSWindow?
    private var learnedWindow: NSWindow?
    private let learnedState = LearnedWordsState()
    private let store = SettingsStore.shared

    private override init() {
        super.init()
    }

    func setup() {
        guard statusItem == nil else { return }

        // 번들 내 OrotDirect.ttf를 프로세스 폰트로 등록
        if let url = Bundle.main.url(forResource: "OrotDirect", withExtension: "ttf") {
            CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
        }

        // 고정 폭 상태 아이콘 (한/A 바뀔 때 옆 아이콘이 흔들리지 않음)
        let item = NSStatusBar.system.statusItem(withLength: 21)
        statusItem = item
        updateIcon(korean: store.isKorean)
        rebuildMenu()
    }

    func updateIcon(korean: Bool) {
        DispatchQueue.main.async { [weak self] in
            guard let self, let btn = self.statusItem?.button else { return }
            let label = korean ? "한" : "A"
            switch self.store.menuBarStyle {
            case "outline":
                btn.title = ""
                btn.image = self.renderOutlineBadge(label)
            case "badge":
                btn.title = ""
                btn.image = self.renderFilledBadge(label)
            default:
                btn.image = nil
                let isOrotFont = (self.store.menuBarFont == "orotDirect")
                let font = self.resolveMenuBarFont(size: isOrotFont ? 16.5 : 15.5, korean: korean)
                btn.attributedTitle = NSAttributedString(
                    string: label,
                    attributes: [
                        .font: font,
                        .baselineOffset: isOrotFont ? -1.0 : (korean ? -0.5 : -0.2),
                    ]
                )
            }
            self.rebuildMenu()
        }
    }

    private func resolveMenuBarFont(size: CGFloat, korean: Bool) -> NSFont {
        let fallback = NSFont.systemFont(ofSize: size, weight: korean ? .regular : .medium)
        switch store.menuBarFont {
        case "orotDirect":
            return NSFont(name: "OrotDirect-Regular", size: size) ?? fallback
        case "pretendard":
            return NSFont(name: "Pretendard-Regular", size: size) ?? fallback
        case "nanumMyeongjo":
            return NSFont(name: "NanumMyeongjoBold", size: size)
                ?? NSFont(name: "NanumMyeongjo", size: size)
                ?? fallback
        case "appleMyungjo":
            return NSFont(name: "AppleMyungjo", size: size) ?? fallback
        case "kopub":
            return NSFont(name: "KoPubDotumMedium", size: size) ?? fallback
        default:
            return fallback
        }
    }

    private func renderOutlineBadge(_ label: String) -> NSImage {
        let size = NSSize(width: 16, height: 16)
        let img = NSImage(size: size, flipped: false) { rect in
            let inset = rect.insetBy(dx: 1.0, dy: 1.0)
            let path = NSBezierPath(roundedRect: inset, xRadius: 3.5, yRadius: 3.5)
            path.lineWidth = 1.25
            NSColor.black.setStroke()
            path.stroke()

            let font = NSFont.systemFont(ofSize: label == "한" ? 9.5 : 10.5, weight: .semibold)
            let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.black]
            let s = label as NSString
            let ts = s.size(withAttributes: attrs)
            let pt = NSPoint(
                x: (rect.width - ts.width) / 2.0,
                y: (rect.height - ts.height) / 2.0 + (label == "한" ? 0.3 : 0.0)
            )
            s.draw(at: pt, withAttributes: attrs)
            return true
        }
        img.isTemplate = true
        return img
    }

    private func renderFilledBadge(_ label: String) -> NSImage {
        let size = NSSize(width: 15, height: 15)
        let img = NSImage(size: size, flipped: false) { rect in
            let path = NSBezierPath(roundedRect: rect, xRadius: 3.2, yRadius: 3.2)
            NSColor.black.setFill()
            path.fill()

            NSGraphicsContext.current?.compositingOperation = .destinationOut
            let font = NSFont.systemFont(ofSize: label == "한" ? 9.5 : 10.5, weight: .bold)
            let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.black]
            let s = label as NSString
            let ts = s.size(withAttributes: attrs)
            let pt = NSPoint(
                x: (rect.width - ts.width) / 2.0,
                y: (rect.height - ts.height) / 2.0 + (label == "한" ? 0.3 : 0.0)
            )
            s.draw(at: pt, withAttributes: attrs)
            return true
        }
        img.isTemplate = true
        return img
    }

    func rebuildMenu() {
        guard let item = statusItem else { return }
        let menu = NSMenu(title: "오롯")

        let modeTitle = store.isKorean ? "오롯 · 한글" : "오롯 · 영문"
        let toggleModeItem = NSMenuItem(title: modeTitle, action: #selector(toggleModeAction), keyEquivalent: "")
        toggleModeItem.target = self
        menu.addItem(toggleModeItem)

        if !store.activeAppName.isEmpty {
            let appItem = NSMenuItem(
                title: "\(store.activeAppName) · \(store.profileLabel)",
                action: nil,
                keyEquivalent: ""
            )
            appItem.isEnabled = false
            menu.addItem(appItem)
        }

        menu.addItem(.separator())

        menu.addItem(makeToggle("자동 한/영 전환", on: store.autoLangSwitch, action: #selector(toggleAutoSwitch)))
        menu.addItem(makeToggle("두벌식 오타 교정", on: store.typoCorrection, action: #selector(toggleTypo)))

        menu.addItem(.separator())

        menu.addItem(makeToggle("₩ 대신 ` 입력", on: store.backtickInKorean, action: #selector(toggleBacktick)))
        menu.addItem(makeToggle("Caps Lock 쌍자음", on: store.capsLockDoubleJamo, action: #selector(toggleCapsDouble)))
        menu.addItem(makeToggle("Caps Lock 길게 대소문자", on: store.capsLockLongPress, action: #selector(toggleCapsLong)))

        menu.addItem(.separator())

        let settingsItem = NSMenuItem(title: "설정…", action: #selector(openSettings), keyEquivalent: ",")
        settingsItem.target = self
        menu.addItem(settingsItem)

        let learnedItem = NSMenuItem(
            title: "예외 단어… (\(store.learnedWordCount))",
            action: #selector(openLearnedWords),
            keyEquivalent: ""
        )
        learnedItem.target = self
        menu.addItem(learnedItem)

        if !store.availableUpdateTag.isEmpty {
            let updateItem = NSMenuItem(
                title: "● 업데이트 있음 (\(store.availableUpdateTag))",
                action: #selector(openAvailableUpdate),
                keyEquivalent: ""
            )
            updateItem.target = self
            menu.addItem(updateItem)
        }

        let checkUpdateItem = NSMenuItem(title: "업데이트 확인…", action: #selector(checkForUpdates), keyEquivalent: "")
        checkUpdateItem.target = self
        menu.addItem(checkUpdateItem)

        let onboardingItem = NSMenuItem(title: "설정 안내…", action: #selector(openOnboarding), keyEquivalent: "")
        onboardingItem.target = self
        menu.addItem(onboardingItem)

        let diagItem = NSMenuItem(title: "디버그 로그 저장", action: #selector(saveDebugSnapshot), keyEquivalent: "")
        diagItem.target = self
        menu.addItem(diagItem)

        item.menu = menu
    }

    private func makeToggle(_ title: String, on: Bool, action: Selector) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        item.target = self
        item.state = on ? .on : .off
        return item
    }

    @objc private func checkForUpdates() {
        UpdateChecker.shared.check(manual: true)
    }

    @objc private func openAvailableUpdate() {
        UpdateChecker.shared.check(manual: true)
    }

    @objc private func toggleModeAction() {
        EngineBridge.shared.toggleModeFromMenu()
    }

    @objc private func toggleAutoSwitch() {
        store.autoLangSwitch.toggle()
        rebuildMenu()
    }

    @objc private func toggleTypo() {
        store.typoCorrection.toggle()
        rebuildMenu()
    }

    @objc private func toggleElectronSafe() {
        store.electronOneSyllableSafe.toggle()
        rebuildMenu()
    }

    @objc private func toggleAppPassthrough() {
        store.toggleActiveAppPassthrough()
        rebuildMenu()
    }

    @objc private func toggleBacktick() {
        store.backtickInKorean.toggle()
        rebuildMenu()
    }

    @objc private func toggleCapsDouble() {
        store.capsLockDoubleJamo.toggle()
        rebuildMenu()
    }

    @objc private func toggleEsc() {
        store.escToEnglish.toggle()
        rebuildMenu()
    }

    @objc private func toggleCapsLong() {
        store.capsLockLongPress.toggle()
        rebuildMenu()
    }

    @objc func openSettings() {
        if let win = settingsWindow {
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }

        let view = OrotSettingsView(store: store, onSaveDiag: { [weak self] in
            self?.saveDiag()
        })
        let host = NSHostingController(rootView: view)
        let win = NSWindow(contentViewController: host)
        win.title = "오롯 설정"
        win.styleMask = [.titled, .closable, .miniaturizable]
        win.setContentSize(NSSize(width: 440, height: 420))
        win.center()
        win.isReleasedWhenClosed = false
        settingsWindow = win

        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    @objc func openOnboarding() {
        if let win = onboardingWindow {
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        let state = OnboardingState()
        let view = OnboardingView(state: state) { [weak self] in
            self?.store.onboarded = true
            self?.onboardingWindow?.close()
            self?.onboardingWindow = nil
        }
        let host = NSHostingController(rootView: view)
        let win = NSWindow(contentViewController: host)
        win.title = "오롯 시작하기"
        win.styleMask = [.titled, .closable]
        win.setContentSize(NSSize(width: 440, height: 340))
        win.center()
        onboardingWindow = win
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    @objc func openLearnedWords() {
        learnedState.reload()
        if let win = learnedWindow {
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        let view = LearnedWordsView(state: learnedState)
        let host = NSHostingController(rootView: view)
        let win = NSWindow(contentViewController: host)
        win.title = "자동 변환 예외 단어"
        win.styleMask = [.titled, .closable, .miniaturizable, .resizable]
        win.setContentSize(NSSize(width: 480, height: 420))
        win.center()
        win.isReleasedWhenClosed = false
        learnedWindow = win
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    @objc func saveDebugSnapshot() {
        if let url = DebugLogger.shared.saveSnapshot() {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        }
    }

    @objc func saveDiag() {
        if let url = EngineBridge.shared.dumpDiagnostics() {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        }
    }
}

struct OrotSettingsView: View {
    @ObservedObject var store: SettingsStore
    let onSaveDiag: () -> Void

    private func binding(_ get: @escaping () -> Bool, _ set: @escaping (Bool) -> Void) -> Binding<Bool> {
        Binding(get: get, set: {
            set($0)
            StatusBarController.shared.rebuildMenu()
        })
    }

    var body: some View {
        Form {
            Section {
                HStack {
                    Text("현재 모드")
                    Spacer()
                    Text(store.isKorean ? "한글 (한)" : "영문 (A)")
                        .font(.system(.body, design: .rounded).weight(.semibold))
                        .foregroundStyle(.secondary)
                }
                HStack {
                    Text("자동 전환 · 오타 모델")
                    Spacer()
                    Text(store.modelLoaded ? "활성 (\(store.modelLabel.isEmpty ? "orot" : store.modelLabel))" : "미로드")
                        .foregroundStyle(store.modelLoaded ? .green : .secondary)
                    Button("교체…") {
                        let panel = NSOpenPanel()
                        panel.title = "오롯 모델(.orot) 선택"
                        panel.canChooseFiles = true
                        panel.canChooseDirectories = false
                        panel.allowsMultipleSelection = false
                        if panel.runModal() == .OK, let url = panel.url {
                            _ = EngineBridge.shared.installHotSwapModel(from: url)
                        }
                    }
                }
                HStack {
                    Text("활성 앱 프로파일")
                    Spacer()
                    Text(store.activeAppName.isEmpty ? store.profileLabel : "\(store.activeAppName) · \(store.profileLabel)")
                        .foregroundStyle(.secondary)
                }
                Picker("메뉴바 아이콘", selection: Binding(
                    get: { store.menuBarStyle },
                    set: {
                        store.menuBarStyle = $0
                        StatusBarController.shared.updateIcon(korean: store.isKorean)
                    }
                )) {
                    Text("글자만 (한 / A)").tag("plain")
                    Text("얇은 테두리").tag("outline")
                    Text("작은 배지").tag("badge")
                }
                Picker("메뉴바 글꼴", selection: Binding(
                    get: { store.menuBarFont },
                    set: {
                        store.menuBarFont = $0
                        StatusBarController.shared.updateIcon(korean: store.isKorean)
                    }
                )) {
                    Text("오롯 직결체 (Orot Direct)").tag("orotDirect")
                    Text("Pretendard").tag("pretendard")
                    Text("나눔명조").tag("nanumMyeongjo")
                    Text("애플명조").tag("appleMyungjo")
                    Text("KoPub돋움").tag("kopub")
                    Text("시스템 기본").tag("system")
                }
            } header: {
                Text("상태")
            }

            Section {
                Toggle("자동 한/영 전환", isOn: binding({ store.autoLangSwitch }, { store.autoLangSwitch = $0 }))
                Toggle("두벌식 오타 교정", isOn: binding({ store.typoCorrection }, { store.typoCorrection = $0 }))
            } header: {
                Text("지능형 입력")
            }

            Section {
                Toggle("₩ 대신 ` 입력", isOn: binding({ store.backtickInKorean }, { store.backtickInKorean = $0 }))
                Toggle("Caps Lock 쌍자음", isOn: binding({ store.capsLockDoubleJamo }, { store.capsLockDoubleJamo = $0 }))
                Toggle("Caps Lock 길게 대소문자", isOn: binding({ store.capsLockLongPress }, { store.capsLockLongPress = $0 }))
                Toggle("ESC 영문 전환 (Vim/IDE용)", isOn: binding({ store.escToEnglish }, { store.escToEnglish = $0 }))
            } header: {
                Text("입력 기능")
            } footer: {
                Text("Caps Lock으로 ABC 전환을 끄고 입력 소스를 오롯으로 고정하면 지연 없이 전환됩니다.")
            }

            Section {
                let sortedApps = Array(store.passthroughBundleIDs).sorted()
                if sortedApps.isEmpty {
                    Text("등록된 앱 없음")
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(sortedApps, id: \.self) { bid in
                        HStack {
                            Text(appDisplayName(for: bid))
                            Spacer()
                            Button {
                                store.passthroughBundleIDs.remove(bid)
                            } label: {
                                Image(systemName: "trash")
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.borderless)
                            .help("목록에서 제거")
                        }
                    }
                }
                Button("앱 추가…") {
                    pickPassthroughApp()
                }
            } header: {
                Text("영문 자동 전환 예외 앱")
            } footer: {
                Text("등록된 앱의 영문 모드에서는 오롯이 한영 자동 전환을 하지 않고 키 입력을 그대로 전달합니다. (터미널·게임·단축키가 많은 앱 권장)")
            }

            Section {
                HStack {
                    Text("자동 변환 예외 단어")
                    Spacer()
                    Text("\(store.learnedWordCount)개")
                        .foregroundStyle(.secondary)
                    Button("관리…") {
                        StatusBarController.shared.openLearnedWords()
                    }
                }
                Toggle("자동 업데이트 확인 (GitHub Releases)", isOn: binding({ store.autoUpdateCheck }, { store.autoUpdateCheck = $0 }))
                HStack {
                    Text(store.availableUpdateTag.isEmpty ? "현재 버전 v\(UpdateChecker.shared.currentAppVersion)" : "새 업데이트 있음: \(store.availableUpdateTag)")
                        .foregroundStyle(store.availableUpdateTag.isEmpty ? Color.primary : Color.orange)
                    Spacer()
                    if !store.availableUpdateTag.isEmpty && store.availableModelURL != nil {
                        Button("모델 교체") { UpdateChecker.shared.applyModelUpdateAndNotify() }
                    }
                    Button("업데이트 확인") { UpdateChecker.shared.check(manual: true) }
                }
                HStack {
                    Text("처음 설정 안내")
                    Spacer()
                    Button("안내 열기") { StatusBarController.shared.openOnboarding() }
                }
                Toggle("상시 디버그 로그 기록 (debug.tsv)", isOn: binding({ store.debugLogEnabled }, { store.debugLogEnabled = $0 }))
                HStack {
                    Text("디버그 스냅샷 (최근 500개 이벤트)")
                    Spacer()
                    Button("debug.tsv 저장") {
                        if let url = DebugLogger.shared.saveSnapshot() {
                            NSWorkspace.shared.activateFileViewerSelecting([url])
                        }
                    }
                }
                HStack {
                    Text("일렉트론/디스코드 깨짐 진단 로그")
                    Spacer()
                    Button("diag.tsv 저장") { onSaveDiag() }
                }
            } header: {
                Text("개인 학습 · 도움말")
            }
        }
        .formStyle(.grouped)
        .frame(width: 460, height: 500)
    }

    private func appDisplayName(for bundleID: String) -> String {
        if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID),
           let bundle = Bundle(url: url),
           let name = (bundle.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String)
                ?? (bundle.object(forInfoDictionaryKey: "CFBundleName") as? String) {
            return "\(name) (\(bundleID))"
        }
        return bundleID
    }

    private func pickPassthroughApp() {
        let panel = NSOpenPanel()
        panel.title = "영문 자동 전환 예외 앱 선택"
        panel.prompt = "추가"
        panel.directoryURL = URL(fileURLWithPath: "/Applications")
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.allowedFileTypes = ["app"]
        if panel.runModal() == .OK, let url = panel.url,
           let bid = Bundle(url: url)?.bundleIdentifier, !bid.isEmpty {
            store.passthroughBundleIDs.insert(bid)
        }
    }
}
