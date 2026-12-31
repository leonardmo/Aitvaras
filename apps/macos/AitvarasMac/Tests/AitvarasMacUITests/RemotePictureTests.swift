import AitvarasCore
import AppKit
import XCTest
@testable import AitvarasMacUI

/// Pictures of a chat on another device (transcript-and-cards.md, "Code and
/// pictures").
@MainActor
final class RemotePictureTests: XCTestCase {
    private var asked = 0
    private var clicked = 0
    private var opened: [String] = []
    private let shelf = PictureShelf()
    private var answer: Result<String, any Error> = .failure(CoreError.Invalid(message: "It isn't there any more."))

    override func setUp() async throws {
        shelf.isMetered = { false }
    }

    private func offer(small: Bool = true, seq: UInt64 = 1) -> PictureOffer {
        PictureOffer(
            picture: RemotePicture(reference: "a.png", version: "1", bytes: 3_200_000, small: small),
            chat: "c", seq: seq, shelf: shelf,
            fetch: { [weak self] click in
                await Task.yield()
                guard let self else { throw CancellationError() }
                asked += 1
                if click { clicked += 1 }
                return try answer.get()
            },
            show: { [weak self] in self?.opened.append($0) })
    }

    private func view(_ offer: PictureOffer?, width: CGFloat = 400, height: CGFloat = 200) -> ImageBlockView {
        let pixels = CGSize(width: width, height: height)
        let view = ImageBlockView(alt: "chart", file: .init(pixels: pixels, offer: offer))
        view.frame = NSRect(x: 0, y: 0, width: 600, height: height)
        view.layoutSubtreeIfNeeded()
        return view
    }

    private func click(_ view: ImageBlockView) throws {
        view.mouseUp(with: try XCTUnwrap(NSEvent.mouseEvent(
            with: .leftMouseUp, location: NSPoint(x: 5, y: 5), modifierFlags: [], timestamp: 0, windowNumber: 0,
            context: nil, eventNumber: 0, clickCount: 1, pressure: 0)))
    }

    private func picture() throws -> String {
        let rep = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 40, pixelsHigh: 20, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("remote-\(UUID().uuidString).png")
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url.path
    }

    private func until(_ done: @MainActor () -> Bool) async throws {
        for _ in 0..<2_000 where !done() { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertTrue(done())
    }

    func testASmallOneLoadsItselfOnceAndOpensOnClick() async throws {
        let path = try picture()
        answer = .success(path)
        let (first, second) = (view(offer()), view(offer()))
        XCTAssertEqual(first.waiting, .loading)
        XCTAssertEqual(first.accessibilityLabel(), "Loading picture…")
        try click(first)
        try await until { first.imageView.image != nil && second.imageView.image != nil }
        XCTAssertNil(first.waiting)
        XCTAssertEqual(asked, 1)
        // A row drawn anew has it at once.
        XCTAssertNil(view(offer()).waiting)
        try click(first)
        XCTAssertEqual(opened, [path])
        XCTAssertEqual(asked, 1)
    }

    func testALargeOneAndAMeteredConnectionWaitForAClick() async throws {
        answer = .success(try picture())
        let large = view(offer(small: false))
        XCTAssertEqual(large.waiting, .asks)
        XCTAssertEqual(large.accessibilityLabel(), "Show Picture (\(Int64(3_200_000).formatted(.byteCount(style: .file))))")
        shelf.isMetered = { true }
        XCTAssertEqual(view(offer(seq: 2)).waiting, .asks)
        XCTAssertEqual(asked, 0)
        try click(large)
        try await until { large.imageView.image != nil }
        XCTAssertEqual(opened, [], "the first click only brings it")
        XCTAssertNil(view(offer(small: false)).waiting, "it is here, so it costs nothing")
    }

    func testAFailureSaysWhyAndTriesAgain() async throws {
        let view = view(offer())
        try await until { view.waiting != .loading }
        XCTAssertEqual(view.accessibilityLabel(), "It isn't there any more. Try Again")
        // Drawn anew it says the same, and asks nobody.
        XCTAssertEqual(self.view(offer()).waiting, view.waiting)
        XCTAssertEqual([asked, clicked], [1, 0])
        answer = .success(try picture())
        XCTAssertTrue(view.accessibilityPerformPress())
        try await until { view.imageView.image != nil }
        XCTAssertEqual([asked, clicked], [2, 1])
        XCTAssertNil(self.view(offer()).waiting)
    }

    /// The first chat after a start can be there before the Mac knows.
    func testAConnectionItDoesNotKnowYetCountsAsMetered() {
        XCTAssertTrue(PictureShelf().isMetered())
    }

    /// The cache made room for others: it is asked for again.
    func testACopyThatIsGoneCanBeBroughtAgain() async throws {
        answer = .success("/nonexistent/a.png")
        let view = view(offer())
        try await until { view.waiting != .loading && view.waiting != nil }
        XCTAssertEqual(view.accessibilityLabel(), "The picture couldn't be read. Try Again")
        answer = .success(try picture())
        try click(view)
        try await until { view.imageView.image != nil }
    }

    func testAPictureKeepsItsRoomAndSaysNothingWhileTheAnswerStreams() {
        let source = ImageSource.elsewhere(
            reference: "a.png", width: 800, height: 400, bytes: 10, version: "1", small: true)
        let block = MdBlock(quote: 0, depth: 0, marker: nil, kind: .image(alt: "chart", source: source, link: nil))
        let part = MarkdownLayouts.part(block, color: .primary)
        XCTAssertEqual(part.height(width: 400), 200)
        guard case .image(_, let file) = part.content else { return XCTFail("\(part.content)") }
        XCTAssertNil(file.offer)
        XCTAssertNil(view(nil).waiting)
        guard case .image(_, let offered) = MarkdownLayouts.part(
            block, color: .primary, picture: { self.offer(small: $0.small) }).content else { return XCTFail() }
        XCTAssertNotNil(offered.offer)
    }

    /// Too small for words: a symbol, and never anything outside its room.
    func testATinyOneHasASymbol() {
        shelf.isMetered = { true }
        for (width, height) in [(20, 10), (100, 100), (400, 12)] as [(CGFloat, CGFloat)] {
            let view = view(offer(), width: width, height: height)
            let shown = view.subviews.filter { !$0.isHidden && $0 !== view.imageView }
            XCTAssertEqual(shown.count, 1)
            XCTAssertTrue(shown[0] is NSImageView)
            XCTAssertTrue(view.imageView.frame.contains(shown[0].frame))
        }
        let words = view(offer(), width: 400, height: 200).subviews.filter { !$0.isHidden }
        XCTAssertTrue(words.contains { $0 is NSTextField })
    }
}
