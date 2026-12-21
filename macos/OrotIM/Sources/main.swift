import Cocoa
import InputMethodKit

@objc(OrotController)
final class OrotController: IMKInputController {
    private let bridge = EngineBridge.shared

    override func recognizedEvents(_ sender: Any!) -> Int {
        Int(NSEvent.EventTypeMask([.keyDown, .keyUp]).rawValue)
    }

    override func handle(_ event: NSEvent!, client sender: Any!) -> Bool {
        guard let event, let client = sender as? IMKTextInput else { return false }
        return bridge.handle(event, client: client)
    }

    override func commitComposition(_ sender: Any!) {
        bridge.commit(client: sender as? IMKTextInput)
    }

    override func activateServer(_ sender: Any!) {
        HIDMapper.shared.enableCapsLockMapping()
        HIDMapper.shared.startF19Tap { isDown, isRepeat, flags in
            EngineBridge.shared.handleCapsLockFromTap(isKeyDown: isDown, isRepeat: isRepeat, flags: flags)
        }
        bridge.activate(client: sender as? IMKTextInput)
    }

    override func deactivateServer(_ sender: Any!) {
        bridge.deactivate(client: sender as? IMKTextInput)
        HIDMapper.shared.scheduleDisableCapsLockMapping()
    }

    override func setValue(_ value: Any!, forTag tag: Int, client sender: Any!) {
        // 오롯은 단일 입력 소스(local.inputmethod.orot.hangul)로 고정하고
        // 한/영 모드는 오롯 내부(Caps Lock·메뉴바·ESC)에서 직접 관리한다.
        // Spotlight 등이 포커스/검색창 갱신 시 시스템이 자동으로 보내는 setValue로
        // 영문 모드가 한글로 초기화되는 문제를 막기 위해 여기서 모드를 덮어쓰지 않는다.
    }

    override func menu() -> NSMenu! {
        let menu = NSMenu(title: "오롯")
        let settingsItem = NSMenuItem(
            title: "오롯 설정…",
            action: #selector(openSettings(_:)),
            keyEquivalent: ""
        )
        settingsItem.target = self
        menu.addItem(settingsItem)

        let diagItem = NSMenuItem(
            title: "진단 로그 저장 (diag.tsv)",
            action: #selector(saveDiagLog(_:)),
            keyEquivalent: ""
        )
        diagItem.target = self
        menu.addItem(diagItem)
        return menu
    }

    @objc private func openSettings(_ sender: Any?) {
        StatusBarController.shared.openSettings()
    }

    @objc private func saveDiagLog(_ sender: Any?) {
        if let url = bridge.dumpDiagnostics() {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        }
    }
}

let server = IMKServer(
    name: Bundle.main.infoDictionary?["InputMethodConnectionName"] as? String,
    bundleIdentifier: Bundle.main.bundleIdentifier
)
_ = server
NotificationCenter.default.addObserver(
    forName: NSApplication.willTerminateNotification,
    object: nil,
    queue: .main
) { _ in
    EngineBridge.shared.savePersonal(force: true)
    HIDMapper.shared.stopF19Tap()
    HIDMapper.shared.disableCapsLockMappingNow()
}
DispatchQueue.main.async {
    HIDMapper.shared.enableCapsLockMapping()
    HIDMapper.shared.startF19Tap { isDown, isRepeat, flags in
        EngineBridge.shared.handleCapsLockFromTap(isKeyDown: isDown, isRepeat: isRepeat, flags: flags)
    }
    StatusBarController.shared.setup()
    UpdateChecker.shared.start()
    if !SettingsStore.shared.onboarded {
        StatusBarController.shared.openOnboarding()
    }
}
NSApplication.shared.run()
