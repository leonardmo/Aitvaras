import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// An answer with every block kind, as agents write them.
let mixedAnswer = """
# Build report

The build **passed** after the fix in `core/src/lib.rs`; see [the docs](https://example.org/docs).
Inline math $e^{i\\pi} + 1 = 0$ sits on the baseline.

## Steps

1. Ran the tests
   - unit
   - integration with a longer line that wraps when the window is narrow
2. Checked the output
- [x] done
- [ ] open

> A quote with *emphasis*.
> > And a nested one.

```swift
let total = values.reduce(0, +)
print(total)
```

$$
\\sum_{k=1}^{n} k = \\frac{n(n+1)}{2}
$$

| Step | Command | Time |
|:-----|:-------:|-----:|
| build | `make app` | 41 s |
| test | `make test-mac` with a long cell that has to wrap | 2 min |

---

![remote chart](https://example.org/chart.png)

Done.
"""

func answer(_ seq: UInt64, _ text: String = mixedAnswer) -> TranscriptRow {
    TranscriptRow(seq: seq, item: .assistant(answer: parseMarkdown(text: text), commentary: false))
}

@MainActor
final class MarkdownLayoutTests: XCTestCase {
    private func layout(_ text: String) -> RowLayout {
        TranscriptLayouts.layout(
            .assistant(answer: parseMarkdown(text: text), commentary: false), actions: TranscriptActions())
    }

    private func markdownParts(_ layout: RowLayout) -> [MarkdownPart] {
        layout.parts.compactMap { if case .markdown(let part) = $0 { part } else { nil } }
    }

    /// Every block kind is a part, and each part view draws at exactly the
    /// height it was measured at, at any width.
    func testEveryBlockKindDrawsAtItsMeasuredHeight() {
        let row = layout(mixedAnswer)
        let parts = markdownParts(row)
        let kinds = Set(parts.map { part -> String in
            switch part.content {
            case .text: "text"
            case .code: "code"
            case .math: "math"
            case .table: "table"
            case .image: "image"
            case .rule: "rule"
            }
        })
        XCTAssertEqual(kinds, ["text", "code", "math", "table", "rule"])
        XCTAssertTrue(parts.contains { $0.marker != nil }, "list markers")
        XCTAssertTrue(parts.contains { $0.quote == 2 }, "nested quote")

        for width in [320.0, 600, 1_200] as [CGFloat] {
            let view = TranscriptRowView()
            view.frame = NSRect(x: 0, y: 0, width: width, height: row.height(width: width))
            view.show(row)
            view.layoutSubtreeIfNeeded()
            let content = row.contentWidth(in: width)
            let partViews = view.subviews.compactMap { $0 as? MarkdownPartView }
            XCTAssertEqual(partViews.count, parts.count)
            var bottom: CGFloat = 0
            for partView in partViews {
                XCTAssertEqual(partView.frame.height, partView.part.height(width: content), "width \(width)")
                partView.layoutSubtreeIfNeeded()
                bottom = max(bottom, partView.frame.maxY)
            }
            XCTAssertLessThanOrEqual(bottom, view.frame.height, "nothing drawn past the row at \(width)")
        }
    }

    func testDisplayMathRendersAndUnknownMathShowsItsSource() {
        let good = MathBlockView(tex: "\\frac{a}{b}", rendered: MathImage.render("\\frac{a}{b}", size: 14, display: true))
        XCTAssertFalse(good.showsSource)
        let tex = "\\notacommand{x}"
        let rendered = MathImage.render(tex, size: 14, display: true)
        XCTAssertNil(rendered)
        XCTAssertTrue(MathBlockView(tex: tex, rendered: rendered).showsSource)

        // The fallback has a height: never a gap.
        let parts = markdownParts(layout("$$\n\\notacommand{x}\n$$"))
        XCTAssertGreaterThan(parts[0].height(width: 400), 10)
        // And it's the source, in mono.
        let source = MarkdownPart.mathSource(tex)
        XCTAssertEqual(source.string, tex)
        let font = source.attribute(.font, at: 0, effectiveRange: nil) as? NSFont
        XCTAssertTrue(font?.isFixedPitch ?? false, "source in mono")
    }

    /// Each block kind on its own is a part of its own kind and draws at
    /// the height it was measured at: paragraph, heading, list, quote,
    /// table, code, display math and a picture.
    func testEachBlockKindAloneDrawsAtItsMeasuredHeight() throws {
        let rep = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 800, pixelsHigh: 400, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("chart-\(UUID().uuidString).png")
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let picture = MdBlock(
            quote: 0, depth: 0, marker: nil,
            kind: .image(alt: "chart", source: .file(path: url.path, width: 800, height: 400), link: nil))

        let cases: [(String, Markdown, String)] = [
            ("paragraph", parseMarkdown(text: "Plain **bold** and `code` with [a link](https://example.org)."), "text"),
            ("heading", parseMarkdown(text: "# Build report"), "text"),
            ("list", parseMarkdown(text: "1. one\n   - nested\n2. two"), "text"),
            ("quote", parseMarkdown(text: "> quoted\n> > nested"), "text"),
            ("table", parseMarkdown(text: "| a | b |\n|---|---|\n| `x` | y |"), "table"),
            ("code", parseMarkdown(text: "```rust\nfn main() {}\n```"), "code"),
            ("math", parseMarkdown(text: "$$\n\\frac{a}{b}\n$$"), "math"),
            ("picture", Markdown(text: "![chart](chart.png)", blocks: [picture]), "image"),
        ]
        for (name, markdown, kind) in cases {
            let row = TranscriptLayouts.layout(.assistant(answer: markdown, commentary: false), actions: TranscriptActions())
            let parts = markdownParts(row)
            XCTAssertFalse(parts.isEmpty, name)
            for part in parts {
                let partKind = switch part.content {
                case .text: "text"
                case .code: "code"
                case .math: "math"
                case .table: "table"
                case .image: "image"
                case .rule: "rule"
                }
                XCTAssertEqual(partKind, kind, name)
            }
            for width in [320.0, 760] as [CGFloat] {
                let view = TranscriptRowView()
                view.frame = NSRect(x: 0, y: 0, width: width, height: row.height(width: width))
                view.show(row)
                view.layoutSubtreeIfNeeded()
                let content = row.contentWidth(in: width)
                let partViews = view.subviews.compactMap { $0 as? MarkdownPartView }
                XCTAssertEqual(partViews.count, parts.count, name)
                for partView in partViews {
                    XCTAssertGreaterThan(partView.frame.height, 0, "\(name) at \(width)")
                    XCTAssertEqual(partView.frame.height, partView.part.height(width: content), "\(name) at \(width)")
                    XCTAssertLessThanOrEqual(partView.frame.maxY, view.frame.height, "\(name) at \(width)")
                }
            }
        }

        // A heading is larger than body text; list items carry markers;
        // quotes their depth.
        let heading = markdownParts(layout("# Build report"))[0]
        guard case .text(let headingText) = heading.content else { return XCTFail("heading") }
        let headingFont = try XCTUnwrap(headingText.attribute(.font, at: 0, effectiveRange: nil) as? NSFont)
        XCTAssertGreaterThan(headingFont.pointSize, RowStyle.bodyFont.pointSize)
        XCTAssertEqual(markdownParts(layout("1. one\n   - nested\n2. two")).filter { $0.marker != nil }.count, 3)
        XCTAssertEqual(markdownParts(layout("> quoted\n> > nested")).map(\.quote), [1, 2])
    }

    func testInlineMathIsAnAttachmentOrItsSource() {
        func text(_ markdown: String) -> NSAttributedString {
            guard case .text(let text) = markdownParts(layout(markdown))[0].content else {
                XCTFail("not text"); return NSAttributedString()
            }
            return text
        }
        let good = text("Area $\\pi r^2$ here")
        var attachments = 0
        good.enumerateAttribute(.attachment, in: NSRange(location: 0, length: good.length)) { value, _, _ in
            if value != nil { attachments += 1 }
        }
        XCTAssertEqual(attachments, 1)

        let bad = text("Broken $\\notacommand{y}$ here")
        XCTAssertTrue(bad.string.contains("\\notacommand{y}"))
        let font = bad.attribute(.font, at: (bad.string as NSString).range(of: "\\notacommand").location, effectiveRange: nil) as? NSFont
        XCTAssertTrue(font?.isFixedPitch ?? false, "source in mono")
    }

    func testWideMathIsScaledToTheColumn() {
        let tex = String(repeating: "a + b + c + d + ", count: 40) + "z"
        guard let math = MathImage.render(tex, size: 14, display: true) else { return XCTFail("render") }
        XCTAssertGreaterThan(math.size.width, 300)
        XCTAssertEqual(math.fitted(width: 300).width, 300)
    }

    func testLinksOpenOnlyForWebAndMail() {
        guard case .text(let text) = markdownParts(layout("[a](https://example.org) [b](file:///etc/hosts)"))[0].content
        else { return XCTFail() }
        var links: [URL] = []
        text.enumerateAttribute(.link, in: NSRange(location: 0, length: text.length)) { value, _, _ in
            if let url = value as? URL { links.append(url) }
        }
        XCTAssertEqual(links, [URL(string: "https://example.org")!])
    }

    func testTableFitsTheColumnAndKeepsInlineCode() throws {
        let parts = markdownParts(layout(mixedAnswer))
        let table = try XCTUnwrap(parts.lazy.compactMap { part -> TableModel? in
            if case .table(let table) = part.content { table } else { nil }
        }.first)
        for width in [260.0, 480, 900] as [CGFloat] {
            let layout = table.layout(width: width)
            XCTAssertEqual(layout.columns.count, 3)
            XCTAssertLessThanOrEqual(layout.columns.reduce(0, +) + 4, width + 0.5, "width \(width)")
            XCTAssertTrue(layout.columns.allSatisfy { $0 >= TableModel.minColumn - 0.5 })
        }
        // Narrow: the long cell wraps, so its row is taller than the header.
        let narrow = table.layout(width: 260)
        XCTAssertGreaterThan(narrow.rows[2], narrow.rows[0])
        let code = table.cells[1][1]
        let font = code.attribute(.font, at: 0, effectiveRange: nil) as? NSFont
        XCTAssertTrue(font?.isFixedPitch ?? false)
    }

    /// Regression: columns sized from the bare text width made every
    /// field wrap its last word ("Ste p").
    func testATableThatFitsWrapsNothing() throws {
        let parts = markdownParts(layout("| Step | Time |\n|---|--:|\n| build | 41 s |\n| test | 2 min |"))
        guard case .table(let table) = parts[0].content else { return XCTFail() }
        let layout = table.layout(width: 700)
        XCTAssertEqual(Set(layout.rows).count, 1, "every row one line: \(layout.rows)")
        XCTAssertLessThan(layout.width, 700, "only as wide as it needs")
    }

    /// Regression: the formula's color was fixed when it was first drawn,
    /// so it vanished after switching between light and dark.
    func testMathFollowsTheAppearance() throws {
        let math = try XCTUnwrap(MathImage.render("x^2", size: 20, display: true))
        func brightness(_ name: NSAppearance.Name) -> CGFloat {
            let rep = NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: Int(math.size.width), pixelsHigh: Int(math.size.height),
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            NSAppearance(named: name)!.performAsCurrentDrawingAppearance {
                math.image.draw(in: NSRect(origin: .zero, size: math.size))
            }
            NSGraphicsContext.restoreGraphicsState()
            var total: CGFloat = 0
            var inked: CGFloat = 0
            for x in 0..<rep.pixelsWide {
                for y in 0..<rep.pixelsHigh {
                    guard let color = rep.colorAt(x: x, y: y), color.alphaComponent > 0.5 else { continue }
                    total += color.brightnessComponent
                    inked += 1
                }
            }
            XCTAssertGreaterThan(inked, 0, "\(name.rawValue) drew nothing")
            return total / max(1, inked)
        }
        XCTAssertLessThan(brightness(.aqua), 0.4, "dark ink on light")
        XCTAssertGreaterThan(brightness(.darkAqua), 0.6, "light ink on dark")
    }

    func testCodeBlockCopiesItsCode() {
        let view = CodeBlockView(code: "make test\nmake app", language: "sh", cut: false)
        view.pasteboard = NSPasteboard(name: NSPasteboard.Name("test-\(UUID().uuidString)"))
        view.copyButton.performClick(nil)
        XCTAssertEqual(view.pasteboard.string(forType: .string), "make test\nmake app")
        view.pasteboard.releaseGlobally()
    }

    func testAHugeCodeBlockIsMeasuredOnceAndCut() {
        let line = "let value = 1234567890 // a line of code\n"
        let huge = "```\n" + String(repeating: line, count: 20_000) + "```"
        let parts = markdownParts(layout(huge))
        guard case .code(let code, _, let cut, _) = parts[0].content else { return XCTFail() }
        XCTAssertTrue(cut)
        XCTAssertLessThanOrEqual(code.utf8.count, 64 * 1024)
        XCTAssertGreaterThan(parts[0].height(width: 600), 1_000)
    }

    func testPicturesFitTheColumnAndAHeightCap() {
        XCTAssertEqual(MarkdownPart.imageSize(CGSize(width: 400, height: 300), width: 600), CGSize(width: 400, height: 300))
        XCTAssertEqual(MarkdownPart.imageSize(CGSize(width: 1_200, height: 600), width: 600), CGSize(width: 600, height: 300))
        let tall = MarkdownPart.imageSize(CGSize(width: 500, height: 2_000), width: 600)
        XCTAssertEqual(tall.height, MarkdownPart.maxImageHeight)
        XCTAssertEqual(MarkdownPart.imageSize(.zero, width: 600), .zero)

        let block = MdBlock(
            quote: 0, depth: 0, marker: nil,
            kind: .image(alt: "chart", source: .file(path: "/nonexistent/chart.png", width: 800, height: 400), link: nil))
        let part = MarkdownLayouts.part(block, color: .primary)
        XCTAssertEqual(part.height(width: 400), 200)
        let view = ImageBlockView(alt: "chart", file: .init(path: "/nonexistent/chart.png", pixels: CGSize(width: 800, height: 400)))
        view.frame = NSRect(x: 0, y: 0, width: 400, height: 200)
        view.layoutSubtreeIfNeeded()
        XCTAssertEqual(view.imageView.frame.size, CGSize(width: 400, height: 200))
    }

    /// A large picture decodes at display size, never at full size.
    func testPicturesDecodeAtDisplaySize() throws {
        let side = 4_000
        let rep = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: side, pixelsHigh: side / 2, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("big-\(UUID().uuidString).png")
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let decoded = try XCTUnwrap(ImageBlockView.decode(path: url.path))
        XCTAssertEqual(max(decoded.width, decoded.height), ImageBlockView.maxDecodedSide)
        XCTAssertNotNil(ImageBlockView.thumbnail(path: url.path))
        XCTAssertNil(ImageBlockView.thumbnail(path: "/nonexistent/picture.png"))
    }

    func testABadgeLinksToItsTarget() throws {
        let parts = markdownParts(layout(
            "[![build](https://ci.example.org/badge.svg)](https://ci.example.org/job/42)"))
        guard case .text(let note) = parts[0].content else { return XCTFail("\(parts[0].content)") }
        var links: [URL] = []
        note.enumerateAttribute(.link, in: NSRange(location: 0, length: note.length)) { value, _, _ in
            if let url = value as? URL { links.append(url) }
        }
        XCTAssertEqual(links, [URL(string: "https://ci.example.org/job/42")!])

        let block = MdBlock(
            quote: 0, depth: 0, marker: nil,
            kind: .image(alt: "chart", source: .file(path: "/nonexistent/c.png", width: 100, height: 50),
                         link: "https://ci.example.org/job/42"))
        guard case .image(_, let file) = MarkdownLayouts.part(block, color: .primary).content else { return XCTFail() }
        let view = ImageBlockView(alt: "chart", file: file)
        var opened: [URL] = []
        view.open = { opened.append($0) }
        view.frame = NSRect(x: 0, y: 0, width: 400, height: 50)
        view.layoutSubtreeIfNeeded()
        let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = view
        let click = try XCTUnwrap(NSEvent.mouseEvent(
            with: .leftMouseUp, location: NSPoint(x: 10, y: 10), modifierFlags: [], timestamp: 0,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 0))
        view.mouseUp(with: click)
        XCTAssertEqual(opened, [URL(string: "https://ci.example.org/job/42")!])
    }

    func testRemoteAndMissingPicturesAreNotes() {
        let parts = markdownParts(layout("![logo](https://example.org/logo.png)\n\n![x](missing.png)"))
        XCTAssertEqual(parts.count, 2)
        for part in parts {
            guard case .text(let note) = part.content else { return XCTFail("\(part.content)") }
            XCTAssertTrue(note.string.hasPrefix("Image: "))
        }
    }

    func testEmptyAndBlankAnswersStillShow() {
        XCTAssertTrue(layout("").parts.isEmpty)
        XCTAssertEqual(layout("   ").parts.count, 1)
    }
}

@MainActor
final class MarkdownScrollTests: XCTestCase {
    private let idle = TranscriptLive(state: .seen)

    func testFollowingKeepsAStreamingMixedAnswerVisible() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: (1...20).map { answer($0) }, total: 20, newer: 0, live: idle, streaming: nil)])
        XCTAssertTrue(h.lastRowFullyVisible)
        // Character chunks, including half-open fences, tables and math.
        var text = ""
        let stream = MarkdownStream()
        for character in mixedAnswer {
            text.append(character)
            guard character == "\n" else { continue }
            h.apply([.live(live: TranscriptLive(state: .running)), .stream(change: stream.update(text: text))])
            XCTAssertTrue(h.lastRowFullyVisible, "after \(text.count) characters")
        }
        h.apply([
            .append(rows: [answer(21, text)]),
            .counts(total: 21, newer: 0),
            .live(live: TranscriptLive(state: .finished)),
            .stream(change: .end),
        ])
        XCTAssertEqual(h.table.numberOfRows, 21)
        XCTAssertTrue(h.lastRowFullyVisible)
        XCTAssertTrue(h.controller.state.isFollowing)
    }

    func testScrolledBackNothingMovesWhenMixedAnswersChange() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: (1...40).map { answer($0) }, total: 40, newer: 0, live: idle, streaming: nil)])
        h.userScroll(toTop: h.table.rect(ofRow: 15).minY + 11)
        let anchor = h.firstVisibleSeq!
        let position = h.position(of: anchor)!
        h.apply([.update(rows: [answer(3, mixedAnswer + "\n\nMore."), answer(38, "short")])])
        XCTAssertEqual(h.position(of: anchor), position)
        for width in stride(from: 360.0, through: 1_300.0, by: 157.0) {
            h.resize(width: width)
            XCTAssertEqual(h.position(of: anchor), position, "width \(width)")
        }
    }

    func testMixedAnswersKeepTheMeasurementBudget() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: (1...100).map { answer($0) }, total: 100, newer: 0, live: idle, streaming: nil)])
        let afterLoad = h.controller.measurements
        XCTAssertLessThanOrEqual(afterLoad, 100)
        h.resize(width: 1_000)
        XCTAssertLessThanOrEqual(h.controller.measurements - afterLoad, 100)
        let before = h.controller.measurements
        h.apply([.update(rows: [answer(100, "changed **once**")])])
        XCTAssertEqual(h.controller.measurements - before, 1)
    }

    func testRowHeightsMatchTheirLayoutAtEveryWidth() {
        let h = TranscriptHarness()
        h.apply([.reset(rows: (1...3).map { answer($0) }, total: 3, newer: 0, live: idle, streaming: nil)])
        for width in [340.0, 700, 1_250] as [CGFloat] {
            h.resize(width: width)
            let tableWidth = h.table.bounds.width
            let expected = TranscriptLayouts.layout(answer(1).item, actions: TranscriptActions()).height(width: tableWidth)
            XCTAssertEqual(h.table.rect(ofRow: 0).height, expected, "width \(width)")
        }
    }
}
