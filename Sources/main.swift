import Cocoa
import Carbon
import IOKit.hid
import IOKit.hidsystem
import ServiceManagement
import SwiftUI

// 전환 원리는 gksdud(docs/tricks.md)를 참고: 한영 키를 F19로 매핑하고, "이전 입력 소스 선택" 단축키를 F19로 맞춘 뒤,
// 키를 누르는 순간 F19 누름·뗌을 HID 단계에 바로 보내 키를 뗄 때까지 기다리지 않고 전환한다.

let marker: Int64 = 0x676B_726D   // 우리가 만든 이벤트 표시 ("gkrm")
let f19: CGKeyCode = 80
let defaults = UserDefaults.standard

enum Opt: String, CaseIterable {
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

func post(_ key: CGKeyCode, flags: CGEventFlags) {
    for down in [true, false] {
        guard let e = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: down) else { continue }
        e.flags = flags
        e.setIntegerValueField(.eventSourceUserData, value: marker)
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

        if defaults.bool(forKey: "onboarded") { requestAccessibility() } else { openOnboarding() }
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] t in
            if self?.startTap() == true { t.invalidate(); self?.applySwitchKeys(); self?.settings.refresh() }
        }
    }

    func applicationWillTerminate(_ n: Notification) {
        mapSwitchKeys([])
        setSwitchHotkey(false)
    }

    func startTap() -> Bool {
        guard tap == nil else { return true }
        let mask = (1 << CGEventType.keyDown.rawValue) | (1 << CGEventType.keyUp.rawValue)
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

    // MARK: 앱마다 마지막 한/영

    var appKorean: [String: Bool] {
        get { defaults.dictionary(forKey: "appKorean") as? [String: Bool] ?? [:] }
        set { defaults.set(newValue, forKey: "appKorean") }
    }

    @objc func appActivated(_ n: Notification) {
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
