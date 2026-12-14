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

// NFC
let nfd = "한글".decomposedStringWithCanonicalMapping
precondition(NFC.hasDecomposed(nfd) && !NFC.hasDecomposed("한글"))
check(NFC.fix(nfd), "한글", "nfc")

// 실제 파일 이름 바꾸기 (APFS에서 NFD → NFC)
let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("gksrmf-test-\(getpid())")
try! FileManager.default.createDirectory(atPath: tmp.path + "/" + "압축폴더".decomposedStringWithCanonicalMapping, withIntermediateDirectories: true)
FileManager.default.createFile(atPath: tmp.path + "/" + "압축폴더".decomposedStringWithCanonicalMapping + "/" + "사진.jpg".decomposedStringWithCanonicalMapping, contents: Data())
let r = NFC.renameTree(tmp)
let names = (FileManager.default.subpaths(atPath: tmp.path) ?? []).sorted()
if r.renamed != 2 || names.contains(where: NFC.hasDecomposed) { print("FAIL rename: \(r) \(names.map { Array($0.unicodeScalars).count })"); failed += 1 }
try? FileManager.default.removeItem(at: tmp)

print(failed == 0 ? "all passed" : "\(failed) failed")
exit(failed == 0 ? 0 : 1)
