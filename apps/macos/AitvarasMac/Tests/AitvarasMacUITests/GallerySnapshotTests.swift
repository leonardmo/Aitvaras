import AitvarasTokens
import AppKit
import SwiftUI
import XCTest
@testable import AitvarasMacUI

@MainActor
final class GallerySnapshotTests: XCTestCase {
    /// The gallery in both appearances, against the checked-in screenshots.
    func testEverySectionLooksAsBefore() throws {
        for section in GallerySection.allCases {
            for dark in [false, true] {
                try Snapshots.check(
                    GallerySectionView(section: section), name: "gallery-\(section.rawValue)",
                    width: 760, dark: dark)
            }
        }
    }

    /// Drawn here even where the screenshots aren't compared: a section that
    /// is empty or ignores the appearance would pass unnoticed.
    func testSectionsAreDrawnInTheirAppearance() throws {
        for section in GallerySection.allCases {
            let light = try Snapshots.render(GallerySectionView(section: section), width: 760, dark: false)
            let dark = try Snapshots.render(GallerySectionView(section: section), width: 760, dark: true)
            XCTAssertGreaterThan(light.pixelsHigh, 160, section.rawValue)
            XCTAssertGreaterThan(try brightness(light), 0.9, section.rawValue)
            XCTAssertLessThan(try brightness(dark), 0.2, section.rawValue)
            let blank = try Snapshots.render(
                Color(nsColor: .white).frame(height: CGFloat(light.pixelsHigh / 2)), width: 760, dark: false)
            XCTAssertNotNil(Snapshots.difference(light, blank), section.rawValue)
        }
    }

    func testAChangedColorIsNoticed() throws {
        let before = try Snapshots.render(AitvarasTokens.Color.State.failed.frame(height: 20), width: 20, dark: false)
        let again = try Snapshots.render(AitvarasTokens.Color.State.failed.frame(height: 20), width: 20, dark: false)
        let after = try Snapshots.render(AitvarasTokens.Color.State.finished.frame(height: 20), width: 20, dark: false)
        XCTAssertNil(Snapshots.difference(again, before))
        XCTAssertEqual(Snapshots.difference(after, before), "1600 pixels changed")
    }

    func testAChangedSizeIsNoticed() throws {
        let before = try Snapshots.render(Color.red.frame(height: 20), width: 20, dark: false)
        let after = try Snapshots.render(Color.red.frame(height: 21), width: 20, dark: false)
        XCTAssertEqual(Snapshots.difference(after, before), "is 40 × 42, was 40 × 40")
    }

    /// Every component's accessibility and layout rests on these sizes.
    func testControlsHaveTheirTokenHeight() {
        _ = NSApplication.shared
        for size in AitvarasButtonStyle.Size.allCases {
            let host = NSHostingView(rootView: Button("Approve") {}.buttonStyle(.aitvaras(.primary, size: size)))
            XCTAssertEqual(host.fittingSize.height, size.height)
        }
        let send = NSHostingView(
            rootView: Button {} label: { Image(systemName: "arrow.up") }.buttonStyle(.aitvaras(.primary, shape: .send)))
        XCTAssertEqual(
            send.fittingSize, NSSize(width: AitvarasTokens.Composer.sendSize, height: AitvarasTokens.Composer.sendSize))
        XCTAssertEqual(
            NSHostingView(rootView: Chip(text: "This Mac")).fittingSize.height, AitvarasTokens.Control.heightMd)
    }

    func testAnUnknownGlyphNameShowsTheFallback() {
        XCTAssertEqual(GlyphIcon(name: "no-such-glyph").glyph, .fallback)
        XCTAssertEqual(GlyphIcon(name: nil).glyph, .fallback)
        XCTAssertEqual(GlyphIcon(name: "bug").glyph, .bug)
    }

    func testTheRunningDotMovesOnlyWhenAllowed() {
        let view = FlowingGradientView()
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 9, height: 9), styleMask: [.borderless],
            backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = view
        view.layout()
        let gradient = view.layer?.sublayers?.first
        XCTAssertEqual(gradient?.animationKeys() ?? [], [])
        view.moves = true
        XCTAssertEqual(gradient?.animationKeys() ?? [], ["flow"])
        view.moves = false
        XCTAssertEqual(gradient?.animationKeys() ?? [], [])
    }

    private func brightness(_ image: NSBitmapImageRep) throws -> CGFloat {
        // The corner is the section's background.
        try XCTUnwrap(image.colorAt(x: 4, y: 4)?.usingColorSpace(.sRGB)).brightnessComponent
    }
}
