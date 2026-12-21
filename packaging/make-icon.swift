// Draws the CrossReverse app icon (original artwork) as a 1024x1024 PNG:
// a window on one side, a rounded app tile on the other, and two arrows
// passing between them. Artwork source: packaging/logos/08-bridge.svg.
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

// The SVG is drawn on a 256 unit canvas whose tile spans 16...240. The icon uses the
// macOS icon grid instead (an 824 pt tile inset by 100), so map SVG units onto that.
let inset: CGFloat = 100
let k: CGFloat = (size - 2 * inset) / 224
func X(_ x: CGFloat) -> CGFloat { inset + (x - 16) * k }
func Y(_ y: CGFloat) -> CGFloat { size - (inset + (y - 16) * k) } // SVG y runs downwards
func P(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: X(x), y: Y(y)) }
func R(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> CGRect {
    CGRect(x: X(x), y: Y(y + h), width: w * k, height: h * k)
}

let white = CGColor(red: 1, green: 1, blue: 1, alpha: 1)
let amber = CGColor(red: 1, green: 0.788, blue: 0.302, alpha: 1)

// Rounded-square background with a diagonal gradient.
let bg = CGRect(x: inset, y: inset, width: size - 2 * inset, height: size - 2 * inset)
ctx.saveGState()
ctx.addPath(CGPath(roundedRect: bg, cornerWidth: 185, cornerHeight: 185, transform: nil))
ctx.clip()
let colors = [CGColor(red: 0.059, green: 0.541, blue: 0.416, alpha: 1), // #0f8a6a
              CGColor(red: 0.071, green: 0.290, blue: 0.541, alpha: 1)] as CFArray // #124a8a
let grad = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1])!
ctx.drawLinearGradient(grad, start: CGPoint(x: bg.minX, y: bg.maxY), end: CGPoint(x: bg.maxX, y: bg.minY), options: [])
ctx.restoreGState()

// The window: four panes.
ctx.setFillColor(white)
for dx in [0, 31] as [CGFloat] {
    for dy in [0, 31] as [CGFloat] {
        ctx.addPath(CGPath(roundedRect: R(44 + dx, 100 + dy, 25, 25), cornerWidth: 3 * k, cornerHeight: 3 * k, transform: nil))
        ctx.fillPath()
    }
}

// The app tile: a rounded outline with a dot.
ctx.setStrokeColor(white)
ctx.setLineWidth(10 * k)
ctx.addPath(CGPath(roundedRect: R(166, 98, 50, 62), cornerWidth: 20 * k, cornerHeight: 20 * k, transform: nil))
ctx.strokePath()
ctx.setFillColor(white)
ctx.fillEllipse(in: R(183, 121, 16, 16))

// Two arrows passing between them.
ctx.setLineWidth(9 * k)
ctx.setLineCap(.round)
ctx.setLineJoin(.round)
func arrow(_ color: CGColor, _ points: [CGPoint], _ head: [CGPoint]) {
    ctx.setStrokeColor(color)
    ctx.move(to: points[0]); ctx.addLine(to: points[1]); ctx.strokePath()
    ctx.move(to: head[0]); ctx.addLine(to: head[1]); ctx.addLine(to: head[2]); ctx.strokePath()
}
arrow(white, [P(106, 116), P(146, 116)], [P(136, 106), P(148, 116), P(136, 126)])
arrow(amber, [P(150, 144), P(110, 144)], [P(120, 134), P(108, 144), P(120, 154)])

NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
print("wrote \(out)")
