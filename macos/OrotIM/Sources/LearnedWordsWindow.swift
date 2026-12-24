import Cocoa
import SwiftUI

struct LearnedWordRow: Identifiable {
    let id: String
    let key: String
    let ko: Double
    let en: Double
    /// 자주 쓰는 말이면 쓴 횟수, 예외 단어면 0
    var uses = 0
    /// 상용구면 풀어 쓸 글
    var expansion: String?

    var total: Double { ko + en }
    var label: String {
        if let expansion { return expansion }
        if uses > 0 { return "\(uses)회" }
        if ko > 0 && en > 0 { return "변환 제외" }
        return ko > 0 ? "한글 유지" : "영문 유지"
    }
}

final class LearnedWordsState: ObservableObject {
    var rows: [LearnedWordRow] = [] { didSet { objectWillChange.send() } }
    var query: String = "" { didSet { objectWillChange.send() } }
    var word: String = "" { didSet { objectWillChange.send() } }
    var expansion: String = "" { didSet { objectWillChange.send() } }
    var message: String = "" { didSet { objectWillChange.send() } }

    func add() {
        let key = word.trimmingCharacters(in: .whitespaces)
        if EngineBridge.shared.addWord(key, expansion: expansion) {
            message = "‘\(key)’ 추가됨"
            word = ""
            expansion = ""
            reload()
        } else {
            message = "공백, 숫자, 기호는 사용할 수 없습니다."
        }
    }

    func exportFile() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "오롯 단어와 설정.tsv"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        message = EngineBridge.shared.exportPersonal(to: url) ? "내보내기 완료. 학습한 단어가 포함되어 있습니다." : "파일을 저장하지 못했습니다."
    }

    func importFile() {
        let panel = NSOpenPanel()
        panel.message = "단어는 추가되고 설정은 파일 내용으로 바뀝니다."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        message = EngineBridge.shared.importPersonal(from: url) ? "가져오기 완료" : "오롯에서 내보낸 파일이 아닙니다."
        reload()
    }

    func clear() {
        let alert = NSAlert()
        alert.messageText = "학습한 단어를 모두 삭제할까요?"
        alert.informativeText = "직접 추가한 단어도 함께 삭제되며 되돌릴 수 없습니다. 상용구는 유지됩니다."
        alert.addButton(withTitle: "삭제")
        alert.addButton(withTitle: "취소")
        alert.alertStyle = .warning
        if alert.runModal() == .alertFirstButtonReturn {
            EngineBridge.shared.clearLearnedWords()
            reload()
        }
    }

    func reload() {
        rows = EngineBridge.shared.listLearnedWords()
    }

    var filtered: [LearnedWordRow] {
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        guard !q.isEmpty else { return rows }
        return rows.filter { $0.key.contains(q) || ($0.expansion ?? "").contains(q) }
    }
}

struct LearnedWordsView: View {
    @ObservedObject var state: LearnedWordsState

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            PageTitle(title: "단어장")

            VStack(alignment: .leading, spacing: 9) {
                HStack(spacing: 8) {
                    InkField(hint: "단어", text: text(\.word), submit: state.add).frame(width: 150)
                    InkField(hint: "상용구 (선택)", text: text(\.expansion), submit: state.add)
                    Button("추가") { state.add() }
                        .buttonStyle(InkButton(filled: true))
                        .disabled(state.word.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                if !state.message.isEmpty {
                    Text(state.message).font(.system(size: 11.5)).foregroundStyle(Theme.soft).padding(.leading, 2)
                }
            }
            .padding(14)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Theme.sheet))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Theme.rule))

            VStack(spacing: 10) {
                HStack(spacing: 8) {
                    Text("\(state.filtered.count)개").font(.system(size: 12, weight: .semibold)).foregroundStyle(Theme.soft).padding(.leading, 2)
                    Spacer()
                    InkField(hint: "검색", icon: "magnifyingglass", text: text(\.query)).frame(width: 170)
                    Menu {
                        Button("가져오기…") { state.importFile() }
                        Button("내보내기…") { state.exportFile() }
                        Divider()
                        Button("학습한 단어 모두 삭제…", role: .destructive) { state.clear() }.disabled(state.rows.isEmpty)
                    } label: {
                        Image(systemName: "ellipsis").frame(width: 14, height: 14)
                    }
                    .menuIndicator(.hidden)
                    .buttonStyle(InkButton())
                    .fixedSize()
                    .accessibilityLabel("더 보기")
                }
                list
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Theme.sheet))
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Theme.rule))
            }
        }
        .frame(maxWidth: 720)
        .onAppear { state.reload() }
    }

    @ViewBuilder private var list: some View {
        if state.filtered.isEmpty {
            Text(state.rows.isEmpty ? "저장된 단어 없음" : "검색 결과 없음").font(.system(size: 13)).foregroundStyle(Theme.faint)
        } else {
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(state.filtered) { row in
                        HStack(spacing: 10) {
                            Text(row.key).font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.ink)
                            if row.expansion != nil { Image(systemName: "arrow.right").font(.system(size: 9.5)).foregroundStyle(Theme.faint) }
                            else { Spacer(minLength: 0) }
                            Text(row.label).font(.system(size: 12)).foregroundStyle(Theme.faint)
                            if row.expansion != nil { Spacer(minLength: 0); Tag(text: "상용구") }
                            RemoveButton(label: "\(row.key) 삭제") {
                                EngineBridge.shared.removeLearnedWord(row)
                                state.reload()
                            }
                        }
                        .lineLimit(1)
                        .padding(.leading, 16)
                        .padding(.trailing, 8)
                        .frame(height: 38)
                        .overlay(alignment: .bottom) { Rule().padding(.leading, 16) }
                    }
                }
            }
        }
    }

    private func text(_ path: ReferenceWritableKeyPath<LearnedWordsState, String>) -> Binding<String> {
        Binding(get: { state[keyPath: path] }, set: { state[keyPath: path] = $0 })
    }
}
