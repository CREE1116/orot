import Carbon
import Cocoa
import IOKit.hid
import IOKit.hidsystem

enum KeyCode {
    static let f19: UInt16 = 80
    /// 외장 키보드 전용 한/영(Lang1 / JIS Kana) 키
    static let jisKana: UInt16 = 104
    /// 외장 키보드 영수(Lang2 / JIS Eisu) 키
    static let jisEisu: UInt16 = 102
    static let space: UInt16 = 49
    static let grave: UInt16 = 50
    static let returnKey: UInt16 = 36
    static let enterPad: UInt16 = 76
    static let tab: UInt16 = 48
    static let backspace: UInt16 = 51
    static let escape: UInt16 = 53
    static let forwardDelete: UInt16 = 117
    static let leftArrow: UInt16 = 123
    static let rightArrow: UInt16 = 124
    static let downArrow: UInt16 = 125
    static let upArrow: UInt16 = 126
    static let home: UInt16 = 115
    static let end: UInt16 = 119
    static let pageUp: UInt16 = 116
    static let pageDown: UInt16 = 121
}

/// 영문 QWERTY 물리 키코드 → 소문자 알파벳
let qwertyLetterKeys: [UInt16: UInt32] = [
    0: 0x61,  // a
    11: 0x62, // b
    8: 0x63,  // c
    2: 0x64,  // d
    14: 0x65, // e
    3: 0x66,  // f
    5: 0x67,  // g
    4: 0x68,  // h
    34: 0x69, // i
    38: 0x6A, // j
    40: 0x6B, // k
    37: 0x6C, // l
    46: 0x6D, // m
    45: 0x6E, // n
    31: 0x6F, // o
    35: 0x70, // p
    12: 0x71, // q
    15: 0x72, // r
    1: 0x73,  // s
    17: 0x74, // t
    32: 0x75, // u
    9: 0x76,  // v
    13: 0x77, // w
    7: 0x78,  // x
    16: 0x79, // y
    6: 0x7A,  // z
]

final class HIDMapper {
    static let shared = HIDMapper()

    private let hid = IOHIDEventSystemClientCreateSimpleClient(kCFAllocatorDefault)
    private let f19Usage = 0x7_0000_006E
    private let capsLockUsage = 0x7_0000_0039
    private let srcKey = "HIDKeyboardModifierMappingSrc"
    private let dstKey = "HIDKeyboardModifierMappingDst"

    private var clearWorkItem: DispatchWorkItem?
    private var hotplugWorkItem: DispatchWorkItem?
    private var hidManager: IOHIDManager?
    private var f19Tap: CFMachPort?
    private var f19RunLoopSource: CFRunLoopSource?
    private var f19TapHandler: ((Bool, Bool, CGEventFlags) -> Void)? // (isKeyDown, isRepeat, flags)

    var isF19TapActive: Bool { f19Tap != nil }

    private init() {
        startKeyboardHotplugMonitor()
    }

    /// USB 외장 키보드 새로 연결 또는 블루투스 키보드 절전 복귀 시
    /// 오롯이 활성 입력 소스이면 Caps Lock → F19 매핑을 자동으로 다시 건다.
    private func startKeyboardHotplugMonitor() {
        let manager = IOHIDManagerCreate(kCFAllocatorDefault, IOOptionBits(kIOHIDOptionsTypeNone))
        let match: [String: Any] = [
            kIOHIDDeviceUsagePageKey as String: kHIDPage_GenericDesktop,
            kIOHIDDeviceUsageKey as String: kHIDUsage_GD_Keyboard,
        ]
        IOHIDManagerSetDeviceMatching(manager, match as CFDictionary)
        let refcon = Unmanaged.passUnretained(self).toOpaque()
        IOHIDManagerRegisterDeviceMatchingCallback(manager, { ctx, _, _, _ in
            guard let ctx else { return }
            let mapper = Unmanaged<HIDMapper>.fromOpaque(ctx).takeUnretainedValue()
            DispatchQueue.main.async {
                mapper.scheduleHotplugReapply()
            }
        }, refcon)
        IOHIDManagerScheduleWithRunLoop(manager, CFRunLoopGetMain(), CFRunLoopMode.defaultMode.rawValue)
        IOHIDManagerOpen(manager, IOOptionBits(kIOHIDOptionsTypeNone))
        hidManager = manager
    }

    private func scheduleHotplugReapply() {
        hotplugWorkItem?.cancel()
        let item = DispatchWorkItem { [weak self] in
            guard let self, self.isOrotCurrentInputSource() else { return }
            self.applySwitchKeys([self.capsLockUsage])
        }
        hotplugWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35, execute: item)
    }

    /// 터미널(iTerm2 등)처럼 F19를 IMK로 넘기지 않고 가로채는 앱에서도 Caps Lock이 동작하도록
    /// CGEventTap으로 F19만 앱보다 먼저 가로챈다. (손쉬운 사용 권한 미허용 시 기존 IMK 경로 fallback)
    func startF19Tap(handler: @escaping (Bool, Bool, CGEventFlags) -> Void) {
        f19TapHandler = handler
        guard f19Tap == nil else { return }
        // keyDown(10), keyUp(11), left/rightMouseDown(1,3),
        // 트랙패드 스페이스/미션컨트롤 전환 제스처: beginGesture(19), gesture(29), swipe(31)
        let mask: UInt64 = (1 << UInt64(CGEventType.keyDown.rawValue))
            | (1 << UInt64(CGEventType.keyUp.rawValue))
            | (1 << UInt64(CGEventType.leftMouseDown.rawValue))
            | (1 << UInt64(CGEventType.rightMouseDown.rawValue))
            | (1 << 19)
            | (1 << 29)
            | (1 << 31)
        let refcon = Unmanaged.passUnretained(self).toOpaque()
        guard let tap = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: CGEventMask(mask),
            callback: { _, type, event, refcon in
                guard let refcon else { return Unmanaged.passUnretained(event) }
                let mapper = Unmanaged<HIDMapper>.fromOpaque(refcon).takeUnretainedValue()
                if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                    if let t = mapper.f19Tap {
                        CGEvent.tapEnable(tap: t, enable: true)
                    }
                    return Unmanaged.passUnretained(event)
                }
                // 다른 창 클릭 또는 트랙패드 스페이스/미션컨트롤 전환 제스처가 시작되는 첫 프레임에
                // WindowServer가 브라우저를 blur하기 직전 headInsertEventTap에서 동기 확정한다.
                let rawType = type.rawValue
                if type == .leftMouseDown || type == .rightMouseDown {
                    if mapper.isOrotCurrentInputSource() {
                        EngineBridge.shared.handleGlobalMouseDown(at: event.location)
                    }
                    return Unmanaged.passUnretained(event)
                }
                if rawType == 19 || rawType == 29 || rawType == 31 {
                    if mapper.isOrotCurrentInputSource() {
                        EngineBridge.shared.commitBeforeWindowSwitch()
                    }
                    return Unmanaged.passUnretained(event)
                }
                guard type == .keyDown || type == .keyUp else {
                    return Unmanaged.passUnretained(event)
                }
                let kc = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
                // Cmd+Tab / Cmd+` 창 전환은 WindowServer가 IMK보다 먼저 가로채므로,
                // 메인 런루프에서 동기 확정해 브라우저가 blur되기 전에 insertText를 완료한다.
                if type == .keyDown
                    && event.flags.contains(.maskCommand)
                    && (kc == KeyCode.tab || kc == KeyCode.grave)
                    && mapper.isOrotCurrentInputSource()
                {
                    EngineBridge.shared.commitBeforeWindowSwitch()
                    return Unmanaged.passUnretained(event)
                }
                if kc == KeyCode.jisKana && mapper.isOrotCurrentInputSource() {
                    if type == .keyDown && event.getIntegerValueField(.keyboardEventAutorepeat) == 0 {
                        let flags = event.flags
                        mapper.f19TapHandler?(true, false, flags)
                        mapper.f19TapHandler?(false, false, flags)
                    }
                    return nil
                }
                guard kc == KeyCode.f19, mapper.isOrotCurrentInputSource() else {
                    return Unmanaged.passUnretained(event)
                }
                let isDown = (type == .keyDown)
                let isRepeat = event.getIntegerValueField(.keyboardEventAutorepeat) != 0
                let flags = event.flags
                mapper.f19TapHandler?(isDown, isRepeat, flags)
                return nil
            },
            userInfo: refcon
        ) else {
            return
        }
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0)
        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
        CGEvent.tapEnable(tap: tap, enable: true)
        f19Tap = tap
        f19RunLoopSource = source
    }

    func stopF19Tap() {
        if let tap = f19Tap {
            CGEvent.tapEnable(tap: tap, enable: false)
        }
        if let source = f19RunLoopSource {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .commonModes)
        }
        f19Tap = nil
        f19RunLoopSource = nil
    }

    /// 오롯이 활성화될 때 Caps Lock → F19 매핑을 켠다.
    func enableCapsLockMapping() {
        clearWorkItem?.cancel()
        clearWorkItem = nil
        applySwitchKeys([capsLockUsage])
    }

    /// 오롯이 비활성화될 때 짧은 디바운스 후 실제로 다른 입력 소스로 넘어간 경우에만 매핑을 해제한다.
    /// (같은 오롯 입력기 안에서 포커스만 잃었거나 메뉴바를 클릭한 경우에는 매핑을 유지한다.)
    func scheduleDisableCapsLockMapping() {
        clearWorkItem?.cancel()
        let item = DispatchWorkItem { [weak self] in
            guard let self else { return }
            if !self.isOrotCurrentInputSource() {
                self.applySwitchKeys([])
            }
        }
        clearWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: item)
    }

    func disableCapsLockMappingNow() {
        clearWorkItem?.cancel()
        clearWorkItem = nil
        applySwitchKeys([])
    }

    private func isOrotCurrentInputSource() -> Bool {
        guard let src = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue(),
              let raw = TISGetInputSourceProperty(src, kTISPropertyInputSourceID) else {
            return false
        }
        let id = Unmanaged<CFString>.fromOpaque(raw).takeUnretainedValue() as String
        return id.hasPrefix("local.inputmethod.orot")
    }

    private func applySwitchKeys(_ want: Set<Int>) {
        let keyboards = (IOHIDEventSystemClientCopyServices(hid) as? [IOHIDServiceClient] ?? [])
            .filter {
                IOHIDServiceClientConformsTo(
                    $0,
                    UInt32(kHIDPage_GenericDesktop),
                    UInt32(kHIDUsage_GD_Keyboard)
                ) != 0
            }
        for kb in keyboards {
            let current = IOHIDServiceClientCopyProperty(kb, "UserKeyMapping" as CFString) as? [[String: Any]] ?? []
            let ours = Set(
                current
                    .filter { $0[dstKey] as? Int == f19Usage }
                    .compactMap { $0[srcKey] as? Int }
            )
            guard ours != want else { continue }
            var next = current.filter {
                $0[dstKey] as? Int != f19Usage && !want.contains($0[srcKey] as? Int ?? 0)
            }
            next += want.map { [srcKey: $0, dstKey: f19Usage] }
            IOHIDServiceClientSetProperty(kb, "UserKeyMapping" as CFString, next as CFArray)
        }
    }

    @discardableResult
    func capsLock(set on: Bool? = nil) -> Bool {
        let svc = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(kIOHIDSystemClass))
        guard svc != 0 else { return false }
        defer { IOObjectRelease(svc) }
        var conn: io_connect_t = 0
        guard IOServiceOpen(svc, mach_task_self_, UInt32(kIOHIDParamConnectType), &conn) == KERN_SUCCESS else {
            return false
        }
        defer { IOServiceClose(conn) }
        if let on {
            IOHIDSetModifierLockState(conn, Int32(kIOHIDCapsLockState), on)
            return on
        }
        var state = false
        IOHIDGetModifierLockState(conn, Int32(kIOHIDCapsLockState), &state)
        return state
    }
}
