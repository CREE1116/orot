import Cocoa
import UserNotifications

/// GitHub Releases API를 주기적으로 조회해 앱·모델 업데이트를 감지한다.
final class UpdateChecker {
    static let shared = UpdateChecker()

    private let repo = "CREE1116/orot"
    private let checkInterval: TimeInterval = 6 * 60 * 60 // 6시간
    private var timer: Timer?
    private var isChecking = false
    private var lastNotifiedTag: String?

    private init() {}

    var currentAppVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.3.4"
    }

    func start() {
        timer?.invalidate()
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in
            if SettingsStore.shared.autoUpdateCheck {
                self?.check(manual: false)
            }
        }
        timer = Timer.scheduledTimer(withTimeInterval: checkInterval, repeats: true) { [weak self] _ in
            if SettingsStore.shared.autoUpdateCheck {
                self?.check(manual: false)
            }
        }
    }

    func check(manual: Bool) {
        guard !isChecking else { return }
        guard let url = URL(string: "https://api.github.com/repos/\(repo)/releases/latest") else { return }
        isChecking = true

        var req = URLRequest(url: url)
        req.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        req.setValue("OrotIM/\(currentAppVersion)", forHTTPHeaderField: "User-Agent")
        req.timeoutInterval = 15

        URLSession.shared.dataTask(with: req) { [weak self] data, response, error in
            guard let self else { return }
            defer {
                DispatchQueue.main.async { self.isChecking = false }
            }
            guard error == nil,
                  let http = response as? HTTPURLResponse,
                  http.statusCode == 200,
                  let data,
                  let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let tagName = json["tag_name"] as? String else {
                if manual {
                    DispatchQueue.main.async {
                        self.showAlert(title: "업데이트 확인 실패", message: "GitHub 릴리즈 정보를 불러오지 못했습니다.")
                    }
                }
                return
            }

            let htmlURL = (json["html_url"] as? String).flatMap(URL.init(string:))
            var modelURL: URL?
            var dmgURL: URL?
            if let assets = json["assets"] as? [[String: Any]] {
                for asset in assets {
                    guard let name = asset["name"] as? String,
                          let dl = (asset["browser_download_url"] as? String).flatMap(URL.init(string:)) else { continue }
                    if name == "model.orot" || name.hasSuffix(".orot") {
                        modelURL = dl
                    } else if name.hasSuffix(".dmg") {
                        dmgURL = dl
                    }
                }
            }

            let isNewer = Self.compareVersions(tagName, self.currentAppVersion) > 0
            DispatchQueue.main.async {
                let store = SettingsStore.shared
                if isNewer {
                    store.availableUpdateTag = tagName
                    store.availableUpdateURL = dmgURL ?? htmlURL
                    store.availableModelURL = modelURL
                    StatusBarController.shared.rebuildMenu()
                    if manual {
                        self.presentUpdatePrompt(tag: tagName, releaseURL: htmlURL, dmgURL: dmgURL, modelURL: modelURL)
                    } else if self.lastNotifiedTag != tagName {
                        self.lastNotifiedTag = tagName
                        self.sendNotification(tag: tagName, hasModel: modelURL != nil)
                    }
                } else {
                    store.availableUpdateTag = ""
                    store.availableUpdateURL = nil
                    store.availableModelURL = nil
                    StatusBarController.shared.rebuildMenu()
                    if manual {
                        self.showAlert(
                            title: "최신 버전입니다",
                            message: "현재 설치된 오롯은 v\(self.currentAppVersion)입니다."
                        )
                    }
                }
            }
        }.resume()
    }

    func applyModelUpdateAndNotify() {
        guard let modelURL = SettingsStore.shared.availableModelURL else {
            openReleasePage()
            return
        }
        URLSession.shared.downloadTask(with: modelURL) { [weak self] tempURL, response, error in
            guard let self else { return }
            guard error == nil,
                  let http = response as? HTTPURLResponse,
                  http.statusCode == 200,
                  let tempURL else {
                DispatchQueue.main.async {
                    self.showAlert(title: "모델 다운로드 실패", message: "model.orot 파일을 내려받지 못했습니다.")
                }
                return
            }
            DispatchQueue.main.async {
                let ok = EngineBridge.shared.installHotSwapModel(from: tempURL)
                if ok {
                    let label = SettingsStore.shared.modelLabel
                    self.showAlert(
                        title: "모델 업데이트 완료",
                        message: "재시작 없이 \(label) 모델로 교체되었습니다."
                    )
                } else {
                    self.showAlert(
                        title: "모델 적용 실패",
                        message: "기존 모델은 그대로 유지됩니다."
                    )
                }
            }
        }.resume()
    }

    func openReleasePage() {
        if let url = SettingsStore.shared.availableUpdateURL {
            NSWorkspace.shared.open(url)
        } else if let url = URL(string: "https://github.com/\(repo)/releases/latest") {
            NSWorkspace.shared.open(url)
        }
    }

    private func sendNotification(tag: String, hasModel: Bool) {
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = "오롯 \(tag) 업데이트 가능"
            content.body = hasModel
                ? "메뉴바 → 오롯에서 모델(.orot) 즉시 교체 또는 앱 다운로드를 할 수 있습니다."
                : "메뉴바 → 오롯에서 새 버전을 내려받을 수 있습니다."
            content.sound = .default
            let req = UNNotificationRequest(identifier: "orot-update-\(tag)", content: content, trigger: nil)
            center.add(req, withCompletionHandler: nil)
        }
    }

    private func presentUpdatePrompt(tag: String, releaseURL: URL?, dmgURL: URL?, modelURL: URL?) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "오롯 \(tag) 업데이트가 있습니다"
        alert.informativeText = "현재 앱 버전: v\(currentAppVersion)\n새 릴리즈를 다운로드하거나, 모델(.orot)만 재시작 없이 바로 교체할 수 있습니다."
        alert.alertStyle = .informational
        if modelURL != nil {
            alert.addButton(withTitle: "모델만 즉시 교체")
        }
        alert.addButton(withTitle: dmgURL != nil ? "DMG 다운로드" : "릴리즈 열기")
        alert.addButton(withTitle: "나중에")

        let resp = alert.runModal()
        if modelURL != nil {
            if resp == .alertFirstButtonReturn {
                applyModelUpdateAndNotify()
            } else if resp == .alertSecondButtonReturn, let u = dmgURL ?? releaseURL {
                NSWorkspace.shared.open(u)
            }
        } else if resp == .alertFirstButtonReturn, let u = dmgURL ?? releaseURL {
            NSWorkspace.shared.open(u)
        }
    }

    private func showAlert(title: String, message: String) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        alert.alertStyle = .informational
        alert.addButton(withTitle: "확인")
        alert.runModal()
    }

    static func compareVersions(_ a: String, _ b: String) -> Int {
        let pa = a.trimmingCharacters(in: CharacterSet(charactersIn: "vV ")).split(separator: ".").compactMap { Int($0) }
        let pb = b.trimmingCharacters(in: CharacterSet(charactersIn: "vV ")).split(separator: ".").compactMap { Int($0) }
        let count = max(pa.count, pb.count)
        for i in 0..<count {
            let va = i < pa.count ? pa[i] : 0
            let vb = i < pb.count ? pb[i] : 0
            if va != vb { return va < vb ? -1 : 1 }
        }
        return 0
    }
}
