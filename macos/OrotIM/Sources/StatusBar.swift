import Cocoa
import SwiftUI

final class StatusBarController: NSObject {
    static let shared = StatusBarController()

    private var statusItem: NSStatusItem?
    private var settingsWindow: NSWindow?
    private var onboardingWindow: NSWindow?
    private let store = SettingsStore.shared

    private override init() {
        super.init()
    }

    func setup() {
        guard statusItem == nil else { return }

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
            case "jikgyeol":
                btn.title = ""
                btn.image = self.renderJikgyeolGlyph(korean: korean)
            case "outline":
                btn.title = ""
                btn.image = self.renderOutlineBadge(label)
            case "badge":
                btn.title = ""
                btn.image = self.renderFilledBadge(label)
            default:
                btn.image = nil
                let font = self.resolveMenuBarFont(size: 15.5, korean: korean)
                btn.attributedTitle = NSAttributedString(
                    string: label,
                    attributes: [
                        .font: font,
                        .baselineOffset: korean ? -0.5 : -0.2,
                    ]
                )
            }
            self.rebuildMenu()
        }
    }

    private func resolveMenuBarFont(size: CGFloat, korean: Bool) -> NSFont {
        let fallback = NSFont.systemFont(ofSize: size, weight: korean ? .regular : .medium)
        switch store.menuBarFont {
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

    /// 직결식(탈네모틀·빨랫줄) 감성의 벡터 '한' / 'A' 메뉴바 아이콘
    private func renderJikgyeolGlyph(korean: Bool) -> NSImage {
        let size = NSSize(width: 17, height: 17)
        let img = NSImage(size: size, flipped: false) { _ in
            NSColor.black.setStroke()
            let stroke: CGFloat = 1.45
            if korean {
                // 윗선(빨랫줄) 기준 ㅎ + ㅏ, 아래로 살짝 내려온 ㄴ
                let p = NSBezierPath()
                p.lineWidth = stroke
                p.lineCapStyle = .round
                p.lineJoinStyle = .round
                // ㅎ 위 점
                p.move(to: NSPoint(x: 4.5, y: 14.5))
                p.line(to: NSPoint(x: 7.2, y: 14.5))
                // ㅎ 가로획
                p.move(to: NSPoint(x: 2.3, y: 12.2))
                p.line(to: NSPoint(x: 9.4, y: 12.2))
                p.stroke()
                // ㅎ 동그라미
                let circle = NSBezierPath(ovalIn: NSRect(x: 3.7, y: 6.4, width: 4.3, height: 4.3))
                circle.lineWidth = stroke
                circle.stroke()
                // ㅏ 세로·가로
                let v = NSBezierPath()
                v.lineWidth = stroke
                v.lineCapStyle = .round
                v.move(to: NSPoint(x: 11.8, y: 14.5))
                v.line(to: NSPoint(x: 11.8, y: 5.8))
                v.move(to: NSPoint(x: 11.8, y: 10.4))
                v.line(to: NSPoint(x: 14.5, y: 10.4))
                v.stroke()
                // ㄴ 받침 (탈네모틀 리듬)
                let n = NSBezierPath()
                n.lineWidth = stroke
                n.lineCapStyle = .round
                n.lineJoinStyle = .round
                n.move(to: NSPoint(x: 5.8, y: 4.6))
                n.line(to: NSPoint(x: 5.8, y: 2.0))
                n.line(to: NSPoint(x: 14.2, y: 2.0))
                n.stroke()
            } else {
                // 타자기 슬랩 감성 'A'
                let a = NSBezierPath()
                a.lineWidth = stroke
                a.lineCapStyle = .round
                a.lineJoinStyle = .round
                a.move(to: NSPoint(x: 3.4, y: 2.4))
                a.line(to: NSPoint(x: 8.5, y: 14.6))
                a.line(to: NSPoint(x: 13.6, y: 2.4))
                a.move(to: NSPoint(x: 5.2, y: 6.3))
                a.line(to: NSPoint(x: 11.8, y: 6.3))
                // 타자기 세리프 발
                a.move(to: NSPoint(x: 2.2, y: 2.4))
                a.line(to: NSPoint(x: 4.8, y: 2.4))
                a.move(to: NSPoint(x: 12.2, y: 2.4))
                a.line(to: NSPoint(x: 14.8, y: 2.4))
                a.stroke()
            }
            return true
        }
        img.isTemplate = true
        return img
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

        let modeTitle = store.isKorean ? "오롯 — 한글 (클릭해 영문으로)" : "오롯 — 영문 (클릭해 한글로)"
        let toggleModeItem = NSMenuItem(title: modeTitle, action: #selector(toggleModeAction), keyEquivalent: "")
        toggleModeItem.target = self
        menu.addItem(toggleModeItem)

        if !store.activeAppName.isEmpty {
            let appItem = NSMenuItem(
                title: "현재 앱: \(store.activeAppName) (\(store.profileLabel))",
                action: nil,
                keyEquivalent: ""
            )
            appItem.isEnabled = false
            menu.addItem(appItem)
        }

        menu.addItem(.separator())

        menu.addItem(makeToggle("한글에서 ₩ 대신 ` 입력", on: store.backtickInKorean, action: #selector(toggleBacktick)))
        menu.addItem(makeToggle("Caps Lock으로 쌍자음·쌍모음", on: store.capsLockDoubleJamo, action: #selector(toggleCapsDouble)))
        menu.addItem(makeToggle("ESC 누르면 영문 전환", on: store.escToEnglish, action: #selector(toggleEsc)))
        menu.addItem(makeToggle("Caps Lock 길게 눌러 대소문자", on: store.capsLockLongPress, action: #selector(toggleCapsLong)))

        menu.addItem(.separator())

        let settingsItem = NSMenuItem(title: "오롯 설정…", action: #selector(openSettings), keyEquivalent: ",")
        settingsItem.target = self
        menu.addItem(settingsItem)

        let onboardingItem = NSMenuItem(title: "처음 설정 안내…", action: #selector(openOnboarding), keyEquivalent: "")
        onboardingItem.target = self
        menu.addItem(onboardingItem)

        let diagItem = NSMenuItem(title: "진단 로그 저장 (diag.tsv)", action: #selector(saveDiag), keyEquivalent: "")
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

    @objc private func toggleModeAction() {
        EngineBridge.shared.toggleModeFromMenu()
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
                    Text("직결식 벡터 (한 / A)").tag("jikgyeol")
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
                Toggle("한글에서 ₩ 대신 ` 입력", isOn: binding({ store.backtickInKorean }, { store.backtickInKorean = $0 }))
                Toggle("Caps Lock으로 쌍자음·쌍모음", isOn: binding({ store.capsLockDoubleJamo }, { store.capsLockDoubleJamo = $0 }))
                Toggle("ESC 누르면 영문 전환", isOn: binding({ store.escToEnglish }, { store.escToEnglish = $0 }))
                Toggle("Caps Lock 길게(0.5초) 눌러 대소문자", isOn: binding({ store.capsLockLongPress }, { store.capsLockLongPress = $0 }))
            } header: {
                Text("입력 기능")
            } footer: {
                Text("시스템 설정 → 키보드 → 입력 소스에서 'Caps Lock 키로 ABC 입력 소스 전환'을 끄고, 입력 소스를 오롯 하나로 고정해 쓰면 전환 지연이 사라집니다.")
            }

            Section {
                HStack {
                    Text("처음 설정 안내")
                    Spacer()
                    Button("안내 열기") { StatusBarController.shared.openOnboarding() }
                }
                HStack {
                    Text("일렉트론/디스코드 깨짐 진단 로그")
                    Spacer()
                    Button("diag.tsv 저장") { onSaveDiag() }
                }
            } header: {
                Text("도움말 · 진단")
            }
        }
        .formStyle(.grouped)
        .frame(width: 440, height: 420)
    }
}
