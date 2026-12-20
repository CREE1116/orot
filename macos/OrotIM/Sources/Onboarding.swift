import Cocoa
import SwiftUI

final class OnboardingState: ObservableObject {
    var step = 0 {
        didSet { objectWillChange.send() }
    }
}

struct OnboardingView: View {
    @ObservedObject var state: OnboardingState
    let onFinish: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            // 상단 단계 표시
            HStack(spacing: 6) {
                ForEach(0..<3, id: \.self) { i in
                    Capsule()
                        .fill(i <= state.step ? Color.accentColor : Color.secondary.opacity(0.25))
                        .frame(height: 4)
                }
            }

            if state.step == 0 {
                VStack(alignment: .leading, spacing: 10) {
                    Text("오롯 (Orot)")
                        .font(.system(size: 24, weight: .bold, design: .rounded))
                    Text("생각을 오롯이 한 흐름으로.")
                        .font(.headline)
                        .foregroundStyle(.secondary)
                    Divider().padding(.vertical, 4)
                    bullet("한/영 전환", "Caps Lock으로 지연 없이 즉시 전환하고 메뉴바에 한/A를 표시합니다.")
                    bullet("일렉트론 안정성", "디스코드·슬랙·노션 등에서 끝 글자 증발과 자소 분리를 줄입니다.")
                    bullet("두벌식 편의", "한글에서 ₩ 대신 `, Caps Lock 쌍자음, ESC 영문 전환을 기본 지원합니다.")
                }
            } else if state.step == 1 {
                VStack(alignment: .leading, spacing: 12) {
                    Text("맥 키보드 설정 확인")
                        .font(.system(size: 20, weight: .bold, design: .rounded))
                    Text("오롯 하나로 한/영을 모두 쓰려면, macOS 기본 Caps Lock 전환을 꺼 두는 게 좋습니다.")
                        .foregroundStyle(.secondary)
                    VStack(alignment: .leading, spacing: 8) {
                        Text("1. 아래 버튼으로 키보드 설정을 엽니다.")
                        Text("2. 텍스트 입력 → 입력 소스 → [편집…] 클릭")
                        Text("3. 'Caps Lock 키로 ABC 입력 소스 전환'을 끕니다.")
                        Text("4. 입력 소스를 오롯으로 선택해 두면 준비 끝!")
                    }
                    .font(.callout)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.secondary.opacity(0.08))
                    .cornerRadius(8)

                    Button("시스템 설정 → 키보드 열기") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Keyboard-Settings.extension") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                }
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    Text("바로 써보기")
                        .font(.system(size: 20, weight: .bold, design: .rounded))
                    bullet("Caps Lock 짧게", "즉시 한/영 전환 (메뉴바 한 / A가 바로 바뀝니다)")
                    bullet("Caps Lock 길게 (0.5초)", "한/영은 유지하고 Caps Lock만 켜고 끕니다")
                    bullet("Caps Lock 켜진 상태", "한글에서는 쌍자음·쌍모음, 영어에서는 대문자")
                    bullet("한글 모드 ` / ESC", "₩ 대신 ` 입력, ESC로 바로 영문 전환")
                }
            }

            Spacer()

            HStack {
                if state.step > 0 {
                    Button("이전") { state.step -= 1 }
                }
                Spacer()
                if state.step < 2 {
                    Button("다음") { state.step += 1 }
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button("시작하기") { onFinish() }
                        .keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(24)
        .frame(width: 440, height: 340)
    }

    private func bullet(_ title: String, _ desc: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.subheadline.weight(.semibold))
            Text(desc).font(.callout).foregroundStyle(.secondary)
        }
    }
}
