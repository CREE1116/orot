import ApplicationServices
import Cocoa
import SwiftUI

enum SettingsPage: String, CaseIterable {
    case input = "입력"
    case keys = "키보드"
    case words = "단어장"
    case apps = "예외 앱"
    case general = "일반"

    var icon: String {
        switch self {
        case .input: return "character.cursor.ibeam"
        case .keys: return "keyboard"
        case .words: return "text.book.closed"
        case .apps: return "square.grid.2x2"
        case .general: return "gearshape"
        }
    }
}

final class SettingsNav: ObservableObject {
    var page = SettingsPage.input { didSet { objectWillChange.send() } }
}

struct OrotSettingsView: View {
    @ObservedObject var store: SettingsStore
    @ObservedObject var nav: SettingsNav
    let words: LearnedWordsState

    var body: some View {
        HStack(spacing: 0) {
            sidebar
            Rectangle().fill(Theme.rule).frame(width: 1)
            Group {
                if nav.page == .words {
                    LearnedWordsView(state: words).padding(EdgeInsets(top: 34, leading: 30, bottom: 24, trailing: 30))
                } else {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 22) { page }
                            .padding(EdgeInsets(top: 34, leading: 30, bottom: 30, trailing: 30))
                            .frame(maxWidth: 720, alignment: .leading)
                            .frame(maxWidth: .infinity)
                    }
                    .id(nav.page)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Theme.paper)
        .frame(minWidth: 720, minHeight: 520)
        .ignoresSafeArea()
    }

    // MARK: 왼쪽 목록

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 10) {
                Image(nsImage: NSApp.applicationIconImage).resizable().interpolation(.high).frame(width: 34, height: 34)
                VStack(alignment: .leading, spacing: 1) {
                    Theme.orotText("오롯", 21)
                    Text("v\(UpdateChecker.shared.currentAppVersion)").font(.system(size: 10.5).monospacedDigit()).foregroundStyle(Theme.faint)
                }
            }
            .padding(EdgeInsets(top: 42, leading: 6, bottom: 16, trailing: 6))

            ForEach(SettingsPage.allCases, id: \.self) { p in
                let on = p == nav.page
                Button { nav.page = p } label: {
                    HStack(spacing: 9) {
                        Image(systemName: p.icon).font(.system(size: 12.5)).frame(width: 18)
                        Text(p.rawValue).font(.system(size: 13, weight: on ? .semibold : .regular))
                        Spacer(minLength: 0)
                        if p == .words, store.learnedWordCount > 0 {
                            Text("\(store.learnedWordCount)").font(.system(size: 11).monospacedDigit()).foregroundStyle(Theme.faint)
                        }
                        if p == .general, hasUpdate {
                            Circle().fill(Theme.ribbon).frame(width: 6, height: 6).accessibilityLabel("업데이트 있음")
                        }
                    }
                    .foregroundStyle(on ? Theme.ink : Theme.soft)
                    .padding(.horizontal, 10)
                    .frame(height: 32)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(on ? Theme.wash : .clear))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
            }
            Spacer()
        }
        .padding(.horizontal, 12)
        .frame(width: 184)
        .frame(maxHeight: .infinity)
        .background(Theme.side)
    }

    private var hasUpdate: Bool { !store.availableUpdateTag.isEmpty || !store.availableModelTag.isEmpty }

    @ViewBuilder private var page: some View {
        switch nav.page {
        case .input: inputPage
        case .keys: keysPage
        case .apps: appsPage
        default: generalPage
        }
    }

    // MARK: 입력

    @ViewBuilder private var inputPage: some View {
        HStack(spacing: 18) {
            Text(store.isKorean ? "한" : "A")
                .font(Theme.orot(56))
                .offset(y: Theme.orotDrop(store.isKorean ? "한" : "A", 56))
                .foregroundStyle(Theme.paper)
                .frame(width: 76, height: 76)
                .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Theme.ink))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 6) {
                Theme.orotText(store.isKorean ? "한국어" : "영어", 27)
                Text(status).font(.system(size: 12.5)).foregroundStyle(store.modelLoaded ? Theme.soft : Theme.ribbon)
            }
            Spacer(minLength: 0)
        }
        .padding(18)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Theme.sheet))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Theme.rule))
        .accessibilityElement(children: .combine)

        Card(title: "자동 변환") {
            SwitchRow(title: "자동 모드", isOn: Binding(
                get: { !store.manualMode },
                set: {
                    store.manualMode = !$0
                    StatusBarController.shared.updateIcon(korean: store.isKorean)
                }
            ))
            Rule()
            SwitchRow(title: "자동 한/영 전환", enabled: !store.manualMode && store.languages.count > 1,
                      isOn: binding({ store.autoLangSwitch }, { store.autoLangSwitch = $0 }))
            Rule()
            SwitchRow(title: "두벌식 오타 교정", enabled: !store.manualMode && !store.sebeolsik,
                      isOn: binding({ store.typoCorrection }, { store.typoCorrection = $0 }))
            Rule()
            SwitchRow(title: "자주 쓰는 단어 학습",
                      isOn: binding({ store.learnWords }, { store.learnWords = $0 }))
        }
        Card(title: "자동 모드 전환") {
            Row(title: "단축키") {
                menu([("cmd", "⌘ + 한/영"), ("opt", "⌥ + 한/영"), ("shift", "⇧ + 한/영"), ("doubleTap", "한/영 2연타"), ("off", "사용 안 함")], "단축키", Binding(
                    get: { store.manualToggleShortcut },
                    set: {
                        store.manualToggleShortcut = $0
                        StatusBarController.shared.rebuildMenu()
                    }
                ))
            }
            if store.manualToggleShortcut == "doubleTap" {
                Rule()
                Row(title: "2연타 간격") {
                    Slider(value: Binding(get: { Double(store.langDoubleTapMs) }, set: { store.langDoubleTapMs = Int($0.rounded()) }), in: 150...600)
                        .tint(Theme.ink).frame(width: 170).accessibilityLabel("2연타 간격")
                    Text("\(store.langDoubleTapMs)ms").font(.system(size: 12).monospacedDigit()).foregroundStyle(Theme.soft).frame(width: 46, alignment: .trailing)
                }
            }
        }
    }

    private var status: String {
        guard store.modelLoaded else { return "모델을 불러오지 못함" }
        let mode = store.manualMode ? "수동 모드" : "자동 모드"
        return store.activeAppName.isEmpty ? mode : "\(mode) · \(store.activeAppName)"
    }

    // MARK: 키

    @ViewBuilder private var keysPage: some View {
        PageTitle(title: "키보드")
        Card(title: "언어") { LanguagePane(store: store) }
        Card {
            SwitchRow(title: "Option + Return으로 한자·기호 변환",
                      isOn: binding({ store.candidateKey }, { store.candidateKey = $0 }))
            Rule()
            SwitchRow(title: "₩ 대신 ` 입력", isOn: binding({ store.backtickInKorean }, { store.backtickInKorean = $0 }))
            Rule()
            SwitchRow(title: "ESC로 영문 전환", enabled: store.languages.count > 1,
                      isOn: binding({ store.escToEnglish }, { store.escToEnglish = $0 }))
        }
        Card(title: "Caps Lock") {
            SwitchRow(title: "길게 눌러 대문자 고정", isOn: binding({ store.capsLockLongPress }, { store.capsLockLongPress = $0 }))
            Rule()
            SwitchRow(title: "쌍자음 입력", enabled: !store.sebeolsik,
                      isOn: binding({ store.capsLockDoubleJamo }, { store.capsLockDoubleJamo = $0 }))
            Rule()
            Row(title: "macOS 키보드 설정") { Button("열기") { openKeyboardSettings() }.buttonStyle(InkButton()) }
        }
    }

    // MARK: 앱

    @ViewBuilder private var appsPage: some View {
        HStack(alignment: .bottom) {
            PageTitle(title: "예외 앱")
            Spacer()
            Button("앱 추가…") { pickApp() }.buttonStyle(InkButton(filled: true))
        }
        let ids = store.passthroughBundleIDs.sorted()
        Card {
            if ids.isEmpty {
                Text("없음").font(.system(size: 13)).foregroundStyle(Theme.faint).frame(maxWidth: .infinity).padding(.vertical, 44)
            }
            ForEach(ids, id: \.self) { id in
                if id != ids.first { Rule() }
                let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id)
                let name = url.map { FileManager.default.displayName(atPath: $0.path).replacingOccurrences(of: ".app", with: "") } ?? id
                HStack(spacing: 12) {
                    Image(nsImage: url.map { NSWorkspace.shared.icon(forFile: $0.path) } ?? NSWorkspace.shared.icon(for: .application))
                        .resizable().frame(width: 28, height: 28)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(name).font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.ink)
                        if url != nil { Text(id).font(.system(size: 11)).foregroundStyle(Theme.faint) }
                    }
                    Spacer()
                    RemoveButton(label: "\(name) 제거") { store.passthroughBundleIDs.remove(id) }
                }
                .lineLimit(1)
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
            }
        }
    }

    // MARK: 일반

    @ViewBuilder private var generalPage: some View {
        PageTitle(title: "일반")
        Card(title: "메뉴 막대") {
            Row(title: "모양") {
                menu([("plain", "글자만"), ("outline", "테두리"), ("badge", "배지")], "모양", icon({ store.menuBarStyle }, { store.menuBarStyle = $0 }))
            }
            Rule()
            Row(title: "글꼴") {
                menu([("orotSebeol", "오롯세벌명조"), ("pretendard", "Pretendard"), ("nanumMyeongjo", "나눔명조"), ("appleMyungjo", "애플명조"), ("kopub", "KoPub돋움"), ("system", "시스템")],
                     "글꼴", icon({ store.menuBarFont }, { store.menuBarFont = $0 }))
            }
        }
        Card(title: "업데이트") {
            Row(title: store.availableUpdateTag.isEmpty ? "오롯 v\(UpdateChecker.shared.currentAppVersion)" : "새 버전 \(store.availableUpdateTag)",
                note: store.modelLabel.isEmpty ? nil : "모델 \(store.modelLabel)") {
                if !store.availableModelTag.isEmpty && store.availableModelURL != nil {
                    Button("모델 업데이트") { UpdateChecker.shared.applyModelUpdateAndNotify() }.buttonStyle(InkButton())
                }
                Button(store.availableUpdateTag.isEmpty ? "업데이트 확인" : "설치") { UpdateChecker.shared.check(manual: true) }
                    .buttonStyle(InkButton(filled: !store.availableUpdateTag.isEmpty))
            }
            Rule()
            SwitchRow(title: "업데이트 자동 확인", isOn: binding({ store.autoUpdateCheck }, { store.autoUpdateCheck = $0 }))
            Rule()
            SwitchRow(title: "모델 자동 업데이트", isOn: binding({ store.autoModelUpdate }, { store.autoModelUpdate = $0 }))
        }
        Card(title: "권한과 안내") {
            let granted = AXIsProcessTrusted()
            Row(title: "손쉬운 사용 권한") {
                if granted { Tag(text: "켜짐", color: Theme.good) } else { Button("설정 열기") { openAccessibility() }.buttonStyle(InkButton()) }
            }
            Rule()
            Row(title: "시작 안내") { Button("열기") { StatusBarController.shared.openOnboarding() }.buttonStyle(InkButton()) }
        }
        Card(title: "진단", note: "로그에는 입력한 글자가 포함됩니다.") {
            SwitchRow(title: "디버그 로그 기록", isOn: binding({ store.debugLogEnabled }, { store.debugLogEnabled = $0 }))
            Rule()
            Row(title: "디버그 로그") {
                Button("저장") { StatusBarController.shared.saveDebugSnapshot() }.buttonStyle(InkButton())
            }
            Rule()
            Row(title: "호환성 진단") { Button("저장") { StatusBarController.shared.saveDiag() }.buttonStyle(InkButton()) }
            Rule()
            Row(title: "모델 파일") { Button("변경…") { pickModel() }.buttonStyle(InkButton()) }
        }
    }

    // MARK: 부품

    private func binding(_ get: @escaping () -> Bool, _ set: @escaping (Bool) -> Void) -> Binding<Bool> {
        Binding(get: get, set: {
            set($0)
            StatusBarController.shared.rebuildMenu()
        })
    }

    private func icon(_ get: @escaping () -> String, _ set: @escaping (String) -> Void) -> Binding<String> {
        Binding(get: get, set: {
            set($0)
            StatusBarController.shared.updateIcon(korean: store.isKorean)
        })
    }

    private func menu(_ options: [(String, String)], _ label: String, _ selection: Binding<String>) -> some View {
        Picker(label, selection: selection) {
            ForEach(options, id: \.0) { Text($0.1).tag($0.0) }
        }
        .labelsHidden()
        .fixedSize()
    }

    private func openAccessibility() {
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        _ = AXIsProcessTrustedWithOptions(opts)
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")!)
    }

    private func pickModel() {
        let panel = NSOpenPanel()
        panel.title = "오롯 모델(.orot) 선택"
        if panel.runModal() == .OK, let url = panel.url {
            _ = EngineBridge.shared.installHotSwapModel(from: url)
        }
    }

    private func pickApp() {
        let panel = NSOpenPanel()
        panel.title = "예외 앱 선택"
        panel.prompt = "추가"
        panel.directoryURL = URL(fileURLWithPath: "/Applications")
        panel.allowedContentTypes = [.application]
        if panel.runModal() == .OK, let url = panel.url,
           let bid = Bundle(url: url)?.bundleIdentifier, !bid.isEmpty {
            store.passthroughBundleIDs.insert(bid)
        }
    }
}

func openKeyboardSettings() {
    NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension")!)
}

/// 왼쪽에서 언어팩을 고르면 오른쪽에 그 언어팩의 상태·자판·전용 옵션이 나온다.
struct LanguagePane: View {
    @ObservedObject var store: SettingsStore
    @StateObject private var picked = Picked()

    final class Picked: ObservableObject { @Published var language = Language.korean }

    private var language: Language { store.languages.contains(picked.language) ? picked.language : store.languages[0] }

    var body: some View {
        HStack(spacing: 0) {
            VStack(spacing: 0) {
                VStack(spacing: 2) {
                    ForEach(store.languages, id: \.self, content: row)
                    Spacer(minLength: 0)
                }
                .padding(6)
                Rule()
                HStack(spacing: 0) {
                    Menu {
                        ForEach(Language.allCases.filter { !store.languages.contains($0) }, id: \.self) { new in
                            Button(new.title) {
                                store.languages = Language.allCases.filter { store.languages.contains($0) || $0 == new }
                                picked.language = new
                            }
                        }
                    } label: { Image(systemName: "plus") }
                        .menuStyle(.borderlessButton).menuIndicator(.hidden).frame(width: 30, height: 24)
                        .disabled(store.languages.count == Language.allCases.count)
                        .accessibilityLabel("언어팩 추가")
                    Button {
                        guard store.languages.count > 1 else { return }
                        let target = language
                        let next = store.languages.filter { $0 != target }
                        store.languages = next
                        if let first = next.first { picked.language = first }
                    } label: {
                        Image(systemName: "minus").frame(width: 30, height: 24).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).disabled(store.languages.count < 2).accessibilityLabel("언어팩 제거")
                    Spacer()
                }
                .font(.system(size: 11, weight: .medium)).foregroundStyle(Theme.ink)
                .padding(.horizontal, 4).padding(.vertical, 2)
            }
            .frame(width: 176)
            Rectangle().fill(Theme.rule).frame(width: 1)
            VStack(alignment: .leading, spacing: 6) {
                // 선택된 언어팩 상태 헤더 + .opack 파일 교체 버튼
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 6) {
                            Text(language.packFileName).font(.system(size: 12, weight: .semibold).monospaced()).foregroundStyle(Theme.ink)
                            if let info = store.packInfo(for: language) {
                                Tag(text: info.sizeText.isEmpty ? "로드됨" : info.sizeText, color: Theme.good)
                            } else {
                                Tag(text: "미설치", color: Theme.faint)
                            }
                        }
                        if let info = store.packInfo(for: language) {
                            Text("\(info.version) · \(info.detail)").font(.system(size: 11)).foregroundStyle(Theme.soft)
                        }
                    }
                    Spacer(minLength: 0)
                    Button("팩 교체…") { pickPackFile() }.buttonStyle(InkButton())
                }
                .padding(.horizontal, 6)
                .padding(.top, 2)

                Rule()

                // 자판 선택
                VStack(alignment: .leading, spacing: 1) {
                    ForEach(Array(language.layouts.enumerated()), id: \.offset) { i, name in
                        let on = store.layout(language) == i
                        Button { store.setLayout(language, i) } label: {
                            HStack(spacing: 8) {
                                Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold)).opacity(on ? 1 : 0)
                                Text(name).font(.system(size: 13, weight: on ? .semibold : .regular))
                                Spacer()
                            }
                            .foregroundStyle(Theme.ink).padding(.horizontal, 8).frame(height: 28).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : [])
                    }
                }

                Rule()

                // 언어팩별 전용 옵션
                packOptions(for: language)

                Spacer(minLength: 0)
                if language != .japanese && language != .chinese {
                    KeyFaces(
                        koLayout: language == .korean ? store.koEngineLayout : nil,
                        enLayout: UInt8(store.enLayout)
                    )
                }
            }
            .padding(10)
        }
        .frame(minHeight: 300)
    }

    @ViewBuilder
    private func packOptions(for lang: Language) -> some View {
        switch lang {
        case .korean:
            VStack(spacing: 4) {
                compactSwitch("두벌식 오타 교정", enabled: !store.manualMode && !store.sebeolsik,
                              isOn: Binding(get: { store.typoCorrection }, set: { store.typoCorrection = $0 }))
                compactSwitch("₩ 대신 ` 입력", enabled: true,
                              isOn: Binding(get: { store.backtickInKorean }, set: { store.backtickInKorean = $0 }))
            }
        case .english:
            VStack(spacing: 4) {
                compactSwitch("자동 한/영 전환", enabled: !store.manualMode && store.languages.count > 1,
                              isOn: Binding(get: { store.autoLangSwitch }, set: { store.autoLangSwitch = $0 }))
                compactSwitch("ESC로 영문 전환", enabled: store.languages.count > 1,
                              isOn: Binding(get: { store.escToEnglish }, set: { store.escToEnglish = $0 }))
            }
        case .japanese:
            VStack(alignment: .leading, spacing: 6) {
                compactSwitch("로마자·연속 문장 자동 변환 (Viterbi)", enabled: !store.manualMode,
                              isOn: Binding(get: { store.jaAutoConvert }, set: { store.jaAutoConvert = $0 }))
                compactSwitch("영문+일본어 조사 (APIで / PRを)", enabled: !store.manualMode,
                              isOn: Binding(get: { store.jaEnParticle }, set: { store.jaEnParticle = $0 }))
                Text("조합 중 또는 선택 후 ⌥+Return을 누르면 Mozc 사전에서 한자·가타카나·히라가나 후보를 고를 수 있습니다.")
                    .font(.system(size: 11))
                    .foregroundStyle(Theme.soft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 6)
                    .padding(.top, 2)
            }
        case .chinese:
            VStack(alignment: .leading, spacing: 6) {
                compactSwitch("병음·연속 문장 자동 변환 (Viterbi)", enabled: !store.manualMode,
                              isOn: Binding(get: { store.zhAutoConvert }, set: { store.zhAutoConvert = $0 }))
                Text("조합 중 또는 선택 후 ⌥+Return을 누르면 Rime-Ice 사전에서 간체자 후보를 고를 수 있습니다.")
                    .font(.system(size: 11))
                    .foregroundStyle(Theme.soft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 6)
                    .padding(.top, 2)
            }
        }
    }

    private func compactSwitch(_ title: String, enabled: Bool, isOn: Binding<Bool>) -> some View {
        HStack {
            Text(title).font(.system(size: 12.5)).foregroundStyle(enabled ? Theme.ink : Theme.faint)
            Spacer()
            Toggle(title, isOn: isOn).labelsHidden().toggleStyle(.switch).controlSize(.mini).disabled(!enabled)
        }
        .padding(.horizontal, 6)
        .frame(height: 24)
    }

    private func pickPackFile() {
        let panel = NSOpenPanel()
        panel.title = "언어팩(.opack) 선택"
        panel.prompt = "적용"
        if panel.runModal() == .OK, let url = panel.url {
            _ = EngineBridge.shared.installPack(from: url)
        }
    }

    private func row(_ item: Language) -> some View {
        let on = item == language
        let info = store.packInfo(for: item)
        return Button { picked.language = item } label: {
            HStack(spacing: 10) {
                Text(item.badge).font(.system(size: 12, weight: .semibold))
                    .frame(width: 26, height: 26)
                    .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Theme.wash))
                VStack(alignment: .leading, spacing: 1) {
                    Text(item.title).font(.system(size: 13, weight: .medium))
                    Text(info?.sizeText.isEmpty == false ? "\(item.layouts[store.layout(item)]) · \(info!.sizeText)" : item.layouts[store.layout(item)])
                        .font(.system(size: 10.5)).foregroundStyle(Theme.soft)
                }
                Spacer(minLength: 0)
            }
            .foregroundStyle(Theme.ink)
            .padding(.horizontal, 8).frame(height: 42)
            .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(on ? Theme.wash : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// 자판 그림. `koLayout == nil`이면 영문 자판(`enLayout`)을 그린다.
struct KeyFaces: View {
    let koLayout: UInt8?
    let enLayout: UInt8
    private let rows = ["1234567890-=", "qwertyuiop[]", "asdfghjkl;'", "zxcvbnm,./"]

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            ForEach(Array(rows.enumerated()), id: \.offset) { i, row in
                HStack(spacing: 3) {
                    ForEach(Array(row.utf8), id: \.self) { key in
                        Text(face(key)).font(.system(size: 12)).foregroundStyle(Theme.ink)
                            .frame(width: 23, height: 24)
                            .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(Theme.wash))
                    }
                }
                .padding(.leading, [0, 11, 17, 29][i])
            }
        }
        .frame(maxWidth: .infinity)
        .accessibilityHidden(true)
    }

    private func face(_ key: UInt8) -> String {
        if let koLayout {
            return UnicodeScalar(orot_layout_face(koLayout, key)).map(String.init) ?? ""
        }
        return UnicodeScalar(orot_en_layout_face(enLayout, key)).map(String.init) ?? ""
    }
}

struct RemoveButton: View {
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).foregroundStyle(Theme.faint)
                .frame(width: 24, height: 24).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(label)
        .accessibilityLabel(label)
    }
}
