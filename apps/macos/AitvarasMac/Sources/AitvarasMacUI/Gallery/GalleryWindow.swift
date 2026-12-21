import AitvarasTokens
import AppKit
import SwiftUI

/// Every component in every state, for comparing with the design catalog.
/// Window > Component Gallery, in debug builds; with `AITVARAS_GALLERY=1`
/// the app opens only this and touches no data.
@MainActor
final class GalleryWindow {
    private var window: NSWindow?

    static var only: Bool {
        ProcessInfo.processInfo.environment["AITVARAS_GALLERY"] == "1"
    }

    func show() {
        if window == nil {
            window = NSWindow.shell(title: "Component Gallery", content: GalleryView())
        }
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate()
    }
}

private struct GalleryView: View {
    @State private var section: GallerySection = .sidebar
    @Environment(\.colorScheme) private var scheme

    private var appearance: Appearance { .shared }

    var body: some View {
        WindowShell(appearance: appearance) {
            VStack(spacing: AitvarasTokens.Space.xxs) {
                HStack {
                    Spacer()
                    SidebarButton(appearance: appearance)
                }
                .frame(height: PaneHeader<EmptyView>.height)
                ForEach(GallerySection.allCases) { choice in
                    Button { section = choice } label: {
                        HStack(spacing: AitvarasTokens.Space.sm) {
                            Image(systemName: choice.symbol)
                                .font(.system(size: AitvarasTokens.Icon.glyph))
                                .frame(width: AitvarasTokens.Icon.frameMd)
                            Text(choice.title)
                        }
                    }
                    .buttonStyle(SidebarRowStyle(selected: section == choice))
                }
                Spacer()
            }
            .padding(.horizontal, AitvarasTokens.Space.sm)
        } rail: {
            Color.clear
        } list: {
            Color.clear
        } content: {
            VStack(spacing: 0) {
                PaneHeader {
                    PaneTitle(title: section.title)
                    Spacer()
                    Button { appearance.switchMode(from: scheme == .dark) } label: {
                        Image(systemName: scheme == .dark ? "sun.max" : "moon")
                            .font(.system(size: AitvarasTokens.Icon.glyph))
                    }
                    .buttonStyle(.aitvaras(.plain, shape: .icon))
                    .help("Switch appearance (⇧⌘L)")
                    .accessibilityLabel("Switch appearance")
                }
                ScrollView {
                    GallerySectionView(section: section)
                }
            }
        }
    }
}
