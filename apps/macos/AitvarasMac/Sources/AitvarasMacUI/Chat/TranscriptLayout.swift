import AitvarasCore
import AitvarasTokens
import AppKit
import SwiftUI

/// What one transcript row shows, as a stack of parts with known heights.
/// The same description is measured (for the table's row height) and
/// laid out (by the row view), so the measured height is the drawn height.
@MainActor
struct RowLayout {
    enum Style {
        case plain
        /// The user's message: only as wide as its text, at the trailing edge.
        case bubble
        /// A filled, rounded block (card, terminal output).
        case block(background: SwiftUI.Color)
    }

    enum Part {
        case text(NSAttributedString)
        /// Buttons in one row, right to left in importance order.
        case buttons([RowButton])
        /// A question: its options as a pop-up, plus a field when typed
        /// answers are allowed.
        case question(QuestionView)
        /// A Markdown block: text, code, math, a table, a picture, a rule.
        case markdown(MarkdownPart)
    }

    var style: Style = .plain
    /// Leading inset inside the content column (indented tool output).
    var indent: CGFloat = 0
    var parts: [Part]

    static let rowPadding = AitvarasTokens.Space.s
    static let blockPadding = AitvarasTokens.Space.md
    static let bubblePadding = CGSize(width: AitvarasTokens.Space.md, height: AitvarasTokens.Space.sm)
    /// The widest a bubble gets, as a share of the column.
    static let bubbleShare: CGFloat = 0.8
    static let partGap = AitvarasTokens.Space.s
    static let buttonHeight = AitvarasTokens.Control.heightMd
    static let fieldHeight = AitvarasTokens.Control.heightSm + 2
    /// Widest the text column gets, so lines stay readable on wide windows.
    static let columnMax = CGFloat(AitvarasTokens.ChatRatio.columnWidth) * AitvarasTokens.Chat.size
    static let sideInset = AitvarasTokens.Space.xl

    /// The text column for a table of `width`: centered, at most `columnMax`.
    static func column(in width: CGFloat) -> (x: CGFloat, width: CGFloat) {
        let usable = max(40, width - 2 * sideInset)
        let column = min(usable, columnMax)
        return ((width - column) / 2, column)
    }

    /// Width available to the parts.
    func contentWidth(in width: CGFloat) -> CGFloat {
        var content = Self.column(in: width).width - indent
        switch style {
        case .plain: break
        case .block: content -= 2 * Self.blockPadding
        case .bubble:
            content = content * Self.bubbleShare - 2 * Self.bubblePadding.width
            let text = parts.map { part in
                switch part {
                case .text(let text): TextMeasure.width(of: text)
                case .buttons(let buttons): ButtonBar.width(of: buttons)
                case .question, .markdown: content
                }
            }.max() ?? 0
            content = min(content, text)
        }
        return max(20, content)
    }

    /// The fill behind the parts, in a row of `size`.
    func blockFrame(in size: CGSize) -> NSRect {
        let column = Self.column(in: size.width)
        var width = column.width - indent
        var x = column.x + indent
        if case .bubble = style {
            width = contentWidth(in: size.width) + 2 * Self.bubblePadding.width
            x = column.x + column.width - width
        }
        return NSRect(x: x, y: Self.rowPadding, width: width, height: size.height - 2 * Self.rowPadding)
    }

    var background: SwiftUI.Color? {
        switch style {
        case .plain: nil
        case .bubble: AitvarasTokens.Color.Surface.userBubble
        case .block(let background): background
        }
    }

    /// Between the fill and the parts.
    var padding: CGSize {
        switch style {
        case .plain: .zero
        case .bubble: Self.bubblePadding
        case .block: CGSize(width: Self.blockPadding, height: Self.blockPadding)
        }
    }

    func height(of part: Part, width: CGFloat) -> CGFloat {
        switch part {
        case .text(let text): TextMeasure.height(of: text, width: width)
        case .buttons: Self.buttonHeight
        case .question(let question):
            TextMeasure.height(of: RowStyle.body(question.prompt), width: width)
                + Self.partGap + Self.fieldHeight
                + (question.freeText ? Self.partGap + Self.fieldHeight : 0)
        case .markdown(let part): part.height(width: width)
        }
    }

    /// The row's height in a table of `width`.
    func height(width: CGFloat) -> CGFloat {
        let content = contentWidth(in: width)
        var total = parts.map { height(of: $0, width: content) }.reduce(0, +)
        total += CGFloat(max(0, parts.count - 1)) * Self.partGap
        total += 2 * padding.height
        return ceil(total + 2 * Self.rowPadding)
    }
}

struct RowButton {
    enum Kind { case primary, normal, destructive }
    let title: String
    let kind: Kind
    let action: @MainActor () -> Void
}

/// Measures wrapped text the way an `NSTextField` draws it.
@MainActor
enum TextMeasure {
    private static let field: NSTextField = {
        let field = NSTextField(wrappingLabelWithString: "")
        field.isEditable = false
        field.isSelectable = true
        return field
    }()


    static func height(of text: NSAttributedString, width: CGFloat) -> CGFloat {
        guard text.length > 0 else { return 0 }
        field.attributedStringValue = text
        let size = field.cell?.cellSize(
            forBounds: NSRect(x: 0, y: 0, width: width, height: .greatestFiniteMagnitude))
        return ceil(size?.height ?? 0)
    }

    /// The width the field needs to draw `text` on one line.
    static func width(of text: NSAttributedString) -> CGFloat {
        guard text.length > 0 else { return 0 }
        field.attributedStringValue = text
        let size = field.cell?.cellSize(
            forBounds: NSRect(x: 0, y: 0, width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude))
        return ceil(size?.width ?? 0)
    }
}

/// Fonts and colors of transcript text.
@MainActor
enum RowStyle {
    static var bodyFont: NSFont { .systemFont(ofSize: AitvarasTokens.Chat.size) }
    static var monoFont: NSFont {
        .monospacedSystemFont(
            ofSize: AitvarasTokens.Chat.size * CGFloat(AitvarasTokens.ChatRatio.codeSize),
            weight: .regular)
    }

    /// What the line height adds above each line of body text.
    static var extraLeading: CGFloat {
        let line = bodyFont.ascender - bodyFont.descender + bodyFont.leading
        return max(0, line * (CGFloat(AitvarasTokens.ChatRatio.lineHeight) / 1.2 - 1))
    }

    static func paragraph() -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineHeightMultiple = CGFloat(AitvarasTokens.ChatRatio.lineHeight) / 1.2
        style.lineBreakMode = .byWordWrapping
        return style
    }

    static func body(
        _ text: String, color: SwiftUI.Color = AitvarasTokens.Color.Text.primary,
        font: NSFont? = nil
    ) -> NSAttributedString {
        NSAttributedString(string: text, attributes: [
            .font: font ?? bodyFont,
            .foregroundColor: NSColor(color),
            .paragraphStyle: paragraph(),
        ])
    }

    static func mono(_ text: String, color: SwiftUI.Color) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineBreakMode = .byCharWrapping
        return NSAttributedString(string: text, attributes: [
            .font: monoFont, .foregroundColor: NSColor(color), .paragraphStyle: style,
        ])
    }

    static func caption(_ text: String, color: SwiftUI.Color, centered: Bool = false)
        -> NSAttributedString
    {
        let style = NSMutableParagraphStyle()
        style.alignment = centered ? .center : .natural
        style.lineBreakMode = .byWordWrapping
        return NSAttributedString(string: text, attributes: [
            .font: NSFont.systemFont(ofSize: AitvarasTokens.Text.footnote),
            .foregroundColor: NSColor(color), .paragraphStyle: style,
        ])
    }

    /// A bold line followed by detail text.
    static func titled(_ title: String, _ detail: String?, color: SwiftUI.Color)
        -> NSAttributedString
    {
        let text = NSMutableAttributedString(
            attributedString: body(title, color: color, font: .boldSystemFont(ofSize: AitvarasTokens.Chat.size)))
        if let detail, !detail.isEmpty {
            text.append(body("  " + detail, color: AitvarasTokens.Color.Text.secondary))
        }
        return text
    }
}

/// What the transcript's buttons do.
@MainActor
struct TranscriptActions {
    var approve: (_ cardId: String, _ forProject: Bool) -> Void = { _, _ in }
    var deny: (_ cardId: String) -> Void = { _ in }
    var answerPlan: (_ request: String, _ approve: Bool) -> Void = { _, _ in }
    var openAttachment: (_ seq: UInt64, _ id: String) -> Void = { _, _ in }
    var answerQuestions: (_ request: String, _ answers: [QuestionAnswer]) -> Void = { _, _ in }
}

/// Answers typed or chosen in a questions card, read when it's submitted.
@MainActor
final class QuestionInputs {
    var read: [() -> QuestionAnswer] = []
}

@MainActor
enum TranscriptLayouts {
    /// Output lines shown under a tool; the rest stays with the agent.
    static let outputLines = 12

    static func layout(
        _ item: TranscriptItem, actions: TranscriptActions, inputs: QuestionInputs = QuestionInputs(), seq: UInt64 = 0
    ) -> RowLayout {
        let text = AitvarasTokens.Color.Text.self
        switch item {
        case .user(let message, let accepted, let attachments):
            var parts: [RowLayout.Part] = []
            if !message.isEmpty || attachments.isEmpty {
                parts.append(.text(RowStyle.body(message, color: accepted ? text.primary : text.secondary)))
            }
            for attachment in attachments {
                parts.append(.buttons([
                    RowButton(title: attachment.name, kind: .normal) {
                        actions.openAttachment(seq, attachment.id)
                    }
                ]))
            }
            return RowLayout(
                style: .bubble,
                parts: parts)
        case .assistant(let answer, let commentary):
            return RowLayout(parts: MarkdownLayouts.parts(answer, color: commentary ? text.secondary : text.primary))
        case .tool(let name, let summary, let state, let reason, let output, let outputCut, let warnings):
            var parts: [RowLayout.Part] = [
                .text(RowStyle.titled("\(glyph(state)) \(name)", summary, color: color(state)))
            ]
            parts += warningParts(warnings)
            if let reason, !reason.isEmpty {
                parts.append(.text(RowStyle.caption("Denied: \(reason)", color: AitvarasTokens.Color.State.failed)))
            }
            let shown = lastLines(output, cut: outputCut)
            if !shown.isEmpty {
                parts.append(.text(RowStyle.mono(shown, color: text.secondary)))
            }
            return RowLayout(parts: parts)
        case .command(let command, let output):
            var parts: [RowLayout.Part] = [.text(RowStyle.mono("$ " + command, color: text.terminal))]
            let shown = lastLines(output, cut: false)
            if !shown.isEmpty { parts.append(.text(RowStyle.mono(shown, color: text.terminal))) }
            return RowLayout(style: .block(background: AitvarasTokens.Color.Surface.terminal), parts: parts)
        case .approval(_, let cardId, let tool, let summary, _, let warnings, let canAllowForProject, let answered, let actionable):
            var parts: [RowLayout.Part] = [
                .text(RowStyle.titled("Run \(tool)?", summary, color: text.primary))
            ]
            parts += warningParts(warnings)
            if actionable, let cardId {
                var buttons = [
                    RowButton(title: "Allow once", kind: .primary) { actions.approve(cardId, false) }
                ]
                if canAllowForProject {
                    buttons.append(RowButton(title: "Always allow in this project", kind: .normal) {
                        actions.approve(cardId, true)
                    })
                }
                buttons.append(RowButton(title: "Deny", kind: .destructive) { actions.deny(cardId) })
                parts.append(.buttons(buttons))
            } else {
                parts.append(.text(RowStyle.caption(answered ? "Answered" : "No longer waiting", color: text.tertiary)))
            }
            return card(parts, waiting: actionable)
        case .plan(let request, let plan, let answered, let actionable):
            var parts: [RowLayout.Part] = [
                .text(RowStyle.body("Plan", font: .boldSystemFont(ofSize: AitvarasTokens.Chat.size))),
            ] + MarkdownLayouts.parts(plan, color: text.primary)
            if actionable {
                parts.append(.buttons([
                    RowButton(title: "Approve plan", kind: .primary) { actions.answerPlan(request, true) },
                    RowButton(title: "Keep planning", kind: .normal) { actions.answerPlan(request, false) },
                ]))
            } else {
                parts.append(.text(RowStyle.caption(answered ? "Answered" : "No longer waiting", color: text.tertiary)))
            }
            return card(parts, waiting: actionable)
        case .questions(let request, let questions, let answered, let actionable):
            var parts: [RowLayout.Part] = []
            if actionable {
                parts += questions.map { .question($0) }
                parts.append(.buttons([
                    RowButton(title: "Answer", kind: .primary) {
                        actions.answerQuestions(request, inputs.read.map { $0() })
                    }
                ]))
            } else {
                parts += questions.map { .text(RowStyle.body($0.prompt, color: text.secondary)) }
                parts.append(.text(RowStyle.caption(answered ? "Answered" : "No longer waiting", color: text.tertiary)))
            }
            return card(parts, waiting: actionable)
        case .marker(let message, let tone):
            let color: SwiftUI.Color = switch tone {
            case .info: text.tertiary
            case .warning: AitvarasTokens.Color.State.needsYou
            case .error: AitvarasTokens.Color.State.failed
            }
            return RowLayout(parts: [.text(RowStyle.caption(message, color: color, centered: true))])
        }
    }

    /// Text streaming in after the last row.
    static func streaming(_ text: Markdown) -> RowLayout {
        RowLayout(parts: MarkdownLayouts.parts(text, color: AitvarasTokens.Color.Text.secondary))
    }

    private static func warningParts(_ warnings: [String]) -> [RowLayout.Part] {
        guard let line = CommandWarnings.line(warnings) else { return [] }
        return [.text(RowStyle.caption(line, color: CommandWarnings.color))]
    }

    private static func card(_ parts: [RowLayout.Part], waiting: Bool) -> RowLayout {
        RowLayout(
            style: .block(background: waiting
                ? AitvarasTokens.Color.State.needsYouCard : AitvarasTokens.Color.Surface.card),
            parts: parts)
    }

    static func lastLines(_ output: String, cut: Bool) -> String {
        let trimmed = output.hasSuffix("\n") ? String(output.dropLast()) : output
        guard !trimmed.isEmpty else { return "" }
        let lines = trimmed.split(separator: "\n", omittingEmptySubsequences: false)
        guard lines.count > outputLines || cut else { return trimmed }
        let kept = lines.suffix(outputLines).joined(separator: "\n")
        return "…\n" + kept
    }

    private static func glyph(_ state: ToolRowState) -> String {
        switch state {
        case .running: "◌"
        case .waitingForApproval: "?"
        case .succeeded: "✓"
        case .failed: "✗"
        case .denied: "⊘"
        }
    }

    private static func color(_ state: ToolRowState) -> SwiftUI.Color {
        switch state {
        case .running: AitvarasTokens.Color.State.running
        case .waitingForApproval: AitvarasTokens.Color.State.needsYou
        case .succeeded: AitvarasTokens.Color.Text.primary
        case .failed, .denied: AitvarasTokens.Color.State.failed
        }
    }
}
