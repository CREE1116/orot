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
        VStack(alignment: .leading, spacing: 20) {
            step
            Spacer(minLength: 0)
            HStack(spacing: 6) {
                ForEach(0..<totalSteps, id: \.self) { i in
                    Capsule().fill(i == state.step ? Theme.ink : Theme.rule).frame(width: i == state.step ? 18 : 6, height: 6)
                }
                Spacer()
                if state.step > 0 { Button("이전") { state.step -= 1 }.buttonStyle(InkButton()) }
                Button(state.step < totalSteps - 1 ? "다음" : "시작하기") {
                    if state.step < totalSteps - 1 { state.step += 1; return }
                    state.stopPolling()
                    onFinish()
                }
                .buttonStyle(InkButton(filled: true))
                .keyboardShortcut(.defaultAction)
            }
            .accessibilityElement(children: .contain)
        }
        .padding(EdgeInsets(top: 44, leading: 32, bottom: 24, trailing: 32))
        .frame(width: 500, height: 420)
        .background(Theme.paper)
        .ignoresSafeArea()
        .onAppear { state.startPolling() }
        .onDisappear { state.stopPolling() }
    }

    @ViewBuilder private var step: some View {
        switch state.step {
        case 0:
            HStack(spacing: 16) {
                Image(nsImage: NSApp.applicationIconImage).resizable().interpolation(.high).frame(width: 68, height: 68)
                PageTitle(title: "오롯", note: "한/영 자동 전환 입력기")
            }
            Card {
                example("자동 한/영 전환", "dkssud → 안녕")
                Rule()
                example("두벌식 오타 교정", "잇엇어 → 있었어")
                Rule()
                example("오프라인 동작", "입력 내용 전송 없음")
            }
        case 1:
            PageTitle(title: "Caps Lock 설정")
            Card {
                Row(title: "1. macOS 키보드 설정") { Button("열기") { openKeyboardSettings() }.buttonStyle(InkButton()) }
                Rule()
                Row(title: "2. 입력 소스 > 편집") { EmptyView() }
                Rule()
                Row(title: "3. ‘Caps Lock 키로 ABC 입력 소스 전환’ 끄기") { EmptyView() }
                Rule()
                Row(title: "4. 입력 소스를 오롯으로 선택") { EmptyView() }
            }
        case 2:
            PageTitle(title: "손쉬운 사용 권한", note: "선택 사항")
            Card {
                Row(title: "입력칸 밖 한/영 전환 경고음 제거") { EmptyView() }
                Rule()
                Row(title: "일부 터미널의 Caps Lock 전환") { EmptyView() }
                Rule()
                Row(title: "권한") {
                    if state.accessibilityGranted { Tag(text: "켜짐", color: Theme.good) } else {
                        Button("설정 열기") {
                            state.requestAccessibility()
                            state.openAccessibilitySettings()
                        }
                        .buttonStyle(InkButton())
                    }
                }
            }
        default:
            PageTitle(title: "단축키")
            Card {
                key("한/영 전환", "Caps Lock")
                Rule()
                key("자동 모드 전환", "⌘ Caps Lock")
                Rule()
                key("대문자 고정", "Caps Lock 길게")
                Rule()
                key("한자·기호·이모지 변환", "⌥ Return")
                Rule()
                key("자동 변환 취소", "⌫")
            }
        }
    }

    private func example(_ title: String, _ text: String) -> some View {
        Row(title: title) { Text(text).font(.system(size: 12.5)).foregroundStyle(Theme.soft) }
    }

    private func key(_ title: String, _ key: String) -> some View {
        Row(title: title) {
            Text(key).font(.system(size: 12, weight: .medium)).foregroundStyle(Theme.ink)
                .padding(.horizontal, 9).frame(height: 24)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Theme.field))
                .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Theme.rule))
        }
    }
}
