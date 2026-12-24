import Cocoa
import SwiftUI

/// 창들이 함께 쓰는 색과 부품. 색은 사이트(site/styles.css)와 같은 종이·먹·리본이다.
enum Theme {
    private static func hex(_ v: Int, _ alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: CGFloat(v >> 16 & 0xFF) / 255, green: CGFloat(v >> 8 & 0xFF) / 255, blue: CGFloat(v & 0xFF) / 255, alpha: alpha)
    }
    private static func pair(_ light: NSColor, _ dark: NSColor) -> NSColor {
        NSColor(name: nil) { $0.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light }
    }

    static let window = pair(hex(0xF4F4F1), hex(0x121211))
    static let paper = Color(nsColor: window)
    static let side = Color(nsColor: pair(hex(0xEAEAE5), hex(0x181816)))
    static let sheet = Color(nsColor: pair(hex(0xFFFFFF), hex(0x1E1E1B)))
    static let field = Color(nsColor: pair(hex(0xF4F4F1), hex(0x151513)))
    static let ink = Color(nsColor: pair(hex(0x141413), hex(0xEFEEE9)))
    static let soft = Color(nsColor: pair(hex(0x52524D), hex(0xACA9A0)))
    static let faint = Color(nsColor: pair(hex(0x6E6C65), hex(0x918E85)))
    static let rule = Color(nsColor: pair(hex(0x141413, 0.13), hex(0xEFEEE9, 0.13)))
    static let wash = Color(nsColor: pair(hex(0x141413, 0.075), hex(0xEFEEE9, 0.10)))
    static let ribbon = Color(nsColor: pair(hex(0xD64026), hex(0xEF5A3F)))
    static let good = Color(nsColor: pair(hex(0x15803D), hex(0x34D399)))

    static func orot(_ size: CGFloat) -> Font { .custom("OrotSebeolSerif-Regular", size: size) }

    /// 오롯세벌 한 글자를 가운데에 두려면 내려야 하는 만큼. 이 글꼴은 받침이 없으면 줄 위쪽에 앉는다.
    static func orotDrop(_ glyph: String, _ size: CGFloat) -> CGFloat {
        guard let font = NSFont(name: "OrotSebeolSerif-Regular", size: size) else { return 0 }
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: glyph, attributes: [.font: font]))
        return CTLineGetBoundsWithOptions(line, .useGlyphPathBounds).midY - (font.ascender + font.descender) / 2
    }

    /// 오롯세벌로 쓴 낱말. 쪽마다 높이가 달라지지 않게 받침 있는 글자의 가운데에 맞춘다.
    static func orotText(_ text: String, _ size: CGFloat) -> some View {
        Text(text).font(orot(size)).foregroundStyle(ink).offset(y: orotDrop("한", size))
    }
}

struct Rule: View {
    var body: some View { Rectangle().fill(Theme.rule).frame(height: 1) }
}

/// 제목과 줄들을 담는 카드
struct Card<Content: View>: View {
    var title: String?
    var note: String?
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title {
                Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(Theme.soft).padding(.leading, 2)
            }
            VStack(spacing: 0) { content }
                .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Theme.sheet))
                .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Theme.rule))
            if let note {
                Text(note).font(.system(size: 11.5)).foregroundStyle(Theme.faint)
                    .fixedSize(horizontal: false, vertical: true).padding(.leading, 2)
            }
        }
    }
}

/// 카드 안의 한 줄. 왼쪽에 이름과 설명, 오른쪽에 바꾸는 것.
struct Row<Control: View>: View {
    let title: String
    var note: String?
    @ViewBuilder let control: Control

    var body: some View {
        HStack(spacing: 16) {
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.ink)
                if let note {
                    Text(note).font(.system(size: 11.5)).foregroundStyle(Theme.faint).fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
            control
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 11)
        .frame(minHeight: 46)
    }
}

/// 줄 전체를 눌러 켜고 끈다
struct SwitchRow: View {
    let title: String
    var enabled = true
    let isOn: Binding<Bool>

    var body: some View {
        Toggle(title, isOn: isOn)
            .toggleStyle(InkToggle())
            .disabled(!enabled)
            .opacity(enabled ? 1 : 0.4)
    }
}

private struct InkToggle: ToggleStyle {
    func makeBody(configuration c: Configuration) -> some View {
        Button { c.isOn.toggle() } label: {
            HStack(spacing: 16) {
                c.label.font(.system(size: 13, weight: .medium)).foregroundStyle(Theme.ink)
                Spacer(minLength: 0)
                Capsule()
                    .fill(c.isOn ? Theme.ink : Theme.wash)
                    .overlay(Capsule().strokeBorder(c.isOn ? .clear : Theme.rule))
                    .frame(width: 36, height: 21)
                    .overlay(alignment: c.isOn ? .trailing : .leading) {
                        Circle().fill(c.isOn ? Theme.sheet : Theme.faint).frame(width: 15, height: 15).padding(.horizontal, 3)
                    }
                    .animation(.easeOut(duration: 0.14), value: c.isOn)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 11)
            .frame(minHeight: 46)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation { Toggle(isOn: c.$isOn) { c.label } }
    }
}

/// 먹으로 채운 버튼과 테두리만 있는 버튼
struct InkButton: ButtonStyle {
    var filled = false

    func makeBody(configuration c: Configuration) -> some View {
        c.label
            .font(.system(size: 12, weight: filled ? .semibold : .medium))
            .foregroundStyle(filled ? Theme.paper : Theme.ink)
            .lineLimit(1)
            .fixedSize()
            .padding(.horizontal, 12)
            .frame(height: 28)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(filled ? Theme.ink : Theme.field))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(filled ? .clear : Theme.rule))
            .opacity(c.isPressed ? 0.7 : 1)
            .modifier(DimWhenDisabled())
    }
}

private struct DimWhenDisabled: ViewModifier {
    @Environment(\.isEnabled) var enabled
    func body(content: Content) -> some View { content.opacity(enabled ? 1 : 0.35) }
}

struct InkField: View {
    let hint: String
    var icon: String?
    let text: Binding<String>
    var submit: () -> Void = {}

    var body: some View {
        HStack(spacing: 6) {
            if let icon { Image(systemName: icon).font(.system(size: 11)).foregroundStyle(Theme.faint) }
            TextField(hint, text: text, prompt: Text(hint).foregroundColor(Theme.faint)).textFieldStyle(.plain).font(.system(size: 12.5)).foregroundStyle(Theme.ink).onSubmit(submit)
        }
        .padding(.horizontal, 10)
        .frame(height: 28)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Theme.field))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Theme.rule))
    }
}

struct Tag: View {
    let text: String
    var color = Theme.soft

    var body: some View {
        Text(text)
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(color)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(Capsule().fill(color.opacity(0.1)))
    }
}

struct PageTitle: View {
    let title: String
    var note: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Theme.orotText(title, 30)
            if let note { Text(note).font(.system(size: 12.5)).foregroundStyle(Theme.soft) }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}
