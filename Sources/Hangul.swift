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
}

/// 맥이 만든 NFD(자모 분리) 한글을 NFC(완성형)로.
enum NFC {
    static func hasDecomposed(_ s: String) -> Bool {
        s.unicodeScalars.contains { (0x1100...0x11FF).contains($0.value) }
    }
    static func fix(_ s: String) -> String { s.precomposedStringWithCanonicalMapping }

    /// 폴더 안 이름을 NFC로 바꿈. `skipNewerThan` 초 안에 바뀐 항목은 쓰는 중일 수 있어 건너뛰고 true를 돌려줌.
    @discardableResult
    static func renameTree(_ root: URL, skipNewerThan: TimeInterval = 0) -> (renamed: Int, busy: Bool) {
        let fm = FileManager.default
        var urls = [root]
        if let e = fm.enumerator(at: root, includingPropertiesForKeys: [.contentModificationDateKey]) {
            for case let u as URL in e { urls.append(u) }
        }
        var renamed = 0, busy = false
        // 안쪽부터 바꿔야 바깥 경로가 바뀌어도 안쪽 경로가 유효함
        for u in urls.sorted(by: { $0.pathComponents.count > $1.pathComponents.count }) {
            let name = u.lastPathComponent
            guard hasDecomposed(name) else { continue }
            if [".crdownload", ".download", ".part"].contains(where: name.hasSuffix) { busy = true; continue }
            if skipNewerThan > 0, let d = try? u.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate,
               Date().timeIntervalSince(d) < skipNewerThan { busy = true; continue }
            let dest = u.deletingLastPathComponent().path + "/" + fix(name)
            // APFS는 NFC/NFD를 같은 이름으로 보므로 FileManager.moveItem은 "이미 있음"으로 실패함: rename(2)를 직접 씀
            if rename(u.path, dest) == 0 { renamed += 1 }
        }
        return (renamed, busy)
    }
}
