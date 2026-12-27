import Cocoa
import Combine

/// 쓸 수 있는 언어. 언어마다 독립 `.opack` 팩과 자판·전용 옵션이 있다.
enum Language: String, CaseIterable {
    case korean = "ko", english = "en", japanese = "ja", chinese = "zh"

    var title: String {
        switch self {
        case .korean: return "한국어"
        case .english: return "영어"
        case .japanese: return "일본어"
        case .chinese: return "중국어"
        }
    }
    var badge: String {
        switch self {
        case .korean: return "한"
        case .english: return "A"
        case .japanese: return "あ"
        case .chinese: return "中"
        }
    }
    var layouts: [String] {
        switch self {
        case .korean: return ["두벌식", "세벌식 390", "세벌식 최종"]
        case .english: return ["QWERTY", "Colemak", "Dvorak"]
        case .japanese: return ["로마자 (Romaji)"]
        case .chinese: return ["병음 (Pinyin)"]
        }
    }
    var packFileName: String { "\(rawValue).opack" }
}

struct PackInfo: Identifiable, Equatable {
    let id: String      // "ko", "en", "ja", "zh"
    let version: String
    let detail: String
    let sizeText: String
}

/// 설정 저장소 (`local.orot` UserDefaults) 및 SwiftUI 갱신 모델.
/// 단독 `swiftc` 빌드 호환을 위해 `@State` 대신 `ObservableObject`를 사용한다.
final class SettingsStore: ObservableObject {
    static let shared = SettingsStore()

    private let defaults = UserDefaults(suiteName: "local.orot") ?? .standard

    var isKorean: Bool {
        didSet {
            defaults.set(isKorean, forKey: "imeKorean")
            objectWillChange.send()
        }
    }

    var activeAppName: String = "" {
        didSet {
            if oldValue != activeAppName { objectWillChange.send() }
        }
    }

    var activeAppBundleID: String = "" {
        didSet {
            if oldValue != activeAppBundleID { objectWillChange.send() }
        }
    }

    var passthroughBundleIDs: Set<String> {
        didSet {
            defaults.set(Array(passthroughBundleIDs), forKey: "opt.passthroughBundleIDs")
            objectWillChange.send()
        }
    }

    var isActiveAppPassthrough: Bool {
        !activeAppBundleID.isEmpty && passthroughBundleIDs.contains(activeAppBundleID)
    }

    func toggleActiveAppPassthrough() {
        guard !activeAppBundleID.isEmpty else { return }
        if passthroughBundleIDs.contains(activeAppBundleID) {
            passthroughBundleIDs.remove(activeAppBundleID)
        } else {
            passthroughBundleIDs.insert(activeAppBundleID)
        }
    }

    var activeAppProfile: UInt8 = UInt8(OROT_APP_NORMAL) {
        didSet {
            if oldValue != activeAppProfile { objectWillChange.send() }
        }
    }

    var backtickInKorean: Bool {
        didSet {
            defaults.set(backtickInKorean, forKey: "opt.backtickInKorean")
            objectWillChange.send()
        }
    }

    var capsLockDoubleJamo: Bool {
        didSet {
            defaults.set(capsLockDoubleJamo, forKey: "opt.capsLockDoubleJamo")
            objectWillChange.send()
        }
    }

    var escToEnglish: Bool {
        didSet {
            defaults.set(escToEnglish, forKey: "opt.escToEnglish")
            onEscToEnglishChanged?(escToEnglish)
            objectWillChange.send()
        }
    }

    var capsLockLongPress: Bool {
        didSet {
            defaults.set(capsLockLongPress, forKey: "opt.capsLockLongPress")
            objectWillChange.send()
        }
    }

    var manualMode: Bool {
        didSet {
            defaults.set(manualMode, forKey: "opt.manualMode")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// 자동/수동 전환 단축키: "cmd" (⌘+한/영), "opt" (⌥+한/영), "shift" (⇧+한/영), "doubleTap" (한/영 2연타), "off" (사용 안 함)
    var manualToggleShortcut: String {
        didSet {
            defaults.set(manualToggleShortcut, forKey: "opt.manualToggleShortcut")
            objectWillChange.send()
        }
    }

    var manualToggleShortcutLabel: String {
        switch manualToggleShortcut {
        case "cmd": return "⌘+한/영"
        case "opt": return "⌥+한/영"
        case "shift": return "⇧+한/영"
        case "doubleTap": return "한/영 2연타"
        default: return ""
        }
    }

    /// 한/영 키 2연타(자동↔수동 전환) 인식 시간 간격 (ms, 150~600)
    var langDoubleTapMs: Int {
        didSet {
            defaults.set(langDoubleTapMs, forKey: "opt.langDoubleTapMs")
            objectWillChange.send()
        }
    }

    var autoLangSwitch: Bool {
        didSet {
            defaults.set(autoLangSwitch, forKey: "opt.autoLangSwitch")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    var typoCorrection: Bool {
        didSet {
            defaults.set(typoCorrection, forKey: "opt.typoCorrection")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// 쓰는 언어. 하나뿐이면 한/영 키도 자동 전환도 하지 않는다
    var languages: [Language] {
        didSet {
            defaults.set(languages.map(\.rawValue), forKey: "opt.languages")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    func layout(_ language: Language) -> Int {
        switch language {
        case .korean: return koLayout
        case .english: return enLayout
        default: return 0
        }
    }

    func setLayout(_ language: Language, _ index: Int) {
        switch language {
        case .korean: koLayout = index
        case .english: enLayout = index
        default: break
        }
    }

    /// 한국어 자판 UI 인덱스: 0 두벌식, 1 세벌식 390, 2 세벌식 최종
    var koLayout: Int {
        didSet {
            defaults.set(koLayout, forKey: "opt.koLayout")
            defaults.set(koLayout != 0, forKey: "opt.sebeolsik")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// Rust 엔진 `Layout` 코드 (0 두벌식, 1 세벌식 최종, 2 세벌식 390)
    var koEngineLayout: UInt8 {
        switch koLayout {
        case 1: return 2
        case 2: return 1
        default: return 0
        }
    }

    /// 영문 자판: 0 QWERTY, 1 Colemak, 2 Dvorak
    var enLayout: Int {
        didSet {
            defaults.set(enLayout, forKey: "opt.enLayout")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// 세벌식 계열 사용 여부 (두벌식 오타 교정·쌍자음 비활성화 가드용)
    var sebeolsik: Bool {
        get { koLayout != 0 }
        set { koLayout = newValue ? 2 : 0 }
    }

    /// ⌥Return으로 후보 창(다시 바꾸기·한자·기호·이모지)을 연다
    var candidateKey: Bool {
        didSet {
            defaults.set(candidateKey, forKey: "opt.candidateKey")
            objectWillChange.send()
        }
    }

    var learnWords: Bool {
        didSet {
            defaults.set(learnWords, forKey: "opt.learnWords")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    var electronOneSyllableSafe: Bool {
        didSet {
            defaults.set(electronOneSyllableSafe, forKey: "opt.electronOneSyllableSafe")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// 일본어 팩: 로마자 단어 및 연속 문장(Viterbi) 자동 변환
    var jaAutoConvert: Bool {
        didSet {
            defaults.set(jaAutoConvert, forKey: "opt.jaAutoConvert")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// 일본어 팩: 영문 약어/코드 뒤 일본어 조사 (`APIで`, `PRを`) 자동 변환
    var jaEnParticle: Bool {
        didSet {
            defaults.set(jaEnParticle, forKey: "opt.jaEnParticle")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// 중국어 팩: 병음 단어 및 연속 문장(Viterbi) 자동 변환
    var zhAutoConvert: Bool {
        didSet {
            defaults.set(zhAutoConvert, forKey: "opt.zhAutoConvert")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
    }

    /// 현재 메모리에 매핑된 언어팩(`.opack`) 정보
    var loadedPacks: [PackInfo] = [] {
        didSet {
            if oldValue != loadedPacks { objectWillChange.send() }
        }
    }

    func packInfo(for lang: Language) -> PackInfo? {
        loadedPacks.first { $0.id == lang.rawValue }
    }

    var modelLoaded: Bool = false {
        didSet {
            if oldValue != modelLoaded { objectWillChange.send() }
        }
    }

    var modelLabel: String = "" {
        didSet {
            if oldValue != modelLabel { objectWillChange.send() }
        }
    }

    var modelVersion: String = "" {
        didSet {
            if oldValue != modelVersion { objectWillChange.send() }
        }
    }

    var learnedWordCount: Int = 0 {
        didSet {
            if oldValue != learnedWordCount { objectWillChange.send() }
        }
    }

    var autoUpdateCheck: Bool {
        didSet {
            defaults.set(autoUpdateCheck, forKey: "opt.autoUpdateCheck")
            objectWillChange.send()
        }
    }

    var autoModelUpdate: Bool {
        didSet {
            defaults.set(autoModelUpdate, forKey: "opt.autoModelUpdate")
            objectWillChange.send()
        }
    }

    var debugLogEnabled: Bool {
        didSet {
            defaults.set(debugLogEnabled, forKey: "opt.debugLogEnabled")
            objectWillChange.send()
        }
    }

    var availableUpdateTag: String = "" {
        didSet {
            if oldValue != availableUpdateTag { objectWillChange.send() }
        }
    }

    var availableModelTag: String = "" {
        didSet {
            if oldValue != availableModelTag { objectWillChange.send() }
        }
    }

    var availableUpdateURL: URL?
    var availableModelURL: URL?

    /// 메뉴바 아이콘 스타일: "plain" (글자만), "outline" (얇은 테두리), "badge" (작은 배지)
    var menuBarStyle: String {
        didSet {
            defaults.set(menuBarStyle, forKey: "opt.menuBarStyle")
            objectWillChange.send()
        }
    }

    /// 메뉴바 글꼴: "pretendard", "nanumMyeongjo", "appleMyungjo", "kopub", "system"
    var menuBarFont: String {
        didSet {
            defaults.set(menuBarFont, forKey: "opt.menuBarFont")
            objectWillChange.send()
        }
    }

    var onboarded: Bool {
        didSet {
            defaults.set(onboarded, forKey: "onboarded")
            objectWillChange.send()
        }
    }

    var onEscToEnglishChanged: ((Bool) -> Void)?
    var onMlOptionsChanged: (() -> Void)?

    private init() {
        self.isKorean = defaults.object(forKey: "imeKorean") as? Bool ?? true
        self.backtickInKorean = defaults.object(forKey: "opt.backtickInKorean") as? Bool ?? true
        self.capsLockDoubleJamo = defaults.object(forKey: "opt.capsLockDoubleJamo") as? Bool ?? true
        self.escToEnglish = defaults.object(forKey: "opt.escToEnglish") as? Bool ?? true
        self.capsLockLongPress = defaults.object(forKey: "opt.capsLockLongPress") as? Bool ?? true
        self.manualMode = defaults.object(forKey: "opt.manualMode") as? Bool ?? false
        self.manualToggleShortcut = defaults.string(forKey: "opt.manualToggleShortcut") ?? "cmd"
        let savedDoubleTap = defaults.object(forKey: "opt.langDoubleTapMs") as? Int ?? 320
        self.langDoubleTapMs = min(max(savedDoubleTap, 150), 600)
        self.autoLangSwitch = defaults.object(forKey: "opt.autoLangSwitch") as? Bool ?? true
        self.typoCorrection = defaults.object(forKey: "opt.typoCorrection") as? Bool ?? true
        let languages = (defaults.stringArray(forKey: "opt.languages") ?? []).compactMap(Language.init)
        self.languages = languages.isEmpty ? [.korean, .english] : languages
        if let savedKo = defaults.object(forKey: "opt.koLayout") as? Int {
            self.koLayout = min(max(savedKo, 0), 2)
        } else {
            self.koLayout = defaults.bool(forKey: "opt.sebeolsik") ? 2 : 0
        }
        let savedEn = defaults.object(forKey: "opt.enLayout") as? Int ?? 0
        self.enLayout = min(max(savedEn, 0), 2)
        self.candidateKey = defaults.object(forKey: "opt.candidateKey") as? Bool ?? true
        self.learnWords = defaults.object(forKey: "opt.learnWords") as? Bool ?? true
        self.jaAutoConvert = defaults.object(forKey: "opt.jaAutoConvert") as? Bool ?? true
        self.jaEnParticle = defaults.object(forKey: "opt.jaEnParticle") as? Bool ?? true
        self.zhAutoConvert = defaults.object(forKey: "opt.zhAutoConvert") as? Bool ?? true
        self.electronOneSyllableSafe = defaults.object(forKey: "opt.electronOneSyllableSafe") as? Bool ?? false
        self.menuBarStyle = defaults.string(forKey: "opt.menuBarStyle") ?? "plain"
        if self.menuBarStyle == "jikgyeol" {
            self.menuBarStyle = "plain"
        }
        self.menuBarFont = defaults.string(forKey: "opt.menuBarFont") ?? "orotSebeol"
        if self.menuBarFont == "orotDirect" {
            self.menuBarFont = "orotSebeol"
        }
        self.onboarded = defaults.bool(forKey: "onboarded")
        self.autoUpdateCheck = defaults.object(forKey: "opt.autoUpdateCheck") as? Bool ?? true
        self.autoModelUpdate = defaults.object(forKey: "opt.autoModelUpdate") as? Bool ?? true
        self.debugLogEnabled = defaults.object(forKey: "opt.debugLogEnabled") as? Bool ?? false
        self.passthroughBundleIDs = Set(defaults.stringArray(forKey: "opt.passthroughBundleIDs") ?? [])
    }

    /// 내보내는 파일에 적는 설정. Windows판의 config.ini와 이름이 같다.
    func exportRows() -> String {
        let flags: [(String, Bool)] = [
            ("manual_mode", manualMode), ("auto_switch", autoLangSwitch), ("typo_fix", typoCorrection),
            ("learn_words", learnWords), ("sebeolsik", sebeolsik), ("esc_to_english", escToEnglish),
            ("caps_double", capsLockDoubleJamo),
        ]
        var rows = flags.map { "SET\t\($0.0)\t\($0.1 ? 1 : 0)" }
        rows.append("SET\tlanguages\t\(languages.map(\.rawValue).joined(separator: "|"))")
        rows.append("SET\tdouble_tap_ms\t\(langDoubleTapMs)")
        rows += passthroughBundleIDs.sorted().map { "SET\texcluded_mac\t\($0)" }
        return rows.joined(separator: "\n") + "\n"
    }

    func importRows(_ text: String) {
        for line in text.split(whereSeparator: \.isNewline) {
            let p = line.split(separator: "\t", omittingEmptySubsequences: false).map(String.init)
            guard p.count == 3, p[0] == "SET" else { continue }
            let on = p[2] == "1"
            switch p[1] {
            case "manual_mode": manualMode = on
            case "auto_switch": autoLangSwitch = on
            case "typo_fix": typoCorrection = on
            case "learn_words": learnWords = on
            case "sebeolsik": sebeolsik = on
            case "languages":
                let list = p[2].split(separator: "|").compactMap { Language(rawValue: String($0)) }
                if !list.isEmpty { languages = list }
            case "esc_to_english": escToEnglish = on
            case "caps_double": capsLockDoubleJamo = on
            case "double_tap_ms": if let ms = Int(p[2]) { langDoubleTapMs = min(max(ms, 150), 600) }
            case "excluded_mac": if !p[2].isEmpty { passthroughBundleIDs.insert(p[2]) }
            default: break
            }
        }
    }

    var profileLabel: String {
        switch activeAppProfile {
        case UInt8(OROT_APP_ELECTRON): return "일렉트론"
        case UInt8(OROT_APP_TERMINAL): return "터미널"
        default: return "일반"
        }
    }
}
