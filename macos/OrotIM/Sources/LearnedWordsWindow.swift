import Cocoa
import SwiftUI

struct LearnedWordRow: Identifiable {
    let id: String
    let key: String
    let ko: Double
    let en: Double

    var total: Double { ko + en }
    var biasLabel: String {
        if ko > en * 1.15 { return "한글 쪽" }
        if en > ko * 1.15 { return "영문 쪽" }
        return "중립"
    }
    var biasColor: Color {
        if ko > en * 1.15 { return .blue }
        if en > ko * 1.15 { return .orange }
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
            // 상단 검색바 및 요약
            HStack(spacing: 10) {
                TextField("키열 검색 (예: hello, git, dkssud)", text: Binding(
                    get: { state.query },
                    set: { state.query = $0 }
                ))
                .textFieldStyle(.roundedBorder)

                Button("새로고침") {
                    state.reload()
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
                        Text("오롯으로 입력하거나 한영 키·⌫로 고치면\n자동으로 여기 쌓이고 기기 안에 저장됩니다.")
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
                            Text(String(format: "한 %.1f · 영 %.1f", row.ko, row.en))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .frame(width: 96, alignment: .trailing)
                            Button {
                                EngineBridge.shared.removeLearnedWord(row.key)
                                state.reload()
                            } label: {
                                Image(systemName: "trash")
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.borderless)
                            .help("이 단어 기록 삭제")
                        }
                        .padding(.vertical, 2)
                    }
                }
                .listStyle(.inset(alternatesRowBackgrounds: true))
            }

            Divider()

            HStack {
                Text("총 \(state.rows.count)개 단어 저장됨")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("전체 초기화", role: .destructive) {
                    let alert = NSAlert()
                    alert.messageText = "개인 학습 기록을 모두 지울까요?"
                    alert.informativeText = "지금까지 배운 단어와 3-gram 통계가 삭제됩니다. 기본 모델은 유지됩니다."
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
