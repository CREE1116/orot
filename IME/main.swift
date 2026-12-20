import Cocoa
import InputMethodKit

/// 시스템이 앱(입력창)마다 하나씩 만드는 연결. 상태는 Engine 하나에 모음 (한/영은 앱을 오가도 이어짐)
@objc(GksrmfController)
final class GksrmfController: IMKInputController {
    let engine = Engine.shared

    override func recognizedEvents(_ sender: Any!) -> Int {
        Int(NSEvent.EventTypeMask([.keyDown, .keyUp]).rawValue)
    }

    override func handle(_ event: NSEvent!, client sender: Any!) -> Bool {
        guard let event, let client = sender as? IMKTextInput else { return false }
        return engine.handle(event, client)
    }

    override func commitComposition(_ sender: Any!) { engine.commit(sender as? IMKTextInput) }

    override func activateServer(_ sender: Any!) {
        mapSwitchKeys([0x7_0000_0039])   // Caps Lock → F19 (누르는 순간 받으려고. macOS의 Caps Lock 지연도 없앰)
        engine.modeShown = nil
        engine.syncMode(sender as? IMKTextInput)
    }

    override func deactivateServer(_ sender: Any!) {
        engine.commit(sender as? IMKTextInput)
        engine.typer.newline()
        engine.save(force: true)
    }

    /// 입력 메뉴에서 한/A를 직접 고름
    override func setValue(_ value: Any!, forTag tag: Int, client sender: Any!) {
        guard let mode = value as? String else { return }
        engine.commit(sender as? IMKTextInput)
        engine.typer.korean = mode == Mode.hangul
        engine.modeShown = engine.typer.korean
    }
}

// shortcut: 다른 입력 소스로 바꿔도 Caps Lock → F19 매핑이 남아 Caps Lock이 안 먹음. 시제품이라 둠, 본격 전환 때 메뉴바 앱과 정리할 것
let server = IMKServer(name: Bundle.main.infoDictionary?["InputMethodConnectionName"] as? String,
                       bundleIdentifier: Bundle.main.bundleIdentifier)
_ = server
NSApplication.shared.run()
