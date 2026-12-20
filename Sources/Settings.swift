import SwiftUI
import ServiceManagement

/// 설정 값은 UserDefaults·시스템에 있고, 이 모델은 창을 다시 그리라고 알리기만 함
final class SettingsModel: ObservableObject {
    // @State는 이 SDK에서 매크로라 swiftc 단독 빌드로는 못 써서, 화면 상태도 여기 둠
    var monitor: Any?           // 한영 키 기록 중인 이벤트 모니터
    var soloModifier: UInt16?   // 기록 중 혼자 눌린 수식키
    var step = 0                // 처음 실행 안내 단계
    var poll: Timer?
    func refresh() { objectWillChange.send() }
    func binding<T>(_ get: @escaping () -> T, _ set: @escaping (T) -> Void) -> Binding<T> {
        Binding(get: get, set: { set($0); self.objectWillChange.send() })
    }
}

func appInfo(_ id: String) -> (name: String, icon: NSImage?) {
    guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) else { return (id, nil) }
    return (FileManager.default.displayName(atPath: url.path).replacingOccurrences(of: ".app", with: ""),
            NSWorkspace.shared.icon(forFile: url.path))
}

// MARK: - 한영 키 기록

let keyNames: [UInt16: String] = [
    57: "Caps Lock", 54: "오른쪽 ⌘", 55: "왼쪽 ⌘", 61: "오른쪽 ⌥", 58: "왼쪽 ⌥", 62: "오른쪽 ⌃", 59: "왼쪽 ⌃", 60: "오른쪽 ⇧", 56: "왼쪽 ⇧",
    49: "Space", 36: "Return", 48: "Tab", 51: "Delete", 50: "`",
    105: "F13", 107: "F14", 113: "F15", 106: "F16", 64: "F17", 79: "F18", 90: "F20"]

func keyName(_ code: UInt16, _ event: NSEvent?) -> String {
    keyNames[code] ?? event?.charactersIgnoringModifiers?.uppercased() ?? "키 \(code)"
}

/// "키 추가"를 누르고 원하는 키나 조합을 누르면 기록. 수식키 하나만 눌렀다 떼면 단독 키로 (이디오렉트 방식)
struct HotkeyRecorder: View {
    @ObservedObject var m: SettingsModel
    var body: some View {
        Button(m.monitor == nil ? "키 추가" : "원하는 키나 조합을 누르세요 (Esc 취소)") {
            m.monitor == nil ? start() : stop()
        }
        .onDisappear { stop() }
    }

    private func add(_ hk: SwitchHotkey) {
        if !SwitchHotkey.all.contains(where: { $0.keyCode == hk.keyCode && $0.mods == hk.mods }) { SwitchHotkey.all.append(hk) }
        stop()
    }

    private func start() {
        app.recording = true
        m.soloModifier = nil
        m.monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged]) { e in
            let mods = e.modifierFlags.intersection([.command, .control, .option, .shift])
            if e.type == .keyDown {
                if e.keyCode == 53 && mods.isEmpty { stop(); return nil }
                var label = ""
                if mods.contains(.control) { label += "⌃" }
                if mods.contains(.option) { label += "⌥" }
                if mods.contains(.shift) { label += "⇧" }
                if mods.contains(.command) { label += "⌘" }
                let flags = CGEventFlags(rawValue: UInt64(mods.rawValue)).intersection(SwitchHotkey.modMask)
                add(SwitchHotkey(keyCode: e.keyCode, mods: flags.rawValue, label: label + keyName(e.keyCode, e)))
                return nil
            }
            if e.keyCode == 57 { add(.capsLock); return nil }   // Caps Lock은 누를 때마다 잠금만 바뀌므로 바로 기록
            if mods.count == 1 { m.soloModifier = e.keyCode }
            else if mods.isEmpty, let code = m.soloModifier { add(SwitchHotkey(keyCode: code, mods: 0, label: keyName(code, nil))) }
            else { m.soloModifier = nil }
            return nil
        }
        m.refresh()
    }

    private func stop() {
        if let monitor = m.monitor { NSEvent.removeMonitor(monitor) }
        m.monitor = nil
        if app.recording { app.recording = false }
        m.refresh()
    }
}

extension NSEvent.ModifierFlags {
    var count: Int { [NSEvent.ModifierFlags.command, .control, .option, .shift].filter { contains($0) }.count }
}

struct HotkeyList: View {
    @ObservedObject var m: SettingsModel
    var body: some View {
        ForEach(SwitchHotkey.all, id: \.self) { hk in
            HStack {
                Image(systemName: "keyboard").foregroundStyle(.secondary)
                Text(hk.label).font(.system(.body, design: .rounded).weight(.semibold))
                Spacer()
                Button { SwitchHotkey.all.removeAll { $0 == hk }; app.applySwitchKeys(); m.refresh() } label: {
                    Image(systemName: "xmark.circle.fill")
                }
                .buttonStyle(.borderless).foregroundStyle(.secondary)
            }
        }
        if SwitchHotkey.all.isEmpty { Text("한영 키가 없어요. 키를 추가하세요.").foregroundStyle(.secondary) }
        HotkeyRecorder(m: m)
    }
}

// MARK: - 설정 창

struct SettingsView: View {
    @ObservedObject var m: SettingsModel

    var body: some View {
        Form {
            if app.tap == nil {
                Section {
                    HStack {
                        Text("⚠️ 손쉬운 사용 권한이 필요해요")
                        Spacer()
                        Button("설정 열기") { app.requestAccessibility(); app.openAccessibility() }
                    }
                }
            }
            Section {
                HotkeyList(m: m)
            } header: { Text("한영 키") } footer: {
                Text("누르는 순간 전환되고, 0.5초 넘게 누르면 입력 소스는 그대로 두고 Caps Lock만 켜고 꺼요. 단독 키(Caps Lock, 오른쪽 ⌘ 등)는 원래 기능을 잃어요.")
            }
            Section("기능") {
                ForEach(Opt.allCases, id: \.self) { o in
                    Toggle(o.rawValue, isOn: m.binding({ o.on }) { o.on = $0 })
                }
                Toggle("로그인 시 실행", isOn: m.binding({ SMAppService.mainApp.status == .enabled }) { _ in app.toggleLogin() })
            }
            Section {
                let apps = app.appKorean.sorted { appInfo($0.key).name < appInfo($1.key).name }
                if apps.isEmpty { Text("아직 기억한 앱이 없어요").foregroundStyle(.secondary) }
                ForEach(apps, id: \.key) { id, korean in
                    let info = appInfo(id)
                    HStack {
                        if let icon = info.icon { Image(nsImage: icon).resizable().frame(width: 18, height: 18) }
                        Text(info.name)
                        Spacer()
                        Picker("", selection: m.binding({ korean }) { app.appKorean[id] = $0 }) {
                            Text("한").tag(true)
                            Text("A").tag(false)
                        }
                        .pickerStyle(.segmented).frame(width: 80).labelsHidden()
                        Button { app.appKorean[id] = nil; m.refresh() } label: { Image(systemName: "xmark.circle.fill") }
                            .buttonStyle(.borderless).foregroundStyle(.secondary)
                    }
                }
                if !apps.isEmpty { Button("모두 지우기") { app.appKorean = [:]; m.refresh() } }
            } header: { Text("앱마다 기억한 한/영") } footer: {
                Text("앱으로 돌아가면 그 앱에서 마지막으로 쓰던 한/영으로 바뀌어요.")
            }
            Section {
                let words = app.learned.sorted { $0.key < $1.key }
                if words.isEmpty { Text("아직 배운 말이 없어요").foregroundStyle(.secondary) }
                ForEach(words, id: \.key) { w, c in
                    // 친 그대로 → 바뀌는 것. 한글로 기억한 건 영어 자판 글자 → 한글, 영어로 기억한 건 한글 자모 → 영어
                    let ko = Hangul.toHangul(w)
                    HStack {
                        Text(c[0] >= c[1] ? w : ko).foregroundStyle(.secondary)
                        Image(systemName: c[0] == c[1] ? "arrow.left.arrow.right" : "arrow.right").foregroundStyle(.tertiary)
                        Text(c[0] >= c[1] ? ko : w).bold(c[0] != c[1])
                        Spacer()
                        if c[0] == c[1] { Text("기본 판단").font(.caption).foregroundStyle(.secondary) }
                        Text("\(c[0]):\(c[1])").font(.caption.monospacedDigit()).foregroundStyle(.tertiary)
                            .help("한글로 쓴 횟수 : 영어로 쓴 횟수")
                        Button { app.learned[w] = nil } label: { Image(systemName: "xmark.circle.fill") }
                            .buttonStyle(.borderless).foregroundStyle(.secondary)
                    }
                }
                Button("배운 것 모두 잊기") { app.forgetAll() }
            } header: { Text("배운 말") } footer: {
                Text("키 순서 통계로 판단하고, 평소 치는 말로 계속 배워요. 자동으로 바꾼 걸 그대로 두면 그쪽으로, 바로 ⌫로 되돌리면 반대로 기억해요. 못 알아챘을 땐 단어를 지우고 한영 전환해서 같은 키로 다시 치면 기억해요. 직접 한영 키를 누르고 친 단어는 안 바꿔요. 기록(단어가 아닌 키 3~4개 조각의 횟수, 고친 단어)은 이 맥에만 있어요.")
            }
        }
        .formStyle(.grouped)
        .frame(width: 460, height: 680)
    }
}

// MARK: - 처음 실행 안내

struct OnboardingView: View {
    @ObservedObject var m: SettingsModel
    let onFinish: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Spacer()
                ForEach(0..<3, id: \.self) { i in
                    Capsule().fill(m.step == i ? Color.primary : Color.secondary.opacity(0.3))
                        .frame(width: m.step == i ? 20 : 10, height: 4)
                }
            }
            .animation(.easeOut(duration: 0.2), value: m.step)
            .padding([.horizontal, .top], 24)

            Group {
                switch m.step {
                case 0: intro
                case 1: permission
                default: keys
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .padding(28)

            Divider()
            HStack {
                if m.step > 0 { Button("이전") { m.step -= 1; m.refresh() } } else { Button("나중에") { onFinish() }.buttonStyle(.borderless) }
                Spacer()
                if m.step < 2 { Button("다음") { m.step += 1; m.refresh() }.keyboardShortcut(.defaultAction) }
                else { Button("시작하기") { onFinish() }.keyboardShortcut(.defaultAction) }
            }
            .padding(.horizontal, 24).padding(.vertical, 14)
        }
        .frame(width: 520, height: 460)
        .onAppear { m.poll = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [m] _ in m.refresh() } }
        .onDisappear { m.poll?.invalidate() }
    }

    private func header(_ title: String, _ sub: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.system(size: 22, weight: .bold))
            Text(sub).foregroundStyle(.secondary)
        }
    }

    private func card<C: View>(_ icon: String, @ViewBuilder _ content: () -> C) -> some View {
        HStack(alignment: .top, spacing: 14) {
            Image(systemName: icon).font(.system(size: 15, weight: .medium)).frame(width: 34, height: 34)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(.quaternary))
            VStack(alignment: .leading, spacing: 3) { content() }
            Spacer(minLength: 0)
        }
        .padding(13)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(.background.secondary))
    }

    private var intro: some View {
        VStack(alignment: .leading, spacing: 18) {
            header("한글, 안 씹히게", "gksrmf는 맥 한글 입력의 작은 불편들을 메뉴바에서 조용히 고쳐요.")
            card("bolt") {
                Text("누르는 순간 한영 전환").bold()
                Text("키를 뗄 때까지 기다리지 않아서 빠르게 쳐도 첫 글자가 안 씹혀요.").font(.callout).foregroundStyle(.secondary)
            }
            card("rectangle.on.rectangle") {
                Text("앱마다 마지막 한/영 기억").bold()
                Text("카톡은 한글, 터미널은 영어로 돌아가면 알아서 맞춰요.").font(.callout).foregroundStyle(.secondary)
            }
            card("capslock") {
                Text("Caps Lock 하나로").bold()
                Text("길게 누르면 대문자, 한글에서 Caps Lock을 켜면 ㅃㅉㄸㄲㅆㅒㅖ. 한글에서도 ` 입력.").font(.callout).foregroundStyle(.secondary)
            }
        }
    }

    private var permission: some View {
        VStack(alignment: .leading, spacing: 18) {
            header("권한 하나만 켜 주세요", "다른 앱에서 누른 한영 키를 바로 알아채려면 손쉬운 사용 권한이 필요해요. 입력 내용은 어디에도 저장하거나 보내지 않아요.")
            card("hand.raised") {
                HStack {
                    Text("손쉬운 사용 (필수)").bold()
                    Text(app.tap != nil ? "연결됨" : "필요").font(.caption.bold())
                        .padding(.horizontal, 7).padding(.vertical, 2)
                        .background(Capsule().fill(app.tap != nil ? Color.green.opacity(0.2) : Color.orange.opacity(0.2)))
                }
                Text("시스템 설정 → 개인정보 보호 및 보안 → 손쉬운 사용에서 gksrmf를 켜세요.").font(.callout).foregroundStyle(.secondary)
                if app.tap == nil {
                    Button("손쉬운 사용 열기") { app.requestAccessibility(); app.openAccessibility() }.padding(.top, 4)
                }
            }
            card("lightbulb") {
                Text("Caps Lock 불을 쓰려면").bold()
                Text("키보드 → 입력 소스 편집…에서 \"Caps Lock 키로 ABC 입력 소스 전환\"을 꺼 주세요. 켜져 있으면 불이 안 들어와요.")
                    .font(.callout).foregroundStyle(.secondary)
                Button("키보드 설정 열기") {
                    NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension")!)
                }.padding(.top, 4)
            }
        }
    }

    private var keys: some View {
        VStack(alignment: .leading, spacing: 18) {
            header("한영 키 고르기", "기본은 Caps Lock이에요. 오른쪽 ⌘나 ⇧Space처럼 원하는 키를 눌러 더할 수 있어요.")
            VStack(alignment: .leading, spacing: 10) { HotkeyList(m: m) }
                .padding(13)
                .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(.background.secondary))
                .disabled(app.tap == nil)
            if app.tap == nil { Text("권한을 켜야 키를 기록할 수 있어요.").font(.callout).foregroundStyle(.orange) }
            Toggle("로그인할 때 자동으로 실행", isOn: m.binding({ SMAppService.mainApp.status == .enabled }) { _ in app.toggleLogin() })
        }
    }
}
