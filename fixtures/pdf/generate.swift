import CoreGraphics
import CoreText
import Foundation

func write(_ name: String, password: String?) {
    let url = URL(fileURLWithPath: CommandLine.arguments[1]).appendingPathComponent(name) as CFURL
    var info: [CFString: Any] = [kCGPDFContextTitle: "Calloway quarterly note", kCGPDFContextCreator: "thelemail fixtures"]
    if let password {
        info[kCGPDFContextUserPassword] = password
        info[kCGPDFContextOwnerPassword] = password + "-owner"
    }
    var letter = CGRect(x: 0, y: 0, width: 612, height: 792)
    guard let ctx = CGContext(url, mediaBox: &letter, info as CFDictionary) else { exit(1) }
    let pages: [(CGRect, String)] = [
        (letter, "Quarterly note for the Calloway household"),
        (CGRect(x: 0, y: 0, width: 842, height: 595), "Landscape page with shapes"),
        (CGRect(x: 0, y: 0, width: 595, height: 842), "A4 page with a gradient"),
    ]
    for (index, (box, title)) in pages.enumerated() {
        var mediaBox = box
        let pageInfo = [kCGPDFContextMediaBox: Data(bytes: &mediaBox, count: MemoryLayout<CGRect>.size)] as CFDictionary
        ctx.beginPDFPage(pageInfo)
        ctx.setFillColor(CGColor(red: 0.12, green: 0.36, blue: 0.28, alpha: 1))
        ctx.fill(CGRect(x: 48, y: box.height - 120, width: box.width - 96, height: 4))
        let font = CTFontCreateWithName("Helvetica-Bold" as CFString, 22, nil)
        let attrs = [kCTFontAttributeName: font] as CFDictionary
        let line = CTLineCreateWithAttributedString(CFAttributedStringCreate(nil, title as CFString, attrs))
        ctx.textPosition = CGPoint(x: 48, y: box.height - 100)
        CTLineDraw(line, ctx)
        let body = CTFontCreateWithName("Times-Roman" as CFString, 12, nil)
        let bodyAttrs = [kCTFontAttributeName: body] as CFDictionary
        for row in 0..<24 {
            let text = "Line \(row + 1) of page \(index + 1): the quick brown fox jumps over the lazy dog."
            let l = CTLineCreateWithAttributedString(CFAttributedStringCreate(nil, text as CFString, bodyAttrs))
            ctx.textPosition = CGPoint(x: 48, y: box.height - 160 - CGFloat(row) * 18)
            CTLineDraw(l, ctx)
        }
        if index == 1 {
            ctx.setStrokeColor(CGColor(red: 0.7, green: 0.2, blue: 0.2, alpha: 1))
            ctx.setLineWidth(3)
            ctx.strokeEllipse(in: CGRect(x: 520, y: 80, width: 240, height: 160))
            ctx.setFillColor(CGColor(red: 0.2, green: 0.3, blue: 0.8, alpha: 0.5))
            ctx.fill(CGRect(x: 600, y: 120, width: 180, height: 120))
        }
        if index == 2 {
            let colors = [CGColor(red: 1, green: 0.8, blue: 0.3, alpha: 1), CGColor(red: 0.2, green: 0.5, blue: 0.4, alpha: 1)] as CFArray
            let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: nil)!
            ctx.saveGState()
            ctx.clip(to: CGRect(x: 48, y: 48, width: 499, height: 200))
            ctx.drawLinearGradient(gradient, start: CGPoint(x: 48, y: 48), end: CGPoint(x: 547, y: 248), options: [])
            ctx.restoreGState()
        }
        ctx.endPDFPage()
    }
    ctx.closePDF()
}

write("plain.pdf", password: nil)
write("locked.pdf", password: "calloway")
