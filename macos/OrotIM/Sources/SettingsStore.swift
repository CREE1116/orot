import Cocoa
import Combine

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

    var electronOneSyllableSafe: Bool {
        didSet {
            defaults.set(electronOneSyllableSafe, forKey: "opt.electronOneSyllableSafe")
            onMlOptionsChanged?()
            objectWillChange.send()
        }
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
        self.autoLangSwitch = defaults.object(forKey: "opt.autoLangSwitch") as? Bool ?? true
        self.typoCorrection = defaults.object(forKey: "opt.typoCorrection") as? Bool ?? true
        self.electronOneSyllableSafe = defaults.object(forKey: "opt.electronOneSyllableSafe") as? Bool ?? false
        self.menuBarStyle = defaults.string(forKey: "opt.menuBarStyle") ?? "plain"
        if self.menuBarStyle == "jikgyeol" {
            self.menuBarStyle = "plain"
        }
        self.menuBarFont = defaults.string(forKey: "opt.menuBarFont") ?? "orotDirect"
        self.onboarded = defaults.bool(forKey: "onboarded")
        self.autoUpdateCheck = defaults.object(forKey: "opt.autoUpdateCheck") as? Bool ?? true
        self.debugLogEnabled = defaults.object(forKey: "opt.debugLogEnabled") as? Bool ?? false
        self.passthroughBundleIDs = Set(defaults.stringArray(forKey: "opt.passthroughBundleIDs") ?? [])
    }

    var profileLabel: String {
        switch activeAppProfile {
        case UInt8(OROT_APP_ELECTRON): return "일렉트론"
        case UInt8(OROT_APP_TERMINAL): return "터미널"
        default: return "일반"
        }
    }
}
