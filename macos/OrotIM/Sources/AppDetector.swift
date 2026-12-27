import Cocoa
import InputMethodKit

final class AppDetector {
    static let shared = AppDetector()

    private let knownElectron: Set<String> = [
        "com.hnc.Discord",
        "com.hnc.DiscordPTB",
        "com.hnc.DiscordCanary",
        "com.tinyspeck.slackmacgap",
        "notion.id",
        "com.microsoft.VSCode",
        "com.microsoft.VSCodeInsiders",
        "com.todesktop.230313mzl4w4u92", // Cursor
        "md.obsidian",
        "com.google.Chrome",
        "company.thebrowser.Browser", // Arc
        "com.brave.Browser",
        "com.microsoft.edgemac",
        "com.citrolabs.ego.lite",
        "com.google.antigravity",
        "com.anthropic.claudefordesktop",
        "com.figma.Desktop",
        "com.linear",
    ]

    private let knownTerminal: Set<String> = [
        "com.apple.Terminal",
        "com.googlecode.iterm2",
        "com.mitchellh.ghostty",
        "com.github.wez.wezterm",
        "dev.warp.Warp-Stable",
        "net.kovidgoyal.kitty",
        "org.alacritty",
    ]

    private var cache: [String: UInt8] = [:]

    func detectProfile(for client: IMKTextInput?) -> UInt8 {
        let bundleID = client?.bundleIdentifier()
            ?? NSWorkspace.shared.frontmostApplication?.bundleIdentifier
            ?? ""
        guard !bundleID.isEmpty else { return UInt8(OROT_APP_NORMAL) }

        if SettingsStore.shared.passthroughBundleIDs.contains(bundleID) {
            return UInt8(OROT_APP_TERMINAL)
        }

        if let cached = cache[bundleID] {
            return cached
        }

        let profile: UInt8
        if knownTerminal.contains(bundleID) {
            profile = UInt8(OROT_APP_TERMINAL)
        } else if knownElectron.contains(bundleID) || isElectronBundle(bundleID: bundleID) {
            profile = UInt8(OROT_APP_ELECTRON)
        } else {
            profile = UInt8(OROT_APP_NORMAL)
        }

        cache[bundleID] = profile
        return profile
    }

    private func isElectronBundle(bundleID: String) -> Bool {
        guard let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) else {
            return false
        }
        let frameworkURL = appURL
            .appendingPathComponent("Contents/Frameworks/Electron Framework.framework")
        return FileManager.default.fileExists(atPath: frameworkURL.path)
    }
}
