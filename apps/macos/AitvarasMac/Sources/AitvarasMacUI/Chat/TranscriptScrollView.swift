import AppKit

/// Scrolls by exactly what each wheel or trackpad event says, from where
/// the list is now (chat.md, "Following").
///
/// AppKit's own scrolling keeps the gesture's position on another thread
/// and applies it a frame later. The transcript changes under a gesture:
/// rows load above, a turn's rows leave the window, an answer grows. A
/// position from before that put the list somewhere else, or back up from
/// the end. It also bounces past the end, where the chat is to stay still.
final class TranscriptScrollView: NSScrollView {
    /// What was too little to move a pixel.
    private var rest: CGFloat = 0
    /// Goes around every change of the view's size, which it makes by calling
    /// the closure: AppKit moves the list then, without the user.
    var resizing: ((() -> Void) -> Void)?

    override func setFrameSize(_ size: NSSize) {
        guard let resizing else { return super.setFrameSize(size) }
        resizing { super.setFrameSize(size) }
    }

    override class var isCompatibleWithResponsiveScrolling: Bool { false }

    override func scrollWheel(with event: NSEvent) {
        if event.phase.contains(.began) || event.phase.contains(.mayBegin) { rest = 0 }
        let lines = event.hasPreciseScrollingDeltas ? 1 : verticalLineScroll
        let delta = event.scrollingDeltaY * lines + rest
        let scale = window?.backingScaleFactor ?? 1
        let whole = (delta * scale).rounded(.towardZero) / scale
        rest = delta - whole
        guard whole != 0, let document = documentView else { return }
        let clip = contentView
        let end = max(0, document.frame.height + contentInsets.bottom - clip.bounds.height)
        let top = min(max(0, clip.bounds.minY - whole), end)
        guard top != clip.bounds.minY else {
            rest = 0
            return
        }
        clip.scroll(to: NSPoint(x: clip.bounds.minX, y: top))
        reflectScrolledClipView(clip)
        flashScrollers()
    }
}
