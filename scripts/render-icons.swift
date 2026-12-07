// Render the icons and installer art from assets/logo.svg (macOS only):
//   swift scripts/render-icons.swift
// The results are committed, so builds don't need this.
import AppKit

let assets = "apps/desktop/assets"
guard let logo = NSImage(contentsOfFile: "\(assets)/logo.svg") else {
    fatalError("run from the repository root")
}

func png(_ width: Int, _ height: Int, draw: () -> Void) -> Data {
    let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height, bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    draw()
    NSGraphicsContext.restoreGraphicsState()
    return bitmap.representation(using: .png, properties: [:])!
}

/// The logo, `inset` being the transparent margin as a fraction of the size.
func icon(_ size: Int, inset: CGFloat = 0) -> Data {
    png(size, size) {
        let margin = CGFloat(size) * inset
        logo.draw(in: NSRect(x: 0, y: 0, width: size, height: size).insetBy(dx: margin, dy: margin))
    }
}

func save(_ data: Data, _ path: String) {
    try! data.write(to: URL(fileURLWithPath: path))
}

// Windows .ico: a directory followed by one PNG per size.
let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
let images = sizes.map { icon($0) }
var ico = Data()
func le16(_ v: Int) { ico.append(contentsOf: [UInt8(v & 0xff), UInt8(v >> 8 & 0xff)]) }
func le32(_ v: Int) { le16(v & 0xffff); le16(v >> 16) }
le16(0); le16(1); le16(sizes.count)
var offset = 6 + 16 * sizes.count
for (size, data) in zip(sizes, images) {
    ico.append(contentsOf: [UInt8(size % 256), UInt8(size % 256), 0, 0])
    le16(1); le16(32); le32(data.count); le32(offset)
    offset += data.count
}
images.forEach { ico.append($0) }
save(ico, "\(assets)/relay.ico")

// macOS .icns, with the margin Apple's icon grid expects.
let iconset = NSTemporaryDirectory() + "relay.iconset"
try! FileManager.default.createDirectory(atPath: iconset, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    save(icon(size, inset: 0.098), "\(iconset)/icon_\(size)x\(size).png")
    save(icon(size * 2, inset: 0.098), "\(iconset)/icon_\(size)x\(size)@2x.png")
}
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", iconset, "-o", "packaging/macos/relay.icns"]
try! iconutil.run()
iconutil.waitUntilExit()

// Installer art (Inno Setup scales these down as needed).
save(icon(256), "packaging/windows/wizard-small.png")
save(
    png(492, 942) {
        NSGradient(
            starting: NSColor(srgbRed: 0.055, green: 0.06, blue: 0.072, alpha: 1),
            ending: NSColor(srgbRed: 0.075, green: 0.17, blue: 0.19, alpha: 1)
        )!.draw(in: NSRect(x: 0, y: 0, width: 492, height: 942), angle: 90)
        logo.draw(in: NSRect(x: 116, y: 500, width: 260, height: 260))
        let centered = NSMutableParagraphStyle()
        centered.alignment = .center
        ("Relay" as NSString).draw(
            in: NSRect(x: 0, y: 360, width: 492, height: 100),
            withAttributes: [
                .font: NSFont.systemFont(ofSize: 76, weight: .bold),
                .foregroundColor: NSColor.white, .paragraphStyle: centered,
            ])
    },
    "packaging/windows/wizard.png")
save(icon(512), "\(assets)/logo.png")

// macOS menu bar: just the letter, which the system tints.
let letter = """
    <svg xmlns="http://www.w3.org/2000/svg" width="36" height="36" viewBox="262 262 500 500">
      <path d="M350 724V300H552A124 124 0 0 1 552 548H506L668 724" fill="none" stroke="#000"
            stroke-width="100" stroke-linecap="round" stroke-linejoin="round"/>
    </svg>
    """
let template = NSImage(data: Data(letter.utf8))!
save(png(36, 36) { template.draw(in: NSRect(x: 0, y: 0, width: 36, height: 36)) }, "\(assets)/menubar.png")
