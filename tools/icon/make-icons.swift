// Draws the app icon and writes every file made from it. Run on macOS from
// the repository's root: swift tools/icon/make-icons.swift
//
// macOS: the plate keeps Apple's 824 of 1024, like the other apps in the Dock.
// Windows: icons there have no margin, so the plate fills the canvas.
// Up to 32 px the grid and the crab would only blur, so `gf` stands
// alone, in solid strokes.
import AppKit

let letters = [
    "...........#####",
    "...........##...",
    "...#####..######",
    "..##...##..##...",
    ".##...##..##....",
    ".##...##..##....",
    ".##...##..##....",
    "..######..##....",
    "......##........",
    ".....##.........",
    "##...##.........",
    ".#####..........",
]
let crab = [
    "##...#.#...##",
    "#.#..#.#..#.#",
    ".##.#####.##.",
    "..#########..",
    "...#######...",
    ".#.#.#.#.#.#.",
]

func color(_ r: Double, _ g: Double, _ b: Double) -> CGColor {
    CGColor(srgbRed: r / 255, green: g / 255, blue: b / 255, alpha: 1)
}

/// The icon's colors. The letters fade from `top` to `bottom`.
struct Look {
    let plate, grid, crab: CGColor
    let top, bottom: (Double, Double, Double)
}
let release = Look(
    plate: color(255, 140, 66), grid: color(226, 112, 42), crab: color(92, 38, 14),
    top: (46, 30, 20), bottom: (23, 19, 15))
/// gf Dev (scripts/install-dev.sh): the colors swapped, to tell the two apart
/// in the Dock at any size.
let dev = Look(
    plate: color(23, 19, 15), grid: color(58, 50, 43), crab: color(246, 211, 174),
    top: (255, 154, 77), bottom: (232, 69, 44))

typealias Dot = (x: Double, y: Double)

/// Where each part's dots go on a plate of 824 with its middle at 0, 0.
/// The files with pixels and the welcome screen's SVGs share these.
func letterRows(pitch: Double, top: Double) -> [[Dot]] {
    letters.enumerated().map { row, line in
        line.enumerated().filter { $0.element == "#" }.map {
            (-7.5 * pitch + Double($0.offset) * pitch, top + Double(row) * pitch)
        }
    }
}
func gridDots(pitch: Double, top: Double) -> [Dot] {
    var dots: [Dot] = []
    for row in -3...16 {
        for column in -2...17 {
            let (x, y) = (-7.5 * pitch + Double(column) * pitch, top + Double(row) * pitch)
            // Inside the plate's corners, and clear of the crab.
            let (dx, dy) = (max(abs(x) - 227, 0), max(abs(y) - 227, 0))
            if hypot(dx, dy) > 150 || (x > 50 && y > 205) { continue }
            dots.append((x, y))
        }
    }
    return dots
}
let crabDots: [Dot] = crab.enumerated().flatMap { row, line in
    line.enumerated().filter { $0.element == "#" }.map {
        (94 + Double($0.offset) * 18, 236 + Double(row) * 18)
    }
}
let (gridRadius, letterRadius, crabRadius) = (5.5, 17.5, 7.4)

/// The color of a row of the letters, as red, green and blue up to 255.
func letterColor(_ look: Look, row: Int) -> (Double, Double, Double) {
    let t = Double(row) / Double(letters.count - 1)
    let (a, b) = (look.top, look.bottom)
    return (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

/// The icon as `size` × `size` RGBA. `plate` is the plate's side in a canvas
/// of 1024; the drawing is laid out for 824 and grows with it.
func draw(_ size: Int, plate: Double, look: Look = release) -> CGContext {
    let c = CGContext(
        data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: size * 4,
        space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let scale = Double(size) / 1024 * plate / 824
    c.translateBy(x: Double(size) / 2, y: Double(size) / 2)
    c.scaleBy(x: scale, y: -scale)  // the origin is the middle, y goes down
    let rect = CGRect(x: -412, y: -412, width: 824, height: 824)
    c.setFillColor(look.plate)
    c.addPath(CGPath(roundedRect: rect, cornerWidth: 185, cornerHeight: 185, transform: nil))
    c.fillPath()

    func dot(_ x: Double, _ y: Double, _ r: Double, _ fill: CGColor) {
        c.setFillColor(fill)
        c.fillEllipse(in: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r))
    }
    let small = size <= 32
    let pitch = small ? 46.0 : 41.0
    let top = small ? -5.5 * pitch : -6.6 * pitch
    if !small {
        for d in gridDots(pitch: pitch, top: top) { dot(d.x, d.y, gridRadius, look.grid) }
        for d in crabDots { dot(d.x, d.y, crabRadius, look.crab) }
    }
    for (row, dots) in letterRows(pitch: pitch, top: top).enumerated() {
        let (red, green, blue) = letterColor(look, row: row)
        let fill = color(red, green, blue)
        for d in dots {
            if small {
                c.setFillColor(fill)
                c.fill(CGRect(x: d.x - 25, y: d.y - 25, width: 50, height: 50))
            } else {
                dot(d.x, d.y, letterRadius, fill)
            }
        }
    }
    return c
}

func png(_ size: Int, plate: Double, look: Look = release) -> Data {
    NSBitmapImageRep(cgImage: draw(size, plate: plate, look: look).makeImage()!)
        .representation(using: .png, properties: [:])!
}

func write(_ data: Data, _ path: String) throws {
    try data.write(to: URL(fileURLWithPath: path))
    print(path)
}

let (mac, full) = (824.0, 1000.0)

func writeIcns(_ look: Look, _ path: String) throws {
    let set = FileManager.default.temporaryDirectory
        .appendingPathComponent("gf-\(ProcessInfo.processInfo.processIdentifier).iconset")
    try FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)
    for points in [16, 32, 128, 256, 512] {
        for (scale, suffix) in [(1, ""), (2, "@2x")] {
            try png(points * scale, plate: mac, look: look)
                .write(to: set.appendingPathComponent("icon_\(points)x\(points)\(suffix).png"))
        }
    }
    let iconutil = try Process.run(
        URL(fileURLWithPath: "/usr/bin/iconutil"),
        arguments: ["-c", "icns", set.path, "-o", path])
    iconutil.waitUntilExit()
    try FileManager.default.removeItem(at: set)
    guard iconutil.terminationStatus == 0 else { fatalError("iconutil failed") }
    print(path)
}
try writeIcns(release, "packaging/macos/gf.icns")
try writeIcns(dev, "packaging/macos/gf-dev.icns")

// An .ico is a header, one 16-byte entry per image, then the PNGs.
func bytes<T: FixedWidthInteger>(_ value: T) -> Data {
    withUnsafeBytes(of: value.littleEndian) { Data($0) }
}
let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
let images = sizes.map { png($0, plate: full) }
var ico = bytes(UInt16(0)) + bytes(UInt16(1)) + bytes(UInt16(sizes.count))
var offset = 6 + 16 * sizes.count
for (size, image) in zip(sizes, images) {
    let side = UInt8(size % 256)  // 0 means 256
    ico += Data([side, side, 0, 0]) + bytes(UInt16(1)) + bytes(UInt16(32))
    ico += bytes(UInt32(image.count)) + bytes(UInt32(offset))
    offset += image.count
}
images.forEach { ico += $0 }
try write(ico, "packaging/windows/gf.ico")

// The window's icon wants straight alpha, not premultiplied.
let window = draw(64, plate: full)
var rgba = Data(bytes: window.data!, count: 64 * 64 * 4)
for i in stride(from: 0, to: rgba.count, by: 4) where rgba[i + 3] > 0 {
    for j in i..<i + 3 {
        rgba[j] = UInt8(min(255, Int(rgba[j]) * 255 / Int(rgba[i + 3])))
    }
}
try write(rgba, "crates/gf-app/assets/gf-icon-64.rgba")
try write(png(256, plate: full), "website/assets/gf-icon.png")

// The welcome screen's logo. The crab is a file of its own, in the same
// frame, so that the app can move it over the plate.
func hex(_ red: Double, _ green: Double, _ blue: Double) -> String {
    "#" + [red, green, blue].map { String(format: "%02x", Int($0.rounded())) }.joined()
}
func hex(_ color: CGColor) -> String {
    let c = color.components!
    return hex(c[0] * 255, c[1] * 255, c[2] * 255)
}
func group(_ dots: [Dot], _ radius: Double, _ fill: String) -> String {
    let circles = dots.map { String(format: "<circle cx=\"%.1f\" cy=\"%.1f\" r=\"%.1f\"/>", $0.x, $0.y, radius) }
    return "<g fill=\"\(fill)\">\n\(circles.joined(separator: "\n"))\n</g>\n"
}
func svg(_ body: String) -> Data {
    let open = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-412 -412 824 824\">\n"
    return Data((open + body + "</svg>\n").utf8)
}
let (pitch, top) = (41.0, -6.6 * 41.0)
var logo = "<rect x=\"-412\" y=\"-412\" width=\"824\" height=\"824\" rx=\"185\" fill=\"\(hex(release.plate))\"/>\n"
logo += group(gridDots(pitch: pitch, top: top), gridRadius, hex(release.grid))
for (row, dots) in letterRows(pitch: pitch, top: top).enumerated() {
    let (red, green, blue) = letterColor(release, row: row)
    logo += group(dots, letterRadius, hex(red, green, blue))
}
try write(svg(logo), "crates/gf-app/assets/logo/gf.svg")
try write(svg(group(crabDots, crabRadius, hex(release.crab))), "crates/gf-app/assets/logo/crab.svg")
