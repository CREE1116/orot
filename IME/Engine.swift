import Cocoa
import InputMethodKit

/// 입력기와 시스템 사이. 판단은 Typer가 하고, 여기는 키 이벤트를 넘기고 조합 중 글자·확정 글자를 화면에 반영하고 기록을 저장함.
final class Engine {
    static let shared = Engine()

    let store = UserDefaults(suiteName: "local.gksrmf")!   // 설정 앱과 같은 설정·배운 말
    var typer: Typer
    var longPress: DispatchWorkItem?
    var saved = Date()

    static let personalURL = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("gksrmf/personal.tsv")

    init() {
        var model = KeyModel()
        if let u = Bundle.main.url(forResource: "keymodel", withExtension: "tsv"), let t = try? String(contentsOf: u, encoding: .utf8) {
            model = KeyModel(tsv: t)
        }
        typer = Typer(model: model)
        if let t = try? String(contentsOf: Self.personalURL, encoding: .utf8) {
            typer.personal = KeyModel(tsv: t)
            typer.model.merge(typer.personal)
        }
        typer.learned = store.dictionary(forKey: "learnedWords") as? [String: [Int]] ?? [:]
        typer.korean = store.object(forKey: "imeKorean") as? Bool ?? true
    }

    /// 바뀐 기록 저장. 배운 말은 바로, 개인 모델 파일은 30초에 한 번까지
    func save(force: Bool = false) {
        guard typer.changed else { return }
        store.set(typer.learned, forKey: "learnedWords")
        guard force || Date().timeIntervalSince(saved) > 30 else { return }
        try? FileManager.default.createDirectory(at: Self.personalURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? typer.personal.tsv().write(to: Self.personalURL, atomically: true, encoding: .utf8)
        typer.changed = false
        saved = Date()
    }

    // MARK: 화면

    func show(_ client: IMKTextInput) {
        let text = typer.marked
        client.setMarkedText(text, selectionRange: NSRange(location: (text as NSString).length, length: 0),
                             replacementRange: NSRange(location: NSNotFound, length: NSNotFound))
    }

    func commit(_ client: IMKTextInput?) {
        let text = typer.commit()
        if !text.isEmpty { client?.insertText(text, replacementRange: NSRange(location: NSNotFound, length: NSNotFound)) }
        save()
        syncMode(client)
    }

    var modeShown: Bool?
    /// 입력 메뉴 아이콘(한/A)을 맞춤. 치는 중에 바꾸면 시스템이 조합 중 글자를 확정해 버려서 단어 사이에서만
    func syncMode(_ client: IMKTextInput?) {
        store.set(typer.korean, forKey: "imeKorean")
        guard typer.keys.isEmpty, modeShown != typer.korean else { return }
        modeShown = typer.korean
        client?.selectMode(typer.korean ? Mode.hangul : Mode.roman)
    }

    // MARK: 키

    /// 처리했으면 true. false면 앱이 그 키를 그대로 받음
    func handle(_ e: NSEvent, _ client: IMKTextInput) -> Bool {
        if e.keyCode == f19 { return switchKey(e, client) }   // 한영 키 (Caps Lock → F19)
        guard e.type == .keyDown else { return false }
        let mods = e.modifierFlags
        if !mods.isDisjoint(with: [.command, .control, .option]) { commit(client); return false }
        if let ch = letterKeys[e.keyCode] {
            // Caps Lock: 영어는 대문자, 한글은 쌍자음·쌍모음 (Shift처럼)
            typer.type(mods.contains(.shift) || mods.contains(.capsLock) ? Character(ch.uppercased()) : ch)
            show(client)
            return true
        }
        if e.keyCode == 51 {   // ⌫
            guard typer.backspace() else { return false }
            show(client)
            if typer.keys.isEmpty { syncMode(client) }
            return true
        }
        commit(client)
        if e.keyCode == 36 || e.keyCode == 76 || e.keyCode == 48 { typer.newline() }   // 줄바꿈·탭
        if e.keyCode == 53 && typer.korean { typer.korean = false; syncMode(client) }   // ESC → 영어 (ESC는 앱에 그대로)
        return false
    }

    /// 누르면 바로 한/영. 0.5초 넘게 누르고 있으면 되돌리고 Caps Lock만
    func switchKey(_ e: NSEvent, _ client: IMKTextInput) -> Bool {
        if e.type == .keyUp { longPress?.cancel(); return true }
        guard e.type == .keyDown, !e.isARepeat else { return true }
        let before = typer
        let capsWas = capsLock()
        typer.switchKey()
        if !typer.keys.isEmpty { show(client) }
        syncMode(client)
        let work = DispatchWorkItem { [weak self] in
            // 입력기엔 키를 뗀 이벤트가 안 와서, 0.5초 뒤 지금 실제로 눌려 있는지 직접 봄
            guard let self, CGEventSource.keyState(.hidSystemState, key: CGKeyCode(f19)) else { return }
            self.typer = before
            self.syncMode(client)
            if !self.typer.keys.isEmpty { self.show(client) }
            capsLock(set: !capsWas)
        }
        longPress = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: work)
        return true
    }
}

enum Mode {
    static let hangul = "local.inputmethod.gksrmf.hangul"
    static let roman = "local.inputmethod.gksrmf.roman"
}
