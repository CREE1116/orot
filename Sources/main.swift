import Cocoa
import Carbon
import IOKit.hid
import IOKit.hidsystem
import ServiceManagement

// 전환 원리는 gksdud(docs/tricks.md)를 참고: Caps Lock을 F19로 매핑하고, "이전 입력 소스 선택" 단축키를 F19로 맞춘 뒤,
// 키를 누르는 순간 F19 누름·뗌을 HID 단계에 바로 보내 키를 뗄 때까지 기다리지 않고 전환한다.

let marker: Int64 = 0x676B_726D   // 우리가 만든 이벤트 표시 ("gkrm")
let f19: CGKeyCode = 80
let defaults = UserDefaults.standard

enum Opt: String, CaseIterable {
    case capsSwitch = "Caps Lock 한영 전환 (길게 누르면 대문자)"
    case escEnglish = "ESC 누르면 영어로"
    case convert = "⌃⌥K: 선택한 글자 한↔영 변환"
    case wonBackquote = "한글에서 ₩ 대신 ` (⌥₩는 ₩)"
    case appEnglish = "앱별 자동 영어 (터미널 등)"
    case hideInputMenu = "macOS 입력 메뉴 아이콘 숨기기"
    case folderNFC = "다운로드·데스크탑 파일 이름 NFC로"
    var on: Bool {
        get { defaults.object(forKey: rawValue) as? Bool ?? true }
        nonmutating set { defaults.set(newValue, forKey: rawValue) }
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
let capsUsage = 0x7_0000_0039, f19Usage = 0x7_0000_006E   // HID 페이지 7 (키보드)

/// 키보드마다 Caps Lock→F19 매핑을 넣거나 뺀다. 다른 매핑은 그대로 두고, 이미 원하는 상태면 쓰지 않음
/// (쓸 때마다 macOS가 메뉴바에 설정 변경 알림을 띄움).
func mapCapsToF19(_ on: Bool) {
    let keyboards = (IOHIDEventSystemClientCopyServices(hid) as? [IOHIDServiceClient] ?? [])
        .filter { IOHIDServiceClientConformsTo($0, UInt32(kHIDPage_GenericDesktop), UInt32(kHIDUsage_GD_Keyboard)) != 0 }
    for kb in keyboards {
        let current = IOHIDServiceClientCopyProperty(kb, "UserKeyMapping" as CFString) as? [[String: Any]] ?? []
        let isOurs = { (m: [String: Any]) in
            m["HIDKeyboardModifierMappingSrc"] as? Int == capsUsage && m["HIDKeyboardModifierMappingDst"] as? Int == f19Usage }
        guard current.contains(where: isOurs) != on else { continue }
        // shortcut: 켤 때 사용자가 시스템 설정에서 Caps Lock에 건 다른 매핑은 덮어쓰고, 끌 때 되살리지 않음. 그런 사용자가 생기면 저장해 뒀다 복원할 것
        var next = current.filter { $0["HIDKeyboardModifierMappingSrc"] as? Int != capsUsage }
        if on { next.append(["HIDKeyboardModifierMappingSrc": capsUsage, "HIDKeyboardModifierMappingDst": f19Usage]) }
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

    if code == f19 && Opt.capsSwitch.on {
        if type == .keyDown && !repeated { app.capsDown() }
        if type == .keyUp { app.capsUp() }
        return nil
    }
    // 한글 + Caps Lock: Shift를 더해 ㅃㅉㄸㄲㅆㅒㅖ로 고정 (맥 한글 입력기는 Caps Lock을 무시함). q w e r t o p만 Shift로 글자가 바뀜
    if [12, 13, 14, 15, 17, 31, 35].contains(code) && app.korean && event.flags.contains(.maskAlphaShift)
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
    guard type == .keyDown, !repeated else { return pass }
    let mods = event.flags.intersection([.maskCommand, .maskControl, .maskAlternate, .maskShift])
    if code == 53 && mods.isEmpty && Opt.escEnglish.on && isKorean() { switchInput() }   // ESC는 그대로 앱에 보냄
    if code == 40 && mods == [.maskControl, .maskAlternate] && Opt.convert.on {           // ⌃⌥K
        DispatchQueue.main.async { app.convertSelection() }
        return nil
    }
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
    var watchers: [DispatchSourceFileSystemObject] = []
    var pendingScan: [String: DispatchWorkItem] = [:]

    func applicationDidFinishLaunching(_ n: Notification) {
        let menu = NSMenu()
        menu.delegate = self
        item.menu = menu
        updateIcon()
        DistributedNotificationCenter.default().addObserver(self, selector: #selector(updateIcon),
            name: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String), object: nil)

        applyCapsSwitch()
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(applyCapsSwitch),
            name: NSWorkspace.didWakeNotification, object: nil)
        // shortcut: 새로 꽂은 키보드에도 매핑이 걸리도록 10초마다 확인(빠졌을 때만 씀). 장치 연결 알림으로 바꿀 수 있음
        Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in
            if Opt.capsSwitch.on, self?.tap != nil { mapCapsToF19(true) }
        }

        AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary)
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] t in
            if self?.startTap() == true { t.invalidate(); self?.applyCapsSwitch() }
        }
        applyFolderWatch()
        applyInputMenu()
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(appActivated(_:)),
            name: NSWorkspace.didActivateApplicationNotification, object: nil)
    }

    func applicationWillTerminate(_ n: Notification) {
        mapCapsToF19(false)
        setSwitchHotkey(false)
        setInputMenuHidden(false)
    }

    // MARK: 앱별 자동 영어

    var englishApps: Set<String> {
        get { Set(defaults.stringArray(forKey: "englishApps") ?? [
            "com.apple.Terminal", "com.googlecode.iterm2", "com.mitchellh.ghostty", "dev.warp.Warp-Stable", "net.kovidgoyal.kitty", "io.alacritty"]) }
        set { defaults.set(Array(newValue).sorted(), forKey: "englishApps") }
    }

    @objc func appActivated(_ n: Notification) {
        guard Opt.appEnglish.on, tap != nil, korean,
              let id = (n.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?.bundleIdentifier,
              englishApps.contains(id) else { return }
        switchInput()
    }

    @objc func toggleEnglishApp(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String else { return }
        if englishApps.contains(id) { englishApps.remove(id) } else { englishApps.insert(id) }
    }

    // MARK: macOS 입력 메뉴 아이콘

    func applyInputMenu() { setInputMenuHidden(Opt.hideInputMenu.on) }

    /// 원래 보이던 경우에만 숨기고, 우리가 숨긴 것만 되살림
    func setInputMenuHidden(_ hide: Bool) {
        let domain = "com.apple.TextInputMenu" as CFString, key = "visible" as CFString
        let visible = CFPreferencesCopyAppValue(key, domain) as? Bool ?? true
        if hide { guard visible else { return } }   // 이미 숨겨져 있으면 손대지 않음
        else { guard !visible, defaults.bool(forKey: "hidInputMenu") else { return } }
        CFPreferencesSetAppValue(key, (!hide) as CFBoolean, domain)
        CFPreferencesAppSynchronize(domain)
        defaults.set(hide, forKey: "hidInputMenu")
        run("/usr/bin/killall", ["TextInputMenuAgent"])   // 다시 뜨면서 설정을 읽음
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

    @objc func applyCapsSwitch() {
        // 권한이 없으면 F19를 받아 줄 탭이 없으니 Caps Lock을 빼앗지 않음
        let on = Opt.capsSwitch.on && tap != nil
        mapCapsToF19(on)
        setSwitchHotkey(on)
    }

    // 누르면 바로 전환, 0.5초 넘게 누르고 있으면 원래 입력 소스로 돌아와 Caps Lock만 토글
    func capsDown() {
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
    func capsUp() { longPress?.cancel(); longPress = nil }

    func convertSelection() {
        let pb = NSPasteboard.general
        let saved = pb.string(forType: .string)
        let before = pb.changeCount
        post(8, flags: .maskCommand)   // ⌘C
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
            guard pb.changeCount != before, let text = pb.string(forType: .string), !text.isEmpty else { NSSound.beep(); return }
            let out = Hangul.toggle(text)
            pb.clearContents()
            pb.setString(out, forType: .string)
            post(9, flags: .maskCommand)   // ⌘V
            if Hangul.isHangul(out) != isKorean() { switchInput() }   // 바꾼 언어로 이어서 칠 수 있게
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
                // shortcut: 원래 클립보드는 글자만 되살림(이미지 등은 사라짐)
                pb.clearContents()
                if let saved { pb.setString(saved, forType: .string) }
            }
        }
    }

    func applyFolderWatch() {
        watchers.forEach { $0.cancel() }
        watchers = []
        guard Opt.folderNFC.on else { return }
        for dir in [FileManager.SearchPathDirectory.downloadsDirectory, .desktopDirectory] {
            guard let url = FileManager.default.urls(for: dir, in: .userDomainMask).first else { continue }
            let fd = open(url.path, O_EVTONLY)
            guard fd >= 0 else { continue }
            let src = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd, eventMask: .write, queue: .main)
            src.setEventHandler { [weak self] in self?.scheduleScan(url, after: 2) }
            src.setCancelHandler { close(fd) }
            src.resume()
            watchers.append(src)
            scheduleScan(url, after: 0)
        }
    }

    func scheduleScan(_ dir: URL, after delay: TimeInterval) {
        pendingScan[dir.path]?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard Opt.folderNFC.on else { return }
            var busy = false
            let items = (try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)) ?? []
            for u in items where !u.lastPathComponent.hasPrefix(".") {
                // shortcut: 최상위 항목마다 하위를 모두 훑음. 다운로드 폴더가 아주 크면 최근 바뀐 항목만 보도록 바꿀 것
                if NFC.renameTree(u, skipNewerThan: 3).busy { busy = true }
            }
            if busy { self?.scheduleScan(dir, after: 3) }   // 압축 해제·다운로드 중인 항목은 끝난 뒤 다시
        }
        pendingScan[dir.path] = work
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }

    @objc func updateIcon() {
        korean = isKorean()
        item.button?.title = korean ? "한" : "A"
        if let t = capsTarget, t.korean == korean { capsTarget = nil; capsLock(set: t.caps) }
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
        if let front = NSWorkspace.shared.frontmostApplication, let id = front.bundleIdentifier, id != Bundle.main.bundleIdentifier {
            let mi = menu.addItem(withTitle: "‘\(front.localizedName ?? id)’도 자동 영어로 (지금 앱)", action: #selector(toggleEnglishApp(_:)), keyEquivalent: "")
            mi.target = self
            mi.representedObject = id
            mi.state = englishApps.contains(id) ? .on : .off
        }
        let login = menu.addItem(withTitle: "로그인 시 실행", action: #selector(toggleLogin), keyEquivalent: "")
        login.target = self
        login.state = SMAppService.mainApp.status == .enabled ? .on : .off
        menu.addItem(.separator())
        menu.addItem(withTitle: "폴더 골라서 파일 이름 NFC로…", action: #selector(pickFolder), keyEquivalent: "").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "gksrmf 종료", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    }

    @objc func toggle(_ sender: NSMenuItem) {
        let opt = Opt.allCases[sender.tag]
        opt.on.toggle()
        if opt == .capsSwitch { applyCapsSwitch() }
        if opt == .folderNFC { applyFolderWatch() }
        if opt == .hideInputMenu { applyInputMenu() }
    }

    @objc func toggleLogin() {
        let svc = SMAppService.mainApp
        do { if svc.status == .enabled { try svc.unregister() } else { try svc.register() } }
        catch { let a = NSAlert(error: error); NSApp.activate(ignoringOtherApps: true); a.runModal() }
    }

    @objc func openAccessibility() {
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")!)
    }

    @objc func pickFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = true
        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK else { return }
        let count = panel.urls.reduce(0) { $0 + NFC.renameTree($1).renamed }
        let alert = NSAlert()
        alert.messageText = count == 0 ? "바꿀 이름이 없어요" : "\(count)개 이름을 NFC로 바꿨어요"
        alert.runModal()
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
