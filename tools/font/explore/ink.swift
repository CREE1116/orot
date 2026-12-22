// 잉크 기능 견본(CoreText). 사용: swift ink.swift out.png font.ttf
import AppKit
import CoreText
let a = CommandLine.arguments
let rows = [("끔", ""), ("ss01 잉크 번짐", "ss01"), ("ss02 덜 찍힘", "ss02"), ("ss03 고르지 않은 타격", "ss03")]
let W = 1000, B = 290, H = B * rows.count
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: W, pixelsHigh: H, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
let g = NSGraphicsContext(bitmapImageRep: rep)!
NSGraphicsContext.current = g
NSColor.white.setFill(); NSRect(x: 0, y: 0, width: W, height: H).fill()
guard let d = (CTFontManagerCreateFontDescriptorsFromURL(URL(fileURLWithPath: a[2]) as CFURL) as? [CTFontDescriptor])?.first else { fatalError(a[2]) }
func draw(_ s: String, _ f: CTFont, _ y: Double, _ c: NSColor = .black) {
    g.cgContext.textPosition = CGPoint(x: 24, y: y)
    CTLineDraw(CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: [.font: f, .foregroundColor: c])), g.cgContext)
}
for (i, r) in rows.enumerated() {
    let top = Double(H - i * B)
    let set = r.1.isEmpty ? [] : [[kCTFontOpenTypeFeatureTag: r.1, kCTFontOpenTypeFeatureValue: 1] as [CFString: Any]]
    let dd = CTFontDescriptorCreateCopyWithAttributes(d, [kCTFontFeatureSettingsAttribute: set] as CFDictionary)
    draw(r.0, NSFont.boldSystemFont(ofSize: 15), top - 24, .systemRed)
    draw("하하하 까치 떡을 읽었다 Orot", CTFontCreateWithFontDescriptor(dd, 92, nil), top - 105)
    draw("동해물과 백두산이 마르고 닳도록 하느님이 보우하사 2026", CTFontCreateWithFontDescriptor(dd, 40, nil), top - 185)
    draw("그래서 종이를 어떻게 움직일지가 글자의 표정을 만든다. 글씨는 한 번 찍으면 위치를 바꿀 수 없다.", CTFontCreateWithFontDescriptor(dd, 22, nil), top - 235)
}
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[1]))
