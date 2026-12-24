import ApplicationServices
import Cocoa
import CoreText
import InputMethodKit
import SwiftUI

final class StatusBarController: NSObject {
    static let shared = StatusBarController()

    private var statusItem: NSStatusItem?
    private var settingsWindow: NSWindow?
    private var onboardingWindow: NSWindow?
    private var learnedWindow: NSWindow?
    private var toastPanel: NSPanel?
    private var toastHideWork: DispatchWorkItem?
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
            btn.alphaValue = self.store.manualMode ? 0.45 : 1.0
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

        let langLabel = store.isKorean ? "한글" : "영문"
        let autoLabel = store.manualMode ? "수동" : "자동"
        let modeTitle = "오롯 · \(langLabel) · \(autoLabel)"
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

        let autoMenuTitle = store.manualToggleShortcutLabel.isEmpty
            ? "자동 모드"
            : "자동 모드 (\(store.manualToggleShortcutLabel))"
        menu.addItem(makeToggle(autoMenuTitle, on: !store.manualMode, action: #selector(toggleAutoMode)))
        let autoSwitchItem = makeToggle("자동 한/영 전환", on: store.autoLangSwitch, action: #selector(toggleAutoSwitch))
        autoSwitchItem.isEnabled = !store.manualMode
        menu.addItem(autoSwitchItem)
        let typoItem = makeToggle("두벌식 오타 교정", on: store.typoCorrection, action: #selector(toggleTypo))
        typoItem.isEnabled = !store.manualMode
        menu.addItem(typoItem)

        menu.addItem(.separator())

        menu.addItem(makeToggle("₩ 대신 ` 입력", on: store.backtickInKorean, action: #selector(toggleBacktick)))
        menu.addItem(makeToggle("Caps Lock 쌍자음", on: store.capsLockDoubleJamo, action: #selector(toggleCapsDouble)))
        menu.addItem(makeToggle("Caps Lock 길게 대소문자", on: store.capsLockLongPress, action: #selector(toggleCapsLong)))

        menu.addItem(.separator())

        let settingsItem = NSMenuItem(title: "설정…", action: #selector(openSettings), keyEquivalent: ",")
        settingsItem.target = self
        menu.addItem(settingsItem)

        let learnedItem = NSMenuItem(
            title: "배운 단어… (\(store.learnedWordCount))",
            action: #selector(openLearnedWords),
            keyEquivalent: ""
        )
        learnedItem.target = self
        menu.addItem(learnedItem)

        if !store.availableModelTag.isEmpty {
            let modelUpdateItem = NSMenuItem(
                title: "● 새 모델 적용 (\(store.availableModelTag))",
                action: #selector(applyModelUpdate),
                keyEquivalent: ""
            )
            modelUpdateItem.target = self
            menu.addItem(modelUpdateItem)
        }

        if !store.availableUpdateTag.isEmpty {
            let updateItem = NSMenuItem(
                title: "● 앱 업데이트 있음 (\(store.availableUpdateTag))",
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

    @objc private func applyModelUpdate() {
        UpdateChecker.shared.applyModelUpdateAndNotify()
    }

    @objc private func toggleModeAction() {
        EngineBridge.shared.toggleModeFromMenu()
    }

    @objc private func toggleAutoMode() {
        store.manualMode.toggle()
        updateIcon(korean: store.isKorean)
    }

    private func axCaretRect() -> NSRect? {
        let systemWide = AXUIElementCreateSystemWide()
        var focusedRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(
            systemWide,
            kAXFocusedUIElementAttribute as CFString,
            &focusedRef
        ) == .success, let focused = focusedRef else {
            return nil
        }
        let el = focused as! AXUIElement

        var rangeRef: CFTypeRef?
        guard AXUIElementCopyAttributeValue(
            el,
            kAXSelectedTextRangeAttribute as CFString,
            &rangeRef
        ) == .success, let rangeVal = rangeRef else {
            return nil
        }

        var boundsRef: CFTypeRef?
        guard AXUIElementCopyParameterizedAttributeValue(
            el,
            kAXBoundsForRangeParameterizedAttribute as CFString,
            rangeVal,
            &boundsRef
        ) == .success, let boundsVal = boundsRef,
              CFGetTypeID(boundsVal) == AXValueGetTypeID() else {
            return nil
        }

        var axRect = CGRect.zero
        guard AXValueGetValue(boundsVal as! AXValue, .cgRect, &axRect) else {
            return nil
        }
        guard axRect.height >= 6, axRect.height <= 80,
              !(axRect.origin.x == 0 && axRect.origin.y == 0) else {
            return nil
        }

        // AX 좌표계(주 디스플레이 좌상단 원점) -> AppKit 좌표계(주 디스플레이 좌하단 원점)
        let primaryHeight = NSScreen.screens.first?.frame.height ?? 0
        guard primaryHeight > 0 else { return nil }
        return NSRect(
            x: axRect.origin.x,
            y: primaryHeight - axRect.origin.y - axRect.height,
            width: axRect.width,
            height: axRect.height
        )
    }

    private func caretAnchorRect(for client: IMKTextInput?) -> NSRect? {
        if let ax = axCaretRect() {
            return ax
        }
        // 일렉트론/Chromium은 비조합 시 firstRect가 옛날 캐시 좌표를 반환하는 버그가 있어 fallback 생략
        if store.activeAppProfile == UInt8(OROT_APP_ELECTRON) {
            return nil
        }
        guard let client else { return nil }
        let sel = client.selectedRange()
        guard sel.location != NSNotFound else { return nil }
        var actual = NSRange(location: NSNotFound, length: 0)
        let rect = client.firstRect(
            forCharacterRange: NSRange(location: sel.location, length: 0),
            actualRange: &actual
        )
        guard rect.height >= 6, rect.height <= 80,
              !(rect.origin.x == 0 && rect.origin.y == 0) else {
            return nil
        }
        return rect
    }

    func caretRect(for client: IMKTextInput) -> NSRect {
        caretAnchorRect(for: client) ?? NSRect(origin: NSEvent.mouseLocation, size: .zero)
    }

    func showModeToast(manual: Bool, client: IMKTextInput? = nil) {
        // 입력 포커스가 없거나 유효한 텍스트 커서 좌표를 얻을 수 없으면 캡슐을 띄우지 않는다.
        guard let anchor = caretAnchorRect(for: client) else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.toastHideWork?.cancel()

            let label = manual ? "수동" : "자동"

            let panel: NSPanel
            if let existing = self.toastPanel {
                panel = existing
            } else {
                let p = NSPanel(
                    contentRect: NSRect(x: 0, y: 0, width: 44, height: 22),
                    styleMask: [.borderless, .nonactivatingPanel],
                    backing: .buffered,
                    defer: false
                )
                p.isOpaque = false
                p.backgroundColor = .clear
                p.hasShadow = true
                p.ignoresMouseEvents = true
                p.level = .popUpMenu
                p.collectionBehavior = [.canJoinAllSpaces, .transient, .ignoresCycle]
                self.toastPanel = p
                panel = p
            }

            let content = Text(label)
                .font(.system(size: 11, weight: .semibold, design: .rounded))
                .foregroundStyle(.white)
                .padding(.horizontal, 9)
                .padding(.vertical, 3.5)
                .background(
                    Capsule(style: .continuous)
                        .fill(manual ? Color(nsColor: .systemGray) : Color.accentColor)
                )

            let host = NSHostingView(rootView: content)
            let fit = host.fittingSize
            host.frame = NSRect(origin: .zero, size: fit)
            panel.setContentSize(fit)
            panel.contentView = host

            let screen = NSScreen.screens.first(where: { $0.frame.contains(anchor.origin) })
                ?? NSScreen.main
                ?? NSScreen.screens.first
            var x = anchor.minX
            var y = anchor.minY - fit.height - 6
            if let sf = screen?.visibleFrame {
                if y < sf.minY + 4 {
                    y = anchor.maxY + 6
                }
                x = min(max(x, sf.minX + 4), sf.maxX - fit.width - 4)
                y = min(max(y, sf.minY + 4), sf.maxY - fit.height - 4)
            }
            panel.setFrameOrigin(NSPoint(x: x, y: y))

            panel.alphaValue = 0.0
            panel.orderFrontRegardless()
            NSAnimationContext.runAnimationGroup { ctx in
                ctx.duration = 0.1
                panel.animator().alphaValue = 1.0
            }

            let work = DispatchWorkItem { [weak panel] in
                guard let panel else { return }
                NSAnimationContext.runAnimationGroup({ ctx in
                    ctx.duration = 0.18
                    panel.animator().alphaValue = 0.0
                }, completionHandler: {
                    if panel.alphaValue <= 0.01 {
                        panel.orderOut(nil)
                    }
                })
            }
            self.toastHideWork = work
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.65, execute: work)
        }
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
        win.setContentSize(NSSize(width: 460, height: 380))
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
        win.title = "단어와 상용구"
        win.styleMask = [.titled, .closable, .miniaturizable, .resizable]
        win.setContentSize(NSSize(width: 520, height: 480))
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
                    Text("\(store.isKorean ? "한글 (한)" : "영문 (A)") · \(store.manualMode ? "수동" : "자동")")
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
                HStack {
                    Text("손쉬운 사용 권한")
                    Spacer()
                    let granted = AXIsProcessTrusted()
                    Text(granted ? "허용됨" : "미사용 (선택)")
                        .foregroundStyle(granted ? .green : .secondary)
                    if !granted {
                        Button("설정 열기") {
                            let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
                            _ = AXIsProcessTrustedWithOptions(opts)
                            if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") {
                                NSWorkspace.shared.open(url)
                            }
                        }
                    }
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
                Toggle("자동 모드", isOn: Binding(
                    get: { !store.manualMode },
                    set: {
                        store.manualMode = !$0
                        StatusBarController.shared.updateIcon(korean: store.isKorean)
                    }
                ))
                Picker("자동/수동 전환 단축키", selection: Binding(
                    get: { store.manualToggleShortcut },
                    set: {
                        store.manualToggleShortcut = $0
                        StatusBarController.shared.rebuildMenu()
                    }
                )) {
                    Text("⌘ + 한/영").tag("cmd")
                    Text("⌥ + 한/영").tag("opt")
                    Text("⇧ + 한/영").tag("shift")
                    Text("한/영 키 2연타").tag("doubleTap")
                    Text("사용 안 함").tag("off")
                }
                if store.manualToggleShortcut == "doubleTap" {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text("한/영 키 2연타 인식 속도")
                            Spacer()
                            Text("\(store.langDoubleTapMs) ms")
                                .monospacedDigit()
                                .foregroundStyle(.secondary)
                        }
                        Slider(
                            value: Binding(
                                get: { Double(store.langDoubleTapMs) },
                                set: { store.langDoubleTapMs = Int($0.rounded()) }
                            ),
                            in: 150...600,
                            step: 10
                        )
                        HStack {
                            Text("빠르게 (150ms)").font(.caption2).foregroundStyle(.tertiary)
                            Spacer()
                            Text("느리게 (600ms)").font(.caption2).foregroundStyle(.tertiary)
                        }
                    }
                }
                Toggle("자동 한/영 전환", isOn: binding({ store.autoLangSwitch }, { store.autoLangSwitch = $0 }))
                    .disabled(store.manualMode)
                Toggle("두벌식 오타 교정", isOn: binding({ store.typoCorrection }, { store.typoCorrection = $0 }))
                    .disabled(store.manualMode || store.sebeolsik)
            } header: {
                Text("지능형 입력")
            } footer: {
                Text("수동 모드에서는 자동 전환과 오타 교정이 모두 꺼지고 한/영 전환만 동작합니다.")
            }

            Section {
                Picker("한글 자판", selection: binding({ store.sebeolsik }, { store.sebeolsik = $0 })) {
                    Text("두벌식").tag(false)
                    Text("세벌식 최종").tag(true)
                }
                Toggle("⌥Return으로 한자·기호·이모지·한/영 다시 바꾸기", isOn: binding({ store.candidateKey }, { store.candidateKey = $0 }))
                Toggle("₩ 대신 ` 입력", isOn: binding({ store.backtickInKorean }, { store.backtickInKorean = $0 }))
                Toggle("Caps Lock 쌍자음", isOn: binding({ store.capsLockDoubleJamo }, { store.capsLockDoubleJamo = $0 }))
                    .disabled(store.sebeolsik)
                Toggle("Caps Lock 길게 대소문자", isOn: binding({ store.capsLockLongPress }, { store.capsLockLongPress = $0 }))
                Toggle("ESC 영문 전환 (Vim/IDE용)", isOn: binding({ store.escToEnglish }, { store.escToEnglish = $0 }))
            } header: {
                Text("입력 기능")
            } footer: {
                Text("⌥Return은 조합 중이거나 글자를 선택했을 때만 후보 창을 엽니다. 그 밖에는 앱이 받습니다.\nCaps Lock으로 ABC 전환을 끄고 입력 소스를 오롯으로 고정하면 지연 없이 전환됩니다.")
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
                Toggle("자주 쓰는 말 배우기 (이 Mac에만 저장)", isOn: binding({ store.learnWords }, { store.learnWords = $0 }))
                HStack {
                    Text("단어와 상용구")
                    Spacer()
                    Text("\(store.learnedWordCount)개")
                        .foregroundStyle(.secondary)
                    Button("관리…") {
                        StatusBarController.shared.openLearnedWords()
                    }
                }
                Toggle("자동 모델 업데이트 (재시작 없이 교체)", isOn: binding({ store.autoModelUpdate }, { store.autoModelUpdate = $0 }))
                Toggle("앱 업데이트 자동 확인", isOn: binding({ store.autoUpdateCheck }, { store.autoUpdateCheck = $0 }))
                HStack {
                    Text(store.availableUpdateTag.isEmpty ? "현재 앱 버전 v\(UpdateChecker.shared.currentAppVersion)" : "새 앱 업데이트: \(store.availableUpdateTag)")
                        .foregroundStyle(store.availableUpdateTag.isEmpty ? Color.primary : Color.orange)
                    Spacer()
                    if !store.availableModelTag.isEmpty && store.availableModelURL != nil {
                        Button("모델 교체 (\(store.availableModelTag))") { UpdateChecker.shared.applyModelUpdateAndNotify() }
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
