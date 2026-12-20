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
        bridge.activate(client: sender as? IMKTextInput)
    }

    override func deactivateServer(_ sender: Any!) {
        bridge.deactivate(client: sender as? IMKTextInput)
        HIDMapper.shared.scheduleDisableCapsLockMapping()
    }

    override func setValue(_ value: Any!, forTag tag: Int, client sender: Any!) {
        guard let mode = value as? String else { return }
        bridge.setMode(mode, client: sender as? IMKTextInput)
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
    HIDMapper.shared.disableCapsLockMappingNow()
}
DispatchQueue.main.async {
    HIDMapper.shared.enableCapsLockMapping()
    StatusBarController.shared.setup()
    if !SettingsStore.shared.onboarded {
        StatusBarController.shared.openOnboarding()
    }
}
NSApplication.shared.run()
