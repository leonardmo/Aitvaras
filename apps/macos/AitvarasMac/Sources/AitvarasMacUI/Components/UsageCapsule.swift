import AitvarasCore
import AitvarasTokens
import SwiftUI

/// One usage limit as the capsule shows it (composer.md, "Usage capsule").
struct UsageReading: Equatable {
    /// "5h", small before the number.
    let short: String
    /// "5 hours", in the details.
    let name: String
    /// 0 to 100; nil once the limit's reset has passed, until the agent
    /// reports again.
    let percent: Int?
    let resets: Date?

    enum Level: Equatable { case low, elevated, high }

    var level: Level? {
        percent.map { $0 >= 85 ? .high : $0 >= 50 ? .elevated : .low }
    }

    var text: String { percent.map { "\($0)%" } ?? "–" }

    /// The limits `usage` has, at `now`.
    static func readings(_ usage: AgentUsage, now: Date) -> [UsageReading] {
        func reading(_ window: UsageWindow?, _ short: String, _ name: String) -> UsageReading? {
            window.map { window in
                let resets = window.resetsMs.map { Date(timeIntervalSince1970: Double($0) / 1000) }
                let outdated = resets.map { $0 <= now } ?? false
                return UsageReading(
                    short: short, name: name, percent: outdated ? nil : Int(window.usedPercent),
                    resets: outdated ? nil : resets)
            }
        }
        return [reading(usage.fiveHour, "5h", "5 hours"), reading(usage.weekly, "W", "Week")].compactMap { $0 }
    }

    /// "Resets at 16:00", or with the day when that isn't today.
    func resetText(now: Date, calendar: Calendar = .current, locale: Locale) -> String {
        guard percent != nil else { return "No new numbers since the reset" }
        guard let resets else { return "Reset time not reported" }
        let time = Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar, timeZone: calendar.timeZone)
        if calendar.isDate(resets, inSameDayAs: now) { return "Resets at \(resets.formatted(time))" }
        let day = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone).weekday(.wide)
        return "Resets on \(resets.formatted(day)) at \(resets.formatted(time))"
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

/// How much of the 5-hour and the weekly limit is used.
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

    var body: some View {
        VStack(spacing: 0) {
            if !readings.isEmpty {
                HStack(spacing: 0) {
                    ForEach(readings, id: \.short) { $0.fill }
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
        .frame(width: AitvarasTokens.Composer.usageMiniWidth, height: AitvarasTokens.Control.heightMd)
        .gauge()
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
            ForEach(readings, id: \.short) { reading in
                MeterRow(
                    name: reading.name, value: reading.text,
                    fraction: Double(reading.percent ?? 0) / 100,
                    gradient: (reading.level ?? .low).gradient,
                    note: reading.resetText(now: now, calendar: calendar, locale: locale))
            }
        }
        .font(.system(size: AitvarasTokens.Text.body))
    }
}

/// A name, its value, a bar and a line below.
struct MeterRow: View {
    let name: String
    let value: String
    let fraction: Double
    let gradient: Gradient
    let note: String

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
            Text(note)
                .font(.system(size: AitvarasTokens.Text.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}
