import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// Converts what the core can't decode before it is staged
/// (`stageAttachmentData`): HEIC and HEIF photos become PNG, upright and
/// without metadata. Everything else goes to the core unchanged; it reads
/// PNG, JPEG, GIF and WebP itself and scales them to the model's limits.
public enum AttachmentConversion {
    /// `data` named `name`, converted when the core needs that; `nil` when
    /// it claims to be HEIC but can't be decoded.
    public static func forCore(data: Data, name: String) -> (data: Data, name: String)? {
        guard isHEIC(data) else { return (data, name) }
        guard let png = uprightPNG(data) else { return nil }
        let stem = (name as NSString).deletingPathExtension
        return (png, (stem.isEmpty ? "image" : stem) + ".png")
    }

    /// HEIC and HEIF, by their ISO `ftyp` brand (as the core checks).
    public static func isHEIC(_ data: Data) -> Bool {
        guard data.count >= 12 else { return false }
        let bytes = [UInt8](data.prefix(12))
        guard bytes[4...7] == [0x66, 0x74, 0x79, 0x70] else { return false } // "ftyp"
        let brand = String(decoding: bytes[8...11], as: UTF8.self)
        return ["heic", "heix", "hevc", "hevx", "heim", "heis", "mif1", "msf1"].contains(brand)
    }

    /// The first image, turned as the camera recorded it, as PNG with no
    /// metadata. Full size: the core does the scaling.
    static func uprightPNG(_ data: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int
        else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: max(width, height),
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
        else { return nil }
        let out = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            out, UTType.png.identifier as CFString, 1, nil)
        else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return out as Data
    }
}
