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
    /// Sends the user's change to the core (`SettingsModel`).
    @ObservationIgnored var onChange: ((String, String) -> Void)?
    @ObservationIgnored private var fromCore = false
    /// The user's choice; a narrow window folds the sidebar anyway.
    var sidebarShown = true
    var sidebarWidth = AitvarasTokens.Layout.sidebarWidth
    /// The folded sidebar is open over the content.
    var peeking = false
    @ObservationIgnored private var peekTask: Task<Void, Never>?
    @ObservationIgnored private var overFloating = false
    @ObservationIgnored private var floatingHeld = false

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
        let size = defaults.double(forKey: "appearance.chatTextSize")
        storedChatSize = size > 0 ? Self.clampedChatSize(CGFloat(size)) : AitvarasTokens.Chat.size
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
        !sidebarShown || windowWidth - sidebarWidth < AitvarasTokens.Layout.contentMinWidth
    }

    /// The sidebar button and ⌃⌘S. A sidebar the window folded opens over
    /// the content instead, since there is no room beside it.
    func toggleSidebar(folded: Bool) {
        if folded && sidebarShown {
            peeking.toggle()
        } else {
            peeking = false
            sidebarShown.toggle()
        }
    }

    /// The pointer on the folded bar opens it at once, so the icons are
    /// there when the pointer gets to them. Leaving closes it after a beat,
    /// so slipping past the edge doesn't.
    func hoverFloating(_ inside: Bool) {
        overFloating = inside
        peekTask?.cancel()
        if inside {
            peeking = true
        } else {
            closeFloatingSoon()
        }
    }

    /// A name is being typed or a glyph picked in the open bar: it stays
    /// open wherever the pointer is, so nothing typed is lost.
    func holdFloating(_ held: Bool) {
        floatingHeld = held
        if !held && !overFloating { closeFloatingSoon() }
    }

    private func closeFloatingSoon() {
        peekTask?.cancel()
        peekTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(180))
            guard let self, !Task.isCancelled, !floatingHeld else { return }
            peeking = false
        }
    }

    /// Something in the open sidebar was chosen.
    func endPeek() {
        peekTask?.cancel()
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
