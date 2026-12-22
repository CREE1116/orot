// 언어 비교표. 사용: swift sheet.swift out.png 이름=gong.ttf,clover.ttf ...
import AppKit
import CoreText
let a = CommandLine.arguments, items = a[2...].map { $0.split(separator: "=").map(String.init) }
let W = 1100, B = 330, H = B * items.count + 10
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: W, pixelsHigh: H, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
let g = NSGraphicsContext(bitmapImageRep: rep)!
NSGraphicsContext.current = g
NSColor.white.setFill(); NSRect(x: 0, y: 0, width: W, height: H).fill()
func draw(_ s: String, _ f: CTFont, _ x: Double, _ y: Double, _ c: NSColor = .black) {
    g.cgContext.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: [.font: f, .foregroundColor: c])), g.cgContext)
}
for (i, it) in items.enumerated() {
    let top = Double(H - i * B)
    draw(it[0], NSFont.boldSystemFont(ofSize: 17), 24, top - 28, .systemRed)
    for (k, p) in it[1].split(separator: ",").enumerated() {
        guard let d = (CTFontManagerCreateFontDescriptorsFromURL(URL(fileURLWithPath: String(p)) as CFURL) as? [CTFontDescriptor])?.first else { fatalError("\(p)") }
        let y = top - 90 - Double(k) * 150
        draw(k == 0 ? "3벌식" : "4벌식", NSFont.systemFont(ofSize: 13), 24, y + 14, .gray)
        draw("어서 고요한 하늘 아래 닭을 쫓다", CTFontCreateWithFontDescriptor(d, 82, nil), 84, y - 10)
        draw("그래서 종이를 어떻게 움직일지가 글자의 표정을 만든다. 까치가 넓은 값을 읽었다 Orot 2026", CTFontCreateWithFontDescriptor(d, 26, nil), 84, y - 62)
    }
}
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[1]))
