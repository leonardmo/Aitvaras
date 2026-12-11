import AitvarasTokens
import AppKit
import SwiftUI

/// Behind a row that waits for the user: three strong amber flashes when it
/// starts to wait, then a slow drift and breathing without a seam. Core
/// Animation runs it, so it costs the app nothing per frame.
struct NeedsYouBackground: View {
    /// Cards are quieter: their own lighter tint and no flashes.
    enum Tint { case row, card, riskCard }

    var tint: Tint = .row
    @Environment(\.drawnOffscreen) private var offscreen

    var body: some View {
        NeedsYouLayers(tint: tint, moves: !offscreen && Motion.allowsMovement)
    }
}

private struct NeedsYouLayers: NSViewRepresentable {
    let tint: NeedsYouBackground.Tint
    let moves: Bool

    func makeNSView(context: Context) -> NeedsYouView { NeedsYouView(tint: tint) }
    func updateNSView(_ view: NeedsYouView, context: Context) { view.moves = moves }
}

final class NeedsYouView: NSView {
    /// Twice the row's width and starting and ending on one color, so
    /// sliding by one tile shows no seam.
    private let base = CAGradientLayer()
    private let flash = CAGradientLayer()
    private let breath = CAGradientLayer()
    private var flashed = false

    var moves = false { didSet { if moves != oldValue { restart() } } }

    private let tint: NeedsYouBackground.Tint

    init(tint: NeedsYouBackground.Tint = .row) {
        self.tint = tint
        super.init(frame: .zero)
        wantsLayer = true
        layer?.masksToBounds = true
        for gradient in [base, flash, breath] {
            gradient.startPoint = CGPoint(x: 0, y: 0.5)
            gradient.endPoint = CGPoint(x: 1, y: 0.5)
            layer?.addSublayer(gradient)
        }
        flash.opacity = 0
        breath.opacity = 0
        breath.locations = [0, 0.45, 0.55, 1]
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    /// The animations running now, for the tests.
    var runningAnimations: Set<String> {
        Set([base, flash, breath].flatMap { $0.animationKeys() ?? [] })
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        paint()
    }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let wide = CGRect(x: -bounds.width * 2, y: 0, width: bounds.width * 4, height: bounds.height)
        let resized = base.frame.size != wide.size
        base.frame = wide
        flash.frame = bounds
        breath.frame = bounds
        CATransaction.commit()
        paint()
        if resized { restart() }
    }

    // Layers drop their animations when the view leaves its window.
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        restart()
    }

    private func paint() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            func cg(_ color: Color) -> CGColor { NSColor(color).cgColor }
            let state = AitvarasTokens.Color.State.self
            let (row, end) = switch tint {
            case .row: (cg(state.needsYouRow), cg(state.needsYouRowEnd))
            case .card: (cg(state.needsYouCard), cg(state.needsYouCardEnd))
            case .riskCard: (cg(state.riskCard), cg(state.riskCardEnd))
            }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            base.colors = [row, end, row, end, row]
            flash.colors = AitvarasTokens.Gradient.needsYou.stops.map { cg($0.color) }
            let clear = row.copy(alpha: 0) ?? row
            breath.colors = [clear, row, row, clear]
            CATransaction.commit()
        }
    }

    private func restart() {
        for gradient in [base, flash, breath] { gradient.removeAllAnimations() }
        guard moves, window != nil, bounds.width > 0 else { return }
        let easing = CAMediaTimingFunction(name: .easeInEaseOut)
        let pulses = Float(AitvarasTokens.Count.needsYouPulses)

        let drift = CABasicAnimation(keyPath: "transform.translation.x")
        drift.fromValue = 0
        drift.toValue = bounds.width * 2
        drift.duration = AitvarasTokens.Duration.needsYouBreath * 2
        drift.repeatCount = .infinity
        base.add(drift, forKey: "drift")

        if tint == .row, !flashed {
            flashed = true
            flash.add(wave(to: 0.7, over: AitvarasTokens.Duration.needsYouPulse, easing, count: pulses), forKey: "flash")
        }
        let breathing = wave(to: 0.9, over: AitvarasTokens.Duration.needsYouBreath, easing, count: .infinity)
        if tint == .row {
            breathing.beginTime = CACurrentMediaTime() + AitvarasTokens.Duration.needsYouPulse * Double(pulses)
        }
        breath.add(breathing, forKey: "breath")
    }

    /// Up from nothing and back, `count` times.
    private func wave(
        to peak: Float, over duration: TimeInterval, _ easing: CAMediaTimingFunction, count: Float
    ) -> CAAnimation {
        let wave = CABasicAnimation(keyPath: "opacity")
        wave.fromValue = 0
        wave.toValue = peak
        wave.duration = duration / 2
        wave.autoreverses = true
        wave.timingFunction = easing
        wave.repeatCount = count
        return wave
    }
}
