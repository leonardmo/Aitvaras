import AitvarasTokens
import AppKit

/// Files a chat names (a tool's path, a file in an answer) open in Quick
/// Look on click or Space (chat.md, "File previews"). The text carries an
/// `aitvaras-file:` link: no app opens that scheme, so a click never
/// launches the file, and the session asks the core whether the path is
/// a file in the chat's folder before anything is shown.
@MainActor
enum FilePreview {
    static let scheme = "aitvaras-file"

    /// Set by the session: previews a path the open chat names.
    static var open: (String) -> Void = { _ in }

    /// The link for a path, as written or resolved.
    static func link(_ path: String) -> URL? {
        var components = URLComponents()
        components.scheme = scheme
        components.path = path
        return components.url
    }

    /// The path in a link made by `link(_:)`; `nil` for any other link.
    static func path(in link: Any) -> String? {
        let url = (link as? URL) ?? (link as? String).flatMap(URL.init(string:))
        guard let url, url.scheme == scheme else { return nil }
        let path = URLComponents(url: url, resolvingAgainstBaseURL: false)?.path ?? ""
        return path.isEmpty ? nil : path
    }

    /// `text` styled and linked as a file.
    static func mark(_ text: NSMutableAttributedString, range: NSRange, path: String) {
        guard let link = link(path) else { return }
        text.addAttributes([
            .link: link,
            .foregroundColor: NSColor(AitvarasTokens.Color.Text.link),
        ], range: range)
    }

    /// The file link at the caret or selection of `view`, if any.
    static func path(at view: NSTextView) -> String? {
        view.textStorage.flatMap { path(in: $0, at: view.selectedRange().location) }
    }

    /// The file link at `caret` in `text`, or right before it.
    static func path(in text: NSAttributedString, at caret: Int) -> String? {
        for index in [caret, caret - 1] where index >= 0 && index < text.length {
            if let link = text.attribute(.link, at: index, effectiveRange: nil),
               let path = path(in: link) {
                return path
            }
        }
        return nil
    }

    private static var monitor: Any?

    /// Space in selectable text whose caret is in a file link opens it.
    static func watchSpace() {
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            guard event.charactersIgnoringModifiers == " ",
                  event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty,
                  let view = event.window?.firstResponder as? NSTextView,
                  !view.isEditable,
                  let path = path(at: view)
            else { return event }
            open(path)
            return nil
        }
    }
}

/// The link of a chat's name in a row. It means nothing outside the app.
enum ChatNameLink {
    private static let scheme = "aitvaras-chat"

    static func url(_ chat: String) -> URL? { URL(string: "\(scheme):\(chat)") }

    static func chat(in link: Any) -> String? {
        guard let url = link as? URL, url.scheme == scheme else { return nil }
        return String(url.absoluteString.dropFirst(scheme.count + 1))
    }
}

/// A selectable label whose file links preview instead of opening.
final class FileLinkField: NSTextField {
    var openChat: ((String) -> Void)?

    @objc func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
        open(link)
        return true
    }

    func open(_ link: Any) {
        if let chat = ChatNameLink.chat(in: link) {
            openChat?(chat)
            return
        }
        if let path = FilePreview.path(in: link) {
            FilePreview.open(path)
            return
        }
        // Web and mail links open as before.
        let url = (link as? URL) ?? (link as? String).flatMap(URL.init(string:))
        if let url { NSWorkspace.shared.open(url) }
    }
}
