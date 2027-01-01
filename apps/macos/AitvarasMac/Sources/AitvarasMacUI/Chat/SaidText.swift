import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The agent's own words in the panel and the box, with the formatting the
/// core kept (activity-panel.md, "Formatting"): one text, so a selection goes
/// through all of it.
struct SaidText: View {
    let blocks: [MdBlock]
    /// What a peer from before the formatting sends.
    let plain: String

    var body: some View {
        Text(blocks.isEmpty ? AttributedString(plain) : Self.text(blocks))
            .tint(AitvarasTokens.Color.Text.link)
            .environment(\.openURL, OpenURLAction { url in
                // A file previews; no app ever opens it (chat.md, "File previews").
                guard let path = FilePreview.path(in: url) else { return .systemAction }
                FilePreview.open(path)
                return .handled
            })
    }

    static func text(_ blocks: [MdBlock]) -> AttributedString {
        var all = AttributedString()
        for (index, block) in blocks.enumerated() {
            guard case .paragraph(let spans) = block.kind else { continue }
            if index > 0 { all += AttributedString("\n") }
            if block.depth > 0 {
                let indent = String(repeating: "   ", count: Int(block.depth) - 1)
                let marker = block.marker.map { $0.checked.map { $0 ? "☑" : "☐" } ?? $0.label }
                all += AttributedString(indent + (marker.map { $0 + " " } ?? "   "))
            }
            for span in spans { all += text(span) }
        }
        return all
    }

    private static func text(_ span: MdSpan) -> AttributedString {
        var text = AttributedString(span.text)
        var intent: InlinePresentationIntent = []
        if span.bold { intent.insert(.stronglyEmphasized) }
        if span.italic { intent.insert(.emphasized) }
        if span.strike { intent.insert(.strikethrough) }
        // A formula shows its source: these lines have no room to draw one.
        if span.kind != .text { intent.insert(.code) }
        if !intent.isEmpty { text.inlinePresentationIntent = intent }
        // The core only passes http, https and mailto targets on.
        text.link = span.link.flatMap(URL.init(string:)) ?? span.file.flatMap(FilePreview.link)
        return text
    }
}
