import Cocoa
import Carbon
import IOKit.hid
import IOKit.hidsystem
import ServiceManagement
import SwiftUI

// 전환 원리는 gksdud(docs/tricks.md)를 참고: 한영 키를 F19로 매핑하고, "이전 입력 소스 선택" 단축키를 F19로 맞춘 뒤,
// 키를 누르는 순간 F19 누름·뗌을 HID 단계에 바로 보내 키를 뗄 때까지 기다리지 않고 전환한다.

let marker: Int64 = 0x676B_726D   // 우리가 만든 이벤트 표시 ("gkrm"). 탭이 그냥 통과시킴
let replayMarker: Int64 = 0x676B_7270   // 모아 뒀다 다시 보내는 사용자 키 ("gkrp"). 단어 추적 등은 하되 다시 모으지 않음
let f19: CGKeyCode = 80
let defaults = UserDefaults.standard

enum Opt: String, CaseIterable {
    case autoKorean = "잘못 친 한/영 자동 변환 (바로 ⌫면 되돌림)"
    case escEnglish = "ESC 누르면 영어로"
    case wonBackquote = "한글에서 ₩ 대신 ` (⌥₩는 ₩)"
    case capsDouble = "한글 + Caps Lock은 쌍자음·쌍모음 (ㅃㅉㄸㄲㅆㅒㅖ)"
    case appMemory = "앱마다 마지막 한/영 기억"
    var on: Bool {
        get { defaults.object(forKey: rawValue) as? Bool ?? true }
        nonmutating set { defaults.set(newValue, forKey: rawValue) }
    }
}

/// 사용자가 기록한 한영 키. mods가 0이면 단독 키(Caps Lock, 오른쪽 ⌘ 등), 아니면 조합(⇧Space 등).
struct SwitchHotkey: Codable, Hashable {
    var keyCode: UInt16
    var mods: UInt64   // CGEventFlags의 ⌘⌃⌥⇧ 부분
    var label: String

    static let capsLock = SwitchHotkey(keyCode: 57, mods: 0, label: "Caps Lock")
    static let modMask: CGEventFlags = [.maskCommand, .maskControl, .maskAlternate, .maskShift]

    /// 단독으로 눌렀을 때 HID 단계에서 F19로 바꿀 수 있는 키 (가상 키코드 → HID usage). 수식키는 keyDown이 없어서 이렇게만 받을 수 있음
    static let hidUsage: [UInt16: Int] = [57: 0x39, 54: 0xE7, 55: 0xE3, 61: 0xE6, 58: 0xE2, 62: 0xE4, 59: 0xE0, 60: 0xE5, 56: 0xE1,
                                          105: 0x68, 107: 0x69, 113: 0x6A, 106: 0x6B, 64: 0x6C, 79: 0x6D, 90: 0x6F]
    var usage: Int? { mods == 0 ? Self.hidUsage[keyCode].map { 0x7_0000_0000 | $0 } : nil }

    static var all: [SwitchHotkey] {
        get { (defaults.data(forKey: "switchHotkeys")).flatMap { try? JSONDecoder().decode([SwitchHotkey].self, from: $0) } ?? [.capsLock] }
        set { defaults.set(try? JSONEncoder().encode(newValue), forKey: "switchHotkeys") }
    }
}

@discardableResult
func run(_ path: String, _ args: [String]) -> Int32 {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: path)
    p.arguments = args
    guard (try? p.run()) != nil else { return -1 }
    p.waitUntilExit()
    return p.terminationStatus
}

// MARK: - 시스템 설정 (켤 때 적용, 끌 때 원래대로)

let hid = IOHIDEventSystemClientCreateSimpleClient(kCFAllocatorDefault)
let f19Usage = 0x7_0000_006E
let srcKey = "HIDKeyboardModifierMappingSrc", dstKey = "HIDKeyboardModifierMappingDst"

/// 키보드마다 주어진 키(HID usage)들→F19 매핑만 남긴다. 다른 매핑은 그대로 두고, 이미 그 상태면 쓰지 않음
/// (쓸 때마다 macOS가 메뉴바에 설정 변경 알림을 띄움).
func mapSwitchKeys(_ want: Set<Int>) {
    let keyboards = (IOHIDEventSystemClientCopyServices(hid) as? [IOHIDServiceClient] ?? [])
        .filter { IOHIDServiceClientConformsTo($0, UInt32(kHIDPage_GenericDesktop), UInt32(kHIDUsage_GD_Keyboard)) != 0 }
    for kb in keyboards {
        let current = IOHIDServiceClientCopyProperty(kb, "UserKeyMapping" as CFString) as? [[String: Any]] ?? []
        let ours = Set(current.filter { $0[dstKey] as? Int == f19Usage }.compactMap { $0[srcKey] as? Int })
        guard ours != want else { continue }
        // shortcut: 고른 키에 사용자가 시스템 설정에서 건 다른 매핑은 덮어쓰고, 끌 때 되살리지 않음. 그런 사용자가 생기면 저장해 뒀다 복원할 것
        var next = current.filter { $0[dstKey] as? Int != f19Usage && !want.contains($0[srcKey] as? Int ?? 0) }
        next += want.map { [srcKey: $0, dstKey: f19Usage] }
        IOHIDServiceClientSetProperty(kb, "UserKeyMapping" as CFString, next as CFArray)
    }
}

let hotkeyDomain = "com.apple.symbolichotkeys" as CFString
let hotkeysKey = "AppleSymbolicHotKeys" as CFString

func setSwitchHotkey(_ on: Bool) {
    var all = CFPreferencesCopyAppValue(hotkeysKey, hotkeyDomain) as? [String: Any] ?? [:]
    let current = all["60"] as? [String: Any]
    let isOurs = ((current?["value"] as? [String: Any])?["parameters"] as? [Int])?.dropFirst().first == Int(f19)
    guard on != isOurs else { return }   // 이미 원하는 상태면 쓰지 않음
    if on {
        defaults.set(current ?? [:], forKey: "originalHotkey60")   // 60 = 이전 입력 소스 선택
        all["60"] = ["enabled": true, "value": ["parameters": [65535, Int(f19), 0x800000], "type": "standard"]]
    } else {
        let saved = defaults.dictionary(forKey: "originalHotkey60") ?? [:]
        all["60"] = saved.isEmpty ? nil : saved
    }
    CFPreferencesSetAppValue(hotkeysKey, all as CFDictionary, hotkeyDomain)
    CFPreferencesAppSynchronize(hotkeyDomain)
    run("/System/Library/PrivateFrameworks/SystemAdministration.framework/Resources/activateSettings", ["-u"])
}

// MARK: - 입력 상태

func isKorean() -> Bool {
    let src = TISCopyCurrentKeyboardInputSource().takeRetainedValue()
    guard let p = TISGetInputSourceProperty(src, kTISPropertyInputSourceLanguages) else { return false }
    let langs = Unmanaged<CFArray>.fromOpaque(p).takeUnretainedValue() as? [String] ?? []
    return langs.first == "ko"
}

/// Caps Lock 잠금 상태를 읽거나(set: nil) 바꾼다. 합성한 Caps Lock 키 이벤트로는 잠금이 안 바뀌어서 직접 설정.
/// CGEventSource.flagsState는 다음 이벤트가 올 때까지 옛 값일 수 있어서 쓰지 않음.
@discardableResult
func capsLock(set on: Bool? = nil) -> Bool {
    let svc = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(kIOHIDSystemClass))
    defer { IOObjectRelease(svc) }
    var conn: io_connect_t = 0
    guard IOServiceOpen(svc, mach_task_self_, UInt32(kIOHIDParamConnectType), &conn) == KERN_SUCCESS else { return false }
    defer { IOServiceClose(conn) }
    if let on { IOHIDSetModifierLockState(conn, Int32(kIOHIDCapsLockState), on); return on }
    var state = false
    IOHIDGetModifierLockState(conn, Int32(kIOHIDCapsLockState), &state)
    return state
}

/// mark: false면 우리 탭을 다시 거침 (사용자가 친 것처럼 단어 추적·쌍자음 등이 적용됨)
func post(_ key: CGKeyCode, flags: CGEventFlags, mark: Bool = true) {
    for down in [true, false] {
        guard let e = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: down) else { continue }
        e.flags = flags
        e.setIntegerValueField(.eventSourceUserData, value: mark ? marker : replayMarker)
        e.post(tap: .cghidEventTap)
    }
}

/// 한영 전환 한 번. 단축키 판정에 F-키 표시(SecondaryFn)가 필요함.
func switchInput() { post(f19, flags: .maskSecondaryFn) }

// MARK: - 이벤트 탭

func tapCallback(proxy: CGEventTapProxy, type: CGEventType, event: CGEvent, refcon: UnsafeMutableRawPointer?) -> Unmanaged<CGEvent>? {
    let pass = Unmanaged.passUnretained(event)
    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
        if let t = app.tap { CGEvent.tapEnable(tap: t, enable: true) }
        return pass
    }
    if event.getIntegerValueField(.eventSourceUserData) == marker { return pass }
    if type == .leftMouseDown || type == .rightMouseDown { app.endWord(); return pass }   // 커서가 옮겨졌을 수 있음
    let code = CGKeyCode(event.getIntegerValueField(.keyboardEventKeycode))
    let repeated = event.getIntegerValueField(.keyboardEventAutorepeat) != 0

    if app.recording { return pass }   // 설정 창에서 한영 키를 기록하는 중: 원래 키를 그대로 보냄
    // 단독 한영 키는 HID 단계에서 F19로 바뀌어 옴
    if code == f19 && app.tap != nil && !SwitchHotkey.all.isEmpty {
        if type == .keyDown && !repeated { app.switchDown() }
        if type == .keyUp { app.switchUp() }
        return nil
    }
    // 조합 한영 키(⇧Space 등)는 여기서 잡음. 뗄 때는 누를 때 잡은 키만 따짐
    if type == .keyDown, SwitchHotkey.all.contains(where: { $0.usage == nil && $0.keyCode == code
        && $0.mods == event.flags.intersection(SwitchHotkey.modMask).rawValue }) {
        if !repeated { app.comboDown = code; app.switchDown() }
        return nil
    }
    if type == .keyUp && app.comboDown == code { app.comboDown = nil; app.switchUp(); return nil }
    // 자동 변환 중(지우기·입력 소스 바꾸기·다시 치기): 누른 키를 모아 뒀다가 끝난 뒤 순서대로 보냄.
    // 떼는 이벤트는 그대로 보냄: 막으면 빠르게 칠 때 먼저 눌린 키가 눌린 채로 남아 악센트 선택 막대가 뜸
    if type == .keyDown && event.getIntegerValueField(.eventSourceUserData) != replayMarker {
        let flags = event.flags
        if app.queued != nil { app.queued?.append((code, flags)); return nil }
        if app.sending { app.send { post(code, flags: flags, mark: false) }; return nil }
    }
    // 한글 + Caps Lock: Shift를 더해 ㅃㅉㄸㄲㅆㅒㅖ로 고정 (맥 한글 입력기는 Caps Lock을 무시함). q w e r t o p만 Shift로 글자가 바뀜
    if Opt.capsDouble.on && [12, 13, 14, 15, 17, 31, 35].contains(code) && app.korean && event.flags.contains(.maskAlphaShift)
        && event.flags.isDisjoint(with: [.maskCommand, .maskControl, .maskAlternate]) {
        event.flags.insert(.maskShift)
    }
    // 한글 두벌식은 ⌥₩가 `라서 ₩ 키의 ⌥를 뒤집어 ₩와 `를 맞바꿈 (gksdud 방식). 뗄 때도 누를 때 판단을 따름
    if code == 50 && Opt.wonBackquote.on {
        if type == .keyDown && !repeated {
            app.swapGrave = app.korean && event.flags.isDisjoint(with: [.maskShift, .maskCommand, .maskControl, .maskSecondaryFn])
        }
        if app.swapGrave {
            if event.flags.contains(.maskAlternate) { event.flags.remove(CGEventFlags(rawValue: CGEventFlags.maskAlternate.rawValue | 0x60)) }
            else { event.flags.insert(CGEventFlags(rawValue: CGEventFlags.maskAlternate.rawValue | 0x40)) }   // 0x40: 오른쪽 ⌥
            if type == .keyUp { app.swapGrave = false }
        }
    }
    if type == .keyDown && Opt.autoKorean.on && app.autoKey(event, code) { return nil }
    // ESC는 그대로 앱에 보냄 (vim 등)
    if type == .keyDown && !repeated && code == 53 && Opt.escEnglish.on && app.korean
        && event.flags.isDisjoint(with: [.maskCommand, .maskControl, .maskAlternate, .maskShift]) { switchInput() }
    return pass
}

// MARK: - 앱

final class App: NSObject, NSApplicationDelegate, NSMenuDelegate {
    var tap: CFMachPort?
    let item = NSStatusBar.system.statusItem(withLength: 24)   // 고정 폭: "한"/"A" 바뀔 때 메뉴바가 밀리지 않게
    var longPress: DispatchWorkItem?
    var korean = false   // 입력 소스 변경 알림 때 갱신. 키마다 TIS를 부르지 않으려고
    var swapGrave = false   // 지금 누른 ₩ 키를 `로 바꾸는 중
    var capsTarget: (korean: Bool, caps: Bool)?   // 길게 누르기: 이 입력 소스로 돌아오면 Caps Lock을 이 값으로
    var recording = false { didSet { applySwitchKeys() } }   // 한영 키 기록 중이면 매핑을 풀어 원래 키를 받음
    var comboDown: UInt16?
    let settings = SettingsModel()
    var settingsWindow: NSWindow?

    func applicationDidFinishLaunching(_ n: Notification) {
        let menu = NSMenu()
        menu.delegate = self
        item.menu = menu
        updateIcon()
        DistributedNotificationCenter.default().addObserver(self, selector: #selector(updateIcon),
            name: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String), object: nil)
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(appActivated(_:)),
            name: NSWorkspace.didActivateApplicationNotification, object: nil)

        applySwitchKeys()
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(applySwitchKeys),
            name: NSWorkspace.didWakeNotification, object: nil)
        // shortcut: 새로 꽂은 키보드에도 매핑이 걸리도록 10초마다 확인(빠졌을 때만 씀). 장치 연결 알림으로 바꿀 수 있음
        Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in
            if self?.tap != nil, self?.recording == false { mapSwitchKeys(Set(SwitchHotkey.all.compactMap(\.usage))) }
        }

        loadModel()
        if defaults.bool(forKey: "onboarded") { requestAccessibility() } else { openOnboarding() }
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] t in
            if self?.startTap() == true { t.invalidate(); self?.applySwitchKeys(); self?.settings.refresh() }
        }
    }

    func applicationWillTerminate(_ n: Notification) {
        savePersonal()
        mapSwitchKeys([])
        setSwitchHotkey(false)
    }

    func startTap() -> Bool {
        guard tap == nil else { return true }
        let mask = (1 << CGEventType.keyDown.rawValue) | (1 << CGEventType.keyUp.rawValue)
            | (1 << CGEventType.leftMouseDown.rawValue) | (1 << CGEventType.rightMouseDown.rawValue)
        guard let t = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap,
                                        eventsOfInterest: CGEventMask(mask), callback: tapCallback, userInfo: nil) else { return false }
        CFRunLoopAddSource(CFRunLoopGetMain(), CFMachPortCreateRunLoopSource(nil, t, 0), .commonModes)
        tap = t
        return true
    }

    @objc func applySwitchKeys() {
        // 권한이 없으면 F19를 받아 줄 탭이 없으니 키를 빼앗지 않음
        let keys = tap != nil && !recording ? SwitchHotkey.all : []
        mapSwitchKeys(Set(keys.compactMap(\.usage)))
        setSwitchHotkey(!keys.isEmpty)
    }

    // 누르면 바로 전환, 0.5초 넘게 누르고 있으면 원래 입력 소스로 돌아와 Caps Lock만 토글
    func switchDown() {
        userSwitched = true
        let wasKorean = isKorean()
        let capsWas = capsLock()
        switchInput()
        longPress?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            if isKorean() == wasKorean { capsLock(set: !capsWas); return }
            // 되돌리는 전환이 끝난 뒤(입력 소스 변경 알림, updateIcon) 설정해야 전환에 묻히지 않음
            self.capsTarget = (wasKorean, !capsWas)
            switchInput()
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { self.capsTarget = nil }   // 알림이 안 오면 포기
        }
        longPress = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: work)
    }
    func switchUp() { longPress?.cancel(); longPress = nil }

    // MARK: 잘못 친 한/영 자동 변환과 학습
    // 단어는 입력 소스와 상관없이 눌린 키 자리(영문 자판 글자)로 기록함. 같은 키 순서가 한글·영어 두 해석을 가짐.
    // 판단은 키 n-gram 모델(KeyModel): 기본 모델 + 평소 입력·고친 것으로 쌓은 개인 모델

    /// carry: 같이 바꾼 앞 단어. shown: 바꿔 넣은 글자 (끝 스페이스 빼고)
    struct Conversion {
        var keys: String; var toKorean: Bool; var carry: String?; var shown: String
        var words: [String] { (carry.map { [$0] } ?? []) + [keys] }
        var typed: String { words.joined(separator: " ") }   // 원래 친 키 순서
    }

    var model = KeyModel(), personal = KeyModel(), unsaved = 0
    var word = ""                       // 지금 치는 단어의 키
    var converted: Conversion?          // 단어 끝에서 방금 바꾼 것. 바로 ⌫면 되돌림
    var prev = "", prevLeft = 0         // 바꾸지 않고 넘어간 앞 단어의 키, 그걸 다 지우려면 남은 ⌫ 수
    var retype: String?                 // 단어를 다 지웠음. 같은 키를 다시 치면 지금 입력 소스가 맞았다는 뜻
    var erasing: String?                // 지우기 시작할 때의 단어
    var prevKorean: Bool?               // 앞 단어 언어 (문맥). 줄바꿈·클릭·앱 전환에서 잊음
    var userSwitched = false            // 이 단어 전에 직접 한영 키를 누름: 의도했을 수 있어 아주 확실할 때만 바꿈
    var toTeach: (keys: String, korean: Bool)?   // 앞 단어. 다음 단어까지 안 고치고 넘어가면 그때 배움 (잘못 친 걸 배우지 않게)
    var pending: (korean: Bool, run: () -> Void)?
    var queued: [(CGKeyCode, CGEventFlags)]?

    static let personalURL = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("gksrmf/personal.tsv")
    // 기본 모델에서 흔한 단어 하나가 약 10. KeyModel.beta(30)보다 적게 쌓인 조각은 거의 안 믿음
    static let passiveWeight = 3.0, fixWeight = 30.0

    func loadModel() {
        if let u = Bundle.main.url(forResource: "keymodel", withExtension: "tsv"), let t = try? String(contentsOf: u, encoding: .utf8) {
            model = KeyModel(tsv: t)
        }
        if let t = try? String(contentsOf: Self.personalURL, encoding: .utf8) { personal = KeyModel(tsv: t); model.merge(personal) }
    }
    func teach(_ keys: String, korean k: Bool, weight: Double) {
        model.add(keys, korean: k, weight: weight)
        personal.add(keys, korean: k, weight: weight)
        unsaved += 1
        if unsaved >= 20 { savePersonal() }
    }
    func savePersonal() {
        guard unsaved > 0 else { return }
        try? FileManager.default.createDirectory(at: Self.personalURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? personal.tsv().write(to: Self.personalURL, atomically: true, encoding: .utf8)
        unsaved = 0
    }
    func forgetAll() {
        learned = [:]
        personal = KeyModel(); unsaved = 0
        try? FileManager.default.removeItem(at: Self.personalURL)
        loadModel()
    }

    /// 키 순서별 [한글로 쓴 횟수, 영어로 쓴 횟수]. 고치거나 자동 변환을 받아들인 단어만 (설정 창 "배운 말")
    var learned: [String: [Int]] {
        get { defaults.dictionary(forKey: "learnedWords") as? [String: [Int]] ?? [:] }
        set { defaults.set(newValue, forKey: "learnedWords"); settings.refresh() }
    }
    func learn(_ keys: String, korean k: Bool, weight: Int = 1) {
        var c = learned[keys] ?? [0, 0]
        c[k ? 0 : 1] += weight
        learned[keys] = c
    }

    static let letterKeys: [CGKeyCode: Character] = [0: "a", 11: "b", 8: "c", 2: "d", 14: "e", 3: "f", 5: "g", 4: "h", 34: "i",
        38: "j", 40: "k", 37: "l", 46: "m", 45: "n", 31: "o", 35: "p", 12: "q", 15: "r", 1: "s", 17: "t", 32: "u", 9: "v",
        13: "w", 7: "x", 16: "y", 6: "z"]
    static let keyCodes = Dictionary(uniqueKeysWithValues: letterKeys.map { ($1, $0) })
    func postKeys(_ keys: String, mark: Bool) {
        for ch in keys {
            guard let k = ch == " " ? 49 : Self.keyCodes[Character(ch.lowercased())] else { continue }
            send { post(k, flags: ch.isUppercase ? .maskShift : [], mark: mark) }
        }
    }
    func erase(_ n: Int) { for _ in 0..<n { send { post(51, flags: []) } } }

    // 우리가 보내는 키는 차례대로 조금씩 띄워 보냄: Electron 앱 등은 몰아 보내면 일부를 놓침 (⌫가 덜 먹어 글자가 남음)
    var outbox: [(gap: Double, run: () -> Void)] = []
    var sending = false
    func send(gap: Double = 0.006, _ run: @escaping () -> Void) {
        outbox.append((gap, run))
        if !sending { pump() }
    }
    func pump() {
        guard !outbox.isEmpty else { sending = false; return }
        sending = true
        let next = outbox.removeFirst()
        next.run()
        DispatchQueue.main.asyncAfter(deadline: .now() + next.gap) { [weak self] in self?.pump() }
    }

    /// 화면에 보이는 글자 수 (한글은 조합된 글자 단위)
    func shownCount(_ keys: String, korean k: Bool) -> Int { k ? Hangul.toHangul(keys).count : keys.count }

    func accept() {
        if let c = converted {   // 되돌리지 않음 = 맞게 바꿈
            for w in c.words { learn(w, korean: c.toKorean); teach(w, korean: c.toKorean, weight: Self.passiveWeight) }
        }
        converted = nil
    }

    func commitTeach() {
        if let t = toTeach { teach(t.keys, korean: t.korean, weight: Self.passiveWeight) }
        toTeach = nil
    }

    func endWord() {
        accept()
        commitTeach()
        word = ""; prev = ""; prevLeft = 0; retype = nil; erasing = nil; prevKorean = nil; userSwitched = false
    }

    /// 입력 소스를 바꾼 뒤 실행. 그동안 친 키는 모아 뒀다가 run 뒤에 보냄
    func whenInput(korean k: Bool, _ run: @escaping () -> Void) {
        if queued == nil { queued = [] }
        let finish = { [weak self] in run(); self?.flushQueue() }
        if korean == k { finish(); return }
        pending = (k, finish)
        send { switchInput() }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in   // 알림이 안 오면 포기하고 모은 키는 보냄
            guard let self, self.pending != nil else { return }; self.pending = nil; self.flushQueue()
        }
    }
    func flushQueue() {
        let q = queued ?? []
        queued = nil
        for (c, f) in q { send { post(c, flags: f, mark: false) } }
    }

    /// 자동 변환이 키를 가져가면 true
    func autoKey(_ e: CGEvent, _ code: CGKeyCode) -> Bool {
        if !e.flags.isDisjoint(with: [.maskCommand, .maskControl, .maskAlternate]) { endWord(); return false }
        if code == 51 {   // ⌫
            if let c = converted { converted = nil; undo(c); return true }
            if !word.isEmpty {
                if erasing == nil { erasing = word }
                word.removeLast()
                if word.isEmpty { retype = erasing; erasing = nil }
            }
            else if prevLeft > 0 { toTeach = nil; prevLeft -= 1; if prevLeft == 0 { retype = prev; prev = "" } }
            return false
        }
        accept()
        if code == 49 {   // 스페이스: 단어 끝
            let w = word, fixed = retype == w, manual = userSwitched
            word = ""; erasing = nil; retype = nil; userSwitched = false
            guard !w.isEmpty else { return false }
            let ctx = prevKorean
            prevKorean = korean
            if fixed && w.count >= 2 {   // 지우고 같은 키를 다시 침: 가장 확실한 정답 (한 키는 오타 수정이라 안 믿음)
                learn(w, korean: korean, weight: 2); teach(w, korean: korean, weight: Self.fixWeight)
            } else if let to = AutoKorean.decide(w, korean: korean, score: model.score(w, end: true),
                                                 learned: learned[w], prevKorean: ctx, manual: manual, end: true) {
                prevKorean = to
                let carry = carryPrev(to: to, manual: manual)
                if carry != nil { toTeach = nil }
                commitTeach()
                prev = ""; prevLeft = 0   // 바꾼 단어는 다시 같이 바꿀 앞 단어가 아님 (⌫ 되돌리기는 converted로)
                if to { toKorean(w, carry: carry); return true }
                // 스페이스는 그대로 보내 조합 중인 글자를 확정시킨 뒤 지움 (조합 중엔 ⌫가 자모 단위라)
                DispatchQueue.main.async { self.toEnglish(w, carry: carry) }
                return false
            } else {
                commitTeach()
                toTeach = (w, korean)   // 평소 입력: 지금 입력 소스가 맞다고 봄
            }
            prev = w; prevLeft = shownCount(w, korean: korean) + 1
            return false
        }
        // 영어에서 Caps Lock으로 친 대문자는 의도한 것이라 보지 않음
        if let k = Self.letterKeys[code], korean || !e.flags.contains(.maskAlphaShift) {
            let next = word + String(e.flags.contains(.maskShift) ? Character(k.uppercased()) : k)
            if !korean && retype == nil && !learnedEnglish(next),
               AutoKorean.decide(next, korean: false, score: model.score(next, end: false), prevKorean: prevKorean,
                                 manual: userSwitched, end: false) == true {
                toKoreanMid(next)
                return true
            }
            word = next
            erasing = nil
        } else if code == 36 || code == 76 || code == 48 { endWord() }   // 줄바꿈·탭: 문맥도 끊음
        else { let ctx = prevKorean; endWord(); prevKorean = ctx }      // 문장부호·숫자: 단어만 끊음
        return false
    }

    /// 영어로 쓰겠다고 고친 적 있는 단어가 이렇게 시작하나 (단어 중간 변환을 막음)
    func learnedEnglish(_ prefix: String) -> Bool {
        let p = prefix.lowercased()
        return learned.contains { $0.value[1] > $0.value[0] && $0.key.lowercased().hasPrefix(p) }
    }

    /// 단어 중간: 친 영어를 지우고 한글로 바꾼 뒤 같은 키를 다시 눌러 입력기가 조합하게 함 (이어 치는 글자도 자연스럽게 붙음)
    func toKoreanMid(_ keys: String) {
        let n = word.count
        word = ""   // 다시 누르는 키가 탭을 거치며 다시 쌓임
        erase(n)
        whenInput(korean: true) { [weak self] in self?.postKeys(keys, mark: false) }
    }

    // 바꾼 글자는 문자열 이벤트가 아니라 실제 키를 눌렀다 떼서 넣음:
    // 문자열 이벤트는 메모 등에서 키를 누르고 있는 걸로 보여 악센트 선택 막대(ô ö ò)가 뜨고 입력이 막힘

    /// 뒷문맥: 이 단어를 바꿀 때, 같은 입력 소스로 이어 친 바로 앞 단어가 애매하면 같이 바꿈.
    /// 한영 키를 안 누르고 이어 쳤으니 이 단어가 잘못된 입력 소스였다면 앞 단어도 그랬을 가능성이 큼 ("so help" → 내 help)
    func carryPrev(to: Bool, manual: Bool) -> String? {
        guard !manual, !prev.isEmpty, prevLeft == shownCount(prev, korean: korean) + 1 else { return nil }
        let p = prev
        return AutoKorean.decide(p, korean: korean, score: model.score(p, end: true), learned: learned[p],
                                 prevKorean: to, end: true) == to ? p : nil
    }

    /// 단어 끝: 영어로 친 것을 지우고, 한글로 바꾼 뒤 같은 키 + 스페이스
    func toKorean(_ keys: String, carry: String? = nil) {
        let c = Conversion(keys: keys, toKorean: true, carry: carry, shown: "")
        let shown = c.words.map { Hangul.toHangul($0) }.joined(separator: " ")
        converted = Conversion(keys: keys, toKorean: true, carry: carry, shown: shown)
        erase(c.typed.count)   // 이 단어의 스페이스는 막았으니 그건 안 지움
        whenInput(korean: true) { [weak self] in self?.postKeys(c.typed + " ", mark: true) }
    }

    /// 한글로 확정된 것과 스페이스를 지우고, 영어로 바꾼 뒤 같은 키 + 스페이스
    func toEnglish(_ keys: String, carry: String? = nil) {
        let c = Conversion(keys: keys, toKorean: false, carry: carry, shown: "")
        converted = Conversion(keys: keys, toKorean: false, carry: carry, shown: c.typed)
        let n = c.words.reduce(0) { $0 + shownCount($1, korean: true) + 1 }
        send(gap: 0.05) {}   // 방금 보낸 스페이스로 앱이 한글 조합을 끝낼 틈 (조합 중엔 ⌫가 자모 단위)
        erase(n)
        whenInput(korean: false) { [weak self] in self?.postKeys(c.typed + " ", mark: true) }
    }

    /// 바꾼 것과 스페이스를 지우고 원래대로. 강하게 기억함
    func undo(_ c: Conversion) {
        for w in c.words { learn(w, korean: !c.toKorean, weight: 2); teach(w, korean: !c.toKorean, weight: Self.fixWeight) }
        erase(c.shown.count + 1)
        whenInput(korean: !c.toKorean) { [weak self] in self?.postKeys(c.typed, mark: true) }
    }

    // MARK: 앱마다 마지막 한/영

    var appKorean: [String: Bool] {
        get { defaults.dictionary(forKey: "appKorean") as? [String: Bool] ?? [:] }
        set { defaults.set(newValue, forKey: "appKorean") }
    }

    @objc func appActivated(_ n: Notification) {
        endWord()
        guard Opt.appMemory.on, tap != nil,
              let id = (n.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?.bundleIdentifier,
              id != Bundle.main.bundleIdentifier else { return }
        if let want = appKorean[id] { if want != korean { switchInput() } }
        else { appKorean[id] = korean; settings.refresh() }   // 처음 본 앱은 지금 상태로 시작
    }

    @objc func updateIcon() {
        korean = isKorean()
        item.button?.title = korean ? "한" : "A"
        if let t = capsTarget, t.korean == korean { capsTarget = nil; capsLock(set: t.caps) }
        // shortcut: 앱이 새 입력 소스를 반영할 때까지 0.1초 고정 대기. 되돌린 글자가 안 나오는 앱이 있으면 늘리거나 확인 방법을 찾을 것
        if let p = pending, p.korean == korean { pending = nil; DispatchQueue.main.asyncAfter(deadline: .now() + 0.1, execute: p.run) }
        // shortcut: 전환 알림이 앱 전환 직후에 오면 직전 앱에 기록될 수 있음. 잘못 기억하는 일이 잦으면 앱별로 전환 시각을 비교할 것
        if Opt.appMemory.on, let id = NSWorkspace.shared.frontmostApplication?.bundleIdentifier, id != Bundle.main.bundleIdentifier {
            appKorean[id] = korean
            settings.refresh()
        }
    }

    // MARK: 메뉴

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        if tap == nil {
            menu.addItem(withTitle: "⚠️ 손쉬운 사용 권한이 필요해요", action: #selector(openAccessibility), keyEquivalent: "").target = self
            menu.addItem(.separator())
        }
        for (i, opt) in Opt.allCases.enumerated() {
            let mi = menu.addItem(withTitle: opt.rawValue, action: #selector(toggle(_:)), keyEquivalent: "")
            mi.target = self
            mi.tag = i
            mi.state = opt.on ? .on : .off
        }
        let login = menu.addItem(withTitle: "로그인 시 실행", action: #selector(toggleLogin), keyEquivalent: "")
        login.target = self
        login.state = SMAppService.mainApp.status == .enabled ? .on : .off
        menu.addItem(.separator())
        menu.addItem(withTitle: "설정…", action: #selector(openSettings), keyEquivalent: ",").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "gksrmf 종료", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    }

    func requestAccessibility() {
        AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary)
    }

    var onboardingWindow: NSWindow?
    func openOnboarding() {
        let w = NSWindow(contentViewController: NSHostingController(rootView: OnboardingView(m: settings) { [weak self] in
            defaults.set(true, forKey: "onboarded")
            self?.onboardingWindow?.close()
            self?.onboardingWindow = nil
        }))
        w.title = "gksrmf 시작하기"
        w.styleMask.remove(.resizable)
        w.center()
        onboardingWindow = w
        NSApp.activate(ignoringOtherApps: true)
        w.makeKeyAndOrderFront(nil)
    }

    @objc func openSettings() {
        if settingsWindow == nil {
            let w = NSWindow(contentViewController: NSHostingController(rootView: SettingsView(m: settings)))
            w.title = "gksrmf 설정"
            w.isReleasedWhenClosed = false
            w.center()
            settingsWindow = w
        }
        settings.refresh()
        NSApp.activate(ignoringOtherApps: true)
        settingsWindow?.makeKeyAndOrderFront(nil)
    }

    @objc func toggle(_ sender: NSMenuItem) { Opt.allCases[sender.tag].on.toggle(); settings.refresh() }

    @objc func toggleLogin() {
        let svc = SMAppService.mainApp
        do { if svc.status == .enabled { try svc.unregister() } else { try svc.register() } }
        catch { let a = NSAlert(error: error); NSApp.activate(ignoringOtherApps: true); a.runModal() }
        settings.refresh()
    }

    @objc func openAccessibility() {
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")!)
    }
}

// SIGTERM(로그아웃, kill)에도 설정을 원래대로 돌려놓음
signal(SIGTERM, SIG_IGN)
let sigterm = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
sigterm.setEventHandler { NSApp.terminate(nil) }
sigterm.resume()

let app = App()
NSApplication.shared.delegate = app
NSApplication.shared.setActivationPolicy(.accessory)
NSApplication.shared.run()
