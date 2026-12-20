import Foundation
import IOKit.hid
import IOKit.hidsystem

// 메뉴바 앱과 입력기가 같이 쓰는 키보드 설정

let f19: UInt16 = 80
/// 영문 자판 글자 키 → 글자
let letterKeys: [UInt16: Character] = [0: "a", 11: "b", 8: "c", 2: "d", 14: "e", 3: "f", 5: "g", 4: "h", 34: "i",
    38: "j", 40: "k", 37: "l", 46: "m", 45: "n", 31: "o", 35: "p", 12: "q", 15: "r", 1: "s", 17: "t", 32: "u", 9: "v",
    13: "w", 7: "x", 16: "y", 6: "z"]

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
