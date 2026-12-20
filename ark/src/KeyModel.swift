import Foundation

/// 키 순서(두벌식 영문 자판 글자)가 한글인지 영어인지: 언어별 키 n-gram 횟수로 나이브 베이즈.
/// 학습은 횟수 더하기라서 칠 때마다 바로 배운다.
struct KeyModel {
    static let order = 4      // 앞 3키 + 이번 키
    static let beta = 30.0    // 낮은 차수와 섞는 비율. 크면 적게 쌓인 조각을 덜 믿음 (3~30 사이 정확도 같음, 개인 학습 몇 번에 휘둘리지 않게 30)
    /// gram → [한글 횟수, 영어 횟수]. 단어 시작은 "^", 끝은 "$". 대소문자는 구분 안 함 (영어 대문자 때문)
    var grams: [String: [Double]] = [:]
    var ctx: [String: [Double]] = [:]   // gram에서 마지막 키를 뺀 것 → 횟수 (확률의 분모)

    static func keys(_ s: String, end: Bool) -> [Character] { Array("^" + s.lowercased() + (end ? "$" : "")) }

    mutating func add(_ s: String, korean: Bool, weight: Double = 1, end: Bool = true) {
        let k = Self.keys(s, end: end), i = korean ? 0 : 1
        for p in 1..<k.count {
            for n in 1...min(Self.order, p + 1) {
                let g = String(k[(p - n + 1)...p])
                grams[g, default: [0, 0]][i] += weight
                ctx[String(g.dropLast()), default: [0, 0]][i] += weight
            }
        }
    }

    /// log P(한글) - log P(영어). 0보다 크면 한글 쪽. end: 단어가 끝났나 (스페이스에서 판단)
    func score(_ s: String, end: Bool) -> Double {
        let k = Self.keys(s, end: end)
        var total = 0.0
        for p in 1..<k.count {
            var pk = 1.0 / 28, pe = 1.0 / 28   // 키 26개 + ^ $
            for n in 1...min(Self.order, p + 1) {
                let g = String(k[(p - n + 1)...p])
                let c = grams[g] ?? [0, 0], h = ctx[String(g.dropLast())] ?? [0, 0]
                pk = (c[0] + Self.beta * pk) / (h[0] + Self.beta)
                pe = (c[1] + Self.beta * pe) / (h[1] + Self.beta)
            }
            total += log(pk) - log(pe)
        }
        return total
    }

    mutating func merge(_ o: KeyModel) {
        for (g, c) in o.grams {
            grams[g, default: [0, 0]][0] += c[0]; grams[g, default: [0, 0]][1] += c[1]
            ctx[String(g.dropLast()), default: [0, 0]][0] += c[0]; ctx[String(g.dropLast()), default: [0, 0]][1] += c[1]
        }
    }

    /// 한 줄에 "gram\t한글\t영어"
    func tsv() -> String {
        grams.sorted { $0.key < $1.key }.map { "\($0.key)\t\(Int($0.value[0].rounded()))\t\(Int($0.value[1].rounded()))" }
            .joined(separator: "\n")
    }

    init() {}
    init(tsv: String) {
        for line in tsv.split(separator: "\n") {
            let f = line.split(separator: "\t", omittingEmptySubsequences: false)
            guard f.count == 3, let a = Double(f[1]), let b = Double(f[2]) else { continue }
            let g = String(f[0])
            grams[g] = [a, b]
            ctx[String(g.dropLast()), default: [0, 0]][0] += a
            ctx[String(g.dropLast()), default: [0, 0]][1] += b
        }
    }
}

/// 잘못 친 한/영을 바꿀지. 점수는 KeyModel.score, 기준은 Tools/train의 정확도 측정으로 정함
enum AutoKorean {
    static let endMargin = 1.0      // 단어 끝. 한 글자 한글(dk 아 2.6, sp 네 1.7)은 넘고, 한 글자로 읽히는 영어(to do go so an: -0.7~0.4)는 못 넘음
    static let midMargin = 8.0      // 단어 중간: 영어 오변환 0.02% (메뉴바 앱은 영어→한글만 씀, 입력기는 양쪽)
    static let contextBias = 3.0    // 앞 단어 언어 쪽으로 기울임
    static let sureMargin = 15.0    // 직접 한영 키를 누른 뒤 친 단어는 이만큼 확실할 때만 바꿈

    /// 두벌식으로 읽었을 때 낱자모 없이 완성된 글자로만 되면 그 한글
    static func candidate(_ keys: String) -> String? {
        guard keys.count >= 2, keys.allSatisfy({ $0.isASCII && $0.isLetter }) else { return nil }
        let h = Hangul.toHangul(keys)
        return h.unicodeScalars.allSatisfy({ (0xAC00...0xD7A3).contains($0.value) }) ? h : nil
    }

    /// 바꿀 언어 (true 한글, false 영어). 안 바꾸면 nil. learned: 이 단어를 [한글로, 영어로] 쓴 횟수
    static func decide(_ keys: String, korean: Bool, score: Double, learned: [Int]? = nil, prevKorean: Bool? = nil,
                       manual: Bool = false, end: Bool) -> Bool? {
        guard keys.allSatisfy({ $0.isASCII && $0.isLetter }) else { return nil }
        if manual && abs(score) < sureMargin { return nil }
        if end, let c = learned, c[0] != c[1] {   // 내 기록이 우선. 한글로는 완성된 글자가 될 때만
            let to = c[0] > c[1]
            return to != korean && (!to || candidate(keys) != nil) ? to : nil
        }
        let s = score + (prevKorean.map { $0 ? contextBias : -contextBias } ?? 0)
        if korean { return end ? (keys.count >= 2 && s < -endMargin ? false : nil) : (keys.count >= 3 && s < -midMargin ? false : nil) }
        if end { return s > endMargin && candidate(keys) != nil ? true : nil }
        return keys.count >= 3 && s > midMargin ? true : nil
    }
}
