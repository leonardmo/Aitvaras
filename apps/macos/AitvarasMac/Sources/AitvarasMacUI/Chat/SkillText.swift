import AitvarasCore
import AitvarasTokens
import SwiftUI

/// The whole text of a skill an agent asks to add or change, never cut and
/// never rendered (transcript-and-cards.md, the Skill row).
struct SkillText: View {
    let skill: ProposalSkillView
    /// Among other changes, where the card's title doesn't name it.
    let named: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: AitvarasTokens.Space.sm) {
            if named {
                Text(verbatim: "Skill “\(skill.name)”").fontWeight(AitvarasTokens.FontWeight.semibold)
            }
            Text(verbatim: skill.file)
                .font(.aitvaras(.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
                .textSelection(.enabled)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(skill.lines.indices, id: \.self) { SkillTextLine(line: skill.lines[$0]) }
            }
            .padding(.vertical, AitvarasTokens.Space.sm)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(AitvarasTokens.Color.Surface.cardWell, in: .rect(cornerRadius: AitvarasTokens.Radius.sm))
            Text("New chats in this project use it.")
                .font(.aitvaras(.footnote))
                .foregroundStyle(AitvarasTokens.Color.Text.secondary)
        }
    }
}

private struct SkillTextLine: View {
    let line: ProposalSkillLine

    /// It carries the meaning, so color is never the only cue.
    private var sign: String {
        switch line.change {
        case .added: "+"
        case .removed: "−"
        case .same: ""
        }
    }

    private var ground: Color {
        switch line.change {
        case .added: AitvarasTokens.Color.State.finishedTint
        case .removed: AitvarasTokens.Color.Risk.fill
        case .same: .clear
        }
    }

    private var spoken: String {
        switch line.change {
        case .added: "Added: \(line.text)"
        case .removed: "Removed: \(line.text)"
        case .same: line.text
        }
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 0) {
            Text(sign).frame(width: AitvarasTokens.Space.lg, alignment: .leading)
            Text(verbatim: line.text.isEmpty ? " " : line.text)
                .frame(maxWidth: .infinity, alignment: .leading)
                .textSelection(.enabled)
        }
        .font(.system(size: AitvarasTokens.Text.footnote, design: .monospaced))
        .padding(.horizontal, AitvarasTokens.Space.md)
        .background(ground)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken)
    }
}
