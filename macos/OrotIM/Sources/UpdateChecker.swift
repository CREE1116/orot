import Cocoa
import UserNotifications

/// GitHub Releases API를 조회해 본체(`v*`)와 호환 모델(`model3-v*`, 파일 형식 3) 업데이트를 독립적으로 처리한다.
/// - 본체 업데이트: 알림/메뉴에 표시하고, 누르면 내려받아 교체한 뒤 다시 시작
/// - 모델 업데이트: `autoModelUpdate`가 켜져 있으면 백그라운드에서 자동 다운로드 후 무중단 핫스왑
final class UpdateChecker: NSObject, UNUserNotificationCenterDelegate {
    static let shared = UpdateChecker()

    private let repo = "CREE1116/orot"
    /// 현재 본체(orot/2 디코더)와 호환되는 모델 릴리즈 태그 접두사
    private let compatibleModelPrefix = "model3-v"
    private let checkInterval: TimeInterval = 6 * 60 * 60 // 6시간
    private var timer: Timer?
    private var isChecking = false
    private var isDownloadingModel = false
    private var lastNotifiedTag: String?

    private var progressPanel: NSPanel?

    private override init() {}

    var currentAppVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.6.12"
    }

    func start() {
        UNUserNotificationCenter.current().delegate = self
        timer?.invalidate()
        DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in
            if SettingsStore.shared.autoUpdateCheck || SettingsStore.shared.autoModelUpdate {
                self?.check(manual: false)
            }
        }
        timer = Timer.scheduledTimer(withTimeInterval: checkInterval, repeats: true) { [weak self] _ in
            if SettingsStore.shared.autoUpdateCheck || SettingsStore.shared.autoModelUpdate {
                self?.check(manual: false)
            }
        }
    }

    private struct ReleaseCandidate {
        let tag: String
        let version: String
        let htmlURL: URL?
        let dmgURL: URL?
        let dmgSHA256: String?
        let modelURL: URL?
    }

    func check(manual: Bool) {
        guard !isChecking else { return }
        guard let url = URL(string: "https://api.github.com/repos/\(repo)/releases?per_page=20") else { return }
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
                  let releases = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
                if manual {
                    DispatchQueue.main.async {
                        self.showAlert(title: "업데이트 확인 실패", message: "GitHub 릴리즈 정보를 불러오지 못했습니다.")
                    }
                }
                return
            }

            var bestApp: ReleaseCandidate?
            var bestModel: ReleaseCandidate?

            for rel in releases {
                if (rel["draft"] as? Bool) == true { continue }
                guard let tagName = rel["tag_name"] as? String else { continue }
                let isPrerelease = (rel["prerelease"] as? Bool) == true
                let htmlURL = (rel["html_url"] as? String).flatMap(URL.init(string:))
                var modelURL: URL?
                var dmgURL: URL?
                var dmgSHA256: String?
                if let assets = rel["assets"] as? [[String: Any]] {
                    for asset in assets {
                        guard let name = asset["name"] as? String,
                              let dl = (asset["browser_download_url"] as? String).flatMap(URL.init(string:)) else { continue }
                        if name == "model.orot" || name.hasSuffix(".orot") {
                            modelURL = dl
                        } else if name.hasSuffix(".dmg") {
                            dmgURL = dl
                            dmgSHA256 = (asset["digest"] as? String)?.replacingOccurrences(of: "sha256:", with: "")
                        }
                    }
                }

                // 1) 모델 전용 릴리즈: `model3-v*` (호환 포맷만 수신)
                if tagName.hasPrefix(self.compatibleModelPrefix), let mURL = modelURL {
                    let ver = String(tagName.dropFirst("model3-".count))
                    let cand = ReleaseCandidate(tag: tagName, version: ver, htmlURL: htmlURL, dmgURL: nil, dmgSHA256: nil, modelURL: mURL)
                    if bestModel == nil || Self.compareVersions(cand.version, bestModel!.version) > 0 {
                        bestModel = cand
                    }
                    continue
                }

                // 2) 본체 릴리즈: `v*` (정식 릴리즈만)
                if !isPrerelease && (tagName.hasPrefix("v") || tagName.hasPrefix("V")) {
                    let cand = ReleaseCandidate(tag: tagName, version: tagName, htmlURL: htmlURL, dmgURL: dmgURL, dmgSHA256: dmgSHA256, modelURL: modelURL)
                    if bestApp == nil || Self.compareVersions(cand.version, bestApp!.version) > 0 {
                        bestApp = cand
                    }
                }
            }

            DispatchQueue.main.async {
                self.handleCheckResult(bestApp: bestApp, bestModel: bestModel, manual: manual)
            }
        }.resume()
    }

    private func handleCheckResult(bestApp: ReleaseCandidate?, bestModel: ReleaseCandidate?, manual: Bool) {
        let store = SettingsStore.shared

        // 1) 모델 업데이트 판정 (본체 버전과 독립)
        var hasNewModel = false
        if let m = bestModel, let mURL = m.modelURL {
            _ = EngineBridge.shared  // 엔진은 첫 입력 때 만들어진다. 그 전엔 버전이 비어 있어 옛 모델로 덮인다
            let curModelVer = store.modelVersion
            let isModelNewer = curModelVer.isEmpty || Self.compareVersions(m.version, curModelVer) > 0
            if isModelNewer {
                hasNewModel = true
                store.availableModelTag = m.version
                store.availableModelURL = mURL
                if store.autoModelUpdate {
                    downloadAndApplyModel(from: mURL, version: m.version, notifyOnFinish: manual)
                }
            } else {
                store.availableModelTag = ""
                store.availableModelURL = nil
            }
        } else {
            store.availableModelTag = ""
            store.availableModelURL = nil
        }

        // 2) 본체 업데이트 판정
        var hasNewApp = false
        if let app = bestApp, Self.compareVersions(app.version, currentAppVersion) > 0 {
            hasNewApp = true
            store.availableUpdateTag = app.tag
            store.availableUpdateURL = app.dmgURL ?? app.htmlURL
            if manual {
                presentUpdatePrompt(app)
            } else if store.autoUpdateCheck && lastNotifiedTag != app.tag {
                lastNotifiedTag = app.tag
                sendNotification(tag: app.tag)
            }
        } else {
            store.availableUpdateTag = ""
            store.availableUpdateURL = nil
        }

        StatusBarController.shared.rebuildMenu()

        if manual && !hasNewApp && !hasNewModel {
            let modelInfo = store.modelVersion.isEmpty ? "" : "\n현재 모델: \(store.modelVersion)"
            showAlert(
                title: "최신 버전입니다",
                message: "현재 설치된 오롯은 v\(currentAppVersion)입니다.\(modelInfo)"
            )
        } else if manual && !hasNewApp && hasNewModel && !store.autoModelUpdate {
            presentModelUpdatePrompt(version: store.availableModelTag)
        }
    }

    func applyModelUpdateAndNotify() {
        guard let modelURL = SettingsStore.shared.availableModelURL else {
            openReleasePage()
            return
        }
        downloadAndApplyModel(from: modelURL, version: SettingsStore.shared.availableModelTag, notifyOnFinish: true)
    }

    private func downloadAndApplyModel(from modelURL: URL, version: String, notifyOnFinish: Bool) {
        guard !isDownloadingModel else { return }
        isDownloadingModel = true
        URLSession.shared.downloadTask(with: modelURL) { [weak self] tempURL, response, error in
            guard let self else { return }
            defer {
                DispatchQueue.main.async { self.isDownloadingModel = false }
            }
            guard error == nil,
                  let http = response as? HTTPURLResponse,
                  http.statusCode == 200,
                  let tempURL else {
                if notifyOnFinish {
                    DispatchQueue.main.async {
                        self.showAlert(title: "모델 다운로드 실패", message: "model.orot 파일을 내려받지 못했습니다.")
                    }
                }
                return
            }
            DispatchQueue.main.async {
                let ok = EngineBridge.shared.installHotSwapModel(from: tempURL)
                if ok {
                    SettingsStore.shared.availableModelTag = ""
                    SettingsStore.shared.availableModelURL = nil
                    StatusBarController.shared.rebuildMenu()
                    if notifyOnFinish {
                        let label = SettingsStore.shared.modelLabel
                        self.showAlert(
                            title: "모델 업데이트 완료",
                            message: "재시작 없이 \(label.isEmpty ? version : label) 모델로 교체되었습니다."
                        )
                    }
                } else if notifyOnFinish {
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

    private func sendNotification(tag: String) {
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = "오롯 \(tag) 업데이트 가능"
            content.body = "누르면 바로 업데이트할 수 있습니다."
            content.sound = .default
            let req = UNNotificationRequest(identifier: "orot-update-\(tag)", content: content, trigger: nil)
            center.add(req, withCompletionHandler: nil)
        }
    }

    private func presentUpdatePrompt(_ app: ReleaseCandidate) {
        NSApp.activate(ignoringOtherApps: true)
        let canInstall = app.dmgURL != nil && app.dmgSHA256 != nil
        let alert = NSAlert()
        alert.messageText = "오롯 \(app.tag) 업데이트가 있습니다"
        alert.informativeText = "현재 앱 버전: v\(currentAppVersion)"
            + (canInstall ? "\n내려받아 설치한 뒤 오롯을 자동으로 다시 시작합니다." : "")
        alert.alertStyle = .informational
        alert.addButton(withTitle: canInstall ? "지금 업데이트" : "릴리즈 열기")
        alert.addButton(withTitle: "나중에")
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        if let dmg = app.dmgURL, let sha = app.dmgSHA256 {
            installApp(from: dmg, sha256: sha, app: app)
        } else if let page = app.htmlURL {
            NSWorkspace.shared.open(page)
        }
    }

    private func installApp(from dmg: URL, sha256: String, app: ReleaseCandidate) {
        guard progressPanel == nil else { return }
        showProgress("오롯 \(app.tag) 업데이트 중…")
        URLSession.shared.downloadTask(with: dmg) { [weak self] file, _, error in
            // HTTP 오류 본문도 해시 검사에서 걸린다
            let result = Result {
                guard let file else { throw error ?? URLError(.unknown) }
                try Installer.update(fromDMG: file, sha256: sha256, version: app.version)
            }
            DispatchQueue.main.async {
                self?.progressPanel?.close()
                self?.progressPanel = nil
                switch result {
                case .success:
                    Installer.relaunch()
                case .failure(let error):
                    self?.showAlert(title: "업데이트하지 못했습니다",
                                    message: "\(error.localizedDescription)\n지금 쓰는 버전은 그대로입니다. 릴리즈 페이지를 엽니다.")
                    if let page = app.htmlURL { NSWorkspace.shared.open(page) }
                }
            }
        }.resume()
    }

    func showUpdated() {
        // 서명이 버전마다 달라 macOS가 권한을 거둔다. 없으면 한/영 키가 앱을 거쳐 오므로 늦거나 씹힌다
        let permission = AXIsProcessTrusted() ? "" :
            "\n\n한/영 키가 늦게 반응하면 시스템 설정 → 개인정보 보호 및 보안 → 손쉬운 사용에서 오롯을 지우고 다시 추가하세요."
        showAlert(title: "업데이트했습니다", message: "오롯 v\(currentAppVersion)이 실행 중입니다.\(permission)")
    }

    private func showProgress(_ text: String) {
        let bar = NSProgressIndicator()
        bar.isIndeterminate = true
        bar.startAnimation(nil)
        let stack = NSStackView(views: [NSTextField(labelWithString: text), bar])
        stack.orientation = .vertical
        stack.edgeInsets = NSEdgeInsets(top: 20, left: 24, bottom: 20, right: 24)
        bar.widthAnchor.constraint(equalToConstant: 260).isActive = true
        let panel = NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        panel.title = "오롯"
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = false
        panel.level = .floating
        panel.contentView = stack
        panel.setContentSize(stack.fittingSize)
        panel.center()
        panel.orderFrontRegardless()
        progressPanel = panel
    }

    /// 업데이트 알림을 누르면 바로 설치 창을 띄운다.
    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        DispatchQueue.main.async { self.check(manual: true) }
        completionHandler()
    }

    private func presentModelUpdatePrompt(version: String) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "새 모델(\(version))이 있습니다"
        alert.informativeText = "현재 모델: \(SettingsStore.shared.modelVersion)\n재시작 없이 바로 새 모델로 교체할 수 있습니다."
        alert.alertStyle = .informational
        alert.addButton(withTitle: "지금 교체")
        alert.addButton(withTitle: "나중에")

        if alert.runModal() == .alertFirstButtonReturn {
            applyModelUpdateAndNotify()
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
