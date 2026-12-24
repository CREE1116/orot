import Cocoa
import SwiftUI

struct Candidate {
    let text: String
    let note: String
}

/// 한자 키(⌥Return)로 여는 후보 창. 열려 있는 동안의 키는 `handle`이 먼저 본다.
final class CandidatePanel {
    static let shared = CandidatePanel()
    static let pageSize = 9

    private(set) var items: [Candidate] = []
    private(set) var selected = 0
    private var anchor = NSRect.zero
    private var onPick: ((Candidate) -> Void)?

    private lazy var panel: NSPanel = {
        let p = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.isOpaque = false
        p.backgroundColor = .clear
        p.hasShadow = true
        p.level = .popUpMenu
        p.collectionBehavior = [.canJoinAllSpaces, .transient, .ignoresCycle, .fullScreenAuxiliary]
        return p
    }()

    var isOpen: Bool { onPick != nil }

    func open(_ items: [Candidate], near anchor: NSRect, onPick: @escaping (Candidate) -> Void) {
        self.items = items
        self.anchor = anchor
        self.onPick = onPick
        selected = 0
        show()
    }

    func close() {
        onPick = nil
        items = []
        panel.orderOut(nil)
    }

    func pick(_ index: Int) {
        guard items.indices.contains(index), let done = onPick else { return }
        let item = items[index]
        close()
        done(item)
    }

    /// 후보 창의 키면 true. 다른 키면 창을 닫고 false라서 그 키는 평소대로 입력된다.
    func handle(keyCode: UInt16, characters: String?) -> Bool {
        let page = selected / Self.pageSize * Self.pageSize
        switch keyCode {
        case KeyCode.downArrow: move(to: selected + 1)
        case KeyCode.upArrow: move(to: selected - 1)
        case KeyCode.rightArrow, KeyCode.pageDown, KeyCode.tab: move(to: page + Self.pageSize)
        case KeyCode.leftArrow, KeyCode.pageUp: move(to: page - Self.pageSize)
        case KeyCode.returnKey, KeyCode.enterPad, KeyCode.space: pick(selected)
        case KeyCode.escape: close()
        default:
            if let n = characters.flatMap({ Int($0) }), (1...Self.pageSize).contains(n) {
                pick(page + n - 1)
                return true
            }
            close()
            return false
        }
        return true
    }

    private func move(to index: Int) {
        guard items.indices.contains(index) else { return }
        selected = index
        show()
    }

    private func show() {
        let host = NSHostingView(rootView: CandidateList(items: items, selected: selected) { [weak self] in self?.pick($0) })
        let size = host.fittingSize
        host.frame = NSRect(origin: .zero, size: size)
        panel.setContentSize(size)
        panel.contentView = host
        let screen = NSScreen.screens.first { $0.frame.contains(anchor.origin) } ?? NSScreen.main
        var origin = NSPoint(x: anchor.minX, y: anchor.minY - size.height - 6)
        if let frame = screen?.visibleFrame {
            if origin.y < frame.minY + 4 { origin.y = anchor.maxY + 6 }
            origin.x = min(max(origin.x, frame.minX + 4), frame.maxX - size.width - 4)
            origin.y = min(max(origin.y, frame.minY + 4), frame.maxY - size.height - 4)
        }
        panel.setFrameOrigin(origin)
        panel.orderFrontRegardless()
        NSAccessibility.post(
            element: NSApp as Any,
            notification: .announcementRequested,
            userInfo: [.announcement: "\(items[selected].text) \(items[selected].note)", .priority: NSAccessibilityPriorityLevel.high.rawValue]
        )
    }
}

struct CandidateList: View {
    let items: [Candidate]
    let selected: Int
    let onPick: (Int) -> Void

    var body: some View {
        let size = CandidatePanel.pageSize
        let start = selected / size * size
        VStack(alignment: .leading, spacing: 1) {
            ForEach(start..<min(start + size, items.count), id: \.self) { i in
                let on = i == selected
                HStack(spacing: 10) {
                    Text("\(i - start + 1)")
                        .font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(on ? Theme.paper.opacity(0.65) : Theme.faint)
                        .frame(width: 10)
                    Text(items[i].text)
                        .font(.system(size: 16))
                        .foregroundStyle(on ? Theme.paper : Theme.ink)
                    Spacer(minLength: 16)
                    Text(items[i].note)
                        .font(.system(size: 11.5))
                        .foregroundStyle(on ? Theme.paper.opacity(0.75) : Theme.faint)
                }
                .lineLimit(1)
                .padding(.horizontal, 9)
                .frame(height: 28)
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(on ? Theme.ink : .clear))
                .contentShape(Rectangle())
                .onTapGesture { onPick(i) }
            }
            if items.count > size {
                HStack {
                    Text("← →")
                    Spacer()
                    Text("\(start / size + 1) / \((items.count + size - 1) / size)").monospacedDigit()
                }
                .font(.system(size: 10.5))
                .foregroundStyle(Theme.faint)
                .padding(EdgeInsets(top: 5, leading: 9, bottom: 2, trailing: 9))
            }
        }
        .padding(5)
        .frame(minWidth: 190, maxWidth: 420)
        .fixedSize()
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Theme.sheet))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Theme.rule))
    }
}
