import AitvarasTokens
import SwiftUI

/// The folded sidebar's icons (L2), in the floating bar under the window
/// buttons. Hovering the bar opens the chats beside them.
struct SidebarRail: View {
    let selection: SidebarSelection
    let waiting: Int
    let hasNotice: Bool
    let actions: SidebarActions
    let appearance: Appearance
    @Environment(\.nestedRadius) private var radius
    @Environment(\.shellWidth) private var width

    var body: some View {
        VStack(spacing: AitvarasTokens.Space.xs) {
            icon("square.and.pencil", "New chat", on: selection == .newChat(project: nil)) {
                actions.select(.newChat(project: nil))
            }
            icon("magnifyingglass", "Search chats (⇧⌘F)", action: actions.search)
            if appearance.sidebarFits(windowWidth: width) {
                icon("sidebar.left", "Show sidebar (⌃⌘S)") { appearance.toggleSidebar(windowWidth: width) }
                    .transition(.opacity)
            }
            Spacer()
            icon("book", "Memory", on: selection == .memory) { actions.select(.memory) }
            icon("waveform.path.ecg", waiting > 0 ? "Activity: \(waiting) waiting" : "Activity",
                 count: waiting, on: selection == .activity) { actions.select(.activity) }
            icon(AitvarasGlyph.gear.sfSymbol, "Settings (⌘,)", count: hasNotice ? 1 : 0, dot: true,
                 on: selection.isSettings) { actions.select(.settings) }
        }
        .padding(.vertical, AitvarasTokens.Space.sm)
        .frame(maxWidth: .infinity)
    }

    private func icon(
        _ symbol: String, _ help: String, count: Int = 0, dot: Bool = false, on: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: AitvarasTokens.Icon.glyph))
                .frame(width: AitvarasTokens.Layout.sidebarIconWidth)
        }
        .buttonStyle(.aitvaras(.plain, shape: .icon))
        .background(
            on ? AitvarasTokens.Color.Surface.selection : .clear, in: .rect(cornerRadius: radius, style: .continuous))
        .overlay(alignment: .topTrailing) {
            if dot && count > 0 {
                Circle()
                    .fill(LinearGradient(
                        gradient: AitvarasTokens.Gradient.needsYou, startPoint: .topLeading, endPoint: .bottomTrailing))
                    .frame(width: AitvarasTokens.Icon.badgeSm, height: AitvarasTokens.Icon.badgeSm)
                    .offset(x: -2, y: 2)
                    .allowsHitTesting(false)
            } else {
                CountBadge(count: count).offset(x: 3, y: -2).allowsHitTesting(false)
            }
        }
        .help(help)
        .accessibilityLabel(help)
    }
}
