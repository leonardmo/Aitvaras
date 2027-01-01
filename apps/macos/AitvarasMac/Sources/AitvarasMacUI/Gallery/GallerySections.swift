import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The gallery's sections: every state of every component, from fixed sample
/// data. The catalog (`make catalog`) has the same sections; the snapshot
/// tests render each one in light and dark. Sample content is fictional.
enum GallerySection: String, CaseIterable, Identifiable {
    case sidebar, composer, subchats, attachments, changes, cards, devices, signIn, connect, activity, terminal, rows, buttons, controls, states, glyphs, colors, text, radii, launch

    var id: Self { self }

    var symbol: String {
        switch self {
        case .sidebar: "sidebar.left"
        case .composer: "text.cursor"
        case .subchats: "bubble.left.and.bubble.right"
        case .attachments: "paperclip"
        case .changes: "arrow.triangle.branch"
        case .cards: "rectangle.on.rectangle"
        case .devices: "laptopcomputer.and.iphone"
        case .signIn: "key"
        case .connect: "network"
        case .activity: "waveform.path.ecg"
        case .terminal: "terminal"
        case .rows: "text.alignleft"
        case .buttons: "button.horizontal"
        case .controls: "switch.2"
        case .states: "circle.lefthalf.filled"
        case .glyphs: "square.grid.3x3"
        case .colors: "paintpalette"
        case .text: "textformat.size"
        case .radii: "square"
        case .launch: "exclamationmark.triangle"
        }
    }

    var title: String {
        switch self {
        case .sidebar: "Sidebar"
        case .composer: "Composer"
        case .subchats: "Subchats"
        case .attachments: "Attachments"
        case .changes: "Changes"
        case .cards: "Cards"
        case .devices: "Adding a device"
        case .signIn: "Signing in an agent"
        case .connect: "Connecting a server"
        case .activity: "Activity panel"
        case .terminal: "Terminal panel"
        case .rows: "Quiet rows"
        case .colors: "Colors and gradients"
        case .text: "Text sizes"
        case .radii: "Corner radii"
        case .launch: "Starting up"
        case .buttons: "Buttons"
        case .controls: "Chips and controls"
        case .states: "Chat states"
        case .glyphs: "Chat glyphs"
        }
    }

    @MainActor @ViewBuilder var content: some View {
        switch self {
        case .sidebar: SidebarSection()
        case .composer: ComposerSection()
        case .subchats: SubchatSection()
        case .attachments: AttachmentsSection()
        case .changes: ChangesSection()
        case .cards: CardsSection()
        case .devices: DevicesSection()
        case .signIn: SignInSection()
        case .connect: ConnectSection()
        case .activity: ActivityPanelSection()
        case .terminal: TerminalSection()
        case .rows: RowsSection()
        case .colors: ColorsSection()
        case .text: TextSection()
        case .radii: RadiiSection()
        case .launch: LaunchSection()
        case .buttons: ButtonsSection()
        case .controls: ControlsSection()
        case .states: StatesSection()
        case .glyphs: GlyphsSection()
        }
    }
}

/// One section as the gallery and the screenshots show it.
struct GallerySectionView: View {
    let section: GallerySection

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.s2xl) {
            section.content
        }
        .font(.system(size: AitvarasTokens.Text.body))
        .foregroundStyle(AitvarasTokens.Color.Text.primary)
        .padding(AitvarasTokens.Space.s2xl)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(AitvarasTokens.Color.Surface.content)
    }
}

/// Small secondary text beside a sample.
struct Caption: View {
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.system(size: AitvarasTokens.Text.caption))
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
    }
}

private struct SidebarSection: View {
    var body: some View {
        HStack(alignment: .top, spacing: AitvarasTokens.Space.s2xl) {
            column(AitvarasTokens.Layout.sidebarWidth, "Default width")
            column(AitvarasTokens.Layout.sidebarWidthMin, "Narrowest")
        }
    }

    private func column(_ width: CGFloat, _ name: String) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            Caption(name)
            VStack(spacing: 0) {
                SidebarContent(
                    model: GallerySample.sidebar, actions: SidebarActions(), appearance: GallerySample.appearance,
                    folded: GallerySample.folded, projectMenu: { _, _, _ in EmptyView() }, collapsed: ["recipes", "photos", "travel"])
                SidebarBottomRow(
                    model: GallerySample.sidebar, actions: SidebarActions(), appearance: GallerySample.appearance)
            }
                .frame(width: width, height: 640)
                .background { SidebarBackdrop(gradient: AitvarasTokens.Backdrop.dusk) }
                .clipShape(.rect(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous))
        }
    }
}

private struct ColorsSection: View {
    private let gradients: [(String, Gradient)] = [
        ("Dusk", AitvarasTokens.Gradient.dusk),
        ("Primary button", AitvarasTokens.Color.Accent.primary),
        ("Ember", AitvarasTokens.Gradient.ember),
        ("Running", AitvarasTokens.Gradient.runningLoop),
        ("Needs you", AitvarasTokens.Gradient.needsYou),
        ("Risk", AitvarasTokens.Gradient.risk),
        ("Finished", AitvarasTokens.Gradient.finished),
        ("Gauge low", AitvarasTokens.Gradient.gaugeLow),
        ("Gauge elevated", AitvarasTokens.Gradient.gaugeElevated),
        ("Gauge high", AitvarasTokens.Gradient.gaugeHigh),
        ("Backdrop Dusk", AitvarasTokens.Backdrop.dusk),
        ("Backdrop Ember", AitvarasTokens.Backdrop.ember),
        ("Backdrop Sea", AitvarasTokens.Backdrop.sea),
        ("Backdrop Moss", AitvarasTokens.Backdrop.moss),
        ("Backdrop Graphite", AitvarasTokens.Backdrop.graphite),
    ]
    private let colors: [(String, Color)] = [
        ("Content", AitvarasTokens.Color.Surface.content),
        ("Card", AitvarasTokens.Color.Surface.card),
        ("User bubble", AitvarasTokens.Color.Surface.userBubble),
        ("Code", AitvarasTokens.Color.Surface.code),
        ("Terminal", AitvarasTokens.Color.Surface.terminal),
        ("Selection", AitvarasTokens.Color.Surface.selection),
        ("Text", AitvarasTokens.Color.Text.primary),
        ("Secondary text", AitvarasTokens.Color.Text.secondary),
        ("Tertiary text", AitvarasTokens.Color.Text.tertiary),
        ("Link", AitvarasTokens.Color.Text.link),
        ("Focus", AitvarasTokens.Color.Line.focus),
        ("Running", AitvarasTokens.Color.State.running),
        ("Needs you", AitvarasTokens.Color.State.needsYou),
        ("Finished", AitvarasTokens.Color.State.finished),
        ("Failed", AitvarasTokens.Color.State.failed),
        ("Stopped", AitvarasTokens.Color.State.stopped),
        ("Destructive", AitvarasTokens.Color.Accent.destructive),
        ("Risk fill", AitvarasTokens.Color.Risk.fill),
        ("Risk text", AitvarasTokens.Color.Risk.text),
    ]

    var body: some View {
        grid(gradients) { LinearGradient(gradient: $0, startPoint: .leading, endPoint: .trailing) }
        grid(colors) { $0 }
    }

    private func grid<Value, Fill: ShapeStyle>(
        _ items: [(String, Value)], fill: @escaping (Value) -> Fill
    ) -> some View {
        LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 12), count: 5), spacing: 12) {
            ForEach(items, id: \.0) { name, value in
                VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
                    RoundedRectangle(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous)
                        .fill(fill(value))
                        .frame(height: 34)
                        .overlay {
                            RoundedRectangle(cornerRadius: AitvarasTokens.Radius.sm, style: .continuous)
                                .strokeBorder(AitvarasTokens.Color.Line.separator)
                        }
                    Caption(name)
                }
            }
        }
    }
}

private struct TextSection: View {
    private let sizes: [(String, CGFloat)] = [
        ("title1", AitvarasTokens.Text.title1), ("title2", AitvarasTokens.Text.title2),
        ("title3", AitvarasTokens.Text.title3), ("body", AitvarasTokens.Text.body),
        ("footnote", AitvarasTokens.Text.footnote), ("caption", AitvarasTokens.Text.caption),
    ]

    var body: some View {
        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 20, verticalSpacing: 10) {
            ForEach(sizes, id: \.0) { name, size in
                GridRow {
                    Caption("\(name), \(Int(size)) pt")
                    Text("Wait for the merged event").font(.system(size: size))
                    Text("Wait for the merged event")
                        .font(.system(size: size, weight: AitvarasTokens.FontWeight.semibold))
                }
            }
        }
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.xs) {
            Text("Primary: every label and all body text")
            Text("Secondary: time, model, counts").foregroundStyle(AitvarasTokens.Color.Text.secondary)
            Text("Tertiary: placeholders and disabled labels").foregroundStyle(AitvarasTokens.Color.Text.tertiary)
            Text("Link: a file or a page").foregroundStyle(AitvarasTokens.Color.Text.link)
        }
    }
}

private struct RadiiSection: View {
    var body: some View {
        HStack(alignment: .bottom, spacing: AitvarasTokens.Space.lg) {
            sample("sm, 8 pt", AitvarasTokens.Radius.sm)
            sample("lg, 16 pt", AitvarasTokens.Radius.lg)
            sample("full, capsule", 28)
            VStack(alignment: .leading, spacing: AitvarasTokens.Space.s) {
                Button("Concentric") {}
                    .buttonStyle(.aitvaras(.primary))
                    .padding(AitvarasTokens.Space.sm)
                    .background(
                        AitvarasTokens.Color.Surface.card,
                        in: .rect(cornerRadius: AitvarasTokens.Radius.lg, style: .continuous))
                Caption("16 outside, 8 pt padding, 8 inside")
            }
        }
    }

    private func sample(_ name: String, _ radius: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.s) {
            RoundedRectangle(cornerRadius: radius, style: .continuous)
                .fill(AitvarasTokens.Color.Fill.secondary)
                .frame(width: 88, height: 56)
            Caption(name)
        }
    }
}

private struct ButtonsSection: View {
    private let kinds: [(String, String, AitvarasButtonStyle.Kind)] = [
        ("Primary", "Approve", .primary), ("Secondary", "Revise", .secondary),
        ("Plain", "Details", .plain), ("Destructive", "Delete", .destructive),
        ("Confirming", "Delete chat", .destructiveConfirm),
    ]

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 10) {
            GridRow {
                Caption("")
                ForEach(["Normal", "Hover", "Pressed", "Focus", "Disabled"], id: \.self) { Caption($0) }
            }
            ForEach(kinds, id: \.0) { name, label, kind in
                GridRow {
                    Caption(name)
                    ForEach(ControlLook.allCases, id: \.self) { look in
                        Button(label) {}.buttonStyle(.aitvaras(kind)).environment(\.forcedLook, look)
                    }
                    Button(label) {}.buttonStyle(.aitvaras(kind)).disabled(true)
                }
            }
        }
        HStack(spacing: AitvarasTokens.Space.sm) {
            ForEach([AitvarasButtonStyle.Kind.primary, .secondary], id: \.self) { kind in
                Button("Small") {}.buttonStyle(.aitvaras(kind, size: .sm))
                Button("Regular") {}.buttonStyle(.aitvaras(kind))
                Button("Large") {}.buttonStyle(.aitvaras(kind, size: .lg))
            }
        }
        HStack(spacing: AitvarasTokens.Space.md) {
            icon("arrow.up", "Send", .primary, .send, size: 18, weight: .semibold)
            icon("arrow.up", "Send, with nothing to send", .primary, .send, size: 18, weight: .semibold)
                .disabled(true)
            icon("stop.fill", "Stop", .secondary, .send, size: 14)
            icon("paperclip", "Attach files", .plain, .icon)
            icon("square.and.pencil", "New chat", .secondary, .icon)
            Caption("Send, disabled Send, Stop, icon-only")
        }
    }

    private func icon(
        _ symbol: String, _ help: String, _ kind: AitvarasButtonStyle.Kind,
        _ shape: AitvarasButtonStyle.Shape, size: CGFloat = AitvarasTokens.Icon.glyph,
        weight: Font.Weight = .regular
    ) -> some View {
        Button {} label: {
            Image(systemName: symbol).font(.system(size: size, weight: weight))
        }
        .buttonStyle(.aitvaras(kind, shape: shape))
        .help(help)
        .accessibilityLabel(help)
    }
}

private struct ControlsSection: View {
    @State private var on = true
    @State private var off = false
    @State private var view = "Chat"

    var body: some View {
        HStack(spacing: AitvarasTokens.Space.s) {
            Chip(text: "This Mac", symbol: "laptopcomputer", opensMenu: true)
            Chip(text: "Opus", symbol: "cloud", opensMenu: true, detail: "Medium")
            Chip(text: "Full access 42m", symbol: "exclamationmark.shield", tone: .risk, opensMenu: true)
            Chip(text: "Own worktree", symbol: "arrow.triangle.branch", tone: .on)
            Chip(text: "ci.yml")
        }
        HStack(spacing: AitvarasTokens.Space.lg) {
            Toggle("On", isOn: $on).toggleStyle(.aitvaras)
            Toggle("Off", isOn: $off).toggleStyle(.aitvaras)
            Toggle("Disabled", isOn: .constant(true)).toggleStyle(.aitvaras).disabled(true)
        }
        HStack(spacing: AitvarasTokens.Space.lg) {
            SegmentedControl(
                label: "View", options: [("Chat", "Chat"), ("Changes", "Changes")], selection: $view)
            SegmentedControl(
                label: "Appearance", options: [("a", "Match system"), ("l", "Light"), ("d", "Dark")],
                selection: .constant("a"))
                .disabled(true)
        }
    }
}

private struct StatesSection: View {
    private let chats: [(AitvarasGlyph, DotState)] = [
        (.bug, .running), (.search, .stuck), (.document, .needsYou), (.calendar, .finished),
        (.chart, .failed), (.terminal, .stopped), (.branch, .seen),
    ]

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 20, verticalSpacing: 10) {
            GridRow { Caption("State"); Caption("On a chat"); Caption("On a device") }
            ForEach(chats, id: \.1) { glyph, state in
                GridRow {
                    Text(state.label ?? "Seen")
                    GlyphIcon(glyph, state: state)
                    StateDot(state: state).frame(width: 20, height: 20)
                }
            }
        }
    }
}

private struct GlyphsSection: View {
    var body: some View {
        LazyVGrid(columns: Array(repeating: GridItem(.flexible(), alignment: .leading), count: 6), spacing: 10) {
            ForEach(AitvarasGlyph.allCases, id: \.self) { glyph in
                HStack(spacing: AitvarasTokens.Space.s) {
                    GlyphIcon(glyph)
                    Caption(glyph.rawValue)
                }
            }
        }
    }
}
