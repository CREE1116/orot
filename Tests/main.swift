import Foundation

var failed = 0
func check(_ got: String, _ want: String, _ label: String) {
    if got != want || Array(got.unicodeScalars) != Array(want.unicodeScalars) { print("FAIL \(label): \(got) != \(want)"); failed += 1 }
}

// 영타 → 한글
for (keys, hangul) in [("gksdud", "한영"), ("gksrmf", "한글"), ("dkssudgktpdy", "안녕하세요"), ("rkqt", "값"),
                       ("rkqtk", "갑사"), ("ekfrdl", "닭이"), ("dho", "왜"), ("dmlwk", "의자"), ("Rkcl", "까치"),
                       ("ekfr", "닭"), ("tkfkdgo", "사랑해"), ("r", "ㄱ"), ("k", "ㅏ"), ("rr", "ㄱㄱ"), ("hello world!", "ㅗ디ㅣㅐ 재깅!"),
                       ("dkf 123", "알 123"), ("Tkd", "쌍"), ("qhk", "봐"), ("ekQkd", "다빵")] {
    check(Hangul.toHangul(keys), hangul, keys)
    check(Hangul.toKeys(hangul), Hangul.toKeys(Hangul.toHangul(keys)), "roundtrip \(keys)")
}
check(Hangul.toKeys("한영"), "gksdud", "한영→keys")
check(Hangul.toKeys("닭이"), "ekfrdl", "닭이→keys")
check(Hangul.toggle("gksdud"), "한영", "toggle en")
check(Hangul.toggle("한영"), "gksdud", "toggle ko")

// 자동 변환 판단 (학습된 기본 모델로)
let model = KeyModel(tsv: try! String(contentsOfFile: "Resources/keymodel.tsv", encoding: .utf8))
func auto(_ w: String, korean: Bool, end: Bool = true, learned: [Int]? = nil, prev: Bool? = nil) -> String {
    AutoKorean.decide(w, korean: korean, score: model.score(w, end: end), learned: learned, prevKorean: prev, end: end).map { $0 ? "ko" : "en" } ?? "-"
}
check(AutoKorean.candidate("dkssudgktpdy") ?? "nil", "안녕하세요", "candidate")
check(AutoKorean.candidate("hello") ?? "nil", "nil", "candidate english")
for (w, want) in [("dkssud", "ko"), ("rmflrh", "ko"), ("tkfkdgo", "ko"), ("git", "-"), ("hello", "-"), ("sudo", "-"), ("claude", "-"), ("go", "-")] {
    check(auto(w, korean: false), want, "영어 상태 \(w)")
}
for (w, want) in [("hello", "en"), ("claude", "en"), ("zz", "-"), ("gg", "-"), ("dkssud", "-"), ("go", "-")] {
    check(auto(w, korean: true), want, "한글 상태 \(w)")
}
check(auto("dkssu", korean: false, end: false), "ko", "단어 중간 dkssu")
for w in ["dk", "sp", "tn", "ek", "gk"] { check(auto(w, korean: false), "ko", "한 글자 한글 \(w)") }
for w in ["to", "do", "so", "an"] { check(auto(w, korean: false), "-", "한 글자로 읽히는 영어 \(w)") }
check(AutoKorean.decide("dk", korean: false, score: model.score("dk", end: true), manual: true, end: true).map { "\($0)" } ?? "-", "-", "직접 전환 뒤 애매한 건 그대로")
check(AutoKorean.decide("dkssud", korean: false, score: model.score("dkssud", end: true), manual: true, end: true).map { "\($0)" } ?? "-", "true", "직접 전환 뒤라도 확실하면 바꿈")
check(auto("cla", korean: false, end: false), "-", "단어 중간 cla")
check(auto("go", korean: false, learned: [1, 0]), "ko", "배운 말 우선 (go→해)")
check(auto("dkssud", korean: false, learned: [0, 2]), "-", "배운 말: 영어")
check(auto("o", korean: false, learned: [2, 0]), "-", "배운 말이어도 낱자모(ㅐ)로는 안 바꿈")

// 입력기 ⌫: 마지막 글자는 자모씩, 다 지운 뒤로는 글자째
func erase(_ keys: String, _ n: Int, korean: Bool = true) -> String {
    var k = keys, st = Hangul.Erase()
    for _ in 0..<n { k = Hangul.backspace(k, korean: korean, state: &st) }
    return korean ? Hangul.render(k, split: st.split) : k
}
check(erase("rkqtdl", 1), "값ㅇ", "⌫1 값이")
check(erase("rkqtdl", 2), "값", "⌫2 값이")
check(erase("rkqtdl", 3), "", "⌫3 값이")
check(erase("rkqt", 1), "갑", "⌫ 마지막 글자는 자모씩")
check(erase("dkssudgktpdy", 1), "안녕하세ㅇ", "⌫1 세요 → 세ㅇ (셍 아님)")
check(erase("dkssudgktpdy", 3), "안녕하", "⌫3 안녕하세요")
check(erase("dkssudgktpdy", 5), "안", "⌫5 안녕하세요")
check(erase("hello", 2, korean: false), "hel", "영어는 한 글자씩")

print(failed == 0 ? "all passed" : "\(failed) failed")
exit(failed == 0 ? 0 : 1)
