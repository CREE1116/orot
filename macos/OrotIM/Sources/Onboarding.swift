import ApplicationServices
import Cocoa
import SwiftUI

final class OnboardingState: ObservableObject {
    var step = 0 {
        didSet { objectWillChange.send() }
    }
    var accessibilityGranted: Bool = AXIsProcessTrusted() {
        didSet {
            if oldValue != accessibilityGranted {
                objectWillChange.send()
            }
        }
    }

    private var timer: Timer?

    func startPolling() {
        refreshAccessibility()
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            self?.refreshAccessibility()
        }
    }

    func stopPolling() {
        timer?.invalidate()
        timer = nil
    }

    func refreshAccessibility() {
        let granted = AXIsProcessTrusted()
        accessibilityGranted = granted
        if granted && !HIDMapper.shared.isF19TapActive {
            HIDMapper.shared.startF19Tap { isDown, isRepeat, flags in
                EngineBridge.shared.handleCapsLockFromTap(isKeyDown: isDown, isRepeat: isRepeat, flags: flags)
            }
        }
    }

    func requestAccessibility() {
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        _ = AXIsProcessTrustedWithOptions(opts)
        refreshAccessibility()
    }

    func openAccessibilitySettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") {
            NSWorkspace.shared.open(url)
        }
    }
}

struct OnboardingView: View {
    @ObservedObject var state: OnboardingState
    let onFinish: () -> Void

    private let totalSteps = 4

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            // 상단 단계 표시
            HStack(spacing: 6) {
                ForEach(0..<totalSteps, id: \.self) { i in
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
                    bullet("자동 한/영 전환 · 오타 교정", "한/영 키를 잊고 쳐도 자연스럽게 바꾸고 두벌식 타이밍 오타를 바로잡습니다.")
                    bullet("한/영 전환", "Caps Lock으로 지연 없이 즉시 전환하고 메뉴바에 한/A를 표시합니다.")
                    bullet("일렉트론 안정성", "디스코드·슬랙·노션 등에서 끝 글자 증발과 자소 분리를 줄입니다.")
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
            } else if state.step == 2 {
                VStack(alignment: .leading, spacing: 11) {
                    HStack {
                        Text("선택: 손쉬운 사용 권한")
                            .font(.system(size: 20, weight: .bold, design: .rounded))
                        Spacer()
                        Text(state.accessibilityGranted ? "허용됨" : "선택 사항")
                            .font(.caption.weight(.semibold))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(
                                Capsule().fill(
                                    state.accessibilityGranted
                                        ? Color.green.opacity(0.18)
                                        : Color.secondary.opacity(0.16)
                                )
                            )
                            .foregroundStyle(state.accessibilityGranted ? .green : .secondary)
                    }
                    Text("권한 없이도 대부분의 앱에서 정상 동작합니다. 아래 상황이 불편할 때만 원하시면 켜세요.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                    VStack(alignment: .leading, spacing: 6) {
                        Text("• 입력칸 밖에서 한/영 키를 눌렀을 때 경고음이 날 때")
                        Text("• iTerm2 등 일부 터미널에서 Caps Lock 전환이 안 될 때")
                        Text("• 일렉트론 앱에서 커서 위치에 자동/수동 표시를 쓰고 싶을 때")
                    }
                    .font(.callout)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.secondary.opacity(0.08))
                    .cornerRadius(8)

                    Text("※ 권한을 켜면 macOS 보안 정책상 키 입력 모니터링 안내가 표시될 수 있습니다.")
                        .font(.caption)
                        .foregroundStyle(.secondary)

                    HStack(spacing: 8) {
                        Button("권한 요청…") {
                            state.requestAccessibility()
                        }
                        Button("손쉬운 사용 설정 열기") {
                            state.openAccessibilitySettings()
                        }
                    }
                }
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    Text("바로 써보기")
                        .font(.system(size: 20, weight: .bold, design: .rounded))
                    bullet("Caps Lock 짧게", "즉시 한/영 전환 (메뉴바 한 / A가 바로 바뀝니다)")
                    bullet("⌘ + Caps Lock", "자동 ↔ 수동 모드 전환 (설정에서 단축키 변경 가능)")
                    bullet("Caps Lock 길게 (0.5초)", "한/영은 유지하고 Caps Lock만 켜고 끕니다")
                    bullet("한글 모드 ` / ESC", "₩ 대신 ` 입력, ESC로 바로 영문 전환")
                }
            }

            Spacer()

            HStack {
                if state.step > 0 {
                    Button("이전") { state.step -= 1 }
                }
                Spacer()
                if state.step < totalSteps - 1 {
                    Button("다음") { state.step += 1 }
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button("시작하기") {
                        state.stopPolling()
                        onFinish()
                    }
                    .keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(24)
        .frame(width: 460, height: 380)
        .onAppear { state.startPolling() }
        .onDisappear { state.stopPolling() }
    }

    private func bullet(_ title: String, _ desc: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.subheadline.weight(.semibold))
            Text(desc).font(.callout).foregroundStyle(.secondary)
        }
    }
}
