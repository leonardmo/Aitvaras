import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

/// Draws views offscreen and compares them with the checked-in screenshots
/// in `Snapshots/` (docs/TESTING.md, "Screenshots of the Mac app").
///
/// Fonts and symbols differ a little between macOS versions, so the
/// references belong to one: the CI image's, named in
/// `Snapshots/macos-version.txt`. On any other macOS the views are drawn but
/// not compared; in CI that is a failure, so an image update can't silently
/// turn the comparison off.
@MainActor
enum Snapshots {
    static let references = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().appendingPathComponent("Snapshots", isDirectory: true)

    private static let environment = ProcessInfo.processInfo.environment

    /// Where the drawn pictures go; CI uploads this folder when a test fails.
    private static let output = environment["AITVARAS_SNAPSHOT_DIR"].map {
        URL(fileURLWithPath: $0, isDirectory: true)
    }

    private static var system: String {
        let version = ProcessInfo.processInfo.operatingSystemVersion
        return "\(version.majorVersion).\(version.minorVersion)"
    }

    static var comparable: Bool {
        let pinned = try? String(
            contentsOf: references.appendingPathComponent("macos-version.txt"), encoding: .utf8)
        return pinned?.trimmingCharacters(in: .whitespacesAndNewlines) == system
    }

    static func check(_ view: some View, name: String, width: CGFloat, dark: Bool) throws {
        let image = try render(view, width: width, dark: dark)
        let file = "\(name)-\(dark ? "dark" : "light").png"
        if let output {
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: output.appendingPathComponent(file))
            // Accepted together with the pictures.
            try Data("\(system)\n".utf8).write(to: output.appendingPathComponent("macos-version.txt"))
        }
        guard comparable else {
            if environment["CI"] != nil {
                XCTFail("The CI image's macOS no longer matches Snapshots/macos-version.txt. Run `make mac-snapshots-accept RUN=<id of this run>` and review the new pictures.")
            }
            return
        }
        let reference = references.appendingPathComponent(file)
        guard let data = try? Data(contentsOf: reference), let expected = NSBitmapImageRep(data: data) else {
            XCTFail("\(file) has no reference. Run `make mac-snapshots-accept RUN=<id of the CI run>`.")
            return
        }
        if let problem = difference(image, expected) {
            XCTFail("\(file): \(problem). If the change is meant, run `make mac-snapshots-accept RUN=<id of the CI run>`.")
        }
    }

    /// At 2x, whatever the screen, in sRGB.
    static func render(_ view: some View, width: CGFloat, dark: Bool) throws -> NSBitmapImageRep {
        _ = NSApplication.shared
        let host = NSHostingView(rootView: view
            .environment(\.drawnOffscreen, true)
            .environment(\.locale, Locale(identifier: "en_US"))
            .frame(width: width)
            .fixedSize(horizontal: false, vertical: true))
        let size = NSSize(width: width, height: ceil(host.fittingSize.height))
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless],
            backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = host
        defer { window.contentView = nil }
        host.layoutSubtreeIfNeeded()
        // Lazy grids fill in on the next turn of the run loop.
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        host.layoutSubtreeIfNeeded()

        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width) * 2, pixelsHigh: Int(size.height) * 2,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)?
            .retagging(with: .sRGB))
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    /// What differs, or nil. A pixel counts once a channel is off by more
    /// than 3 of 255: below that is rounding, which varies between chips.
    static func difference(_ actual: NSBitmapImageRep, _ expected: NSBitmapImageRep) -> String? {
        guard actual.pixelsWide == expected.pixelsWide, actual.pixelsHigh == expected.pixelsHigh else {
            return "is \(actual.pixelsWide) × \(actual.pixelsHigh), was \(expected.pixelsWide) × \(expected.pixelsHigh)"
        }
        guard let a = pixels(actual), let b = pixels(expected) else { return "can't be read" }
        // Tests build unoptimized, where a per-pixel loop over arrays took
        // minutes for the gallery. Equal pictures, the usual case, are one
        // memcmp; the rest is a plain loop over raw bytes.
        let changed = a.withUnsafeBufferPointer { a in
            b.withUnsafeBufferPointer { b -> Int in
                guard let pa = a.baseAddress, let pb = b.baseAddress else { return 0 }
                if memcmp(pa, pb, a.count) == 0 { return 0 }
                var changed = 0
                var pixel = 0
                while pixel < a.count {
                    var channel = pixel
                    let end = pixel + 4
                    while channel < end {
                        let x = pa[channel], y = pb[channel]
                        if (x > y ? x - y : y - x) > 3 {
                            changed += 1
                            break
                        }
                        channel += 1
                    }
                    pixel = end
                }
                return changed
            }
        }
        return changed == 0 ? nil : "\(changed) pixels changed"
    }

    private static func pixels(_ image: NSBitmapImageRep) -> [UInt8]? {
        let (width, height) = (image.pixelsWide, image.pixelsHigh)
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        guard let cgImage = image.cgImage, let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        let drawn = bytes.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            context.draw(cgImage, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        return drawn ? bytes : nil
    }
}
