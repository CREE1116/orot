import Foundation

/// 입력기의 판단 (화면·시스템과 무관). 키를 넣으면 조합 중 글자(marked)와 확정할 글자를 내줌.
/// 입력기(IME/Engine)와 평가 도구(Tools/eval)가 같이 씀.
struct Typer {
    var model: KeyModel
    var personal = KeyModel()           // 기본 모델 위에 쌓인 개인 기록 (저장은 바깥에서)
    var learned: [String: [Int]] = [:]  // 고친 단어: [한글로, 영어로] 횟수
    var learning = true                 // 평가 때는 끔
    var changed = false                 // 개인 기록·배운 말이 바뀜 (바깥에서 저장하고 끔)

    var korean = true                   // 사용자가 고른 한/영 (한영 키). 단어가 자동으로 바뀌면 같이 따라감
    var keys = ""                       // 치는 중인 단어 (영문 자판 글자, 대문자 = Shift)
    var showKorean = true               // 지금 단어를 어느 쪽으로 그리나
    var startKorean = true              // 단어를 치기 시작할 때의 모드 (자동으로 바뀌었나 보려고)
    var forced: Bool?                   // 단어 중간에 한영 키로 직접 정함 → 그대로 두고 강하게 배움
    var manual = false                  // 이 단어 전에 한영 키를 누름: 아주 확실할 때만 바꿈
    var prevKorean: Bool?               // 앞 단어 언어 (문맥)
    var toTeach: (keys: String, korean: Bool)?   // 앞 단어. 다음 단어까지 안 지우고 넘어가면 그때 배움
    var erasing = Hangul.Erase()        // ⌫ 상태 (맥 한글 입력기처럼 지우려고)
    var erasedFrom: String?             // 지우기 시작할 때의 단어

    static let passiveWeight = 3.0, fixWeight = 30.0   // 기본 모델에서 흔한 단어 하나가 약 10

    init(model: KeyModel) { self.model = model }

    var marked: String { render(keys, showKorean) }
    func render(_ k: String, _ ko: Bool) -> String { ko ? Hangul.render(k, split: erasing.split) : k }

    // MARK: 학습

    mutating func teach(_ k: String, korean ko: Bool, weight: Double) {
        guard learning else { return }
        model.add(k, korean: ko, weight: weight)
        personal.add(k, korean: ko, weight: weight)
        changed = true
    }
    /// 직접 고친 것: 배운 말(이 단어는 이쪽)에 +2, 모델에도 강하게
    mutating func fix(_ k: String, korean ko: Bool) {
        guard learning else { return }
        var c = learned[k] ?? [0, 0]; c[ko ? 0 : 1] += 2; learned[k] = c
        teach(k, korean: ko, weight: Self.fixWeight)
    }

    // MARK: 키

    /// 글자 키 (대문자 = Shift 또는 Caps Lock)
    mutating func type(_ ch: Character) {
        if keys.isEmpty { showKorean = korean; startKorean = korean }
        erasedFrom = nil
        keys.append(ch)
        // 글자째 지운 뒤 다시 치면 앞 글자들은 확정된 걸로 (안녕하 + ㄴ → 안녕하ㄴ, 맥 입력기와 같게). 자모만 지웠으면 이어서 조합
        if erasing.whole { erasing = Hangul.Erase(split: keys.count - 1) }
        if forced == nil, let to = AutoKorean.decide(keys, korean: showKorean, score: model.score(keys, end: false),
                                                     prevKorean: prevKorean, manual: manual, end: false) { showKorean = to }
    }

    /// 처리했으면 true. false면 지울 조합 중 글자가 없어 앱이 지움 (확정된 글자)
    mutating func backspace() -> Bool {
        guard !keys.isEmpty else { toTeach = nil; return false }   // 확정된 글자를 지움: 앞 단어는 배우지 않음
        if erasedFrom == nil { erasedFrom = keys }
        keys = Hangul.backspace(keys, korean: showKorean, state: &erasing)
        if keys.isEmpty {
            // 자동으로 바꾼 단어를 다 지움 = 바꾼 게 틀림. 다시 치면 원래 모드대로 나오게 기억
            if forced == nil, showKorean != startKorean, let w = erasedFrom, w.count >= 2 { fix(w, korean: startKorean) }
            forced = nil; erasedFrom = nil; showKorean = startKorean; korean = startKorean
        }
        return true
    }

    /// 단어를 확정. 넣을 글자를 돌려줌 (없으면 빈 문자열). 스페이스·문장부호 등은 그다음 앱이 그대로 받음
    mutating func commit() -> String {
        guard !keys.isEmpty else { return "" }
        if let f = forced {
            showKorean = f
            fix(keys, korean: f)
        } else {
            if let to = AutoKorean.decide(keys, korean: showKorean, score: model.score(keys, end: true), learned: learned[keys],
                                          prevKorean: prevKorean, manual: manual, end: true) { showKorean = to }
            if let t = toTeach { teach(t.keys, korean: t.korean, weight: Self.passiveWeight) }
            toTeach = (keys, showKorean)
        }
        let text = marked
        korean = showKorean   // 자동으로 바뀌었으면 다음 단어도 그쪽으로
        prevKorean = showKorean
        keys = ""; forced = nil; manual = false; erasing = Hangul.Erase()
        return text
    }

    /// 줄바꿈·탭: 문맥을 끊음
    mutating func newline() { prevKorean = nil }

    /// 한영 키. 단어를 치는 중이면 그 단어를 반대로 바꿔 그림(그리고 그렇게 배움), 아니면 모드 전환
    mutating func switchKey() {
        if keys.isEmpty {
            korean.toggle()
            manual = true
        } else {
            showKorean.toggle()
            forced = showKorean
            korean = showKorean
        }
    }
}
