// Draws the CrossReverse app icon (original artwork) as a 1024x1024 PNG.
// Usage: swift packaging/make-icon.swift out.png
import AppKit

let size: CGFloat = 1024
let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "AppIcon.png"
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size), pixelsHigh: Int(size), bitsPerSample: 8,
                           samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                           bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
let ctx = NSGraphicsContext.current!.cgContext

// Rounded-square background with a diagonal gradient.
let inset: CGFloat = 100
let bg = CGRect(x: inset, y: inset, width: size - 2 * inset, height: size - 2 * inset)
let bgPath = CGPath(roundedRect: bg, cornerWidth: 185, cornerHeight: 185, transform: nil)
ctx.saveGState()
ctx.addPath(bgPath)
ctx.clip()
let colors = [CGColor(red: 0.07, green: 0.36, blue: 0.47, alpha: 1), CGColor(red: 0.29, green: 0.16, blue: 0.49, alpha: 1)] as CFArray
let grad = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1])!
ctx.drawLinearGradient(grad, start: CGPoint(x: bg.minX, y: bg.maxY), end: CGPoint(x: bg.maxX, y: bg.minY), options: [])
ctx.restoreGState()

// A window frame (Windows app) ...
ctx.setStrokeColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.95))
ctx.setLineWidth(34)
let win = CGRect(x: 300, y: 330, width: 424, height: 330)
ctx.addPath(CGPath(roundedRect: win, cornerWidth: 36, cornerHeight: 36, transform: nil))
ctx.strokePath()
ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.95))
ctx.fill(CGRect(x: 300, y: 590, width: 424, height: 70))
// ... with four panes.
ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.35))
for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
    ctx.fill(CGRect(x: 350 + CGFloat(dx) * 170, y: 380 + CGFloat(dy) * 100, width: 150, height: 80))
}
// Circular "reverse" arrow around it.
ctx.setStrokeColor(CGColor(red: 0.98, green: 0.78, blue: 0.30, alpha: 1))
ctx.setLineWidth(40)
ctx.setLineCap(.round)
let c = CGPoint(x: 512, y: 495)
ctx.addArc(center: c, radius: 300, startAngle: .pi * 0.15, endAngle: .pi * 1.75, clockwise: false)
ctx.strokePath()
let tipAngle = CGFloat.pi * 0.15
let tip = CGPoint(x: c.x + 300 * cos(tipAngle), y: c.y + 300 * sin(tipAngle))
ctx.setFillColor(CGColor(red: 0.98, green: 0.78, blue: 0.30, alpha: 1))
ctx.move(to: CGPoint(x: tip.x + 70, y: tip.y + 10))
ctx.addLine(to: CGPoint(x: tip.x - 60, y: tip.y + 40))
ctx.addLine(to: CGPoint(x: tip.x + 10, y: tip.y - 85))
ctx.closePath()
ctx.fillPath()

NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
print("wrote \(out)")
