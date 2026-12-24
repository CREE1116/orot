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
    var biasLabel: String {
        if let expansion { return expansion }
        if uses > 0 { return "\(uses)번" }
        if ko > 0 && en > 0 { return "한/영 모두 유지" }
        if ko > 0 { return "한글 유지" }
        if en > 0 { return "영문 유지" }
        return "유지"
    }
    var biasColor: Color {
        if uses > 0 { return .green }
        if ko > 0 && en > 0 { return .purple }
        if ko > 0 { return .blue }
        if en > 0 { return .orange }
        return .secondary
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
            message = expansion.isEmpty ? "‘\(key)’을(를) 단어로 추가했습니다." : "이제 ‘\(key)’을(를) 치면 풀어 씁니다."
            word = ""
            expansion = ""
            reload()
        } else {
            message = "띄어쓰기와 숫자, 기호 없이 글자로만 된 낱말을 넣어 주세요."
        }
    }

    func exportFile() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "오롯 단어와 설정.tsv"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        message = EngineBridge.shared.exportPersonal(to: url) ? "내보냈습니다. 자주 쓴 말이 들어 있으니 다른 사람에게 주지 마세요." : "파일을 쓰지 못했습니다."
    }

    func importFile() {
        let panel = NSOpenPanel()
        panel.message = "단어와 상용구는 지금 것에 더하고, 설정은 파일의 것으로 바꿉니다."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        message = EngineBridge.shared.importPersonal(from: url) ? "가져왔습니다." : "오롯에서 내보낸 파일이 아닙니다."
        reload()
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
        VStack(spacing: 0) {
            // 동작 설명 배너 + 검색바
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    TextField("단어 또는 줄임말", text: Binding(get: { state.word }, set: { state.word = $0 }))
                        .frame(width: 140)
                    TextField("풀어 쓸 글 (비우면 단어로 추가)", text: Binding(get: { state.expansion }, set: { state.expansion = $0 }))
                        .onSubmit { state.add() }
                    Button("추가") { state.add() }
                        .disabled(state.word.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                .textFieldStyle(.roundedBorder)
                Text(state.message.isEmpty ? "단어를 넣으면 모르던 이름이나 용어도 바로 알아봅니다. 풀어 쓸 글을 함께 적으면 상용구가 됩니다. (ㅈㅅ → 죄송합니다)" : state.message)
                    .font(.caption)
                    .foregroundStyle(state.message.isEmpty ? .secondary : .primary)
                Divider()
                Text("두 번 이상 쓴 말은 배워서 변환과 오타 교정에 씁니다. 자동 변환을 한영 키나 ⌫로 되돌린 말은 다음부터 바꾸지 않습니다. 모두 이 Mac에만 저장됩니다.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 10) {
                    TextField("배운 단어 검색", text: Binding(
                        get: { state.query },
                        set: { state.query = $0 }
                    ))
                    .textFieldStyle(.roundedBorder)

                    Button("새로고침") {
                        state.reload()
                    }
                }
            }
            .padding(14)

            Divider()

            if state.filtered.isEmpty {
                VStack(spacing: 8) {
                    Spacer()
                    Text(state.rows.isEmpty ? "아직 배운 단어가 없어요" : "검색 결과가 없어요")
                        .font(.headline)
                        .foregroundStyle(.secondary)
                    if state.rows.isEmpty {
                        Text("자주 쓰는 말과, 자동 변환을 되돌린 말이 여기에 모입니다.")
                            .font(.callout)
                            .foregroundStyle(.tertiary)
                            .multilineTextAlignment(.center)
                    }
                    Spacer()
                }
                .frame(maxWidth: .infinity)
            } else {
                List {
                    ForEach(state.filtered) { row in
                        HStack {
                            Text(row.key)
                                .font(.system(.body, design: .monospaced).weight(.medium))
                            Spacer()
                            Text(row.biasLabel)
                                .font(.caption.weight(.semibold))
                                .lineLimit(1)
                                .foregroundStyle(row.biasColor)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 2)
                                .background(row.biasColor.opacity(0.12))
                                .cornerRadius(6)
                            Button {
                                EngineBridge.shared.removeLearnedWord(row)
                                state.reload()
                            } label: {
                                Image(systemName: "trash")
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.borderless)
                            .help("이 말과 조사가 붙은 꼴을 잊기")
                        }
                        .padding(.vertical, 2)
                    }
                }
                .listStyle(.inset(alternatesRowBackgrounds: true))
            }

            Divider()

            HStack {
                Text("총 \(state.rows.count)개")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("가져오기…") { state.importFile() }
                Button("내보내기…") { state.exportFile() }
                Button("배운 단어 모두 지우기", role: .destructive) {
                    let alert = NSAlert()
                    alert.messageText = "배운 단어를 모두 지울까요?"
                    alert.informativeText = "배운 말과 직접 추가한 단어, 예외 단어가 모두 지워지고 되돌릴 수 없습니다. 상용구와 기본 모델은 그대로입니다."
                    alert.addButton(withTitle: "초기화")
                    alert.addButton(withTitle: "취소")
                    alert.alertStyle = .warning
                    if alert.runModal() == .alertFirstButtonReturn {
                        EngineBridge.shared.clearLearnedWords()
                        state.reload()
                    }
                }
                .disabled(state.rows.isEmpty)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
        }
        .frame(minWidth: 440, minHeight: 380)
        .onAppear {
            state.reload()
        }
    }
}
