import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Files a chat names open in Quick Look, never in their app
/// (chat.md, "File previews").
@MainActor
final class FilePreviewTests: XCTestCase {
    private var opened: [String] = []
    private var before: ((String) -> Void)?

    override func setUp() async throws {
        before = FilePreview.open
        FilePreview.open = { [weak self] in self?.opened.append($0) }
    }

    override func tearDown() async throws {
        if let before { FilePreview.open = before }
    }

    private func links(_ text: NSAttributedString) -> [URL] {
        var links: [URL] = []
        text.enumerateAttribute(.link, in: NSRange(location: 0, length: text.length)) { value, _, _ in
            if let url = value as? URL { links.append(url) }
        }
        return links
    }

    func testLinksRoundTripPathsWithSpacesAndOnlyTheirScheme() throws {
        let path = "/home/user/My Project/src/main file.rs"
        let link = try XCTUnwrap(FilePreview.link(path))
        XCTAssertEqual(link.scheme, FilePreview.scheme)
        XCTAssertEqual(FilePreview.path(in: link), path)
        XCTAssertEqual(FilePreview.path(in: link.absoluteString), path)
        XCTAssertEqual(FilePreview.path(in: "src/a.rs:12"), nil)
        XCTAssertNil(FilePreview.path(in: URL(string: "https://example.org/a.rs")!))
        XCTAssertNil(FilePreview.path(in: URL(fileURLWithPath: path)))
        XCTAssertNil(FilePreview.path(in: 42))
    }

    /// A span the core resolved to a file gets a preview link; web links
    /// keep theirs; a plain code span stays text.
    func testResolvedSpansBecomeFileLinks() throws {
        let spans = [
            MdSpan(text: "main.rs", kind: .code, bold: false, italic: false, strike: false, link: nil, file: "/p/src/main.rs"),
            MdSpan(text: " and ", kind: .text, bold: false, italic: false, strike: false, link: nil, file: nil),
            MdSpan(text: "site", kind: .text, bold: false, italic: false, strike: false, link: "https://example.org", file: nil),
            MdSpan(text: " ", kind: .text, bold: false, italic: false, strike: false, link: nil, file: nil),
            MdSpan(text: "cargo test", kind: .code, bold: false, italic: false, strike: false, link: nil, file: nil),
        ]
        let text = Inline.attributed(spans, font: RowStyle.bodyFont, color: .primary)
        XCTAssertEqual(links(text), [FilePreview.link("/p/src/main.rs")!, URL(string: "https://example.org")!])
    }

    /// Parsing alone never names a file: only the core's resolution
    /// against the chat's folder does.
    func testParsedLocalLinksAreNotFiles() {
        let markdown = parseMarkdown(text: "[a](src/a.rs) `src/a.rs` [b](file:///etc/hosts)")
        for block in markdown.blocks {
            guard case .paragraph(let spans) = block.kind else { continue }
            XCTAssertTrue(spans.allSatisfy { $0.file == nil }, "\(spans)")
        }
    }

    func testReadEditAndWriteTargetsAreFileLinks() {
        for tool in ["Read", "Edit", "Write", "MultiEdit", "NotebookEdit"] {
            XCTAssertTrue(TranscriptLayouts.names(file: tool), tool)
        }
        for tool in ["Bash", "Grep", "WebFetch", "Task"] {
            XCTAssertFalse(TranscriptLayouts.names(file: tool), tool)
        }
        let read = QuietLine.tool("Read", "src/a.rs", file: true)
        XCTAssertEqual(links(read), [FilePreview.link("src/a.rs")!])
        XCTAssertEqual(read.string, "Read  src/a.rs")
        XCTAssertEqual(links(QuietLine.tool("Bash", "cat src/a.rs")), [])
    }

    /// The turn panel's touched files: one Quick Look target per file a
    /// Read or Edit names; a Codex edit names several.
    func testTouchedFilesAreEachTheirOwnTarget() {
        XCTAssertEqual(FileTargets.paths("src/a b.rs", codex: false), ["src/a b.rs"])
        XCTAssertEqual(FileTargets.paths("src/a.rs, docs/b.md", codex: true), ["src/a.rs", "docs/b.md"])
        XCTAssertEqual(FileTargets.paths("src/a.rs", codex: true), ["src/a.rs"])
    }

    func testAClickOnAFileLinkPreviewsAndNeverOpensIt() throws {
        let field = FileLinkField(wrappingLabelWithString: "")
        let handled = field.textView(NSTextView(), clickedOnLink: FilePreview.link("/p/a.rs")!, at: 0)
        XCTAssertTrue(handled)
        XCTAssertEqual(opened, ["/p/a.rs"])
    }

    /// Space previews the file whose link holds the caret or selection.
    func testSpaceFindsTheLinkAtTheCaret() throws {
        let text = NSMutableAttributedString(string: "see src/a.rs now")
        FilePreview.mark(text, range: NSRange(location: 4, length: 8), path: "/p/src/a.rs")
        let view = NSTextView()
        view.textStorage?.setAttributedString(text)
        view.isEditable = false
        view.setSelectedRange(NSRange(location: 6, length: 0))
        XCTAssertEqual(FilePreview.path(at: view), "/p/src/a.rs")
        view.setSelectedRange(NSRange(location: 12, length: 0))
        XCTAssertEqual(FilePreview.path(at: view), "/p/src/a.rs", "right after the link")
        view.setSelectedRange(NSRange(location: 0, length: 3))
        XCTAssertNil(FilePreview.path(at: view))
        view.setSelectedRange(NSRange(location: 14, length: 0))
        XCTAssertNil(FilePreview.path(at: view))
    }

    /// A picture without a badge link opens in Quick Look on click.
    func testAPictureOpensInQuickLook() throws {
        let view = ImageBlockView(alt: "chart", file: .init(path: "/p/chart.png", pixels: CGSize(width: 100, height: 50)))
        var previewed: [String] = []
        var linked: [URL] = []
        view.preview = { previewed.append($0) }
        view.open = { linked.append($0) }
        view.frame = NSRect(x: 0, y: 0, width: 400, height: 50)
        view.layoutSubtreeIfNeeded()
        let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.contentView = view
        let click = try XCTUnwrap(NSEvent.mouseEvent(
            with: .leftMouseUp, location: NSPoint(x: 10, y: 10), modifierFlags: [], timestamp: 0,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 0))
        view.mouseUp(with: click)
        XCTAssertEqual(previewed, ["/p/chart.png"])
        XCTAssertEqual(linked, [])
    }
}
