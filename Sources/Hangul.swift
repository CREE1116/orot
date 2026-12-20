import Foundation

/// 두벌식 영타 ↔ 한글 변환 ("gksdud" ↔ "한영").
enum Hangul {
    static let cho = Array("ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ")
    static let jung = Array("ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ")
    static let jong: [Character?] = [nil] + Array("ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ")

    static let keyToJamo: [Character: Character] = {
        var m: [Character: Character] = [:]
        for (k, j) in zip("qwertyuiopasdfghjklzxcvbnm", "ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔㅁㄴㅇㄹㅎㅗㅓㅏㅣㅋㅌㅊㅍㅠㅜㅡ") {
            m[k] = j
            m[Character(k.uppercased())] = j
        }
        for (k, j) in zip("QWERTOP", "ㅃㅉㄸㄲㅆㅒㅖ") { m[k] = j }
        return m
    }()
    static let jamoToKey: [Character: String] = {
        var m: [Character: String] = [:]
        for (k, j) in zip("qwertyuiopasdfghjklzxcvbnm", "ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔㅁㄴㅇㄹㅎㅗㅓㅏㅣㅋㅌㅊㅍㅠㅜㅡ") { m[j] = String(k) }
        for (k, j) in zip("QWERTOP", "ㅃㅉㄸㄲㅆㅒㅖ") { m[j] = String(k) }
        return m
    }()
    static let vowelPairs: [String: Character] = ["ㅗㅏ": "ㅘ", "ㅗㅐ": "ㅙ", "ㅗㅣ": "ㅚ", "ㅜㅓ": "ㅝ", "ㅜㅔ": "ㅞ", "ㅜㅣ": "ㅟ", "ㅡㅣ": "ㅢ"]
    static let finalPairs: [String: Character] = ["ㄱㅅ": "ㄳ", "ㄴㅈ": "ㄵ", "ㄴㅎ": "ㄶ", "ㄹㄱ": "ㄺ", "ㄹㅁ": "ㄻ", "ㄹㅂ": "ㄼ",
                                                 "ㄹㅅ": "ㄽ", "ㄹㅌ": "ㄾ", "ㄹㅍ": "ㄿ", "ㄹㅎ": "ㅀ", "ㅂㅅ": "ㅄ"]

    static func isVowel(_ c: Character) -> Bool { jung.contains(c) }
    static func isHangul(_ s: String) -> Bool {
        s.unicodeScalars.contains { (0xAC00...0xD7A3).contains($0.value) || (0x3131...0x318E).contains($0.value) }
    }

    /// 한글이 있으면 영타로, 없으면 한글로.
    static func toggle(_ s: String) -> String { isHangul(s) ? toKeys(s) : toHangul(s) }

    static func toHangul(_ s: String) -> String {
        var out = ""
        var c: Character?, v: [Character] = [], f: [Character] = []   // 초성, 중성(최대 2), 종성(최대 2)

        func vowel() -> Character? { v.isEmpty ? nil : (v.count == 2 ? vowelPairs[String(v)]! : v[0]) }
        func final() -> Character? { f.isEmpty ? nil : (f.count == 2 ? finalPairs[String(f)]! : f[0]) }
        func flush() {
            if let ch = c, let vw = vowel(), let i = cho.firstIndex(of: ch), let m = jung.firstIndex(of: vw) {
                let t = jong.firstIndex(of: final()) ?? 0
                out.append(Character(Unicode.Scalar(0xAC00 + (i * 21 + m) * 28 + t)!))
            } else {
                if let ch = c { out.append(ch) }
                if let vw = vowel() { out.append(vw) }
            }
            c = nil; v = []; f = []
        }

        for key in s {
            guard let j = keyToJamo[key] else { flush(); out.append(key); continue }
            if isVowel(j) {
                if !f.isEmpty {   // 받침이 다음 글자 초성으로 넘어감 (갑+ㅅ+ㅏ → 갑사)
                    let moved = f.removeLast()
                    flush(); c = moved; v = [j]
                } else if v.count == 1, vowelPairs[String(v) + String(j)] != nil {
                    v.append(j)
                } else if v.isEmpty && c != nil {
                    v = [j]
                } else {
                    flush(); v = [j]
                }
            } else {
                if c != nil && !v.isEmpty && f.isEmpty && jong.contains(j) {
                    f = [j]
                } else if f.count == 1, finalPairs[String(f) + String(j)] != nil {
                    f.append(j)
                } else {
                    flush(); c = j
                }
            }
        }
        flush()
        return out
    }

    static func toKeys(_ s: String) -> String {
        var out = ""
        func emit(_ j: Character) {
            if let k = jamoToKey[j] { out += k; return }
            if let pair = (vowelPairs.first { $0.value == j } ?? finalPairs.first { $0.value == j }) {
                for p in pair.key { out += jamoToKey[p] ?? String(p) }
            } else { out.append(j) }
        }
        for ch in s {
            let u = ch.unicodeScalars.first!.value
            if ch.unicodeScalars.count == 1, (0xAC00...0xD7A3).contains(u) {
                let n = Int(u - 0xAC00)
                emit(cho[n / 588]); emit(jung[(n % 588) / 28])
                if let t = jong[n % 28] { emit(t) }
            } else { emit(ch) }
        }
        return out
    }

    /// 입력기 ⌫ 상태. split: 지우기 시작할 때 마지막 글자가 시작된 자리 (그 앞은 확정된 글자로 봄)
    struct Erase { var split: Int?; var whole = false }

    /// 한글은 맥 입력기처럼: 쓰고 있는 마지막 글자는 자모(키) 하나씩, 그 글자를 다 지운 뒤로는 앞 글자를 글자째.
    /// 예: 값이 → 값ㅇ → 값 → (없음), ⌫ 3번
    static func backspace(_ keys: String, korean: Bool, state: inout Erase) -> String {
        guard korean, let last = toHangul(keys).last else { return String(keys.dropLast()) }
        if state.whole {
            let next = String(keys.dropLast(toKeys(String(last)).count))
            state.split = next.count
            return next
        }
        if state.split == nil { state.split = keys.count - toKeys(String(last)).count }
        let next = String(keys.dropLast())
        if next.count <= state.split! { state.whole = true }
        return next
    }

    /// 지우는 중엔 확정된 앞 글자와 마지막 글자를 따로 조합 (세요에서 ㅛ를 지우면 셍이 아니라 세ㅇ)
    static func render(_ keys: String, split: Int?) -> String {
        guard let s = split, s > 0, s < keys.count else { return toHangul(keys) }
        return toHangul(String(keys.prefix(s))) + toHangul(String(keys.dropFirst(s)))
    }
}
