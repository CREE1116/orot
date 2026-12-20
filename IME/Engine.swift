import Cocoa
import InputMethodKit

/// 입력기 본체. 치는 단어를 키 순서로 들고 있다가 조합 중 글자(밑줄)로 한글/영어 중 맞는 쪽을 그려 줌.
/// 확정 전이라 지우고 다시 칠 필요 없이 그 자리에서 바꿔 그리기만 하면 됨.
final class Engine {
    static let shared = Engine()

    let store = UserDefaults(suiteName: "local.gksrmf")!   // 메뉴바 앱과 같은 설정·배운 말
    var model = KeyModel(), personal = KeyModel(), unsaved = 0

    var korean: Bool                    // 사용자가 고른 한/영 (한영 키). 단어가 자동으로 바뀌면 같이 따라감
    var keys = ""                       // 치는 중인 단어 (영문 자판 글자, 대문자 = Shift)
    var showKorean = false              // 지금 단어를 어느 쪽으로 그리나
    var forced: Bool?                   // 단어 중간에 한영 키로 직접 정함 → 그대로 두고 강하게 배움
    var manual = false                  // 이 단어 전에 한영 키를 누름: 아주 확실할 때만 바꿈
    var prevKorean: Bool?               // 앞 단어 언어 (문맥)
    var toTeach: (keys: String, korean: Bool)?   // 앞 단어. 다음 단어까지 안 지우고 넘어가면 그때 배움
    var switchDown: Date?, longPress: DispatchWorkItem?
    var erasing = Hangul.Erase()        // ⌫ 상태 (맥 한글 입력기처럼 지우려고). 단어가 확정되면 처음으로
    var startKorean = true              // 단어를 치기 시작할 때의 모드 (자동으로 바뀌었나 보려고)
    var erasedFrom: String?             // 지우기 시작할 때의 단어

    init() {
        korean = store.object(forKey: "imeKorean") as? Bool ?? true
        if let u = Bundle.main.url(forResource: "keymodel", withExtension: "tsv"), let t = try? String(contentsOf: u, encoding: .utf8) {
            model = KeyModel(tsv: t)
        }
        if let t = try? String(contentsOf: Self.personalURL, encoding: .utf8) { personal = KeyModel(tsv: t); model.merge(personal) }
    }

    // MARK: 학습 (메뉴바 앱과 같은 파일·같은 무게)

    static let personalURL = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("gksrmf/personal.tsv")
    static let passiveWeight = 3.0, fixWeight = 30.0

    var learned: [String: [Int]] {
        get { store.dictionary(forKey: "learnedWords") as? [String: [Int]] ?? [:] }
        set { store.set(newValue, forKey: "learnedWords") }
    }
    /// 직접 고친 것: 배운 말(이 단어는 이쪽)에 +2, 모델에도 강하게
    func fix(_ k: String, korean ko: Bool) {
        var c = learned[k] ?? [0, 0]; c[ko ? 0 : 1] += 2; learned[k] = c
        teach(k, korean: ko, weight: Self.fixWeight)
    }
    func teach(_ k: String, korean ko: Bool, weight: Double) {
        model.add(k, korean: ko, weight: weight)
        personal.add(k, korean: ko, weight: weight)
        unsaved += 1
        if unsaved >= 20 { save() }
    }
    func save() {
        guard unsaved > 0 else { return }
        try? FileManager.default.createDirectory(at: Self.personalURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? personal.tsv().write(to: Self.personalURL, atomically: true, encoding: .utf8)
        unsaved = 0
    }

    // MARK: 그리기·확정

    func render(_ k: String, _ ko: Bool) -> String { ko ? Hangul.render(k, split: erasing.split) : k }

    func show(_ client: IMKTextInput) {
        let text = render(keys, showKorean)
        client.setMarkedText(text, selectionRange: NSRange(location: (text as NSString).length, length: 0),
                             replacementRange: NSRange(location: NSNotFound, length: NSNotFound))
    }

    /// 단어를 확정해 넣음. 스페이스·문장부호 등은 그다음 앱이 그대로 받음
    func commit(_ client: IMKTextInput?) {
        guard !keys.isEmpty else { return }
        if let f = forced {
            showKorean = f
            fix(keys, korean: f)
        } else {
            if let to = AutoKorean.decide(keys, korean: showKorean, score: model.score(keys, end: true), learned: learned[keys],
                                          prevKorean: prevKorean, manual: manual, end: true) { showKorean = to }
            if let t = toTeach { teach(t.keys, korean: t.korean, weight: Self.passiveWeight) }
            toTeach = (keys, showKorean)
        }
        client?.insertText(render(keys, showKorean), replacementRange: NSRange(location: NSNotFound, length: NSNotFound))
        korean = showKorean   // 자동으로 바뀌었으면 다음 단어도 그쪽으로
        prevKorean = showKorean
        keys = ""; forced = nil; manual = false; erasing = Hangul.Erase()
        syncMode(client)
    }

    var modeShown: Bool?
    /// 입력 메뉴 아이콘(한/A)을 맞춤. 치는 중에 바꾸면 시스템이 조합 중 글자를 확정해 버려서 단어 사이에서만
    func syncMode(_ client: IMKTextInput?) {
        store.set(korean, forKey: "imeKorean")
        guard keys.isEmpty, modeShown != korean else { return }
        modeShown = korean
        client?.selectMode(korean ? Mode.hangul : Mode.roman)
    }

    // MARK: 키

    /// 처리했으면 true. false면 앱이 그 키를 그대로 받음
    func handle(_ e: NSEvent, _ client: IMKTextInput) -> Bool {
        if e.keyCode == f19 { return switchKey(e, client) }   // 한영 키 (Caps Lock → F19)
        guard e.type == .keyDown else { return false }
        let mods = e.modifierFlags
        if !mods.isDisjoint(with: [.command, .control, .option]) { commit(client); return false }
        if let ch = letterKeys[e.keyCode] {
            if keys.isEmpty { showKorean = korean; startKorean = korean }
            erasedFrom = nil
            // Caps Lock: 영어는 대문자, 한글은 쌍자음·쌍모음 (Shift처럼)
            keys.append(mods.contains(.shift) || mods.contains(.capsLock) ? Character(ch.uppercased()) : ch)
            // 글자째 지운 뒤 다시 치면 앞 글자들은 확정된 걸로 (안녕하 + ㄴ → 안녕하ㄴ, 맥 입력기와 같게). 자모만 지웠으면 이어서 조합
            if erasing.whole { erasing = Hangul.Erase(split: keys.count - 1) }
            if forced == nil, let to = AutoKorean.decide(keys, korean: showKorean, score: model.score(keys, end: false),
                                                         prevKorean: prevKorean, manual: manual, end: false) { showKorean = to }
            show(client)
            return true
        }
        if e.keyCode == 51 {   // ⌫
            guard !keys.isEmpty else { toTeach = nil; return false }   // 확정된 글자를 지움: 앞 단어는 배우지 않음
            if erasedFrom == nil { erasedFrom = keys }
            keys = Hangul.backspace(keys, korean: showKorean, state: &erasing)
            if keys.isEmpty {
                // 자동으로 바꾼 단어를 다 지움 = 바꾼 게 틀림. 다시 치면 원래 모드대로 나오게 기억
                if forced == nil, showKorean != startKorean, let w = erasedFrom, w.count >= 2 { fix(w, korean: startKorean) }
                forced = nil; erasedFrom = nil; showKorean = startKorean; korean = startKorean
            }
            show(client)
            return true
        }
        commit(client)
        if e.keyCode == 36 || e.keyCode == 76 || e.keyCode == 48 { prevKorean = nil }   // 줄바꿈·탭: 문맥 끊음
        if e.keyCode == 53 && korean { korean = false; syncMode(client) }   // ESC → 영어 (ESC는 앱에 그대로)
        return false
    }

    /// 누르면 바로 한/영. 단어를 치는 중이면 그 단어도 바꿔 그림(그리고 그렇게 배움). 0.5초 넘게 누르고 있으면 되돌리고 Caps Lock만
    func switchKey(_ e: NSEvent, _ client: IMKTextInput) -> Bool {
        if e.type == .keyUp { longPress?.cancel(); switchDown = nil; return true }
        guard e.type == .keyDown, !e.isARepeat else { return true }
        let before = (korean, showKorean, forced, manual)
        let capsWas = capsLock()
        flip(client)
        let work = DispatchWorkItem { [weak self] in
            // 입력기엔 키를 뗀 이벤트가 안 와서, 0.5초 뒤 지금 실제로 눌려 있는지 직접 봄
            guard let self, CGEventSource.keyState(.hidSystemState, key: CGKeyCode(f19)) else { return }
            (self.korean, self.showKorean, self.forced, self.manual) = before
            self.syncMode(client)
            if !self.keys.isEmpty { self.show(client) }
            capsLock(set: !capsWas)
        }
        longPress = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: work)
        return true
    }

    func flip(_ client: IMKTextInput) {
        if keys.isEmpty {
            korean.toggle()
            manual = true
        } else {
            showKorean.toggle()
            forced = showKorean
            korean = showKorean
            show(client)
        }
        syncMode(client)
    }
}

enum Mode {
    static let hangul = "local.inputmethod.gksrmf.hangul"
    static let roman = "local.inputmethod.gksrmf.roman"
}
