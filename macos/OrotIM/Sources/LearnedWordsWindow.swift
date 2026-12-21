import Cocoa
import SwiftUI

struct LearnedWordRow: Identifiable {
    let id: String
    let key: String
    let ko: Double
    let en: Double

    var total: Double { ko + en }
    var biasLabel: String {
        if ko > 0 && en > 0 { return "한/영 모두 유지" }
        if ko > 0 { return "한글 유지" }
        if en > 0 { return "영문 유지" }
        return "유지"
    }
    var biasColor: Color {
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
                Text("자동 변환을 한영 키나 ⌫로 되돌리면 자동으로 등록되어, 다음부터 같은 모드에서는 원문을 유지합니다.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 10) {
                    TextField("예외 키열 검색 (예: git, pr, dkssud)", text: Binding(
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
                    Text(state.rows.isEmpty ? "등록된 예외 단어가 없어요" : "검색 결과가 없어요")
                        .font(.headline)
                        .foregroundStyle(.secondary)
                    if state.rows.isEmpty {
                        Text("자동 변환이 마음에 들지 않을 때 한영 키나 ⌫로 되돌리면\n여기에 자동 등록되어 다시는 같은 곳에서 틀리지 않습니다.")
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
                            .help("예외 해제")
                        }
                        .padding(.vertical, 2)
                    }
                }
                .listStyle(.inset(alternatesRowBackgrounds: true))
            }

            Divider()

            HStack {
                Text("총 \(state.rows.count)개 예외 단어 등록됨")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("전체 초기화", role: .destructive) {
                    let alert = NSAlert()
                    alert.messageText = "등록된 예외 단어를 모두 지울까요?"
                    alert.informativeText = "예외 목록만 비워지며 기본 모델은 유지됩니다."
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
