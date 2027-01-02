import AitvarasTokens
import AppKit
import Observation
import SwiftUI

/// How the app looks on this Mac: light or dark, and the backdrop behind
/// the sidebar (Settings > Appearance).
@MainActor
@Observable
final class Appearance {
    enum Mode: String, CaseIterable {
        case system, light, dark

        var title: String {
            switch self {
            case .system: "Match system"
            case .light: "Light"
            case .dark: "Dark"
            }
        }
    }

    enum Backdrop: String, CaseIterable {
        case dusk, ember, sea, moss, graphite, custom
    }

    static let shared = Appearance()

    // The core keeps these (settings registry, #232); `UserDefaults` is
    // only a copy, so the window opens in the right look before the core
    // has answered.
    var mode: Mode {
        didSet {
            defaults.set(mode.rawValue, forKey: "appearance.mode")
            apply()
            report(SettingIds.appearanceMode, SettingJSON.quoted(mode.rawValue), changed: mode != oldValue)
        }
    }
    var backdrop: Backdrop {
        didSet {
            defaults.set(backdrop.rawValue, forKey: "appearance.backdrop")
            report(SettingIds.backdrop, SettingJSON.quoted(backdrop.rawValue), changed: backdrop != oldValue)
        }
    }
    /// The two colors of the custom backdrop, as RRGGBB.
    var customColors: [String] {
        didSet {
            defaults.set(customColors, forKey: "appearance.backdropColors")
            report(SettingIds.backdropColors, SettingJSON.array(customColors), changed: customColors != oldValue)
        }
    }
    /// The chat text size in points (⌘+ / ⌘− / ⌘0): the transcript, the
    /// composer and the prose column follow it. The rest of the interface
    /// follows the system's text size instead.
    var chatSize: CGFloat {
        get { storedChatSize }
        set {
            let size = Self.clampedChatSize(newValue)
            guard size != storedChatSize else { return }
            NotificationCenter.default.post(name: Self.chatSizeWillChange, object: self)
            storedChatSize = size
            defaults.set(Double(size), forKey: "appearance.chatTextSize")
            report(SettingIds.chatTextSize, SettingJSON.quoted(String(Int(size))), changed: true)
            NotificationCenter.default.post(name: Self.chatSizeChanged, object: self)
        }
    }
    private var storedChatSize: CGFloat
    /// Posted when `chatSize` changes, for the AppKit lists that measure
    /// their rows with it.
    static let chatSizeChanged = Notification.Name("AitvarasChatSizeChanged")
    /// Posted right before, while text is still laid out in the old size.
    static let chatSizeWillChange = Notification.Name("AitvarasChatSizeWillChange")
    /// Sends the user's change to the core (`SettingsModel`).
    @ObservationIgnored var onChange: ((String, String) -> Void)?
    @ObservationIgnored private var fromCore = false
    /// The user's choice; a narrow window folds the sidebar anyway.
    var sidebarShown = true
    var sidebarWidth = AitvarasTokens.Layout.sidebarWidth
    /// The terminal panel's width, dragged by the user.
    private(set) var terminalWidth: CGFloat
    /// The folded sidebar is open over the content.
    var peeking = false
    @ObservationIgnored private var peekTask: Task<Void, Never>?
    @ObservationIgnored private var floatingHeld = false
    /// The wait before each look at the pointer while the bar is open.
    /// Replaced in tests, which count the looks.
    @ObservationIgnored var untilNextLook: @MainActor () async -> Void = {
        try? await Task.sleep(for: .milliseconds(60))
    }
    /// Covers the folded bar, open or not.
    @ObservationIgnored weak var barView: NSView?
    /// Replaced in tests.
    @ObservationIgnored lazy var pointerOnBar: () -> Bool = { [weak self] in
        guard let view = self?.barView, let window = view.window else { return false }
        // Where the pointer is on the screen, which is also right outside
        // the window and while another app is in front; the window's own
        // idea of it can stop there.
        let screen = NSEvent.mouseLocation
        let inBar = view.bounds.contains(view.convert(window.convertPoint(fromScreen: screen), from: nil))
        guard inBar else { return false }
        // Not when another window lies over the bar there. A popover or
        // menu of this window counts as the bar.
        let top = NSWindow.windowNumber(at: screen, belowWindowWithWindowNumber: 0)
        return top == window.windowNumber || NSApp.windows.contains { $0.windowNumber == top && $0.parent != nil }
    }

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let setAppearance: (NSAppearance?) -> Void

    init(
        defaults: UserDefaults = .standard,
        setAppearance: @escaping (NSAppearance?) -> Void = { NSApp?.appearance = $0 }
    ) {
        self.defaults = defaults
        self.setAppearance = setAppearance
        mode = defaults.string(forKey: "appearance.mode").flatMap(Mode.init) ?? .system
        backdrop = defaults.string(forKey: "appearance.backdrop").flatMap(Backdrop.init) ?? .dusk
        let saved = defaults.stringArray(forKey: "appearance.backdropColors") ?? []
        customColors = saved.count == 2 && saved.allSatisfy { Color(hex: $0) != nil } ? saved : ["8296FF", "C49EFF"]
        let terminal = CGFloat(defaults.double(forKey: "terminal.width"))
        terminalWidth = terminal > 0 ? terminal : AitvarasTokens.Layout.terminalWidth
        let size = defaults.double(forKey: "appearance.chatTextSize")
        storedChatSize = size > 0 ? Self.clampedChatSize(CGFloat(size)) : AitvarasTokens.Chat.size
    }

    /// Kept on this Mac only, like the window's size.
    func setTerminalWidth(_ width: CGFloat) {
        terminalWidth = min(max(width, AitvarasTokens.Layout.sidebarWidthMin), 3 * AitvarasTokens.Layout.terminalWidth)
        defaults.set(Double(terminalWidth), forKey: "terminal.width")
    }

    /// Applies values that came from the core without sending them back.
    func applyingFromCore(_ body: () -> Void) {
        fromCore = true
        defer { fromCore = false }
        body()
    }

    private func report(_ id: String, _ json: String, changed: Bool) {
        guard changed, !fromCore else { return }
        onChange?(id, json)
    }

    func apply() {
        let appearance: NSAppearance? = switch mode {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
        setAppearance(appearance)
    }

    /// The sun/moon button and ⇧⌘L: the other one of light and dark.
    func switchMode(from dark: Bool) {
        mode = dark ? .light : .dark
    }

    /// Whole points from `chat.sizeMin` to `chat.sizeMax`.
    static func clampedChatSize(_ size: CGFloat) -> CGFloat {
        min(max(size.rounded(), AitvarasTokens.Chat.sizeMin), AitvarasTokens.Chat.sizeMax)
    }

    /// View > Make Text Bigger (⌘+).
    func makeChatTextBigger() { chatSize += AitvarasTokens.Chat.sizeStep }
    /// View > Make Text Smaller (⌘−).
    func makeChatTextSmaller() { chatSize -= AitvarasTokens.Chat.sizeStep }
    /// View > Actual Size (⌘0).
    func resetChatTextSize() { chatSize = AitvarasTokens.Chat.size }

    var gradient: Gradient { gradient(backdrop) }

    func gradient(_ backdrop: Backdrop) -> Gradient {
        switch backdrop {
        case .dusk: AitvarasTokens.Backdrop.dusk
        case .ember: AitvarasTokens.Backdrop.ember
        case .sea: AitvarasTokens.Backdrop.sea
        case .moss: AitvarasTokens.Backdrop.moss
        case .graphite: AitvarasTokens.Backdrop.graphite
        case .custom: Gradient(colors: customColors.compactMap(Color.init(hex:)))
        }
    }

    /// Whether the sidebar is a rail: hidden by the user, or the content
    /// would get narrower than `layout.contentMinWidth`. Folding and
    /// unfolding happen at the same width, so it can't flicker.
    func folds(windowWidth: CGFloat) -> Bool {
        !sidebarShown || !sidebarFits(windowWidth: windowWidth)
    }

    /// Whether the full sidebar has room; without it there is no Show
    /// sidebar button. The window's size is the user's: nothing in the app
    /// changes it.
    func sidebarFits(windowWidth: CGFloat) -> Bool {
        windowWidth - sidebarWidth >= AitvarasTokens.Layout.contentMinWidth
    }

    /// The sidebar button and ⌃⌘S: the full sidebar, or the bar. In a window
    /// too narrow for the sidebar the shortcut opens and closes the bar, and
    /// the user's choice for a wider one stays as it was.
    func toggleSidebar(windowWidth: CGFloat) {
        let open = peeking
        endPeek()
        if sidebarFits(windowWidth: windowWidth) {
            sidebarShown.toggle()
        } else if !open {
            openFloating(visited: false)
        }
    }

    /// The pointer came onto the folded bar. It opens at once, so the icons
    /// are there when the pointer gets to them.
    func hoverFloating() { openFloating(visited: true) }

    /// A name is being typed or a glyph picked in the open bar: it stays
    /// open wherever the pointer is, so nothing typed is lost.
    func holdFloating(_ held: Bool) { floatingHeld = held }

    /// Opens the bar and closes it once the pointer has been outside for a
    /// beat. It looks where the pointer is instead of waiting for an exit
    /// event, which AppKit can drop. Opened without the pointer, it stays
    /// until the pointer has been there or a click lands elsewhere.
    private func openFloating(visited: Bool) {
        peeking = true
        peekTask?.cancel()
        peekTask = Task { [weak self] in
            var visited = visited
            var outside = 0
            while !Task.isCancelled {
                guard let wait = self?.untilNextLook else { return }
                await wait()
                guard let self, !Task.isCancelled else { return }
                // An open menu or a drag tracks the pointer itself.
                let tracking = RunLoop.main.currentMode == .eventTracking
                if floatingHeld || tracking {
                    outside = 0
                } else if pointerOnBar() {
                    visited = true
                    outside = 0
                } else if visited || NSEvent.pressedMouseButtons != 0 {
                    outside += 1
                    if outside == 3 { return endPeek() }
                }
            }
        }
    }

    /// Closes the open bar: something in it was chosen, or it was left.
    func endPeek() {
        peekTask?.cancel()
        peekTask = nil
        peeking = false
    }

    func setSidebarWidth(_ width: CGFloat) {
        sidebarWidth = min(
            max(width, AitvarasTokens.Layout.sidebarWidthMin), AitvarasTokens.Layout.sidebarWidth * 1.5)
    }
}

extension Color {
    init?(hex: String) {
        guard hex.count == 6, let value = UInt32(hex, radix: 16) else { return nil }
        self.init(
            .sRGB, red: Double(value >> 16 & 0xFF) / 255, green: Double(value >> 8 & 0xFF) / 255,
            blue: Double(value & 0xFF) / 255)
    }

    /// RRGGBB in sRGB.
    var hex: String? {
        guard let color = NSColor(self).usingColorSpace(.sRGB) else { return nil }
        func byte(_ part: CGFloat) -> Int { Int((min(max(part, 0), 1) * 255).rounded()) }
        return String(
            format: "%02X%02X%02X", byte(color.redComponent), byte(color.greenComponent),
            byte(color.blueComponent))
    }
}
