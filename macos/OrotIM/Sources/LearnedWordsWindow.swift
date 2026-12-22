import Cocoa
import SwiftUI

struct LearnedWordRow: Identifiable {
    let id: String
    let key: String
    let ko: Double
    let en: Double
    /// 자주 쓰는 말이면 쓴 횟수, 예외 단어면 0
    var uses = 0

    var total: Double { ko + en }
    var biasLabel: String {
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

    func reload() {
        rows = EngineBridge.shared.listLearnedWords()
    }

    var filtered: [LearnedWordRow] {
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        guard !q.isEmpty else { return rows }
        return rows.filter { $0.key.contains(q) }
    }
}

struct LearnedWordsView: View {
    @ObservedObject var state: LearnedWordsState

    var body: some View {
        VStack(spacing: 0) {
            // 동작 설명 배너 + 검색바
            VStack(alignment: .leading, spacing: 8) {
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
                                .foregroundStyle(row.biasColor)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 2)
                                .background(row.biasColor.opacity(0.12))
                                .cornerRadius(6)
                            Button {
                                EngineBridge.shared.removeLearnedWord(row.key)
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
                Button("전체 초기화", role: .destructive) {
                    let alert = NSAlert()
                    alert.messageText = "배운 단어를 모두 지울까요?"
                    alert.informativeText = "자주 쓰는 말과 예외 단어가 모두 지워집니다. 되돌릴 수 없으며 기본 모델은 그대로입니다."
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
