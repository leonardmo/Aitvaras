import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// What a chat's dot says. `seen` has none.
enum DotState: String, CaseIterable {
    case running, stuck, needsYou, finished, failed, stopped, seen

    var label: String? {
        switch self {
        case .running: "Running"
        case .stuck: "Not responding"
        case .needsYou: "Needs you"
        case .finished: "Finished, new"
        case .failed: "Failed"
        case .stopped: "Stopped"
        case .seen: nil
        }
    }
}

/// The colored dot of a chat, device or step (shell-and-sidebar.md, "Chat
/// row"). Dots that carry a glyph are always the regular size: it needs room.
struct StateDot: View {
    let state: DotState
    var small = false

    var size: CGFloat {
        switch state {
        case .failed, .stopped, .stuck: AitvarasTokens.Icon.badge
        default: small ? AitvarasTokens.Icon.badgeSm : AitvarasTokens.Icon.badge
        }
    }

    var body: some View {
        if let label = state.label {
            face
                .frame(width: size, height: size)
                .accessibilityElement()
                .accessibilityLabel(label)
        }
    }

    @ViewBuilder private var face: some View {
        switch state {
        case .running: RunningDot()
        case .stuck:
            Circle().fill(diagonal(AitvarasTokens.Gradient.stuck))
                .overlay(DotGlyph.ellipsis.fill(AitvarasTokens.Palette.Neutral.ink))
        case .needsYou: Circle().fill(diagonal(AitvarasTokens.Gradient.needsYou))
        case .finished: Circle().fill(diagonal(AitvarasTokens.Gradient.finished))
        case .failed:
            Circle().fill(AitvarasTokens.Color.State.failed).overlay(DotGlyph.exclamation.fill(.white))
        case .stopped:
            Circle().fill(AitvarasTokens.Color.State.stopped).overlay(DotGlyph.pause.fill(.white))
        case .seen: EmptyView()
        }
    }

    private func diagonal(_ gradient: Gradient) -> LinearGradient {
        LinearGradient(gradient: gradient, startPoint: .topLeading, endPoint: .bottomTrailing)
    }
}

extension DotState {
    init(_ state: ChatState) {
        self = switch state {
        case .running: .running
        case .needsYou: .needsYou
        case .finished: .finished
        case .failed: .failed
        case .stopped: .stopped
        // A row that moves says so with its own mark.
        case .moving, .seen: .seen
        }
    }
}

/// Glyphs inside dots, drawn in a 12 × 12 box symmetric about its center, so
/// they are centered at every size. The same shapes as the catalog's.
enum DotGlyph: Shape {
    case exclamation, pause, ellipsis

    func path(in rect: CGRect) -> Path {
        let unit = rect.width / 12
        func box(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat) -> CGRect {
            CGRect(
                x: rect.minX + x * unit, y: rect.minY + y * unit, width: width * unit, height: height * unit)
        }
        var path = Path()
        switch self {
        case .exclamation:
            path.addRoundedRect(
                in: box(5.05, 1.85, 1.9, 5.1), cornerSize: CGSize(width: 0.95 * unit, height: 0.95 * unit))
            path.addEllipse(in: box(4.85, 7.85, 2.3, 2.3))
        case .ellipsis:
            for x in [2.5, 5.1, 7.7] { path.addEllipse(in: box(x, 5.1, 1.8, 1.8)) }
        case .pause:
            let corner = CGSize(width: 0.5 * unit, height: 0.5 * unit)
            path.addRoundedRect(in: box(3.5, 3, 1.9, 6), cornerSize: corner)
            path.addRoundedRect(in: box(6.6, 3, 1.9, 6), cornerSize: corner)
        }
        return path
    }
}

/// The running gradient flowing through a dot in a seamless loop. Core
/// Animation runs it, so it costs the app nothing per frame.
struct RunningDot: View {
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        FlowingGradient(moves: Motion.allowsMovement && !offscreen)
            .clipShape(.circle)
    }
}

struct FlowingGradient: NSViewRepresentable {
    let moves: Bool

    func makeNSView(context: Context) -> FlowingGradientView { FlowingGradientView() }

    func updateNSView(_ view: FlowingGradientView, context: Context) { view.moves = moves }
}

final class FlowingGradientView: NSView {
    /// One tile is three dots wide and starts and ends on the same color;
    /// sliding by exactly one tile leaves no seam.
    private let gradient = CAGradientLayer()
    private static let key = "flow"

    var moves = false { didSet { if moves != oldValue { restart() } } }

    init() {
        super.init(frame: .zero)
        wantsLayer = true
        layer?.masksToBounds = true
        let tile = AitvarasTokens.Gradient.runningLoop.stops
        let stops = [0.0, 1.0].flatMap { offset in
            tile.map { (NSColor($0.color).cgColor, (Double($0.location) + offset) / 2) }
        }
        gradient.colors = stops.map(\.0)
        gradient.locations = stops.map { NSNumber(value: $0.1) }
        gradient.startPoint = CGPoint(x: 0, y: 0.5)
        gradient.endPoint = CGPoint(x: 1, y: 0.5)
        layer?.addSublayer(gradient)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func layout() {
        super.layout()
        let frame = CGRect(x: 0, y: 0, width: bounds.width * 6, height: bounds.height)
        guard gradient.frame != frame else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        gradient.frame = frame
        CATransaction.commit()
        restart()
    }

    // Layers drop their animations when the view leaves its window.
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        restart()
    }

    private func restart() {
        gradient.removeAnimation(forKey: Self.key)
        guard moves, window != nil, bounds.width > 0 else { return }
        let flow = CABasicAnimation(keyPath: "transform.translation.x")
        flow.fromValue = -bounds.width * 3
        flow.toValue = 0
        flow.duration = AitvarasTokens.Duration.runningCycle
        flow.repeatCount = .infinity
        flow.isRemovedOnCompletion = false
        gradient.add(flow, forKey: Self.key)
    }
}
