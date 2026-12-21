import AitvarasCore
import AitvarasTokens
import SwiftUI

private typealias Tokens = AitvarasTokens
private typealias Moves = AitvarasMotion.Activity

/// The activity panel and its compact form, the working pill
/// (design/components/activity-panel.md). One shape changes between them.
struct TurnPanel: View {
    let model: TurnPanelModel
    @State private var pillWidth: CGFloat?
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        GeometryReader { room in
            let open = model.isOpen
            let radius = open ? Tokens.Radius.lg : TurnPanelModel.pillHeight / 2
            // Circular: a continuous corner draws unevenly on a capsule.
            let shape = RoundedRectangle(cornerRadius: radius, style: .circular)
            ZStack(alignment: .topLeading) {
                if model.activity.panel {
                    PanelBody(model: model, width: room.size.width)
                        .frame(width: room.size.width, height: model.panelHeight)
                        .opacity(open ? 1 : 0)
                        .animation(open ? Moves.Expand.panelOpacity.animation : Moves.Compact.panelContentOpacity.animation, value: open)
                        .allowsHitTesting(open)
                        .accessibilityHidden(!open)
                }
                WorkingPill(model: model)
                    .frame(maxWidth: room.size.width, alignment: .leading)
                    .fixedSize(horizontal: room.size.width > 560, vertical: true)
                    .onGeometryChange(for: CGFloat.self, of: \.size.width) { pillWidth = $0 }
                    .opacity(open ? 0 : 1)
                    .animation(open ? Moves.Expand.pillOpacity.animation : Moves.Compact.pillOpacity.animation, value: open)
                    .allowsHitTesting(!open)
                    .accessibilityHidden(open)
            }
            .frame(width: open ? room.size.width : pillWidth, height: model.height, alignment: .topLeading)
            .clipShape(shape)
            .background {
                // Always there, so it grows and shrinks with the shape.
                shape.fill(Tokens.Color.Surface.card)
                    .tokenShadow(Tokens.Shadow.card)
                    .opacity(open ? 1 : 0)
            }
            .overlay { shape.strokeBorder(Tokens.Color.Line.separator, lineWidth: 0.5).allowsHitTesting(false) }
            .animation(Motion.allowsMovement ? Moves.Compact.shapeSize.animation : nil, value: open)
        }
        .foregroundStyle(Tokens.Color.Text.primary)
        .font(.system(size: Tokens.Text.body))
    }
}

/// Acts when pressed, not when released. Return and Space work as on any
/// button.
private struct PressButton<Label: View>: View {
    let action: () -> Void
    @ViewBuilder let label: Label
    @State private var acted = false

    var body: some View {
        Button {
            if acted { acted = false } else { action() }
        } label: {
            label.contentShape(.rect)
        }
        .buttonStyle(Style { pressed in
            if pressed {
                acted = true
                action()
            } else {
                // Also when the press ended elsewhere.
                Task { acted = false }
            }
        })
    }

    private struct Style: ButtonStyle {
        let pressed: (Bool) -> Void

        func makeBody(configuration: Configuration) -> some View {
            configuration.label.onChange(of: configuration.isPressed) { _, now in pressed(now) }
        }
    }
}

// MARK: - Pill

struct WorkingPill: View {
    let model: TurnPanelModel
    @Environment(\.drawnOffscreen) private var offscreen
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        if model.activity.panel {
            PressButton(action: model.toggle) { face }
                .help("Show the activity")
                .accessibilityHint("Shows the activity")
        } else {
            face.accessibilityElement(children: .combine)
        }
    }

    private var face: some View {
        HStack(spacing: Tokens.Space.sm) {
            StateDot(state: dot)
            Text(model.title)
                .fontWeight(Tokens.FontWeight.semibold)
                .frame(minWidth: 62, alignment: .leading)
            if let doing {
                Text(doing)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    // One width, so the pill doesn't jitter.
                    .frame(minWidth: 60, idealWidth: 300, maxWidth: 300, alignment: .leading)
            }
            Ticking(model: model) { date in
                if let elapsed = model.elapsed(at: date) {
                    Text(elapsed)
                        .monospacedDigit()
                        .foregroundStyle(Tokens.Color.Text.secondary)
                        .frame(minWidth: 32, alignment: .trailing)
                }
            }
            if model.activity.panel {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(Tokens.Color.Text.secondary)
                    .frame(width: 20, height: 20)
                    .background(Tokens.Color.Fill.secondary, in: .circle)
                    .padding(.trailing, -6)
                    .accessibilityHidden(true)
            }
        }
        .font(.system(size: Tokens.Text.footnote))
        .padding(.leading, Tokens.Space.md)
        .padding(.trailing, 14)
        .frame(height: TurnPanelModel.pillHeight)
        .background { wash.opacity(Tokens.Color.workingWash(scheme)) }
        // A sentence that is cut off reads in full here.
        .help(doing ?? "")
    }

    private var doing: String? {
        model.activity.phase == .waiting ? "Waiting for you" : model.narration
    }

    private var dot: DotState {
        switch model.activity.phase {
        case .working: .running
        case .waiting: .needsYou
        case .finished: .finished
        case .stopped: .stopped
        case .failed: .failed
        }
    }

    @ViewBuilder private var wash: some View {
        switch model.activity.phase {
        case .working: FlowingGradient(moves: Motion.allowsMovement && !offscreen)
        case .waiting: LinearGradient(gradient: Tokens.Gradient.needsYou, startPoint: .leading, endPoint: .trailing)
        case .finished: LinearGradient(gradient: Tokens.Gradient.finished, startPoint: .leading, endPoint: .trailing)
        case .stopped, .failed: Tokens.Color.Fill.secondary
        }
    }
}

/// Redraws every second while the turn's clock runs.
private struct Ticking<Content: View>: View {
    let model: TurnPanelModel
    @ViewBuilder let content: (Date) -> Content

    var body: some View {
        if model.activity.phase == .working {
            TimelineView(.periodic(from: .now, by: Tokens.Duration.workingTick)) { _ in content(model.clock()) }
        } else {
            content(model.clock())
        }
    }
}

// MARK: - Panel

private struct PanelBody: View {
    let model: TurnPanelModel
    let width: CGFloat
    private var activity: TurnActivity { model.activity }
    private var finished: Bool { activity.phase == .finished }

    var body: some View {
        VStack(spacing: 0) {
            head.frame(height: TurnPanelModel.headHeight)
            if !activity.steps.isEmpty {
                progress
                    .padding(.horizontal, Tokens.Space.md)
                    .frame(height: TurnPanelModel.progressHeight, alignment: .top)
                StepList(steps: activity.steps)
                    .padding(.horizontal, Tokens.Space.md)
                    .frame(height: model.stepsHeight, alignment: .top)
            }
            ToolBar(model: model)
                .padding(.horizontal, Tokens.Space.md)
                .frame(height: TurnPanelModel.toolBarHeight)
            Stage(model: model)
                .padding(.horizontal, Tokens.Space.md)
                .frame(height: TurnPanelModel.stageHeight)
            narration
                .padding(.horizontal, Tokens.Space.md)
                .frame(height: TurnPanelModel.narrationHeight)
        }
        .background {
            ZStack {
                LinearGradient(
                    stops: [
                        .init(color: Tokens.Color.Surface.gloss, location: 0),
                        .init(color: Tokens.Color.Surface.gloss.opacity(0), location: 0.55),
                    ], startPoint: .top, endPoint: .bottom)
                Tokens.Color.State.finishedTint.opacity(finished ? 1 : 0)
            }
            .animation(Moves.Finish.panelTintOpacity.animation, value: finished)
        }
        .overlay(alignment: .topLeading) {
            if let landing = model.landing {
                LandingView(dark: landing.dark, from: stageFrame, to: bubbleFrame).id(landing.id)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Activity")
    }

    private var stageFrame: CGRect {
        CGRect(
            x: Tokens.Space.md, y: model.toolBarTop + TurnPanelModel.toolBarHeight,
            width: width - 2 * Tokens.Space.md, height: TurnPanelModel.stageHeight)
    }

    /// The newest bubble: after the others, or at the end of a full bar.
    private var bubbleFrame: CGRect {
        let size = Tokens.Control.heightMd
        let first = Tokens.Space.md + Tokens.Space.s
        let x = first + CGFloat(max(0, model.bubbles.count - 1)) * (size + Tokens.Space.s)
        return CGRect(
            x: min(x, width - first - size), y: model.toolBarTop + (TurnPanelModel.toolBarHeight - size) / 2,
            width: size, height: size)
    }

    private var head: some View {
        PressButton(action: model.toggle) {
            HStack(spacing: Tokens.Space.sm) {
                Image(systemName: "waveform.path.ecg")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 20, height: 20)
                    .background {
                        ZStack {
                            diagonal(Tokens.Gradient.dusk)
                            diagonal(Tokens.Gradient.finished).opacity(finished ? 1 : 0)
                        }
                        .clipShape(.rect(cornerRadius: Tokens.Radius.sm * 0.75, style: .continuous))
                    }
                    .accessibilityHidden(true)
                Text(model.title).fontWeight(Tokens.FontWeight.semibold)
                Spacer(minLength: 0)
                Ticking(model: model) { date in
                    Text(model.meta(at: date))
                        .font(.system(size: Tokens.Text.footnote))
                        .monospacedDigit()
                        .foregroundStyle(Tokens.Color.Text.secondary)
                }
                Image(systemName: "arrow.down.right.and.arrow.up.left")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(Tokens.Color.Text.secondary)
                    .frame(width: 22, height: 22)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, Tokens.Space.md)
            .frame(maxHeight: .infinity)
            .modifier(HoverFill())
        }
        .help("Show less")
        .accessibilityHint("Shows less")
    }

    private func diagonal(_ gradient: Gradient) -> LinearGradient {
        LinearGradient(gradient: gradient, startPoint: .topLeading, endPoint: .bottomTrailing)
    }

    private var progress: some View {
        let share = Double(model.doneSteps) / Double(max(1, activity.steps.count))
        return ZStack {
            Capsule().fill(Tokens.Color.Fill.secondary)
            ZStack {
                LinearGradient(gradient: Tokens.Gradient.dusk, startPoint: .leading, endPoint: .trailing)
                LinearGradient(gradient: Tokens.Gradient.finished, startPoint: .leading, endPoint: .trailing)
                    .opacity(finished ? 1 : 0)
                    .animation(Moves.Finish.progressDoneOpacity.animation, value: finished)
            }
            .clipShape(.capsule)
            .scaleEffect(x: share, anchor: .leading)
            .animation(Moves.StepAdvance.progressFillScaleX.animation, value: share)
        }
        .frame(height: 3)
        .accessibilityElement()
        .accessibilityLabel("Progress")
        .accessibilityValue("\(model.doneSteps) of \(activity.steps.count) steps")
    }

    private var narration: some View {
        HStack(alignment: .top, spacing: Tokens.Space.sm) {
            ZStack(alignment: .topLeading) {
                if let text = model.narration {
                    Text(text)
                        .lineLimit(2)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                        .id(text)
                        .transition(.asymmetric(
                            insertion: .modifier(
                                active: Shifted(opacity: 0, y: 6), identity: Shifted(opacity: 1, y: 0)
                            ).animation(Moves.NarrationLine.narrationNewOffsetY.animation),
                            removal: .modifier(
                                active: Shifted(opacity: 0, y: -6), identity: Shifted(opacity: 1, y: 0)
                            ).animation(Moves.NarrationLine.narrationOldOpacity.animation)))
                }
            }
            .animation(Moves.NarrationLine.narrationOldOpacity.animation, value: model.narration)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .frame(height: 36, alignment: .top)
            Button("History") { model.showsHistory.toggle() }
                .buttonStyle(.aitvaras(model.showsHistory ? .secondary : .plain, size: .sm))
                .accessibilityAddTraits(model.showsHistory ? .isSelected : [])
                .padding(.top, -Tokens.Space.xs)
        }
    }
}

private struct Shifted: ViewModifier {
    let opacity: Double
    let y: CGFloat

    func body(content: Content) -> some View {
        content.opacity(opacity).offset(y: Motion.allowsMovement ? y : 0)
    }
}

private struct HoverFill: ViewModifier {
    @State private var hovered = false

    func body(content: Content) -> some View {
        content
            .background(hovered ? Tokens.Color.Fill.hover : .clear)
            .onHover { hovered = $0 }
    }
}

// MARK: Steps

private struct StepList: View {
    let steps: [ActivityStep]

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView(.vertical) {
                VStack(spacing: 0) {
                    ForEach(steps.indices, id: \.self) { index in row(index).id(index) }
                }
            }
            .scrollIndicators(.never)
            .scrollDisabled(steps.count <= TurnPanelModel.maxSteps)
            .onChange(of: active, initial: true) {
                if steps.count > TurnPanelModel.maxSteps { scroll.scrollTo(active, anchor: .center) }
            }
        }
        .padding(.top, 2)
    }

    private var active: Int { steps.firstIndex { $0.state != .done } ?? steps.count - 1 }

    private func row(_ index: Int) -> some View {
        let step = steps[index]
        let size = Tokens.Icon.stepMark
        return HStack(spacing: Tokens.Space.sm) {
            mark(step.state).frame(width: size, height: size)
            Text(step.text)
                .lineLimit(1)
                .truncationMode(.tail)
                .foregroundStyle(step.state == .active ? Tokens.Color.Text.primary : Tokens.Color.Text.secondary)
            Spacer(minLength: 0)
        }
        .font(.system(size: Tokens.Text.footnote))
        .padding(.horizontal, Tokens.Space.s)
        .frame(height: TurnPanelModel.stepHeight)
        .background {
            RoundedRectangle(cornerRadius: Tokens.Radius.sm, style: .continuous)
                .fill(Tokens.Color.Surface.selection)
                .opacity(step.state == .active ? 1 : 0)
        }
        .overlay(alignment: .topLeading) {
            if index > 0 {
                let line = TurnPanelModel.stepHeight - size - 4
                Rectangle()
                    .fill(Tokens.Color.Line.separator)
                    .frame(width: 2, height: line)
                    .offset(x: Tokens.Space.s + size / 2 - 1, y: -line / 2)
            }
        }
        .animation(Moves.StepAdvance.stepNextHighlight.animation, value: step.state)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(step.text)
        .accessibilityValue(step.state == .done ? "Done" : step.state == .active ? "In progress" : "To do")
    }

    @ViewBuilder private func mark(_ state: ActivityStepState) -> some View {
        switch state {
        case .done:
            Circle()
                .fill(LinearGradient(gradient: Tokens.Gradient.finished, startPoint: .topLeading, endPoint: .bottomTrailing))
                .overlay { CheckGlyph().stroke(.white, style: StrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round)) }
        case .active: RunningDot()
        case .pending: Circle().strokeBorder(Tokens.Color.Text.secondary, lineWidth: 1.5)
        }
    }
}

/// A check in the dot's own 12 × 12 box, centered on what it draws.
private struct CheckGlyph: Shape {
    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 12
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + x * unit, y: rect.minY + y * unit)
        }
        return Path { path in
            path.move(to: point(3.5, 6.1))
            path.addLine(to: point(5.25, 7.85))
            path.addLine(to: point(8.5, 4.15))
        }
    }
}

// MARK: Tool bar

private struct ToolBar: View {
    let model: TurnPanelModel

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView(.horizontal) {
                HStack(spacing: Tokens.Space.s) {
                    ForEach(model.bubbles) { bubble in
                        BubbleView(bubble: bubble, lands: model.landing?.id == bubble.id).id(bubble.id)
                    }
                    if model.bubbles.isEmpty {
                        Text("Tool calls land here")
                            .font(.system(size: Tokens.Text.footnote))
                            .foregroundStyle(Tokens.Color.Text.secondary)
                            .padding(.leading, Tokens.Space.s)
                    }
                }
                .padding(.horizontal, Tokens.Space.s)
                .frame(height: 40)
            }
            .scrollIndicators(.never)
            .onChange(of: model.bubbles.last?.id, initial: true) { _, last in
                if let last { scroll.scrollTo(last, anchor: .trailing) }
            }
        }
        .background(Tokens.Color.Fill.secondary, in: .capsule)
        .clipShape(.capsule)
        .frame(height: 40)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Tool calls")
    }
}

private struct BubbleView: View {
    let bubble: TurnPanelModel.Bubble
    /// A live view is landing in it.
    let lands: Bool
    @State private var shown = false
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        Image(systemName: bubble.symbol)
            .font(.system(size: 12))
            .frame(width: Tokens.Control.heightMd, height: Tokens.Control.heightMd)
            .background(Tokens.Color.Surface.card, in: .circle)
            .overlay { Circle().strokeBorder(Tokens.Color.Line.border, lineWidth: 0.5) }
            .overlay(alignment: .topTrailing) { badge.offset(x: 4, y: -3) }
            .opacity(shown || offscreen ? 1 : 0)
            .scaleEffect(shown || offscreen || lands || !Motion.allowsMovement ? 1 : 0.5)
            .onAppear {
                let track = lands ? Moves.LiveToToolbar.toolbarSlotBubbleOpacity : Moves.ToolLand.toolbarSlotBubbleOpacity
                withAnimation(track.animation) { shown = true }
            }
            .help(bubble.label)
            .accessibilityElement()
            .accessibilityLabel(bubble.label)
            .accessibilityValue(bubble.failed ? "Failed" : bubble.count > 1 ? "\(bubble.count) calls" : "")
    }

    @ViewBuilder private var badge: some View {
        if bubble.count > 1 {
            Text("\(bubble.count)")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(bubble.failed ? Color.white : Tokens.Color.Surface.content)
                .padding(.horizontal, 3)
                .frame(minWidth: 14, minHeight: 14)
                .background(bubble.failed ? Tokens.Color.State.failed : Tokens.Color.Text.secondary, in: .capsule)
        } else if bubble.failed {
            StateDot(state: .failed)
        }
    }
}

// MARK: Stage

private struct Stage: View {
    let model: TurnPanelModel

    var body: some View {
        ZStack {
            if model.showsHistory {
                History(entries: model.activity.entries)
                    .transition(.opacity.animation(Moves.HistoryToggle.stageIncomingOpacity.animation))
            } else if !model.activity.phase.isActive {
                Summary(model: model)
                    .transition(.opacity.animation(Moves.Finish.stageSummaryOpacity.animation))
            } else {
                Idle(model: model)
                    .opacity(model.live == nil ? 1 : 0)
                    .animation(
                        model.live == nil
                            ? Moves.LiveToToolbar.stageIdleOpacity.animation : Moves.LiveOpen.stageIdleOpacity.animation,
                        value: model.live == nil)
                if let live = model.live {
                    LiveView(live: live).id(live.id)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .clipShape(.rect(cornerRadius: Tokens.Radius.sm, style: .continuous))
    }
}

/// Between actions: the model's thinking on a soft wash.
private struct Idle: View {
    let model: TurnPanelModel
    @Environment(\.drawnOffscreen) private var offscreen
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let waits = model.activity.phase == .waiting
        VStack(alignment: .leading, spacing: Tokens.Space.s) {
            HStack(spacing: Tokens.Space.sm) {
                StateDot(state: waits ? .needsYou : .running)
                Text(waits ? "Waiting for you" : "Thinking").fontWeight(Tokens.FontWeight.semibold)
                if !waits {
                    Ticking(model: model) { date in
                        Text(TurnPanelModel.minutes(date.timeIntervalSince(model.idleSince)))
                            .monospacedDigit()
                            .foregroundStyle(Tokens.Color.Text.secondary)
                    }
                }
                Spacer(minLength: 0)
            }
            if let thinking = model.activity.thinking {
                Text(thinking)
                    .lineLimit(5)
                    .truncationMode(.head)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            Spacer(minLength: 0)
        }
        .font(.system(size: Tokens.Text.footnote))
        .padding(.horizontal, Tokens.Space.md)
        .padding(.vertical, 10)
        .background {
            Group {
                if waits {
                    LinearGradient(gradient: Tokens.Gradient.needsYou, startPoint: .leading, endPoint: .trailing)
                } else {
                    FlowingGradient(moves: Motion.allowsMovement && !offscreen)
                }
            }
            .opacity(Tokens.Color.workingWash(scheme) * 0.55)
        }
    }
}

private struct Summary: View {
    let model: TurnPanelModel

    var body: some View {
        let activity = model.activity
        Grid(alignment: .leading, horizontalSpacing: Tokens.Space.lg, verticalSpacing: Tokens.Space.xs) {
            if let time = model.elapsed(at: model.clock()) { row("Time", time) }
            row("Tool calls", "\(activity.calls)")
            if activity.files > 0 { row("Files changed", "\(activity.files)") }
        }
        .font(.system(size: Tokens.Text.footnote))
        .padding(.horizontal, Tokens.Space.md)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        .background(Tokens.Color.Fill.secondary)
    }

    private func row(_ key: String, _ value: String) -> some View {
        GridRow {
            Text(key).foregroundStyle(Tokens.Color.Text.secondary)
            Text(value).monospacedDigit()
        }
    }
}

private struct LiveView: View {
    let live: TurnPanelModel.Live
    @State private var shown = false
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        let visible = shown || offscreen
        content
            .opacity(visible ? 1 : 0)
            .animation(Moves.LiveOpen.liveOpacity.animation, value: visible)
            .offset(y: visible || !Motion.allowsMovement ? 0 : 14)
            .animation(Moves.LiveOpen.liveOffsetY.animation, value: visible)
            .onAppear { shown = true }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(live.calls.count == 1 ? live.calls[0].label : batchTitle)
    }

    private var batchTitle: String {
        let count = live.calls.count
        guard let kind = live.calls.first?.kind, live.calls.allSatisfy({ $0.kind == kind }) else {
            return "\(count) calls"
        }
        return switch kind {
        case .read: "Reading \(count) files"
        case .edit: "Editing \(count) files"
        case .search: "\(count) searches"
        case .terminal: "\(count) commands"
        default: "\(count) calls"
        }
    }

    @ViewBuilder private var content: some View {
        if live.calls.count == 1 {
            let call = live.calls[0]
            let dark = call.kind == .terminal
            frame(
                symbol: call.symbol, title: dark ? "Terminal" : call.label, state: call.state,
                lines: dark ? "$ \(call.text)" : nil, detail: call.detail, dark: dark)
        } else {
            let names = live.calls.map { $0.text.isEmpty ? $0.plainName : $0.text }
            let shown = names.prefix(5) + (names.count > 5 ? ["and \(names.count - 5) more"] : [])
            frame(
                symbol: live.calls.first?.symbol ?? "circle", title: batchTitle, state: nil, lines: nil,
                detail: shown.joined(separator: "\n"), dark: false)
        }
    }

    private func frame(
        symbol: String, title: String, state: ToolRowState?, lines: String?, detail: String, dark: Bool
    ) -> some View {
        VStack(alignment: .leading, spacing: Tokens.Space.s) {
            HStack(spacing: Tokens.Space.s) {
                Image(systemName: symbol)
                Text(title).fontWeight(Tokens.FontWeight.semibold).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: Tokens.Space.sm)
                switch state {
                case .running: Text("running").opacity(0.7)
                case .waitingForApproval: Text("waiting for you").opacity(0.7)
                case .failed: Text("failed").foregroundStyle(dark ? Tokens.Palette.Red.light : Tokens.Color.Accent.destructive)
                case .denied: Text("denied").opacity(0.7)
                case .notRun: Text("not run").opacity(0.7)
                case .succeeded, nil: EmptyView()
                }
            }
            .font(.system(size: Tokens.Text.footnote))
            VStack(alignment: .leading, spacing: 3) {
                if let lines {
                    Text(verbatim: RequestContent.visible(lines)).fontWeight(Tokens.FontWeight.semibold).foregroundStyle(.white).lineLimit(2)
                }
                if !detail.isEmpty {
                    Text(verbatim: RequestContent.visible(detail)).lineLimit(6).truncationMode(dark ? .head : .tail)
                }
            }
            .font(.system(size: Tokens.Text.footnote, design: .monospaced))
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Tokens.Space.md)
        .padding(.vertical, Tokens.Space.sm)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .foregroundStyle(dark ? Tokens.Color.Text.terminal : Tokens.Color.Text.primary)
        // Opaque: it covers the thinking.
        .background(dark ? Tokens.Color.Surface.terminal : Tokens.Color.Surface.code)
        .background(Tokens.Color.Surface.content)
        .overlay {
            RoundedRectangle(cornerRadius: Tokens.Radius.sm, style: .continuous)
                .strokeBorder(Tokens.Color.Line.separator, lineWidth: 0.5)
        }
    }
}

/// A finished live view shrinking into its bubble: one outline, never
/// scaled, so it stays a rounded rectangle until it is a circle.
private struct LandingView: View {
    let dark: Bool
    let from: CGRect
    let to: CGRect
    @State private var landed = false

    var body: some View {
        let frame = landed ? to : from
        let shape = RoundedRectangle(
            cornerRadius: landed ? to.width / 2 : Tokens.Radius.sm, style: .continuous)
        ZStack {
            shape.fill(Tokens.Color.Surface.content)
            shape.fill(dark ? Tokens.Color.Surface.terminal : Tokens.Color.Surface.code)
            shape.fill(Tokens.Color.Surface.card)
                .opacity(landed ? 1 : 0)
                .animation(Moves.LiveToToolbar.liveTintOpacity.animation, value: landed)
        }
        .frame(width: frame.width, height: frame.height)
        .offset(x: frame.minX, y: frame.minY)
        .animation(Moves.LiveToToolbar.liveFrame.animation, value: landed)
        .opacity(landed ? 0 : 1)
        .animation(Moves.LiveToToolbar.liveOpacity.animation, value: landed)
        .onAppear { landed = true }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

private struct History: View {
    let entries: [ActivityEntry]

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Tokens.Space.s) {
                ForEach(entries, id: \.seq, content: row)
            }
            .padding(.vertical, Tokens.Space.xs)
        }
        .defaultScrollAnchor(.bottom)
        .accessibilityLabel("History")
    }

    private func row(_ entry: ActivityEntry) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Tokens.Space.sm) {
            Text(entry.at.map { TurnPanelModel.minutes(Double($0)) } ?? "")
                .monospacedDigit()
                .foregroundStyle(Tokens.Color.Text.secondary)
                .frame(width: 34, alignment: .leading)
            if entry.kind == .narration {
                Circle()
                    .fill(LinearGradient(gradient: Tokens.Gradient.dusk, startPoint: .topLeading, endPoint: .bottomTrailing))
                    .frame(width: 6, height: 6)
                    .frame(width: 16)
                Text(entry.text).fixedSize(horizontal: false, vertical: true)
            } else {
                Image(systemName: entry.symbol)
                    .font(.system(size: 8))
                    .frame(width: 16, height: 16)
                    .background(Tokens.Color.Fill.pressed, in: .circle)
                VStack(alignment: .leading, spacing: 2) {
                    if entry.kind == .read || entry.kind == .edit, !entry.text.isEmpty {
                        FileTargets(name: entry.plainName, text: entry.text, codex: entry.kind == .edit)
                    } else {
                        Text(verbatim: RequestContent.visible("\(entry.plainName) \(entry.text)"))
                            .lineLimit(3)
                            .foregroundStyle(Tokens.Color.Text.secondary)
                    }
                    if entry.state == .failed {
                        Text("Failed").foregroundStyle(Tokens.Color.Accent.destructive)
                        if !entry.detail.isEmpty {
                            Text(verbatim: RequestContent.visible(entry.detail))
                                .foregroundStyle(Tokens.Color.Text.secondary)
                        }
                    } else if entry.state == .denied {
                        Text("Denied").foregroundStyle(Tokens.Color.Text.secondary)
                    }
                }
                .font(.system(size: Tokens.Text.caption, design: .monospaced))
                .textSelection(.enabled)
            }
        }
        .font(.system(size: Tokens.Text.footnote))
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// A Read or Edit call's files: each opens in Quick Look on click, or on
/// Space once focused (chat.md, "File previews").
struct FileTargets: View {
    let name: String
    let text: String
    /// A Codex edit names its files joined by ", ".
    let codex: Bool

    /// The files a Read or Edit entry names, each its own Quick Look target.
    static func paths(_ text: String, codex: Bool) -> [String] {
        codex ? text.components(separatedBy: ", ") : [text]
    }

    private var paths: [String] { Self.paths(text, codex: codex) }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Tokens.Space.xs) {
            Text(verbatim: name).foregroundStyle(Tokens.Color.Text.secondary)
            ForEach(Array(paths.enumerated()), id: \.offset) { _, path in
                FileTarget(path: path)
            }
        }
        .lineLimit(1)
    }
}

private struct FileTarget: View {
    let path: String
    @FocusState private var focused: Bool

    var body: some View {
        Text(verbatim: RequestContent.visible(path))
            .truncationMode(.middle)
            .foregroundStyle(Tokens.Color.Text.link)
            .focusable()
            .focused($focused)
            .focusEffectDisabled()
            .underline(focused)
            .onTapGesture { FilePreview.open(path) }
            .onKeyPress(.space) {
                FilePreview.open(path)
                return .handled
            }
            .pointerStyle(.link)
            .help("Quick Look")
            .accessibilityAddTraits(.isButton)
            .accessibilityLabel("Preview \(path)")
            .accessibilityAction { FilePreview.open(path) }
    }
}
