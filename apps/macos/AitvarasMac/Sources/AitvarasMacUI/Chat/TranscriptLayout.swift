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
        /// A tool call (T3): a tight, indented well, apart from the answer.
        case tool
    }

    enum Part {
        case text(NSAttributedString)
        /// Buttons in one row, right to left in importance order.
        case buttons([RowButton])
        /// A card that asks for something.
        case card(CardContent, CardInputs)
        /// A glyph and a quiet line.
        case line(QuietLine)
        /// A Markdown block: text, code, math, a table, a picture, a rule.
        case markdown(MarkdownPart)
        /// A message's files, opened on click.
        case attachments([AttachmentTileModel], open: (String) -> Void)
    }

    var style: Style = .plain
    /// Leading inset inside the content column (indented tool output).
    var indent: CGFloat = 0
    var parts: [Part]

    /// Above and below the row's content.
    var rowPadding = AitvarasTokens.Space.s
    /// The turn's activity panel, across the column below the parts.
    var panel: TurnPanelModel?
    /// Its view, which goes from row to row with it.
    var panelView: NSView?
    /// Shown in a panel instead: the row takes no room. (A table row
    /// can't be zero points high.)
    static let hidden: CGFloat = 0.0001
    /// Quiet rows sit close together.
    static let linePadding = AitvarasTokens.Space.xxs / 2
    static let blockPadding = AitvarasTokens.Space.md
    static let toolPadding = CGSize(width: AitvarasTokens.Space.sm, height: AitvarasTokens.Space.xxs)
    /// How far tool calls sit in from the answer's edge.
    static let toolIndent = AitvarasTokens.Space.lg
    static let bubblePadding = CGSize(width: AitvarasTokens.Space.md, height: AitvarasTokens.Space.sm)
    /// The widest a bubble gets, as a share of the column.
    static let bubbleShare: CGFloat = 0.8
    static let partGap = AitvarasTokens.Space.s
    static let buttonHeight = AitvarasTokens.Control.heightMd
    /// Widest the text column gets, so lines stay readable on wide windows.
    static var columnMax: CGFloat { CGFloat(AitvarasTokens.ChatRatio.columnWidth) * Appearance.shared.chatSize }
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
        case .tool: content -= 2 * Self.toolPadding.width
        case .bubble:
            content = content * Self.bubbleShare - 2 * Self.bubblePadding.width
            let text = parts.map { part in
                switch part {
                case .text(let text): TextMeasure.width(of: text)
                case .buttons(let buttons): ButtonBar.width(of: buttons)
                case .attachments(let tiles, _): Self.attachmentsSize(tiles, width: content).width
                case .card, .line, .markdown: content
                }
            }.max() ?? 0
            content = min(content, text)
        }
        return max(20, content)
    }

    /// The fill behind the parts, in a row of `size`.
    func blockFrame(in size: CGSize) -> NSRect {
        let column = Self.column(in: size.width)
        let panelSpace = panelSpace(in: size.width)
        var width = column.width - indent
        var x = column.x + indent
        if case .bubble = style {
            width = contentWidth(in: size.width) + 2 * Self.bubblePadding.width
            x = column.x + column.width - width
        }
        return NSRect(x: x, y: rowPadding, width: width, height: size.height - 2 * rowPadding - panelSpace)
    }

    var background: SwiftUI.Color? {
        switch style {
        case .plain: nil
        case .bubble: AitvarasTokens.Color.Surface.userBubble
        case .block(let background): background
        case .tool: AitvarasTokens.Color.Surface.code
        }
    }

    /// Between the fill and the parts.
    var padding: CGSize {
        switch style {
        case .plain: .zero
        case .bubble: Self.bubblePadding
        case .block: CGSize(width: Self.blockPadding, height: Self.blockPadding)
        case .tool: Self.toolPadding
        }
    }

    /// What belongs to a quiet line starts under its text.
    func inset(of index: Int) -> CGFloat {
        guard index > 0, case .line = parts[0] else { return 0 }
        return QuietLine.glyphWidth + QuietLine.gap
    }

    func height(of part: Part, width: CGFloat) -> CGFloat {
        switch part {
        case .text(let text): TextMeasure.height(of: text, width: width)
        case .buttons: Self.buttonHeight
        case .card(let content, let inputs): Self.cardHeight(content, inputs, width: width)
        case .line(let line): line.height(width: width)
        case .markdown(let part): part.height(width: width)
        case .attachments(let tiles, _): Self.attachmentsSize(tiles, width: width).height
        }
    }

    /// The tiles' own layout decides, at most `width` wide.
    static func attachmentsSize(_ tiles: [AttachmentTileModel], width: CGFloat) -> CGSize {
        let host = NSHostingController(rootView: AttachmentTiles(tiles: tiles))
        let size = host.sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude))
        return CGSize(width: ceil(size.width), height: ceil(size.height))
    }

    /// The row's height in a table of `width`.
    func height(width: CGFloat) -> CGFloat {
        if parts.isEmpty { return panel == nil ? Self.hidden : ceil(panelSpace(in: width) + 2 * rowPadding) }
        let content = contentWidth(in: width)
        var total = parts.indices.map { height(of: parts[$0], width: content - inset(of: $0)) }.reduce(0, +)
        total += CGFloat(max(0, parts.count - 1)) * Self.partGap
        total += 2 * padding.height
        return ceil(total + panelSpace(in: width) + 2 * rowPadding)
    }

    /// The panel's height and the gap above it.
    func panelSpace(in width: CGFloat) -> CGFloat {
        panel.map { $0.height(width: Self.column(in: width).width) + (parts.isEmpty ? 0 : AitvarasTokens.Space.md) } ?? 0
    }

    /// The card's own layout decides, at exactly this width.
    private static func cardHeight(_ content: CardContent, _ inputs: CardInputs, width: CGFloat) -> CGFloat {
        let host = NSHostingController(rootView: AskCard(content: content, inputs: inputs).frame(width: width))
        return ceil(host.sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height)
    }
}

extension RowLayout {
    /// A card's place among those that wait, in its head.
    mutating func count(_ waiting: WaitingCards, _ card: WaitingCards.Card) {
        parts = parts.map { part in
            guard case .card(var content, let inputs) = part else { return part }
            content.count = { waiting.count(of: card) }
            return .card(content, inputs)
        }
    }
}

struct RowButton {
    enum Kind { case primary, normal, plain, destructive }
    let title: String
    let kind: Kind
    let action: @MainActor () -> Void
    /// Why it can't be pressed; it is greyed then.
    var blocked: String?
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
    static var bodyFont: NSFont { .systemFont(ofSize: Appearance.shared.chatSize) }
    static var monoFont: NSFont {
        .monospacedSystemFont(
            ofSize: Appearance.shared.chatSize * CGFloat(AitvarasTokens.ChatRatio.codeSize),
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
            attributedString: body(title, color: color, font: .boldSystemFont(ofSize: Appearance.shared.chatSize)))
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
    var cancelMessage: (String) -> Void = { _ in }
    var deny: (_ cardId: String) -> Void = { _ in }
    var answerPlan: (_ request: String, _ approve: Bool) -> Void = { _, _ in }
    var openAttachment: (_ seq: UInt64, _ id: String) -> Void = { _, _ in }
    /// In a copy of a chat: the device its files stay on.
    var attachmentsOwner: String?
    var answerQuestions: (_ request: String, _ answers: [QuestionAnswer]) -> Void = { _, _ in }
    /// Undo on a memory line (D20).
    var undoMemory: (_ undo: MemoryUndoView) -> Void = { _ in }
    var forgetMemory: (_ memory: MemoryRow) -> Void = { _ in }
    var editMemory: (_ memory: MemoryRow) -> Void = { _ in }
    /// Opens the Memory page.
    var openMemory: () -> Void = {}
    /// Opens a file of this chat's on this Mac, such as the transcript a
    /// catch-up named; `nil` for a chat on another device (#282).
    var openFile: ((String) -> Void)?
    /// Stops the turn that says nothing and goes on; `nil` in a copy.
    var stopAndContinue: (@MainActor () async -> Void)?
    /// Starts a review of what the chat changed; `nil` in a copy.
    var startReview: (@MainActor () async -> Void)?
    /// Lets the agent make a declined proposal once more; `nil` in a copy.
    var allowProposalAgain: ((_ id: String, _ revision: UInt32) -> Void)?
    /// Opens another chat, such as the subchat a note is about.
    var openChat: ((String) -> Void)?
    /// What explains a command of the chat (D30); nil where the user has it
    /// off, and in a copy.
    var explain: @MainActor (Explainable) -> AskExplanation? = { _ in nil }
    /// The Run button of a command in an answer; `nil` where nothing can run.
    var offer: ((_ seq: UInt64, _ command: String) -> RunOffer?)?
    /// Brings a picture of a row from the device that runs the chat; `nil`
    /// where nothing can.
    var picture: ((_ seq: UInt64, _ picture: RemotePicture) -> PictureOffer?)?
}

@MainActor
enum TranscriptLayouts {
    /// Whether it is a card the user can answer now.
    static func waits(_ item: TranscriptItem) -> Bool {
        switch item {
        case .approval(_, let card, _, _, _, _, _, _, _, let actionable, _, _, _, _, _): actionable && card != nil
        case .plan(_, _, _, let actionable, _), .questions(_, _, _, let actionable, _): actionable
        default: false
        }
    }

    /// Output lines shown under a tool; the rest stays with the agent.
    static let outputLines = 12

    static func layout(
        _ item: TranscriptItem, actions: TranscriptActions, inputs: CardInputs = CardInputs(), seq: UInt64 = 0,
        expanded: Bool = false, toggle: @escaping @MainActor () -> Void = {}, resized: @escaping @MainActor () -> Void = {}
    ) -> RowLayout {
        let text = AitvarasTokens.Color.Text.self
        switch item {
        case .user(let message, let accepted, let attachments, let intoTurn):
            var parts: [RowLayout.Part] = []
            if !attachments.isEmpty {
                let tiles = attachments.map { AttachmentTileModel($0, owner: actions.attachmentsOwner) }
                parts.append(.attachments(tiles, open: { actions.openAttachment(seq, $0) }))
            }
            if !message.isEmpty || attachments.isEmpty {
                parts.append(.text(RowStyle.body(message, color: accepted ? text.primary : text.secondary)))
            }
            if intoTurn {
                // The app's word, not the user's: a copied message is without it.
                let note = NSMutableAttributedString(attributedString: RowStyle.caption("Delivered", color: text.tertiary))
                note.addAttribute(.copiesAs, value: "", range: NSRange(location: 0, length: note.length))
                parts.append(.text(note))
            }
            return RowLayout(
                style: .bubble,
                parts: parts)
        case .handed(let summary, let from, let chat, let line, let task, let instructions, let edited):
            let words = HandedWords(
                summary: summary, from: from, chat: chat, line: line, text: task, instructions: instructions, edited: edited)
            return handed(words, actions: actions, expanded: expanded, toggle: toggle)
        case .assistant(let answer, let commentary):
            return RowLayout(parts: MarkdownLayouts.parts(
                answer, color: commentary ? text.secondary : text.primary, offer: { actions.offer?(seq, $0) },
                picture: { actions.picture?(seq, $0) }))
        case .tool(
            let name, let summary, let state, let reason, let output, let outputCut, let warnings, let flagged,
            let memory, let files, let label, let proposal
        ):
            if let proposal { return proposalLine(proposal, actions: actions, expanded: expanded, toggle: toggle) }
            if let memory { return memoryLine(memory, actions: actions) }
            let ask = RequestContent.runsCommand(name) ? actions.explain(.row(seq)) : nil
            var layout = tool(
                name, label, summary, state, reason, output, outputCut, warnings, flagged: flagged, files: files,
                explains: ask != nil, expanded: expanded, toggle: toggle)
            if expanded, let ask { layout.parts += explanation(inputs.explaining, ask, resized) }
            return layout
        case .conversation(let id, let summary, let detail, let cancellable, let subchat):
            var layout = line(QuietLine(
                mark: .symbol("bubble.left.and.bubble.right", text.secondary),
                text: RowStyle.caption(summary, color: text.secondary),
                button: RowButton(title: expanded ? "Hide" : "Show", kind: .plain, action: toggle),
                second: subchat.flatMap { chat in
                    actions.openChat.map { open in RowButton(title: "Open", kind: .plain) { open(chat) } }
                }))
            if expanded {
                layout.parts.append(.text(RowStyle.body(detail)))
                if cancellable {
                    layout.parts.append(.buttons([
                        RowButton(title: "Cancel message", kind: .normal) { actions.cancelMessage(id) }
                    ]))
                }
            }
            return layout
        case .command(let command, let output):
            var parts: [RowLayout.Part] = [.text(RowStyle.mono("$ " + command, color: text.terminal))]
            let shown = expanded ? output : lastLines(output, cut: false)
            if !shown.isEmpty { parts.append(.text(RowStyle.mono(shown, color: text.terminal))) }
            return RowLayout(style: .block(background: AitvarasTokens.Color.Surface.terminal), parts: parts)
        case .approval(
            _, let cardId, let tool, let summary, let detail, let warnings, let canAllowForProject, let alwaysCommand,
            let answered,
            let actionable, let reviewing, let blocked, let unreviewed, let label, let settled
        ):
            if let reviewing, !answered, !actionable {
                return self.reviewing(label ?? tool, summary, warnings, reviewing)
            }
            let request = RequestContent(tool: tool, title: label, summary: summary, detail: detail, warnings: warnings)
                .stopped(blocked, unreviewed: unreviewed).allowing(alwaysCommand)
            guard actionable, let cardId else {
                let words = [label, summary.isEmpty && label == nil ? tool : summary].compactMap { $0 }
                return resolved(answered, settled, RequestContent.visible(words.filter { !$0.isEmpty }.joined(separator: ": ")))
            }
            var buttons = [
                RowButton(title: "Deny", kind: .normal) { actions.deny(cardId) },
                RowButton(title: "Allow once", kind: .primary) { actions.approve(cardId, false) },
            ]
            if canAllowForProject {
                buttons.insert(RowButton(title: request.always, kind: .plain) {
                    actions.approve(cardId, true)
                }, at: 0)
            }
            var content = CardContent(request: request, buttons: buttons)
            (content.showsAll, content.toggleAll) = (expanded, toggle)
            if request.command != nil, let ask = actions.explain(.card(cardId)) {
                content.explain = CardExplanation(ask: ask, resized: resized)
            }
            return card(content, inputs)
        case .plan(let request, let plan, let answered, let actionable, let settled):
            guard actionable else {
                var layout = resolved(
                    answered, settled, "plan",
                    button: RowButton(title: expanded ? "Hide" : "Show", kind: .plain, action: toggle))
                if expanded {
                    layout.parts += MarkdownLayouts.parts(plan, color: text.primary, picture: { actions.picture?(seq, $0) })
                }
                return layout
            }
            return card(CardContent(
                symbol: "list.bullet", title: "Plan",
                tone: .needsYou, body: .plan(plan, picture: { actions.picture?(seq, $0) }),
                buttons: [
                    RowButton(title: "Keep planning", kind: .normal) { actions.answerPlan(request, false) },
                    RowButton(title: "Approve plan", kind: .primary) { actions.answerPlan(request, true) },
                ]), inputs)
        case .questions(let request, let questions, let answered, let actionable, let settled):
            guard actionable else {
                return resolved(answered, settled, questions.map(\.prompt).joined(separator: "; "))
            }
            return card(CardContent(
                symbol: "questionmark.circle",
                title: questions.count == 1 ? questions[0].prompt : "\(questions.count) questions",
                tone: .needsYou, body: .questions(questions),
                buttons: [
                    RowButton(title: "Answer", kind: .primary) {
                        actions.answerQuestions(request, questions.map {
                            QuestionAnswer(question: $0.id, values: inputs.values(for: $0))
                        })
                    }
                ]), inputs)
        case .caughtUp(let message, let handover, let file):
            // The exact handover sent, on Show (#282).
            var layout = line(QuietLine(
                mark: .symbol("arrow.triangle.swap", text.secondary),
                text: RowStyle.caption(message, color: text.secondary), wraps: true,
                button: RowButton(title: expanded ? "Hide" : "Show", kind: .plain, action: toggle)))
            if expanded {
                layout.parts.append(.text(RowStyle.mono(handover, color: text.secondary)))
                if let open = actions.openFile, !file.isEmpty {
                    layout.parts.append(.buttons([
                        RowButton(title: "Open transcript.md", kind: .plain) { open(file) }
                    ]))
                }
            }
            return layout
        case .marker(let message, let tone):
            let (symbol, color): (String, SwiftUI.Color) = switch tone {
            case .info: ("text.alignleft", text.secondary)
            case .warning: ("pause.circle.fill", AitvarasTokens.Color.State.stopped)
            case .error: ("exclamationmark.circle.fill", AitvarasTokens.Color.State.failed)
            }
            return line(QuietLine(
                mark: .symbol(symbol, color), text: RowStyle.caption(message, color: text.secondary), wraps: true))
        }
    }

    /// A call the Auto reviewer judges (D33): the running dot, the call, and
    /// the stage with the time so far, so the wait has a name.
    static func reviewing(
        _ tool: String, _ summary: String, _ warnings: [String], _ reviewing: ReviewingView
    ) -> RowLayout {
        let stage = switch reviewing.stage {
        case .quick: "quick check"
        case .reasoned: "taking a closer look"
        }
        var layout = line(QuietLine(
            mark: .running,
            text: QuietLine.tool(RequestContent.plainName(tool), summary.isEmpty ? tool : summary),
            ticking: .init(
                words: "Reviewing, \(stage)",
                since: Date(timeIntervalSince1970: Double(reviewing.startedMs) / 1000))))
        layout.parts += warningParts(warnings)
        return layout
    }

    /// A tool call (T3): one line in an indented well, with its one status
    /// (S2) and its warnings as a badge. What the reviewer would have
    /// stopped stands under it; Show opens the reason and the output.
    private static func tool(
        _ name: String, _ label: String?, _ summary: String, _ state: ToolRowState, _ reason: String?, _ output: String,
        _ outputCut: Bool, _ warnings: [String], flagged: String? = nil, files: [String] = [], explains: Bool = false, expanded: Bool,
        toggle: @escaping @MainActor () -> Void = {}
    ) -> RowLayout {
        let text = AitvarasTokens.Color.Text.self
        let status: NSAttributedString? = switch state {
        case .running, .succeeded: nil
        case .waitingForApproval: RowStyle.caption("Waiting for you", color: text.secondary)
        case .failed: RowStyle.caption("Failed", color: AitvarasTokens.Color.Accent.destructive)
        case .denied: RowStyle.caption("Denied", color: text.secondary)
        case .notRun: RowStyle.caption("Not run", color: text.secondary)
        }
        let trailing = NSMutableAttributedString()
        if let badge = CommandWarnings.badge(warnings) { trailing.append(badge) }
        if let status {
            if trailing.length > 0 { trailing.append(NSAttributedString(string: "   ")) }
            trailing.append(status)
        }
        let shown = expanded ? output : lastLines(output, cut: outputCut)
        let reason = reason.flatMap { $0.isEmpty ? nil : $0 }
        let opens = !shown.isEmpty || reason != nil || explains
        var layout = RowLayout(
            style: .tool,
            indent: RowLayout.toolIndent,
            parts: [.line(QuietLine(
                mark: state == .running ? .running : .symbol(symbol(tool: name), text.secondary),
                text: QuietLine.tool(label ?? RequestContent.plainName(name), summary, files: files),
                trailing: trailing.length > 0 ? trailing : nil,
                button: opens
                    ? RowButton(title: expanded ? "Hide" : "Show", kind: .plain, action: toggle) : nil))],
            rowPadding: RowLayout.linePadding)
        // Always under the row, not behind Show: the call already ran (D33).
        if let flagged { layout.parts.append(flaggedPart(flagged)) }
        guard expanded else { return layout }
        if let reason { layout.parts.append(.text(RowStyle.caption(reason, color: text.secondary))) }
        if !shown.isEmpty { layout.parts.append(.text(RowStyle.mono(shown, color: text.secondary))) }
        return layout
    }

    /// Explain in a command's opened row, or what came of it.
    private static func explanation(
        _ explaining: Explaining, _ ask: @escaping AskExplanation, _ changed: @escaping @MainActor () -> Void
    ) -> [RowLayout.Part] {
        let text = AitvarasTokens.Color.Text.self
        let button = RowLayout.Part.buttons([
            RowButton(title: "Explain", kind: .plain) { explaining.start(ask, changed: changed) }
        ])
        func note(_ words: String) -> RowLayout.Part { .text(RowStyle.caption(words, color: text.secondary)) }
        return switch explaining.state {
        case .none: [button]
        case .running: [note("Explaining…")]
        case .off: [note(HeadWords.off)]
        case .done(let words): [.text(RowStyle.body(words, color: text.primary)), note(HeadWords.byModel)]
        case .failed(let why): [note(why), button]
        }
    }

    /// A configuration proposal in the details: what became of it, and
    /// what it wanted to change on Show.
    static func proposalLine(
        _ proposal: ProposalLineView, actions: TranscriptActions, expanded: Bool,
        toggle: @escaping @MainActor () -> Void
    ) -> RowLayout {
        let secondary = AitvarasTokens.Color.Text.secondary
        let changes = proposal.changes.map(\.label)
        let answer = switch proposal.answer {
        case _ where proposal.refused:
            proposal.byParent ? "The parent chat rejected this earlier" : "You rejected this earlier in this chat"
        case .waiting: "Proposed"
        case .approved: proposal.turnedDown ? "You declined a part" : "You accepted"
        case .rejected: proposal.byParent ? "The parent chat declined" : "You declined"
        }
        var layout = line(QuietLine(
            mark: .symbol("slider.horizontal.3", secondary),
            text: RowStyle.caption(
                "\(answer): \(changes.isEmpty ? "configuration changes" : changes.joined(separator: ", "))",
                color: secondary),
            button: proposal.changes.isEmpty
                ? nil : RowButton(title: expanded ? "Hide" : "Show", kind: .plain, action: toggle)))
        if expanded {
            for change in proposal.changes {
                layout.parts.append(.text(RowStyle.caption(
                    "\(change.label)\nBefore: \(change.before)\nAfter: \(change.after)", color: secondary)))
            }
        }
        if proposal.turnedDown {
            if proposal.mayRepeat {
                layout.parts.append(.text(RowStyle.caption("The agent can propose this again.", color: secondary)))
            } else if let allow = actions.allowProposalAgain {
                layout.parts.append(.buttons([
                    RowButton(title: "Allow Again", kind: .normal) { allow(proposal.id, proposal.revision) }
                ]))
            }
        }
        return layout
    }

    /// A memory tool call (D20; transcript-and-cards.md, "Memory"): one
    /// quiet line, "Saved: …" with Undo while the change is the memory's
    /// latest, "Recalled 3 memories" with Show. An erased memory reads
    /// "Erased".
    static func memoryLine(_ memory: MemoryLineView, actions: TranscriptActions) -> RowLayout {
        let secondary = AitvarasTokens.Color.Text.secondary
        let (symbol, text) = memoryWords(memory)
        let undoButton = memory.undo.map { undo in
            RowButton(title: "Undo", kind: .plain) { actions.undoMemory(undo) }
        }
        let status = memory.undone ? RowStyle.caption("Undone", color: secondary) : nil
        var layout: RowLayout
        if let details = memory.details {
            var buttons: [RowButton] = []
            switch details.state {
            case .active, .archived:
                buttons.append(RowButton(title: "Forget", kind: .plain) { actions.forgetMemory(details) })
                buttons.append(RowButton(title: "Edit", kind: .normal) { actions.editMemory(details) })
            case .trashed:
                break
            }
            if let undoButton { buttons.append(undoButton) }
            let source = MemoryWords.source(details.source)
            let caption = details.alwaysKnown ? source + ", always known" : source
            var parts: [RowLayout.Part] = [
                .line(QuietLine(mark: .symbol(symbol, secondary),
                    text: RowStyle.caption(text, color: secondary), trailing: status)),
                .text(RowStyle.body(details.text, color: AitvarasTokens.Color.Text.primary)),
                .text(RowStyle.caption(caption, color: secondary))
            ]
            if !buttons.isEmpty { parts.append(.buttons(buttons)) }
            layout = RowLayout(style: .block(background: AitvarasTokens.Color.Surface.card), parts: parts)
        } else {
            var button = undoButton
            if button == nil, memory.kind == .found, !memory.memories.isEmpty {
                button = RowButton(title: "Show", kind: .plain) { actions.openMemory() }
            }
            let factStatus = memory.alwaysKnown ? RowStyle.caption("Always known", color: secondary) : nil
            layout = line(QuietLine(mark: .symbol(symbol, secondary),
                text: RowStyle.caption(text, color: secondary), trailing: status ?? factStatus, button: button))
        }
        for replacement in memory.replacements {
            let undo = replacement.undo.map { change in
                RowButton(title: "Undo", kind: .plain) { actions.undoMemory(change) }
            }
            let title = replacement.memory.title ?? "Erased"
            layout.parts.append(.line(QuietLine(mark: .symbol("trash", secondary),
                text: RowStyle.caption("Moved to trash: " + title, color: secondary),
                trailing: replacement.undone ? RowStyle.caption("Undone", color: secondary) : nil,
                button: undo)))
        }
        return layout
    }

    /// The glyph and words of a memory line.
    static func memoryWords(_ memory: MemoryLineView) -> (String, String) {
        func title(_ reference: MemoryRefView?) -> String {
            guard let reference else { return "a sensitive memory" }
            return reference.title ?? "Erased"
        }
        switch memory.kind {
        case .saved: return ("lightbulb", "Saved: " + title(memory.memories.first))
        case .changed: return ("pencil", "Changed: " + title(memory.memories.first))
        case .trashed: return ("trash", "Moved to trash: " + title(memory.memories.first))
        case .found:
            switch memory.memories.count {
            case 0: return ("magnifyingglass", "Recalled no memories")
            case 1: return ("magnifyingglass", "Recalled: " + title(memory.memories.first))
            default: return ("magnifyingglass", "Recalled \(memory.memories.count) memories")
            }
        }
    }

    /// The symbol of a tool's row and of its bubble.
    static func symbol(tool name: String) -> String {
        let gateway = "mcp__aitvaras__"
        let name = name.lowercased()
        return switch name.hasPrefix(gateway) ? String(name.dropFirst(gateway.count)) : name {
        case "bash", "shell", "bashoutput", "killshell", "worktree_setup": "terminal"
        case "read", "notebookread": "doc.text"
        case "edit", "multiedit", "write", "notebookedit": "pencil"
        case "grep", "glob", "ls", "toolsearch": "magnifyingglass"
        case "webfetch", "websearch", "web_search", "aitvaras_web_search", "aitvaras_open_page": "globe"
        case "task", "agent": "person.2"
        case "todowrite": "checklist"
        default: "wrench.adjustable"
        }
    }

    /// What the user didn't type (transcript-and-cards.md, "Quiet rows").
    private static func handed(
        _ words: HandedWords, actions: TranscriptActions, expanded: Bool, toggle: @escaping @MainActor () -> Void
    ) -> RowLayout {
        let secondary = AitvarasTokens.Color.Text.secondary
        let row = NSMutableAttributedString(attributedString: RowStyle.caption(words.row, color: secondary))
        // The caption's own line break would cut the line without "…".
        let oneLine = NSMutableParagraphStyle()
        oneLine.lineBreakMode = .byTruncatingTail
        row.addAttribute(.paragraphStyle, value: oneLine, range: NSRange(location: 0, length: row.length))
        if let link = words.opens.flatMap(ChatNameLink.url), let name = words.name, actions.openChat != nil {
            row.addAttributes(
                [.link: link, .foregroundColor: NSColor(AitvarasTokens.Color.Text.link)], range: name)
        }
        var layout = line(QuietLine(
            mark: .symbol(words.text.isEmpty ? "text.alignleft" : "arrow.turn.down.right", secondary), text: row,
            trailing: words.note.map { RowStyle.caption($0, color: AitvarasTokens.Color.Text.tertiary) },
            button: RowButton(title: expanded ? "Hide" : "Show", kind: .plain, action: toggle),
            openChat: actions.openChat))
        if expanded {
            for (title, text) in words.open {
                if !title.isEmpty { layout.parts.append(.text(RowStyle.caption(title, color: secondary))) }
                layout.parts.append(.text(RowStyle.body(text, color: title.isEmpty ? AitvarasTokens.Color.Text.primary : secondary)))
            }
        }
        return layout
    }

    private static func line(_ line: QuietLine) -> RowLayout {
        RowLayout(parts: [.line(line)], rowPadding: RowLayout.linePadding)
    }

    /// What became of a card: "Allowed on Phone: npm test". A device before
    /// this version says only that it was answered.
    private static func resolved(
        _ answered: Bool, _ settled: SettledView?, _ what: String, button: RowButton? = nil
    ) -> RowLayout {
        let symbol = switch settled?.mark ?? (answered ? .yes : .gone) {
        case .yes: "checkmark"
        case .no: "xmark"
        case .gone: "clock"
        }
        let words = settled?.words ?? (answered ? "Answered" : "No longer waiting")
        return line(QuietLine(
            mark: .symbol(symbol, AitvarasTokens.Color.Text.secondary),
            text: RowStyle.caption(
                "\(words): \(what)", color: AitvarasTokens.Color.Text.secondary),
            wraps: true, button: button))
    }

    /// The card of a row that waits, to show it outside its own transcript.
    static func card(
        _ item: TranscriptItem, actions: TranscriptActions, inputs: CardInputs, count: @escaping @MainActor () -> String?
    ) -> CardContent? {
        guard waits(item), case .card(var content, _)? = layout(item, actions: actions, inputs: inputs).parts.first
        else { return nil }
        // Not a row, so the card itself keeps whether it shows everything.
        content.toggleAll = nil
        content.count = count
        return content
    }

    private static func card(_ content: CardContent, _ inputs: CardInputs) -> RowLayout {
        RowLayout(parts: [.card(content, inputs)], rowPadding: AitvarasTokens.Space.sm)
    }

    /// Text streaming in after the last row.
    static func streaming(_ text: Markdown) -> RowLayout {
        RowLayout(parts: MarkdownLayouts.parts(text, color: AitvarasTokens.Color.Text.secondary))
    }

    /// The text of a Full access call's mark (D33): the call already ran.
    static func flaggedText(_ reason: String) -> String {
        "The reviewer would have stopped this: \(reason)"
    }

    /// Under a call that ran in Full access and that the reviewer would
    /// have stopped (D33), in the warnings' color.
    private static func flaggedPart(_ reason: String) -> RowLayout.Part {
        .text(CommandWarnings.marked(flaggedText(reason)))
    }

    private static func warningParts(_ warnings: [String]) -> [RowLayout.Part] {
        guard let line = CommandWarnings.line(warnings) else { return [] }
        return [.text(CommandWarnings.marked(line))]
    }

    static func lastLines(_ output: String, cut: Bool) -> String {
        let trimmed = output.hasSuffix("\n") ? String(output.dropLast()) : output
        guard !trimmed.isEmpty else { return "" }
        let lines = trimmed.split(separator: "\n", omittingEmptySubsequences: false)
        guard lines.count > outputLines || cut else { return trimmed }
        let kept = lines.suffix(outputLines).joined(separator: "\n")
        return "…\n" + kept
    }
}
