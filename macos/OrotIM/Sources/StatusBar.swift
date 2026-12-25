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
    private let settingsNav = SettingsNav()
    private var toastPanel: NSPanel?
    private var toastHideWork: DispatchWorkItem?
    private let learnedState = LearnedWordsState()
    private let store = SettingsStore.shared

    private override init() {
        super.init()
    }

    func setup() {
        guard statusItem == nil else { return }

        // 번들 내 OrotSebeol-Serif.ttf를 프로세스 폰트로 등록
        if let url = Bundle.main.url(forResource: "OrotSebeol-Serif", withExtension: "ttf") {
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
                btn.title = ""
                let orot = self.store.menuBarFont == "orotSebeol"
                btn.image = Self.renderGlyph(label, font: self.resolveMenuBarFont(size: orot ? 20 : 15.5, korean: korean))
            }
            btn.alphaValue = self.store.manualMode ? 0.45 : 1.0
            self.rebuildMenu()
        }
    }

    /// 글꼴마다 글자가 줄에서 앉는 높이가 달라, 실제 모양을 재서 가운데에 그린다.
    private static func renderGlyph(_ label: String, font: NSFont) -> NSImage {
        let img = NSImage(size: NSSize(width: 18, height: 18), flipped: false) { rect in
            guard let ctx = NSGraphicsContext.current?.cgContext else { return false }
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: label, attributes: [.font: font]))
            let ink = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
            ctx.textPosition = CGPoint(x: rect.midX - ink.midX, y: rect.midY - ink.midY)
            CTLineDraw(line, ctx)
            return true
        }
        img.isTemplate = true
        img.accessibilityDescription = label
        return img
    }

    private func resolveMenuBarFont(size: CGFloat, korean: Bool) -> NSFont {
        let fallback = NSFont.systemFont(ofSize: size, weight: korean ? .regular : .medium)
        switch store.menuBarFont {
        case "orotSebeol":
            return NSFont(name: "OrotSebeolSerif-Regular", size: size) ?? fallback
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

            let font = NSFont.systemFont(ofSize: label != "A" ? 9.5 : 10.5, weight: .semibold)
            let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.black]
            let s = label as NSString
            let ts = s.size(withAttributes: attrs)
            let pt = NSPoint(
                x: (rect.width - ts.width) / 2.0,
                y: (rect.height - ts.height) / 2.0 + (label != "A" ? 0.3 : 0.0)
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
            let font = NSFont.systemFont(ofSize: label != "A" ? 9.5 : 10.5, weight: .bold)
            let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.black]
            let s = label as NSString
            let ts = s.size(withAttributes: attrs)
            let pt = NSPoint(
                x: (rect.width - ts.width) / 2.0,
                y: (rect.height - ts.height) / 2.0 + (label != "A" ? 0.3 : 0.0)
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

        for language in store.languages {
            let korean = language == .korean
            let item = makeToggle(language.title, on: store.isKorean == korean, action: #selector(selectLanguage(_:)))
            item.representedObject = korean ? OrotModeID.hangul : OrotModeID.roman
            menu.addItem(item)
        }
        menu.addItem(.separator())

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
            title: "단어와 상용구…",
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

    @objc private func selectLanguage(_ item: NSMenuItem) {
        (item.representedObject as? String).map { EngineBridge.shared.setMode($0, client: nil) }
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

    /// 조합 중인 글자의 자리. 앱이 바로 알려 주면 느린 손쉬운 사용 조회를 하지 않는다.
    func compositionRect(for client: IMKTextInput) -> NSRect {
        var rect = NSRect.zero
        _ = client.attributes(forCharacterIndex: 0, lineHeightRectangle: &rect)
        if rect.height >= 6, rect.height <= 80, rect.origin != .zero { return rect }
        return caretAnchorRect(for: client) ?? NSRect(origin: NSEvent.mouseLocation, size: .zero)
    }

    func showModeToast(manual: Bool, client: IMKTextInput? = nil) {
        // 키를 처리하는 동안 커서 위치를 물으면 답을 기다리는 앱과 서로 기다린다.
        DispatchQueue.main.async { [weak self] in
            // 입력 포커스가 없거나 유효한 텍스트 커서 좌표를 얻을 수 없으면 캡슐을 띄우지 않는다.
            guard let self, let anchor = self.caretAnchorRect(for: client) else { return }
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
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(manual ? Theme.ink : Theme.paper)
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
                .background(Capsule().fill(manual ? Theme.sheet : Theme.ink))
                .overlay(Capsule().strokeBorder(Theme.rule))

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
        if settingsWindow == nil {
            let win = makeWindow(OrotSettingsView(store: store, nav: settingsNav, words: learnedState), title: "오롯 설정")
            win.styleMask.formUnion([.miniaturizable, .resizable])
            win.setContentSize(NSSize(width: 780, height: 600))
            win.contentMinSize = NSSize(width: 720, height: 520)
            win.center()
            settingsWindow = win
        }
        present(settingsWindow)
    }

    @objc func openLearnedWords() {
        learnedState.reload()
        settingsNav.page = .words
        openSettings()
    }

    @objc func openOnboarding() {
        if onboardingWindow == nil {
            let win = makeWindow(OnboardingView(state: OnboardingState()) { [weak self] in
                self?.store.onboarded = true
                self?.onboardingWindow?.close()
                self?.onboardingWindow = nil
            }, title: "오롯 시작하기")
            win.setContentSize(NSSize(width: 500, height: 420))
            win.center()
            onboardingWindow = win
        }
        present(onboardingWindow)
    }

    /// 제목줄이 바탕에 스며든 창
    private func makeWindow(_ view: some View, title: String) -> NSWindow {
        let win = NSWindow(contentViewController: NSHostingController(rootView: view))
        win.title = title
        win.styleMask = [.titled, .closable, .fullSizeContentView]
        win.titleVisibility = .hidden
        win.titlebarAppearsTransparent = true
        win.backgroundColor = Theme.window
        win.isReleasedWhenClosed = false
        return win
    }

    private func present(_ win: NSWindow?) {
        win?.makeKeyAndOrderFront(nil)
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
