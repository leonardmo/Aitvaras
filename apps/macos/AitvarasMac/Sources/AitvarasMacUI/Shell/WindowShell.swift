import AitvarasTokens
import AppKit
import SwiftUI

/// The frame every main window shares: the sidebar over the app's backdrop,
/// full height under the window buttons, and opaque content beside it.
///
/// When the content would be narrower than `layout.contentMinWidth`, or the
/// user hid the sidebar, it folds into a floating glass bar of icons under
/// the window buttons. Hovering the bar widens it at once into a panel with
/// the chats, over the content; the bar's icons stay where they are (L2, L3).
struct WindowShell<Sidebar: View, Rail: View, List: View, Content: View>: View {
    let appearance: Appearance
    @ViewBuilder let sidebar: Sidebar
    @ViewBuilder let rail: Rail
    /// What the open bar adds beside its icons: the projects and chats.
    @ViewBuilder let list: List
    @ViewBuilder let content: Content

    /// Where the content starts while the sidebar is folded.
    static var foldedInset: CGFloat { AitvarasTokens.Layout.railWidth + 2 * AitvarasTokens.Space.sm }

    var body: some View {
        GeometryReader { window in
            let folded = appearance.folds(windowWidth: window.size.width)
            ZStack(alignment: .topLeading) {
                // Under the folded bar. The open sidebar shows the desktop
                // through instead.
                AitvarasTokens.Color.Surface.content
                    .opacity(folded ? 1 : 0)
                content
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(AitvarasTokens.Color.Surface.content)
                    .padding(.leading, folded ? Self.foldedInset : appearance.sidebarWidth)
                MorphingSidebar(appearance: appearance, folded: folded, sidebar: sidebar, rail: rail, list: list)
            }
            .environment(\.sidebarFolded, folded)
            .environment(\.shellWidth, window.size.width)
            // Folding moves the sidebar's edge, the content and its header
            // together. Dragging the sidebar's width isn't animated.
            .animation(Motion.allowsMovement ? AitvarasTokens.Spring.fold : nil, value: folded)
            // The bar's Show sidebar button comes and goes with the room.
            .animation(
                Motion.allowsMovement ? AitvarasTokens.Spring.fold : nil,
                value: appearance.sidebarFits(windowWidth: window.size.width))
            .onChange(of: folded) { appearance.endPeek() }
        }
        .ignoresSafeArea()
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .font(.aitvaras(.body))
        .environment(appearance)
    }
}

/// The sidebar in its three shapes, as one element whose edges move: full
/// height beside the content, folded into a floating glass bar of icons,
/// and that bar opened to the right with the chats. Only what is inside
/// fades; the bar's icons never move.
private struct MorphingSidebar<Sidebar: View, Rail: View, List: View>: View {
    let appearance: Appearance
    let folded: Bool
    let sidebar: Sidebar
    let rail: Rail
    let list: List
    @Environment(\.drawnOffscreen) private var offscreen

    /// The chats beside the icons.
    static var listWidth: CGFloat { AitvarasTokens.Layout.sidebarWidthMin }

    /// Closed, the bar is a capsule. It keeps its corners when it opens.
    static var radius: CGFloat { AitvarasTokens.Layout.railWidth / 2 }

    private var open: Bool { folded && appearance.peeking }
    private var width: CGFloat {
        folded ? AitvarasTokens.Layout.railWidth + (open ? Self.listWidth : 0) : appearance.sidebarWidth
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: folded ? Self.radius : 0, style: .continuous)
        // Each part keeps its own width, so nothing inside reflows or slides
        // while the edge passes over it.
        ZStack(alignment: .topLeading) {
            if folded {
                rail
                    .frame(width: AitvarasTokens.Layout.railWidth)
                    .transition(.opacity)
                if open {
                    list
                        .frame(width: Self.listWidth)
                        .padding(.leading, AitvarasTokens.Layout.railWidth)
                        .transition(.opacity)
                }
            } else {
                sidebar
                    .frame(width: appearance.sidebarWidth)
                    .transition(.opacity)
            }
        }
        // Inset by `space.sm` on every side, so concentric with the bar: the
        // icons are round.
        .environment(\.nestedRadius, folded ? Self.radius - AitvarasTokens.Space.sm : AitvarasTokens.Radius.sm)
        .frame(width: width, alignment: .topLeading)
        .frame(maxHeight: .infinity)
        .background {
            if folded {
                glass(shape).transition(.opacity)
            } else {
                SidebarBackdrop(gradient: appearance.gradient).transition(.opacity)
            }
        }
        .clipShape(shape)
        .tokenShadow(open ? AitvarasTokens.Shadow.popover : AitvarasTokens.Shadow.card, visible: folded)
        .overlay(alignment: .trailing) {
            if !folded { ResizeHandle(appearance: appearance) }
        }
        .contentShape(shape)
        .background { BarView(appearance: appearance) }
        .onHover { if $0 && folded { appearance.hoverFloating() } }
        .animation(Motion.allowsMovement ? AitvarasTokens.Spring.fold : nil, value: open)
        .padding(.top, folded ? PaneHeader<EmptyView>.height : 0)
        .padding([.leading, .bottom], folded ? AitvarasTokens.Space.sm : 0)
    }

    /// Liquid Glass with the app's backdrop color, faint, so the bar keeps
    /// the sidebar's hue.
    @ViewBuilder private func glass(_ shape: RoundedRectangle) -> some View {
        let tint = LinearGradient(gradient: appearance.gradient, startPoint: .topLeading, endPoint: .bottom)
            .opacity(AitvarasTokens.Color.backdropOpacity.light / 3)
        if offscreen {
            tint
                .background(AitvarasTokens.Color.Surface.card)
                .overlay { shape.strokeBorder(AitvarasTokens.Color.Line.separator, lineWidth: 0.5) }
        } else {
            tint
                .background(AitvarasTokens.Color.Surface.glass)
                .glassEffect(.regular, in: shape)
        }
    }
}

/// Tells `Appearance` where the bar is and in which window.
private struct BarView: NSViewRepresentable {
    let appearance: Appearance

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        appearance.barView = view
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {}
}

extension EnvironmentValues {
    /// The sidebar is a rail (or open over the content from the rail).
    @Entry var sidebarFolded = false
    /// The window's width: whether the full sidebar has room.
    @Entry var shellWidth: CGFloat = 0
    /// The radius of rows and icon buttons, set by a container whose own
    /// corners ask for a concentric one.
    @Entry var nestedRadius = AitvarasTokens.Radius.sm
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
    @Environment(\.sidebarFolded) private var folded
    @ViewBuilder let content: Content

    static var height: CGFloat { 44 }
    /// Where the window buttons end, from the window's leading edge.
    static var windowButtons: CGFloat { 84 }

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.sm) {
            content
        }
        // Room for the window buttons, which lie over the content's top
        // while the sidebar is folded.
        .padding(
            .leading,
            folded
                ? Self.windowButtons - AitvarasTokens.Layout.railWidth - 2 * AitvarasTokens.Space.sm
                : AitvarasTokens.Space.lg)
        .padding(.trailing, AitvarasTokens.Space.lg)
        .frame(maxWidth: .infinity, minHeight: Self.height, maxHeight: Self.height, alignment: .leading)
        .background { Color.clear.contentShape(.rect).gesture(WindowDragGesture()) }
        // No line: what scrolls under the header fades out.
        .overlay(alignment: .bottom) {
            let page = AitvarasTokens.Color.Surface.content
            LinearGradient(colors: [page, page.opacity(0)], startPoint: .top, endPoint: .bottom)
                .frame(height: AitvarasTokens.Space.md)
                .offset(y: AitvarasTokens.Space.md)
                .allowsHitTesting(false)
        }
        .zIndex(1)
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
    /// What a click on the title does; nil: nothing.
    var press: (() -> Void)?

    static let font = Font.system(size: AitvarasTokens.Text.headline, weight: AitvarasTokens.FontWeight.semibold)

    private var name: some View {
        Text(title)
            .font(Self.font)
            .contentTransition(.opacity)
            .animation(
                .timingCurve(AitvarasTokens.Easing.standard, duration: AitvarasTokens.Duration.standard),
                value: title)
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: AitvarasTokens.Space.sm) {
            Group {
                if let press {
                    Button(action: press) { name }
                        .buttonStyle(TitleButtonStyle())
                        .help("Rename")
                        .accessibilityHint("Rename")
                } else {
                    name
                }
            }
            .layoutPriority(1)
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

/// An open chat's title. A click turns it into a field with its name
/// (shell-and-sidebar.md, "Chat header"); `rename` is nil where it can't be
/// renamed.
struct ChatTitle: View {
    let title: String
    let detail: String
    let rename: ((String) -> Void)?
    /// The name it had when the field opened. The agent may name the chat
    /// meanwhile: Return on the old name keeps the new one.
    @State private var renaming: String?

    var body: some View {
        if let old = renaming, let rename {
            InlineName("Title", text: old, dropsOnBlur: true) { name in
                renaming = nil
                if name != old { rename(name) }
            } cancel: {
                renaming = nil
            }
            .font(PaneTitle.font)
            .frame(maxWidth: AitvarasTokens.Layout.sidebarWidth)
        } else if rename != nil {
            // Only the title is the button, so the rest still drags the window.
            PaneTitle(title: title, detail: detail, press: { renaming = title })
        } else {
            PaneTitle(title: title, detail: detail)
        }
    }
}

/// A title that can be clicked: it stays where it is, with the hover fill of a
/// plain button around it. That button's own style never shortens its text.
private struct TitleButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { Face(configuration: configuration) }

    private struct Face: View {
        let configuration: Configuration
        @State private var hovering = false
        @Environment(\.isFocused) private var focused

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous)
            configuration.label
                .background {
                    shape.fill(hovering || configuration.isPressed ? AitvarasTokens.Color.Fill.hover : .clear)
                        .modifier(FocusRing(shown: focused, radius: AitvarasTokens.Radius.sm))
                        .padding(.horizontal, -AitvarasTokens.Space.xs)
                        .padding(.vertical, -AitvarasTokens.Space.xxs)
                }
                .contentShape(.rect)
                .onHover { hovering = $0 }
                .focusEffectDisabled()
        }
    }
}

struct SidebarButton: View {
    let appearance: Appearance
    @Environment(\.sidebarFolded) private var folded
    @Environment(\.shellWidth) private var width

    var body: some View {
        Button { appearance.toggleSidebar(windowWidth: width) } label: {
            Image(systemName: "sidebar.left")
                    .font(.system(size: AitvarasTokens.Icon.glyph))
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
        .buttonStyle(.aitvaras(.plain, shape: .icon))
        .help(folded ? "Show sidebar (⌃⌘S)" : "Hide sidebar (⌃⌘S)")
        .accessibilityLabel(folded ? "Show sidebar" : "Hide sidebar")
    }
}

extension NSWindow {
    /// The size a new main window opens at.
    static let defaultSize = NSSize(width: 1100, height: 720)
    /// No main window gets smaller than this.
    static let minimumSize = NSSize(
        width: AitvarasTokens.Layout.windowMinWidth, height: AitvarasTokens.Layout.windowMinHeight)

    /// A window whose content reaches up under its buttons.
    static func shell(title: String, content: some View) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: Self.defaultSize.width, height: Self.defaultSize.height),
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
        let host = NSHostingController(rootView: content)
        // The window decides its size; SwiftUI never resizes it.
        host.sizingOptions = []
        host.sceneBridgingOptions = []
        window.contentViewController = host
        // Constraints, not `contentMinSize`: SwiftUI's hosting controller sets
        // that to zero when the window is shown. They also grow a smaller
        // frame saved by an earlier run.
        NSLayoutConstraint.activate([
            host.view.widthAnchor.constraint(greaterThanOrEqualToConstant: Self.minimumSize.width),
            host.view.heightAnchor.constraint(greaterThanOrEqualToConstant: Self.minimumSize.height),
        ])
        window.setContentSize(Self.defaultSize)
        window.isReleasedWhenClosed = false
        window.center()
        return window
    }
}
