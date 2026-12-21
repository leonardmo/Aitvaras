import AitvarasTokens
import SwiftUI

/// The folded sidebar (L2): one column of icons under the window buttons.
/// Hovering it opens the whole sidebar over the content.
struct SidebarRail: View {
    let selection: SidebarSelection
    let waiting: Int
    let hasNotice: Bool
    let actions: SidebarActions
    let appearance: Appearance

    var body: some View {
        VStack(spacing: AitvarasTokens.Space.xs) {
            // The window buttons sit here.
            Color.clear
                .frame(height: PaneHeader<EmptyView>.height)
                .contentShape(.rect)
                .gesture(WindowDragGesture())
            icon("square.and.pencil", "New chat", on: selection == .newChat(project: nil)) {
                actions.select(.newChat(project: nil))
            }
            icon("magnifyingglass", "Search chats (⇧⌘F)", action: actions.search)
            icon("sidebar.left", "Show sidebar (⌃⌘S)") { appearance.toggleSidebar(folded: true) }
            Spacer()
            icon("book", "Memory", on: selection == .memory) { actions.select(.memory) }
            icon("waveform.path.ecg", waiting > 0 ? "Activity: \(waiting) waiting" : "Activity",
                 count: waiting, on: selection == .activity) { actions.select(.activity) }
            icon("slider.horizontal.3", "Settings (⌘,)", count: hasNotice ? 1 : 0, dot: true,
                 on: selection == .settings) { actions.select(.settings) }
        }
        .padding(.bottom, AitvarasTokens.Space.sm)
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
            on ? AitvarasTokens.Color.Surface.selection : .clear, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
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
