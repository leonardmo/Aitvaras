import AitvarasTokens
import AppKit
import SwiftUI

/// What a command may do that deserves a look ("Deletes files", "Works
/// outside the project folder"): a shield and the words, in the risk color.
@MainActor
enum CommandWarnings {
    static let color = AitvarasTokens.Color.Risk.text
    static let symbol = "exclamationmark.shield"

    static func line(_ warnings: [String]) -> String? {
        warnings.isEmpty ? nil : warnings.joined(separator: ", ")
    }

    /// The shield and `text`, at caption size.
    static func marked(_ text: String, size: CGFloat = AitvarasTokens.Text.footnote) -> NSAttributedString {
        let result = NSMutableAttributedString()
        let config = NSImage.SymbolConfiguration(pointSize: size, weight: .medium)
        if let image = NSImage(systemSymbolName: symbol, accessibilityDescription: "Warning")?
            .withSymbolConfiguration(config)
        {
            let attachment = NSTextAttachment()
            attachment.image = image
            let font = NSFont.systemFont(ofSize: size)
            attachment.bounds = NSRect(
                x: 0, y: (font.capHeight - image.size.height) / 2, width: image.size.width, height: image.size.height)
            result.append(NSAttributedString(attachment: attachment))
            result.append(NSAttributedString(string: " "))
        }
        result.append(NSAttributedString(string: text))
        result.addAttributes([
            .font: NSFont.systemFont(ofSize: size, weight: .medium),
            .foregroundColor: NSColor(color),
        ], range: NSRange(location: 0, length: result.length))
        return result
    }

    /// The warnings as a tool line's badge, or nil without any.
    static func badge(_ warnings: [String]) -> NSAttributedString? {
        line(warnings).map { marked($0) }
    }
}
