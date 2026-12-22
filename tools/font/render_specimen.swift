// 고정 견본 렌더. 사용: swift render_specimen.swift out.png a.ttf b.ttf ...
import AppKit
import CoreText
let args = CommandLine.arguments, fonts = Array(args[2...])
let lines = ["동해물과 백두산이 마르고 닳도록 하느님이", "고요한 우주 귤 두유 과외 의자 뒤 웬 예쁜 얘기",
             "닭을 삶고 책을 읽다 앉아 많은 넓은 값 없었다", "까치 떡 빵 쓰고 짜다 뽀얀 뚜껑 꽃 쏟다 뻗"]
let small = "글씨는 한 번 찍으면 위치를 바꿀 수 없다. 그래서 종이를 어떻게 움직일지가 글자의 표정을 만든다. Orot 2026"
let W = 1000, block = 480, H = block * fonts.count + 20
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: W, pixelsHigh: H, bitsPerSample: 8, samplesPerPixel: 4,
                           hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
let g = NSGraphicsContext(bitmapImageRep: rep)!
NSGraphicsContext.current = g
NSColor.white.setFill()
NSRect(x: 0, y: 0, width: W, height: H).fill()
for (i, path) in fonts.enumerated() {
    guard let d = (CTFontManagerCreateFontDescriptorsFromURL(URL(fileURLWithPath: path) as CFURL) as? [CTFontDescriptor])?.first
    else { fatalError("폰트를 열 수 없음: \(path)") }
    var y = Double(H - i * block) - 75
    func draw(_ s: String, _ size: Double, _ step: Double) {
        let f = CTFontCreateWithFontDescriptor(d, size, nil)
        g.cgContext.textPosition = CGPoint(x: 24, y: y)
        CTLineDraw(CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: [.font: f])), g.cgContext)
        y -= step
    }
    for l in lines { draw(l, 76, 92) }
    draw(small, 24, 34)
    draw(small, 17, 34)
}
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[1]))
