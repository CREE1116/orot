import Foundation

// 단어 빈도 목록으로 기본 키 모델을 만들고, 학습에 안 쓴 단어로 정확도를 잰다.
// 사용법: Tools/train.sh (build/data/ko_50k.txt, en_50k.txt → Resources/keymodel.tsv)

func load(_ path: String, _ ok: (String) -> Bool) -> [(String, Double)] {
    guard let text = try? String(contentsOfFile: path, encoding: .utf8) else { fatalError("없음: \(path)") }
    return text.split(separator: "\n").compactMap { line in
        let f = line.split(separator: " ")
        guard f.count == 2, let n = Double(f[1]), ok(String(f[0])) else { return nil }
        return (String(f[0]), n)
    }
}
let ko = load("build/data/ko_50k.txt") { $0.unicodeScalars.allSatisfy { (0xAC00...0xD7A3).contains($0.value) } }
    .map { (Hangul.toKeys($0.0), $0.1) }
// 자막에 없는 채팅 자모 (안 넣으면 한글에서 ㅋㅋ가 영어 zz로 바뀜)
let chat = ["ㅋㅋ", "ㅋㅋㅋ", "ㅋㅋㅋㅋ", "ㅎㅎ", "ㅎㅎㅎ", "ㅠㅠ", "ㅜㅜ", "ㅠㅠㅠ", "ㅇㅇ", "ㄱㄱ", "ㄴㄴ", "ㅇㅋ", "ㄷㄷ", "ㅅㅂ",
            "ㅈㅅ", "ㄱㅅ", "ㅊㅋ", "ㅂㅂ", "ㅃㅇ", "ㅎㅇ", "ㅇㅈ", "ㄹㅇ", "ㅁㅊ", "ㅋ", "ㅎ", "ㅇ"].map { (Hangul.toKeys($0), 20000.0) }
let en = load("build/data/en_50k.txt") { $0.unicodeScalars.allSatisfy { (97...122).contains($0.value) } }
print("한글 \(ko.count)개, 영어 \(en.count)개")

// 단어별 무게는 log 빈도: 흔한 말이 더 중요하되 몇 단어가 다 덮지 않게
func weight(_ n: Double) -> Double { log(1 + n) }
func isTest(_ w: String) -> Bool { w.unicodeScalars.reduce(0) { $0 &* 31 &+ Int($1.value) } % 10 == 0 }

func train(_ all: Bool) -> KeyModel {
    var m = KeyModel()
    for (w, n) in chat { m.add(w, korean: true, weight: weight(n)) }
    for (w, n) in ko where all || !isTest(w) { m.add(w, korean: true, weight: weight(n)) }
    for (w, n) in en where all || !isTest(w) { m.add(w, korean: false, weight: weight(n)) }
    return m
}

// 정확도: 학습에 안 쓴 10% 단어, 빈도로 가중 (실제로 칠 때 자주 나오는 말이 더 중요)
let m = train(false)
let tko = ko.filter { isTest($0.0) }, ten = en.filter { isTest($0.0) }
func rate(_ set: [(String, Double)], _ prefix: Int?, _ hit: (Double) -> Bool) -> String {
    var good = 0.0, all = 0.0
    for (w, n) in set {
        let s = prefix.map { w.count >= $0 ? m.score(String(w.prefix($0)), end: false) : m.score(w, end: true) } ?? m.score(w, end: true)
        all += n; if hit(s) { good += n }
    }
    return String(format: "%5.1f%%", good / all * 100)
}
print("\n맞힌 비율 (학습에 안 쓴 단어, 빈도 가중)")
print("            한글     영어")
for p in [2, 3, 4, nil] as [Int?] {
    print("\(p.map { "앞 \($0)키 " } ?? "단어 끝")   \(rate(tko, p) { $0 > 0 })   \(rate(ten, p) { $0 < 0 })")
}
print("\n단어 중간에 바꾸는 기준(점수)별: 한글을 잡는 비율 / 영어를 잘못 바꾸는 비율 (앞 3키 이상)")
for t in [2.0, 4, 6, 8, 10] {
    func midHit(_ set: [(String, Double)], _ sign: Double) -> Double {   // 단어를 치는 동안 한 번이라도 기준을 넘나
        var hit = 0.0, all = 0.0
        for (w, n) in set {
            all += n
            if w.count >= 3, (3...w.count).contains(where: { sign * m.score(String(w.prefix($0)), end: false) > t }) { hit += n }
        }
        return hit / all * 100
    }
    print(String(format: "  %4.0f   한글 %5.1f%%  영어 오변환 %5.2f%%", t, midHit(tko, 1), midHit(ten, 1)))
}

let full = train(true)
try! full.tsv().write(toFile: "Resources/keymodel.tsv", atomically: true, encoding: .utf8)
print("\nResources/keymodel.tsv: \(full.grams.count)줄")
