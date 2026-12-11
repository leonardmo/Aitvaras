import AitvarasTokens
import AppKit
import SwiftUI

/// The frame every main window shares: the sidebar over the app's backdrop,
/// full height under the window buttons, and opaque content beside it.
struct WindowShell<Sidebar: View, Content: View>: View {
    let appearance: Appearance
    @ViewBuilder let sidebar: Sidebar
    @ViewBuilder let content: Content

    var body: some View {
        HStack(spacing: 0) {
            if appearance.sidebarShown {
                sidebar
                    .frame(width: appearance.sidebarWidth)
                    .frame(maxHeight: .infinity)
                    .background { SidebarBackdrop(gradient: appearance.gradient) }
                    .overlay(alignment: .trailing) { ResizeHandle(appearance: appearance) }
                    .zIndex(1)
                    .transition(.move(edge: .leading))
            }
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(AitvarasTokens.Color.Surface.content)
        }
        .ignoresSafeArea()
        .animation(
            Motion.allowsMovement ? AitvarasTokens.Spring.snappy : nil, value: appearance.sidebarShown)
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .font(.system(size: AitvarasTokens.Text.body))
        .environment(appearance)
    }
}

/// The backdrop gradient under the sidebar's tint, over the platform's
/// sidebar material.
struct SidebarBackdrop: View {
    let gradient: Gradient
    @Environment(\.colorScheme) private var scheme
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        ZStack {
            if offscreen {
                AitvarasTokens.Color.Surface.content
            } else {
                SidebarMaterial()
            }
            ZStack {
                LinearGradient(gradient: gradient, startPoint: .topLeading, endPoint: .bottom)
                    .opacity(opacity)
                AitvarasTokens.Color.Surface.sidebarTint
            }
            .saturation(AitvarasTokens.Material.Saturation.sidebar)
        }
    }

    private var opacity: Double {
        let opacity = AitvarasTokens.Color.backdropOpacity
        return scheme == .dark ? opacity.dark : opacity.light
    }
}

private struct SidebarMaterial: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .sidebar
        view.blendingMode = .behindWindow
        view.state = .followsWindowActiveState
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}

private struct ResizeHandle: View {
    let appearance: Appearance
    @State private var start: CGFloat?

    var body: some View {
        Color.clear
            .frame(width: 8)
            .contentShape(.rect)
            .offset(x: 4)
            .pointerStyle(.columnResize)
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { drag in
                        let from = start ?? appearance.sidebarWidth
                        start = from
                        appearance.setSidebarWidth(from + drag.translation.width)
                    }
                    .onEnded { _ in start = nil })
            .accessibilityHidden(true)
    }
}

/// The 44 pt line on top of the content. It drags the window, and makes
/// room for the window buttons while the sidebar is hidden.
struct PaneHeader<Content: View>: View {
    @Environment(Appearance.self) private var appearance: Appearance?
    @ViewBuilder let content: Content

    static var height: CGFloat { 44 }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: AitvarasTokens.Space.sm) {
                if let appearance, !appearance.sidebarShown {
                    SidebarButton(appearance: appearance)
                }
                content
            }
            .padding(.leading, appearance?.sidebarShown == false ? 84 : AitvarasTokens.Space.lg)
            .padding(.trailing, AitvarasTokens.Space.lg)
            .frame(maxWidth: .infinity, minHeight: Self.height - 1, maxHeight: Self.height - 1, alignment: .leading)
            .background { Color.clear.contentShape(.rect).gesture(WindowDragGesture()) }
            AitvarasTokens.Color.Line.separator.frame(height: 1)
        }
    }
}

extension PaneHeader where Content == TupleView<(PaneTitle, Spacer)> {
    init(_ title: String, detail: String = "") {
        self.init { PaneTitle(title: title, detail: detail); Spacer() }
    }
}

/// A title, then in secondary text what differs from the usual.
struct PaneTitle: View {
    let title: String
    var detail = ""

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
            Text(title)
                .font(.system(size: AitvarasTokens.Text.headline, weight: AitvarasTokens.FontWeight.semibold))
                .layoutPriority(1)
                .contentTransition(.opacity)
                .animation(
                    .timingCurve(AitvarasTokens.Easing.standard, duration: AitvarasTokens.Duration.standard),
                    value: title)
                .accessibilityAddTraits(.isHeader)
            if !detail.isEmpty {
                Text(detail)
                    .font(.system(size: AitvarasTokens.Text.footnote))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .monospacedDigit()
            }
        }
        .lineLimit(1)
    }
}

struct SidebarButton: View {
    let appearance: Appearance

    var body: some View {
        Button { appearance.sidebarShown.toggle() } label: {
            Image(systemName: "sidebar.left").foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
        .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
        .help(appearance.sidebarShown ? "Hide sidebar (⌃⌘S)" : "Show sidebar (⌃⌘S)")
        .accessibilityLabel(appearance.sidebarShown ? "Hide sidebar" : "Show sidebar")
    }
}

extension NSWindow {
    /// A window whose content reaches up under its buttons.
    static func shell(title: String, content: some View) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered, defer: false)
        window.title = title
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.titlebarSeparatorStyle = .none
        // An empty compact toolbar only centers the window buttons in the
        // header line.
        window.toolbar = NSToolbar()
        window.toolbarStyle = .unifiedCompact
        window.contentMinSize = NSSize(
            width: AitvarasTokens.Layout.windowMinWidth, height: AitvarasTokens.Layout.windowMinHeight)
        let host = NSHostingController(rootView: content)
        // The window decides its size; SwiftUI never resizes it.
        host.sizingOptions = []
        host.sceneBridgingOptions = []
        window.contentViewController = host
        window.setContentSize(NSSize(width: 1100, height: 720))
        window.isReleasedWhenClosed = false
        window.center()
        return window
    }
}
