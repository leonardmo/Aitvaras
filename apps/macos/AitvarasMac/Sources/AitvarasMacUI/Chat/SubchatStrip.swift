import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The open chat's subchats above its composer (composer.md, "Subchats").
struct SubchatStrip: View {
    let subchats: [PlacedSubchat]
    let folded: Bool
    var now: Date?
    var fold: () -> Void = {}
    var open: (PlacedSubchat) -> Void = { _ in }
    var dismiss: (PlacedSubchat) -> Void = { _ in }
    var stopAll: () -> Void = {}
    @State var showsAll = false

    var body: some View {
        let model = SubchatStripModel(subchats: subchats, showsAll: showsAll)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: AitvarasTokens.Space.xs) {
                Text(model.title)
                    .fontWeight(AitvarasTokens.FontWeight.medium)
                    .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    .lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: AitvarasTokens.Space.sm)
                if model.canStop {
                    Button("Stop All", action: stopAll)
                        .buttonStyle(.aitvaras(.plain, size: .sm))
                        .help("Stop this chat and all of its subchats")
                }
                Button(action: fold) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: AitvarasTokens.Text.caption, weight: AitvarasTokens.FontWeight.semibold))
                        .rotationEffect(.degrees(folded ? 0 : 90))
                }
                .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
                .help(folded ? "Show the subchats" : "Fold the subchats")
                .accessibilityLabel("Subchats")
                .accessibilityValue(folded ? "Collapsed" : "Expanded")
            }
            .frame(height: AitvarasTokens.Layout.rowHeight)
            if !folded {
                ForEach(model.shown) { row($0) }
                if let more = model.more {
                    Button(more) { showsAll = true }
                        .buttonStyle(.aitvaras(.plain, size: .sm))
                        .padding(.leading, AitvarasTokens.Icon.frameMd)
                }
            }
        }
        .font(.system(size: AitvarasTokens.Text.footnote))
        .padding(.trailing, AitvarasTokens.Space.xs)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Subchats")
    }

    private func row(_ subchat: PlacedSubchat) -> some View {
        let chat = subchat.row.chat
        return HStack(spacing: AitvarasTokens.Space.xs) {
            Button { open(subchat) } label: {
                HStack(spacing: AitvarasTokens.Space.sm) {
                    GlyphIcon(name: chat.glyph, state: chat.dot)
                    Text(chat.title)
                        .foregroundStyle(AitvarasTokens.Color.Text.primary)
                        .layoutPriority(1)
                    Text(subchat.step).foregroundStyle(AitvarasTokens.Color.Text.secondary)
                    Spacer(minLength: 0)
                    if let since = subchat.row.sinceMs, subchat.away == nil {
                        RunningTime(since: Date(timeIntervalSince1970: Double(since) / 1000), now: now)
                    }
                }
                .lineLimit(1)
                .frame(maxWidth: .infinity, minHeight: AitvarasTokens.Layout.rowHeight, alignment: .leading)
                .contentShape(.rect)
                .opacity(subchat.away == nil ? 1 : 0.5)
            }
            .buttonStyle(.plain)
            .help(subchat.step.isEmpty ? chat.title : "\(chat.title): \(subchat.step)")
            if !subchat.isActive, chat.unseen, subchat.away == nil {
                Button { dismiss(subchat) } label: {
                    Image(systemName: "xmark").font(.system(size: AitvarasTokens.Text.caption))
                }
                .buttonStyle(.aitvaras(.plain, size: .sm, shape: .icon))
                .help("Take it off this list")
                .accessibilityLabel("Take \(chat.title) off this list")
            }
        }
    }
}

/// "2:14", counting up.
private struct RunningTime: View {
    let since: Date
    let now: Date?

    var body: some View {
        if let now {
            time(now)
        } else {
            TimelineView(.periodic(from: .now, by: 1)) { time($0.date) }
        }
    }

    private func time(_ date: Date) -> some View {
        Text(TurnPanelModel.minutes(date.timeIntervalSince(since)))
            .monospacedDigit()
            .foregroundStyle(AitvarasTokens.Color.Text.secondary)
    }
}
