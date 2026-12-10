import CoreGraphics
import ImageIO
import UniformTypeIdentifiers
import XCTest

@testable import AitvarasCore

final class AttachmentConversionTests: XCTestCase {
    /// A `width` × `height` picture encoded as `type`, optionally with an
    /// EXIF orientation.
    private func encoded(_ type: UTType, width: Int, height: Int, orientation: Int? = nil) -> Data {
        let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        context.setFillColor(CGColor(red: 0.2, green: 0.4, blue: 0.8, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let out = NSMutableData()
        let destination = CGImageDestinationCreateWithData(out, type.identifier as CFString, 1, nil)!
        var properties: [CFString: Any] = [:]
        if let orientation { properties[kCGImagePropertyOrientation] = orientation }
        CGImageDestinationAddImage(destination, context.makeImage()!, properties as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return out as Data
    }

    private func size(_ data: Data) -> (Int, Int)? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let p = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        else { return nil }
        return (p[kCGImagePropertyPixelWidth] as! Int, p[kCGImagePropertyPixelHeight] as! Int)
    }

    func testAHEICPhotoBecomesAnUprightPNG() throws {
        // Stored 400 × 300, taken turned a quarter (orientation 6).
        let heic = encoded(.heic, width: 400, height: 300, orientation: 6)
        XCTAssertTrue(AttachmentConversion.isHEIC(heic))
        let converted = try XCTUnwrap(AttachmentConversion.forCore(data: heic, name: "IMG_0001.HEIC"))
        XCTAssertEqual(converted.name, "IMG_0001.png")
        XCTAssertEqual(Array(converted.data.prefix(4)), [0x89, 0x50, 0x4E, 0x47])
        let (width, height) = try XCTUnwrap(size(converted.data))
        XCTAssertEqual(width, 300)
        XCTAssertEqual(height, 400)
    }

    func testOtherFilesGoUnchanged() throws {
        let png = encoded(.png, width: 10, height: 10)
        let same = try XCTUnwrap(AttachmentConversion.forCore(data: png, name: "a.png"))
        XCTAssertEqual(same.data, png)
        XCTAssertEqual(same.name, "a.png")
        let text = Data("hello".utf8)
        XCTAssertEqual(AttachmentConversion.forCore(data: text, name: "a.txt")?.data, text)
    }

    func testABrokenHEICIsRefused() {
        var broken = Data([0, 0, 0, 24])
        broken.append(Data("ftypheic".utf8))
        broken.append(Data(repeating: 7, count: 64))
        XCTAssertNil(AttachmentConversion.forCore(data: broken, name: "x.heic"))
    }
}
