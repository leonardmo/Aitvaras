import AitvarasCore
import AitvarasTokens
import SwiftUI

/// One usage limit as the capsule shows it (composer.md, "Usage capsule").
struct UsageReading: Equatable, Identifiable {
    /// Two limits may have the same name.
    let id: String
    /// "5h", small before the number.
    let short: String
    /// "5 hours", in the details.
    let name: String
    /// 0 to 100; nil once the limit's reset has passed, until the agent
    /// reports again.
    let percent: Int?
    let resets: Date?
    /// How long the limit's window is, in seconds; nil when not reported.
    var length: TimeInterval?

    enum Level: Equatable { case low, elevated, high }

    var level: Level? {
        percent.map { $0 >= 85 ? .high : $0 >= 50 ? .elevated : .low }
    }

    var text: String { percent.map { "\($0)%" } ?? "–" }

    /// All of `limits` at `now`, for the details.
    static func readings(_ limits: [UsageLimitView], now: Date) -> [UsageReading] {
        limits.map { limit in
            let resets = limit.resetsMs.map { Date(timeIntervalSince1970: Double($0) / 1000) }
            let outdated = resets.map { $0 <= now } ?? false
            return UsageReading(
                id: limit.id, short: limit.short, name: limit.title, percent: outdated ? nil : Int(limit.usedPercent),
                resets: outdated ? nil : resets, length: limit.lengthMs.map { Double($0) / 1000 })
        }
    }

    /// The ones the capsule has room for. `model`: the id and the name of
    /// the chosen model, for a limit of its own.
    static func capsule(_ usage: AgentUsage, model: [String] = [], now: Date) -> [UsageReading] {
        readings(capsuleLimits(limits: usage.limits, model: model), now: now)
    }

    /// "Resets at 16:00", or with the day when that isn't today.
    func resetText(now: Date, calendar: Calendar = .current, locale: Locale) -> String {
        guard percent != nil else { return "No new numbers since the reset" }
        guard let resets else { return "Reset time not reported" }
        return "Resets \(Self.when(resets, at: "at", now: now, calendar: calendar, locale: locale))"
    }

    /// The share of the window's time that has passed, 0 to 1; nil without
    /// a reset time still to come and a window length.
    func elapsed(now: Date) -> Double? {
        guard percent != nil, let resets, resets > now, let length, length > 0 else { return nil }
        return min(max(1 - resets.timeIntervalSince(now) / length, 0), 1)
    }

    /// When the limit is reached if its use goes on as it did since the
    /// window began; nil unless that is before the reset. Before a tenth of
    /// the window has passed, a few messages would decide it.
    func runsOut(now: Date) -> Date? {
        guard let percent, percent < 100, let length, let elapsed = elapsed(now: now), elapsed >= 0.1,
              Double(percent) > elapsed * 100 else { return nil }
        return now.addingTimeInterval(elapsed * length * Double(100 - percent) / Double(percent))
    }

    /// "Ahead of pace: at this rate the limit is reached at about 15:20",
    /// or nothing to say. An estimate, so rounded down: to 5 minutes today,
    /// else to the hour.
    func paceText(now: Date, calendar: Calendar = .current, locale: Locale) -> String? {
        guard let runsOut = runsOut(now: now) else { return nil }
        let parts = calendar.dateComponents([.minute, .second, .nanosecond], from: runsOut)
        let today = calendar.isDate(runsOut, inSameDayAs: now)
        let minutes = today ? (parts.minute ?? 0) % 5 : parts.minute ?? 0
        let rounded = runsOut.addingTimeInterval(
            -Double(minutes * 60 + (parts.second ?? 0)) - Double(parts.nanosecond ?? 0) / 1e9)
        let shown = rounded > now ? rounded : runsOut
        let when = Self.when(shown, at: "at about", now: now, calendar: calendar, locale: locale)
        return "Ahead of pace: at this rate the limit is reached \(when)"
    }

    /// "at 16:00", or "on Friday at 16:00" when that isn't today.
    static func when(_ date: Date, at: String, now: Date, calendar: Calendar, locale: Locale) -> String {
        let time = Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar, timeZone: calendar.timeZone)
        if calendar.isDate(date, inSameDayAs: now) { return "\(at) \(date.formatted(time))" }
        let day = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone).weekday(.wide)
        return "on \(date.formatted(day)) \(at) \(date.formatted(time))"
    }
}

extension UsageReading.Level {
    var gradient: Gradient {
        switch self {
        case .low: AitvarasTokens.Gradient.gaugeLow
        case .elevated: AitvarasTokens.Gradient.gaugeElevated
        case .high: AitvarasTokens.Gradient.gaugeHigh
        }
    }
}

extension UsageReading {
    @ViewBuilder fileprivate var fill: some View {
        if let level {
            LinearGradient(gradient: level.gradient, startPoint: .leading, endPoint: .trailing)
        } else {
            AitvarasTokens.Color.Fill.secondary
        }
    }

    fileprivate var ink: Color {
        switch level {
        case .high: AitvarasTokens.Palette.Neutral.n0
        case .low, .elevated: AitvarasTokens.Palette.Neutral.ink
        case nil: AitvarasTokens.Color.Text.secondary
        }
    }
}

extension View {
    /// The gloss and hairline every gauge shares.
    fileprivate func gauge() -> some View {
        overlay {
            LinearGradient(
                stops: [
                    .init(color: AitvarasTokens.Palette.Neutral.n0.opacity(0.4), location: 0),
                    .init(color: .clear, location: 0.55),
                ], startPoint: .top, endPoint: .bottom)
                .allowsHitTesting(false)
        }
        // A line on the edge, half of it clipped away: an inner border
        // drawn separately misses the fills' edges where two meet.
        .overlay { Capsule().stroke(AitvarasTokens.Color.Surface.glassShade, lineWidth: 1) }
        .clipShape(.capsule)
        .contentShape(.capsule)
    }
}

/// How much of the account's windows and of the model's own limit is used.
struct UsageCapsule: View {
    let readings: [UsageReading]

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Array(readings.enumerated()), id: \.offset) { index, reading in
                segment(reading)
                    .padding(.leading, index == 0 ? 10 : 6)
                    .padding(.trailing, index == readings.count - 1 ? 10 : 6)
                    .frame(maxHeight: .infinity)
                    .background { reading.fill }
                    .overlay(alignment: .leading) {
                        if index > 0 { AitvarasTokens.Palette.Neutral.ink.opacity(0.22).frame(width: 1) }
                    }
            }
        }
        .fixedSize(horizontal: true, vertical: false)
        .frame(height: AitvarasTokens.Control.heightMd)
        .gauge()
    }

    private func segment(_ reading: UsageReading) -> some View {
        HStack(spacing: 3) {
            Text(reading.short)
                .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.medium))
            Text(reading.text)
                .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.bold))
                .monospacedDigit()
        }
        .foregroundStyle(reading.ink)
    }
}

/// The limits and the context in one, where there is no room for both.
struct MiniUsageCapsule: View {
    let readings: [UsageReading]
    /// 0 to 1; nil without a context to show.
    var context: Double?
    var width = AitvarasTokens.Composer.usageMiniWidth
    var height = AitvarasTokens.Control.heightMd

    var body: some View {
        VStack(spacing: 0) {
            if !readings.isEmpty {
                HStack(spacing: 0) {
                    ForEach(readings) { $0.fill }
                }
            }
            if let context {
                GeometryReader { space in
                    LinearGradient(
                        gradient: AitvarasTokens.Gradient.dusk, startPoint: .leading, endPoint: .trailing)
                        .frame(width: space.size.width * min(max(context, 0), 1))
                }
            }
        }
        // Behind the whole capsule, so the empty part has no edge of its own.
        .background(AitvarasTokens.Color.Fill.pressed)
        .frame(width: width, height: height)
        .gauge()
    }
}

/// How fast a local model answered last, where the others have limits. It
/// keeps its place while nothing was measured yet.
struct SpeedPill: View {
    let tokensPerSecond: UInt32?

    var body: some View {
        Text("\(tokensPerSecond.map(String.init) ?? "–") tok/s")
            .font(.system(size: AitvarasTokens.Text.footnote, weight: AitvarasTokens.FontWeight.medium))
            .monospacedDigit()
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
            .padding(.horizontal, AitvarasTokens.Space.sm)
            .frame(height: AitvarasTokens.Control.heightMd)
            .background(AitvarasTokens.Color.Fill.secondary, in: .capsule)
            .fixedSize()
            .help(Self.spoken(tokensPerSecond))
            .accessibilityElement()
            .accessibilityLabel(Self.spoken(tokensPerSecond))
    }

    static func spoken(_ speed: UInt32?) -> String {
        guard let speed else { return "Speed: not measured yet" }
        return speed == 1 ? "1 token per second" : "\(speed) tokens per second"
    }
}

/// What the capsules open.
struct UsageDetails: View {
    let agent: String
    let readings: [UsageReading]
    let now: Date
    @Environment(\.locale) private var locale
    @Environment(\.calendar) private var calendar

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.md) {
            Text("\(agent) usage").fontWeight(AitvarasTokens.FontWeight.semibold)
            ForEach(readings) { reading in
                MeterRow(
                    name: reading.name, value: reading.text,
                    fraction: Double(reading.percent ?? 0) / 100,
                    gradient: (reading.level ?? .low).gradient,
                    note: reading.resetText(now: now, calendar: calendar, locale: locale),
                    mark: reading.elapsed(now: now),
                    warning: reading.paceText(now: now, calendar: calendar, locale: locale))
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
    }
}

/// A name, its value, a bar and a line below. VoiceOver reads the lines;
/// the mark says nothing they don't.
struct MeterRow: View {
    let name: String
    let value: String
    let fraction: Double
    let gradient: Gradient
    let note: String
    /// 0 to 1: a tick on the bar.
    var mark: Double?
    /// What the mark means in words, for the bar's tooltip and VoiceOver.
    var warning: String?

    private static let markWidth: CGFloat = 2

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Text(name)
                Spacer()
                Text(value).fontWeight(AitvarasTokens.FontWeight.semibold).monospacedDigit()
            }
            GeometryReader { space in
                LinearGradient(gradient: gradient, startPoint: .leading, endPoint: .trailing)
                    .frame(width: space.size.width * min(max(fraction, 0), 1))
            }
            .frame(height: 5)
            .background(AitvarasTokens.Color.Fill.pressed)
            .clipShape(.capsule)
            .overlay {
                if let mark {
                    GeometryReader { space in
                        Capsule()
                            .fill(AitvarasTokens.Color.Text.primary)
                            .frame(width: Self.markWidth, height: 11)
                            .offset(x: (space.size.width - Self.markWidth) * min(max(mark, 0), 1), y: -3)
                    }
                    .accessibilityHidden(true)
                }
            }
            // The bar is thin: a little room around it finds the tooltip too.
            .padding(.vertical, AitvarasTokens.Space.xxs)
            .contentShape(.rect)
            .help(warning ?? "")
            .accessibilityElement()
            .accessibilityLabel(warning ?? "")
            .accessibilityHidden(warning == nil)
            .padding(.vertical, -AitvarasTokens.Space.xxs)
            Text(note)
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}
