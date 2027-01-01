import AitvarasCore
import AitvarasTokens
import SwiftUI

private typealias Tokens = AitvarasTokens
private typealias Moves = AitvarasMotion.Activity

/// The activity panel and its compact form, the working pill
/// (design/components/activity-panel.md). One shape changes between them.
struct TurnPanel: View {
    let model: TurnPanelModel

    var body: some View {
        if model.activity.phase.isActive {
            running
        } else {
            VStack(spacing: 0) {
                TurnSummary(model: model)
                Spacer(minLength: 0)
            }
        }
    }

    private var running: some View {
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
                    .frame(width: room.size.width)
                    .opacity(open ? 0 : 1)
                    .animation(open ? Moves.Expand.pillOpacity.animation : Moves.Compact.pillOpacity.animation, value: open)
                    .allowsHitTesting(!open)
                    .accessibilityHidden(open)
            }
            .frame(width: room.size.width, height: model.height, alignment: .topLeading)
            .clipShape(shape)
            .background {
                // Always there, so it grows and shrinks with the shape.
                shape.fill(Tokens.Color.Surface.card)
                    .tokenShadow(Tokens.Shadow.floating)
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
        press
            .overlay(alignment: .trailing) {
                StopAndContinue(model: model)
                    .padding(.trailing, Self.trailing + (model.activity.panel ? Self.expand + Tokens.Space.sm : 0))
            }
            .background { wash.opacity(Tokens.Color.workingWash(scheme)) }
    }

    private static let trailing: CGFloat = 14
    /// The expand icon's room.
    private static let expand: CGFloat = 14

    @ViewBuilder private var press: some View {
        if model.activity.panel {
            PressButton(action: model.toggle) { face }
                .help("Show the activity")
                .accessibilityHint("Shows the activity")
        } else if model.hasDetails {
            PressButton(action: model.toggleDetails) { face }
                .accessibilityHint(model.detailsOpen ? "Hides the details" : "Shows the details")
        } else {
            face.accessibilityElement(children: .combine)
        }
    }

    private var face: some View {
        HStack(spacing: Tokens.Space.sm) {
            StateDot(state: model.dot)
            Ticking(model: model) { date in
                Text(model.title(at: date))
                    .fontWeight(Tokens.FontWeight.semibold)
                    .monospacedDigit()
                    .lineLimit(1)
                    .fixedSize()
                    .frame(minWidth: 62, alignment: .leading)
            }
            // Takes what is left, so the time and the button stay at the
            // trailing edge whatever the sentence says.
            Ticking(model: model) { date in
                let call = model.runningCall(at: date)
                HStack(spacing: Tokens.Space.sm) {
                    Text(verbatim: call.map { RequestContent.visible($0.title) } ?? doing ?? "")
                        .lineLimit(1)
                        .truncationMode(.tail)
                    if let call {
                        Text(call.time)
                            .monospacedDigit()
                            .foregroundStyle(Tokens.Color.Text.secondary)
                            .fixedSize()
                            .accessibilityLabel("running for \(call.time)")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            StopAndContinue(model: model).hidden()
            Ticking(model: model) { date in
                if model.stuck == nil, let elapsed = model.elapsed(at: date) {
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
        .padding(.trailing, Self.trailing)
        .frame(height: TurnPanelModel.pillHeight)
        // A sentence that is cut off reads in full here.
        .help(doing ?? "")
    }

    private var doing: String? {
        // The title says it all.
        model.activity.phase == .waiting || model.stuck != nil ? nil : model.narration
    }

    @ViewBuilder private var wash: some View {
        switch model.activity.phase {
        case .working where model.stuck != nil: StuckWash()
        case .working: FlowingGradient(moves: Motion.allowsMovement && !offscreen)
        case .waiting: LinearGradient(gradient: Tokens.Gradient.needsYou, startPoint: .leading, endPoint: .trailing)
        // Over: the summary shows instead.
        case .finished, .stopped, .failed: Tokens.Color.Fill.secondary
        }
    }
}

/// Nothing moves while nothing comes.
private struct StuckWash: View {
    var body: some View {
        LinearGradient(gradient: Tokens.Gradient.stuck, startPoint: .leading, endPoint: .trailing)
    }
}

/// The one thing to do about a silent agent. Nothing stops it by itself.
private struct StopAndContinue: View {
    let model: TurnPanelModel

    var body: some View {
        if model.offersStop, let action = model.stopAndContinue {
            Button("Stop and continue") { model.stopping.run(action) }
                .buttonStyle(.aitvaras(.secondary, size: .sm))
                .fixedSize()
                .disabled(model.stopping.busy)
                .help("Ends this turn and lets the agent go on where it was")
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
    @Environment(\.colorScheme) private var scheme
    private var activity: TurnActivity { model.activity }

    var body: some View {
        VStack(spacing: 0) {
            head.frame(height: TurnPanelModel.headHeight)
            if !activity.steps.isEmpty {
                progress
                    .padding(.horizontal, Tokens.Space.md)
                    .frame(height: TurnPanelModel.progressHeight, alignment: .top)
                StepList(steps: activity.steps, moves: model.stuck == nil)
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
                if model.stuck != nil {
                    StuckWash().opacity(Tokens.Color.workingWash(scheme) * 0.55)
                }
                LinearGradient(
                    stops: [
                        .init(color: Tokens.Color.Surface.gloss, location: 0),
                        .init(color: Tokens.Color.Surface.gloss.opacity(0), location: 0.55),
                    ], startPoint: .top, endPoint: .bottom)
            }
        }
        .overlay(alignment: .topLeading) {
            if let landing = model.landing {
                LandingView(landing: landing, from: stageFrame, to: bubbleFrame).id(landing.id)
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
        toggle.overlay(alignment: .trailing) {
            StopAndContinue(model: model)
                .padding(.trailing, Tokens.Space.md + Self.collapse + Tokens.Space.sm)
        }
    }

    /// The collapse icon's room.
    private static let collapse: CGFloat = 22

    private var toggle: some View {
        PressButton(action: model.toggle) {
            HStack(spacing: Tokens.Space.sm) {
                Image(systemName: "waveform.path.ecg")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 20, height: 20)
                    .background {
                        LinearGradient(
                            gradient: model.stuck == nil ? Tokens.Gradient.dusk : Tokens.Gradient.stuck,
                            startPoint: .topLeading, endPoint: .bottomTrailing)
                        .clipShape(.rect(cornerRadius: Tokens.Radius.sm * 0.75, style: .continuous))
                    }
                    .accessibilityHidden(true)
                Ticking(model: model) { date in
                    Text(model.title(at: date))
                        .fontWeight(Tokens.FontWeight.semibold)
                        .monospacedDigit()
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                Ticking(model: model) { date in
                    Text(model.meta(at: date))
                        .font(.system(size: Tokens.Text.footnote))
                        .monospacedDigit()
                        .foregroundStyle(Tokens.Color.Text.secondary)
                }
                StopAndContinue(model: model).hidden()
                Image(systemName: "arrow.down.right.and.arrow.up.left")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(Tokens.Color.Text.secondary)
                    .frame(width: Self.collapse, height: Self.collapse)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, Tokens.Space.md)
            .frame(maxHeight: .infinity)
            .modifier(HoverFill())
        }
        .help("Show less")
        .accessibilityHint("Shows less")
    }

    private var progress: some View {
        let share = Double(model.doneSteps) / Double(max(1, activity.steps.count))
        return ZStack {
            Capsule().fill(Tokens.Color.Fill.secondary)
            LinearGradient(gradient: Tokens.Gradient.dusk, startPoint: .leading, endPoint: .trailing)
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
                    SaidText(blocks: activity.said, plain: text)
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
            DetailsButton(model: model).padding(.top, -Tokens.Space.xs)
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

struct HoverFill: ViewModifier {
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
    let moves: Bool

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
        case .active: if moves { RunningDot() } else { StateDot(state: .stuck) }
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
                        BubbleView(bubble: bubble, lands: model.landing?.id == bubble.id, isNew: model.isNew(bubble.arrived))
                            .id(bubble.id)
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
    @State private var shown: Bool
    @Environment(\.drawnOffscreen) private var offscreen

    init(bubble: TurnPanelModel.Bubble, lands: Bool, isNew: Bool) {
        self.bubble = bubble
        self.lands = lands
        _shown = State(initialValue: !isNew)
    }

    var body: some View {
        Image(systemName: bubble.symbol)
            .font(.system(size: 12))
            .foregroundStyle(ink(dark: bubble.dark))
            .frame(width: Tokens.Control.heightMd, height: Tokens.Control.heightMd)
            .background { ActionGround(shape: Circle(), dark: bubble.dark) }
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
            Idle(model: model)
                .opacity(model.live == nil ? 1 : 0)
                .animation(
                    model.live == nil
                        ? Moves.LiveToToolbar.stageIdleOpacity.animation : Moves.LiveOpen.stageIdleOpacity.animation,
                    value: model.live == nil)
            if let live = model.live {
                LiveView(model: model, live: live, isNew: model.isNew(live.arrived)).id(live.id)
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
        let stuck = model.stuck != nil
        VStack(alignment: .leading, spacing: Tokens.Space.s) {
            HStack(spacing: Tokens.Space.sm) {
                StateDot(state: model.dot)
                // The head has the reason.
                Text(waits ? "Waiting for you" : stuck ? "Not responding" : "Thinking")
                    .fontWeight(Tokens.FontWeight.semibold)
                if !waits, !stuck {
                    Ticking(model: model) { date in
                        Text(TurnPanelModel.minutes(date.timeIntervalSince(model.idleSince)))
                            .monospacedDigit()
                            .foregroundStyle(Tokens.Color.Text.secondary)
                    }
                }
                Spacer(minLength: 0)
            }
            if let thinking = model.activity.thinking {
                SaidText(blocks: model.activity.thought, plain: thinking)
                    .lineLimit(5)
                    .truncationMode(.head)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else if !model.recentCalls.isEmpty {
                VStack(alignment: .leading, spacing: Tokens.Space.xs) {
                    ForEach(model.recentCalls, id: \.seq) { RecentCall(call: $0) }
                }
            } else if let next = model.activity.steps.first(where: { $0.state != .done }) {
                Text("Next: \(next.text)")
                    .lineLimit(2)
                    .foregroundStyle(Tokens.Color.Text.secondary)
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
                } else if stuck {
                    StuckWash()
                } else {
                    FlowingGradient(moves: Motion.allowsMovement && !offscreen)
                }
            }
            .opacity(Tokens.Color.workingWash(scheme) * 0.55)
        }
    }
}

/// "Searched the web: tomatoes   8 results"
private struct RecentCall: View {
    let call: ActivityEntry

    var body: some View {
        HStack(spacing: Tokens.Space.s) {
            Image(systemName: call.symbol)
                .foregroundStyle(Tokens.Color.Text.secondary)
                .frame(width: Tokens.Icon.frameSm)
                .accessibilityHidden(true)
            Text(verbatim: RequestContent.visible(call.title))
                .truncationMode(.middle)
                .layoutPriority(1)
            Spacer(minLength: Tokens.Space.sm)
            Text(verbatim: RequestContent.visible(call.outcome ?? ""))
                .truncationMode(.tail)
                .foregroundStyle(call.state?.isBad == true ? Tokens.Color.State.failed : Tokens.Color.Text.secondary)
        }
        .lineLimit(1)
        .accessibilityElement(children: .combine)
    }
}

private struct LiveView: View {
    let model: TurnPanelModel
    let live: TurnPanelModel.Live
    @State private var shown: Bool
    @Environment(\.drawnOffscreen) private var offscreen

    init(model: TurnPanelModel, live: TurnPanelModel.Live, isNew: Bool) {
        self.model = model
        self.live = live
        _shown = State(initialValue: !isNew)
    }

    var body: some View {
        let visible = shown || offscreen
        content
            .opacity(visible ? 1 : 0)
            .animation(Moves.LiveOpen.liveOpacity.animation, value: visible)
            .offset(y: visible || !Motion.allowsMovement ? 0 : 14)
            .animation(Moves.LiveOpen.liveOffsetY.animation, value: visible)
            .onAppear { shown = true }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(live.calls.count == 1 ? live.calls[0].title : batchTitle)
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
            let dark = live.dark
            frame(
                symbol: call.symbol, title: dark ? "Terminal" : call.title, state: call.state,
                lines: dark ? "$ \(call.text)" : nil, detail: call.detail, dark: dark)
        } else {
            let names = live.calls.map { $0.text.isEmpty ? $0.plainName : $0.text }
            let shown = names.prefix(5) + (names.count > 5 ? ["and \(names.count - 5) more"] : [])
            frame(
                symbol: live.calls.first?.symbol ?? "circle", title: batchTitle, state: nil, lines: nil,
                detail: shown.joined(separator: "\n"), dark: live.dark)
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
                case .running:
                    Ticking(model: model) { date in
                        let time = live.calls.first.flatMap { model.runningTime(of: $0, at: date) }
                        Text(time.map { "running for \($0)" } ?? "running").monospacedDigit().opacity(0.7)
                    }
                case .waitingForApproval: Text("waiting for you").opacity(0.7)
                case .failed: Text("failed").foregroundStyle(dark ? Tokens.Color.Text.terminalFailed : Tokens.Color.Accent.destructive)
                case .denied: Text("denied").opacity(0.7)
                case .notRun: Text("not run").opacity(0.7)
                case .succeeded, nil: EmptyView()
                }
            }
            .font(.system(size: Tokens.Text.footnote))
            VStack(alignment: .leading, spacing: 3) {
                if let lines {
                    Text(verbatim: RequestContent.visible(lines)).fontWeight(Tokens.FontWeight.semibold).foregroundStyle(Tokens.Color.Text.terminalCommand).lineLimit(2)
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
        .foregroundStyle(ink(dark: dark))
        .background { ActionGround(shape: Rectangle(), dark: dark) }
        .overlay {
            RoundedRectangle(cornerRadius: Tokens.Radius.sm, style: .continuous)
                .strokeBorder(Tokens.Color.Line.separator, lineWidth: 0.5)
        }
    }
}

/// What an action stands on, from its live view to its bubble: the
/// terminal's dark gray for commands, the code surface for the rest. Opaque,
/// because a live view covers the thinking.
private struct ActionGround<S: Shape>: View {
    let shape: S
    let dark: Bool

    var body: some View {
        ZStack {
            shape.fill(Tokens.Color.Surface.content)
            shape.fill(dark ? Tokens.Color.Surface.terminal : Tokens.Color.Surface.code)
        }
    }
}

private func ink(dark: Bool) -> Color { dark ? Tokens.Color.Text.terminal : Tokens.Color.Text.primary }

/// A finished live view shrinking into its bubble: one outline, never
/// scaled, so it stays a rounded rectangle until it is a circle.
private struct LandingView: View {
    let landing: TurnPanelModel.Landing
    let from: CGRect
    let to: CGRect
    @State private var landed = false

    var body: some View {
        let frame = landed ? to : from
        let shape = RoundedRectangle(
            cornerRadius: landed ? to.width / 2 : Tokens.Radius.sm, style: .continuous)
        ZStack {
            ActionGround(shape: shape, dark: landing.dark)
            ActionGround(shape: shape, dark: landing.ontoDark)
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

/// A file of the turn: opens in Quick Look on click, or on Space once
/// focused (chat.md, "File previews").
struct FileTarget: View {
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
