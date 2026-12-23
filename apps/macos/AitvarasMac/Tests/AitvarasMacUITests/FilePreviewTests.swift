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
        // A name may hold what a link reads as a fragment, a query or an
        // escape (#402): the path comes back as it went in.
        for marked in ["notes #2.md", "C#/notes.md", "what?.md", "50%25.md", "a%20b.md"] {
            let link = try XCTUnwrap(FilePreview.link(marked))
            XCTAssertEqual(FilePreview.path(in: link), marked)
            XCTAssertEqual(FilePreview.path(in: link.absoluteString), marked)
        }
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

    /// A tool row links the files its call names (#402): the path as the
    /// call has it, however the row's line shortens it. Without files (a
    /// command, or a chat whose files are on another device, #403) the
    /// target is plain text.
    func testAToolRowLinksTheFilesOfItsCall() {
        let read = QuietLine.tool("Read", "src/a.rs", files: ["src/a.rs"])
        XCTAssertEqual(links(read), [FilePreview.link("src/a.rs")!])
        XCTAssertEqual(read.string, "Read  src/a.rs")
        XCTAssertEqual(links(QuietLine.tool("Bash", "cat src/a.rs")), [])
        XCTAssertEqual(links(QuietLine.tool("Read", "src/a.rs")), [], "no file here")

        // The line collapses spaces and is cut; the link isn't.
        let long = "docs/" + String(repeating: "long ", count: 60) + "name  with  spaces.md"
        let cut = QuietLine.tool("Edit", "docs/long long…", files: [long])
        XCTAssertEqual(links(cut), [FilePreview.link(long)!])
        XCTAssertEqual(cut.string, "Edit  docs/long long…")

        // Several files: each name is its own link, in order.
        let several = QuietLine.tool("edit", "a.rs, b, c.rs, a.rs", files: ["a.rs", "b, c.rs", "a.rs"])
        XCTAssertEqual(links(several), ["a.rs", "b, c.rs", "a.rs"].map { FilePreview.link($0)! })
        let hidden = QuietLine.tool("edit", "a.rs, …", files: ["a.rs", "gone.rs"])
        XCTAssertEqual(links(hidden), [FilePreview.link("a.rs")!], "a name the line doesn't show has no link")
    }

    /// The transcript row passes the core's files on: a Read in a chat on
    /// this Mac links, the same row in a copy of another device's chat
    /// (the core sends no files) is text.
    func testATranscriptToolRowLinksOnlyWithFiles() throws {
        func row(_ files: [String]) -> NSAttributedString? {
            let item = TranscriptItem.tool(
                name: "Read", summary: "src/a b.rs", state: .succeeded, reason: nil, output: "",
                outputCut: false, warnings: [], files: files)
            for part in TranscriptLayouts.layout(item, actions: TranscriptActions()).parts {
                if case .line(let line) = part { return line.text }
            }
            return nil
        }
        XCTAssertEqual(links(try XCTUnwrap(row(["src/a  b.rs"]))), [FilePreview.link("src/a  b.rs")!])
        XCTAssertEqual(links(try XCTUnwrap(row([]))), [])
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
