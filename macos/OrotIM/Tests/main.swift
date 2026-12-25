// 가짜 입력칸에 키를 넣어 앱이 받는 글자를 본다. 설정과 배운 말을 실제로 쓰므로 CI에서만 돌린다 (macos/test.sh).
import Cocoa
import InputMethodKit
import SwiftUI

/// 글자와 선택 영역만 있는 입력칸
final class Field: NSObject, IMKTextInput {
    var text = ""
    var marked = ""
    var selection = NSRange(location: 0, length: 0)

    func string(_ s: Any?) -> String { (s as? NSAttributedString)?.string ?? s as? String ?? "" }
    func insertText(_ string: Any!, replacementRange: NSRange) {
        let s = self.string(string)
        let range = replacementRange.location == NSNotFound ? selection : replacementRange
        text = (text as NSString).replacingCharacters(in: range, with: s)
        selection = NSRange(location: range.location + s.utf16.count, length: 0)
        marked = ""
    }
    func setMarkedText(_ string: Any!, selectionRange: NSRange, replacementRange: NSRange) { marked = self.string(string) }
    func selectedRange() -> NSRange { selection }
    func markedRange() -> NSRange { NSRange(location: marked.isEmpty ? NSNotFound : selection.location, length: marked.utf16.count) }
    func attributedSubstring(from range: NSRange) -> NSAttributedString! {
        NSMaxRange(range) <= text.utf16.count ? NSAttributedString(string: (text as NSString).substring(with: range)) : nil
    }
    func length() -> Int { text.utf16.count }
    func characterIndex(for point: NSPoint, tracking: IMKLocationToOffsetMappingMode, inMarkedRange: UnsafeMutablePointer<ObjCBool>!) -> Int { 0 }
    func attributes(forCharacterIndex index: Int, lineHeightRectangle rect: UnsafeMutablePointer<NSRect>!) -> [AnyHashable: Any]! {
        rect?.pointee = NSRect(x: 300, y: 500, width: 1, height: 18)
        return [:]
    }
    func validAttributesForMarkedText() -> [Any]! { [] }
    func overrideKeyboard(withKeyboardNamed name: String!) {}
    func selectMode(_ mode: String!) {}
    func supportsUnicode() -> Bool { true }
    func bundleIdentifier() -> String! { "local.orot.test" }
    func windowLevel() -> CGWindowLevel { 0 }
    func supportsProperty(_ property: TSMDocumentPropertyTag) -> Bool { false }
    func uniqueClientIdentifierString() -> String! { "test" }
    func string(from range: NSRange, actualRange: NSRangePointer!) -> String! { attributedSubstring(from: range)?.string }
    func firstRect(forCharacterRange aRange: NSRange, actualRange: NSRangePointer!) -> NSRect { NSRect(x: 300, y: 500, width: 1, height: 18) }
}

let field = Field()
let bridge = EngineBridge.shared
let store = SettingsStore.shared
var failed = 0

func check(_ got: String, _ want: String, _ what: String) {
    print("\(got == want ? "ok" : "WRONG") \(what): \(got)")
    if got != want { failed += 1 }
}

func key(_ code: UInt16, _ chars: String, _ flags: NSEvent.ModifierFlags = []) -> Bool {
    let event = NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: 0, context: nil,
        characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code)!
    return bridge.handle(event, client: field)
}

/// 글자를 친다. 입력기가 받지 않은 키는 앱처럼 직접 넣는다.
func type(_ s: String) {
    let digits: [Character: UInt16] = ["0": 29, "1": 18, "2": 19, "3": 20, ";": 41, ".": 47]
    for c in s {
        let code = c == " " ? KeyCode.space : digits[c] ?? qwertyLetterKeys.first { $0.value == c.lowercased().unicodeScalars.first!.value }!.key
        if !key(code, String(c), c.isUppercase ? .shift : []) { field.insertText(String(c), replacementRange: NSRange(location: NSNotFound, length: 0)) }
    }
}

func open() -> Bool { key(KeyCode.returnKey, "\r", .option) }

func run(_ what: String, _ want: String, korean: Bool = true, _ body: () -> Void) {
    bridge.commit(client: field)
    bridge.setMode(korean ? OrotModeID.hangul : OrotModeID.roman, client: field)
    field.text = ""
    field.selection = NSRange(location: 0, length: 0)
    body()
    bridge.commit(client: field)
    check(field.text, want, what)
}

func shoot(_ view: some View, _ name: String) {
    let host = NSHostingView(rootView: view.environment(\.colorScheme, .light))
    host.frame = NSRect(origin: .zero, size: host.fittingSize)
    let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds)!
    host.cacheDisplay(in: host.bounds, to: rep)
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: name))
}

_ = NSApplication.shared
bridge.activate(client: field)
check("\(store.modelLoaded)", "true", "모델을 읽는다")

run("두벌식", "안녕 pr을 ") { type("dkssud prdmf ") }
run("조합 중 한자", "學校 ") { type("gkrry"); _ = open(); type("3"); type(" ") }
run("조사는 남는다", "學校에서 ") { type("gkrrydptj"); _ = open(); _ = key(KeyCode.downArrow, ""); _ = key(KeyCode.returnKey, "\r"); type(" ") }
run("ESC는 닫기만 한다", "학교 ") { type("gkrry"); _ = open(); _ = key(KeyCode.escape, "\u{1b}"); type(" ") }
run("다른 키는 창을 닫고 이어 친다", "학교가 ") { type("gkrry"); _ = open(); type("rk ") }
run("선택한 글자를 다시 바꾼다", "hello world") {
    field.text = "ㅗ디ㅣㅐ world"
    field.selection = NSRange(location: 0, length: 4)
    _ = open()
    shoot(CandidateList(items: CandidatePanel.shared.items, selected: 0) { _ in }, "candidates-flip.png")
    _ = key(KeyCode.space, " ")
}
run("선택한 글자를 두고 닫으면 그대로다", "학교 world") {
    field.text = "학교 world"
    field.selection = NSRange(location: 0, length: 2)
    check("\(open()) \(field.marked)", "true 학교", "선택한 글자를 조합으로 바꾼다")
    _ = key(KeyCode.escape, "\u{1b}")
}
run("창이 뜨기 전에 친 키도 후보를 고른다", "學校") { type("gkrry"); _ = open(); check("\(CandidatePanel.shared.isOpen)", "true", "바로 키를 받는다"); type("3") }
run("기호", "※") { type("a"); _ = open(); shoot(CandidateList(items: CandidatePanel.shared.items, selected: 1) { _ in }, "candidates.png"); type("2") }
run("바꿀 것이 없으면 앱이 받는다", "") { check("\(open())", "false", "⌥Return 통과") }
check("\(bridge.addWord("ㅈㅅ", expansion: "죄송합니다"))", "true", "상용구 추가")
check("\(bridge.addWord("두 말", expansion: ""))", "false", "낱말만 추가한다")
run("상용구", "죄송합니다 ") { type("wt ") }

// 조합 중의 Enter와 Tab은 확정한 뒤 다시 보낸다. 권한이 없으면 앱이 바로 받는다
for (name, code, chars) in [("Enter", KeyCode.returnKey, "\r"), ("Tab", KeyCode.tab, "\t")] {
    run("조합 중 \(name)", "안녕") {
        type("dkssud")
        check("\(key(code, chars))", "\(AXIsProcessTrusted())", "\(name)를 다시 보낸다")
        check(field.text, "안녕", "\(name) 전에 확정한다")
        check("\(key(code, chars))", "false", "조합이 없으면 앱이 받는다")
    }
}

let file = FileManager.default.temporaryDirectory.appendingPathComponent("orot-export.tsv")
store.escToEnglish = false
check("\(bridge.exportPersonal(to: file))", "true", "내보내기")
store.escToEnglish = true
bridge.removeLearnedWord(LearnedWordRow(id: "", key: "ㅈㅅ", ko: 0, en: 0, expansion: ""))
run("지운 상용구", "ㅈㅅ ") { type("wt ") }
check("\(bridge.importPersonal(from: file)) \(store.escToEnglish)", "true false", "가져오기")
run("가져온 상용구", "죄송합니다 ") { type("wt ") }
try! "아무 글".write(to: file, atomically: true, encoding: .utf8)
check("\(bridge.importPersonal(from: file))", "false", "다른 파일은 받지 않는다")

store.sebeolsik = true
run("세벌식", "안녕 카 github에서 ") { type("jfshea 0f githubjcnt ") }
store.sebeolsik = false
// 한/영은 언어만 바꾸고 자판은 그대로다. 연타해도 빠지지 않는다
store.sebeolsik = true
var before = store.isKorean, missed = 0
for _ in 0..<201 {
    _ = key(KeyCode.f19, "")
    if store.isKorean == before { missed += 1 }
    before = store.isKorean
}
check("\(missed) \(store.sebeolsik)", "0 true", "연타에서 빠진 한/영")
store.manualMode = false
for korean in [true, false, true] {
    if store.isKorean != korean { _ = key(KeyCode.f19, "") }
    run(korean ? "한국어는 세벌식" : "영어는 QWERTY", korean ? "안녕 " : "hello ", korean: korean) { type(korean ? "jfshea " : "hello ") }
}
store.sebeolsik = false
run("두벌식으로 돌린다", "안녕 ") { type("dkssud ") }
// 언어를 하나만 쓰면 한/영 키로도 자동으로도 바뀌지 않는다
let caps = HIDMapper.shared.capsLock()
store.languages = [.korean]
_ = key(KeyCode.f19, "")
HIDMapper.shared.capsLock(set: caps)
check("\(store.isKorean)", "true", "한국어만 쓸 때 한/영")
run("한국어만", "안녕 ㅗ디ㅣㅐ ") { type("dkssud hello ") }
store.languages = [.english]
check("\(store.isKorean)", "false", "영어만 남기면 영어로")
run("영어만", "dkssud ", korean: true) { type("dkssud ") }
store.languages = Language.allCases
run("다시 둘 다", "안녕 pr을 ") { type("dkssud prdmf ") }
CTFontManagerRegisterFontsForURL(Bundle.main.url(forResource: "OrotSebeol-Serif", withExtension: "ttf")! as CFURL, .process, nil)
let nav = SettingsNav()
let words = LearnedWordsState()
words.reload()
for page in SettingsPage.allCases {
    nav.page = page
    shoot(OrotSettingsView(store: store, nav: nav, words: words).frame(width: 780, height: 600), "settings-\(page).png")
}
exit(failed == 0 ? 0 : 1)
